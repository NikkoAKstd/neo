//! Mode de déploiement : `personal` ne contraint rien ; `enterprise` cloisonne les sessions par login, donne
//! les rôles par groupes ou par `enterprise.admins`, tient le journal d'audit et sert `/metrics`.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::auth::Identity;
use neo_server::router;
use neo_store::deployment_config::DeploymentMode;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const BOB: &str = "bob@example.com";
const BOSS: &str = "boss@example.com";

async fn rest(srv: &Srv, login: &str, method: &str, uri: &str) -> (StatusCode, String) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let st = resp.status();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, String::from_utf8_lossy(&b).into_owned())
}

async fn connect_as(srv: &Srv, login: &str) -> Client {
    let ticket = srv
        .state
        .auth
        .tokens
        .mint_ticket(
            &Identity {
                login: login.into(),
            },
            now(),
        )
        .unwrap()
        .as_str()
        .to_owned();
    let url = format!("ws://{}/api/ws?ticket={}", srv.addr, ticket);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ready = next_json(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready");
    c
}

async fn listed(c: &mut Client, id: i64) -> Vec<String> {
    let r = call(c, id, "session.list", json!({})).await;
    r["result"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["id"].as_str().map(str::to_owned))
        .collect()
}

async fn enterprise() -> Srv {
    start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec![BOSS.into()];
    })
    .await
}

#[tokio::test]
async fn enterprise_mode_isolates_sessions_per_login() {
    let srv = enterprise().await;
    let mut alice = connect_as(&srv, LOGIN).await;
    let (_, stored) = create(&mut alice).await;
    assert!(listed(&mut alice, 2).await.contains(&stored));

    // Bob neither lists nor opens Alice's session.
    let mut bob = connect_as(&srv, BOB).await;
    assert!(!listed(&mut bob, 3).await.contains(&stored));
    let r = call(&mut bob, 4, "session.resume", json!({"session_id": stored})).await;
    assert!(r["error"].is_object(), "{r}");
    let (st, _) = rest(
        &srv,
        BOB,
        "GET",
        &format!("/api/sessions/{stored}/messages"),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Alice reaches it (an empty session answers 404, never 403).
    let (st, _) = rest(
        &srv,
        LOGIN,
        "GET",
        &format!("/api/sessions/{stored}/messages"),
    )
    .await;
    assert_ne!(st, StatusCode::FORBIDDEN);

    // A declared administrator sees everything.
    let mut boss = connect_as(&srv, BOSS).await;
    assert!(listed(&mut boss, 5).await.contains(&stored));
    let r = call(
        &mut boss,
        6,
        "session.resume",
        json!({"session_id": stored}),
    )
    .await;
    assert!(r["result"].is_object(), "{r}");
    let _ = alice.close(None).await;
}

/// A copy without an owner could be opened by everyone.
#[tokio::test]
async fn the_copy_of_a_conversation_belongs_to_the_same_person() {
    let srv = enterprise().await;
    let mut alice = connect_as(&srv, LOGIN).await;
    let (rt, stored) = create(&mut alice).await;
    srv.state
        .store
        .append_message(
            &neo_store::SessionId(stored.clone()),
            neo_store::NewMessage {
                role: neo_store::Role::User,
                content: "between us".into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    let r = call(&mut alice, 2, "session.branch", json!({"session_id": rt})).await;
    let copy = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        &mut alice,
        5,
        "session.mutate",
        json!({"session_id": stored, "operation": "branch", "payload": {}}),
    )
    .await;
    let other = r["result"]["branched_session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .to_owned();

    assert!(listed(&mut alice, 3).await.contains(&copy));
    let mut bob = connect_as(&srv, BOB).await;
    let seen = listed(&mut bob, 4).await;
    for id in [copy, other] {
        assert!(!seen.contains(&id), "{seen:?}");
        let (st, _) = rest(&srv, BOB, "GET", &format!("/api/sessions/{id}/messages")).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn enterprise_roles_metrics_audit_and_disabled_logins() {
    let srv = enterprise().await;
    // Not an administrator unless declared: `default_role` is operator.
    let (_, me) = rest(&srv, BOB, "GET", "/api/auth/me").await;
    let me: Value = serde_json::from_str(&me).unwrap();
    assert_eq!(me["role"], "operator");
    assert_eq!(me["deployment"]["mode"], "enterprise");
    let (st, _) = rest(&srv, BOB, "GET", "/api/env").await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // `/metrics` is on in enterprise mode, for an administrator.
    let (st, body) = rest(&srv, BOSS, "GET", "/metrics").await;
    assert_eq!(st, StatusCode::OK);
    assert!(body.contains("neo_info{version="), "{body}");
    assert!(body.contains("mode=\"enterprise\""));
    let (st, _) = rest(&srv, BOB, "GET", "/metrics").await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // A refused request is in the audit log, and the chain holds.
    let (st, _) = rest(&srv, BOB, "PUT", "/api/env").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let mut found = false;
    for _ in 0..50 {
        let (_, body) = rest(&srv, BOSS, "GET", "/api/audit?actor=bob@example.com").await;
        let v: Value = serde_json::from_str(&body).unwrap();
        if v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "rest.PUT" && e["outcome"] == "denied")
        {
            found = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(found, "the refusal was not audited");
    let (_, body) = rest(&srv, BOSS, "GET", "/api/audit/verify").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(v["broken_at"].is_null(), "{v}");

    // An administrator disables Bob: his tokens stop working.
    let (st, _) = rest(&srv, BOSS, "POST", "/api/users/bob@example.com/disable").await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = rest(&srv, BOB, "GET", "/api/sessions").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (_, body) = rest(&srv, BOSS, "GET", "/api/users").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(v["users"]
        .as_array()
        .unwrap()
        .iter()
        .any(|u| u["login"] == BOB && u["disabled"] == true));
    // Nobody disables themselves.
    let (st, _) = rest(&srv, BOSS, "POST", "/api/users/boss@example.com/disable").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn personal_mode_constrains_nothing() {
    let srv = start_with(vec![], |c| {
        c.auth.allowed_logins = vec!["*@example.com".into()];
    })
    .await;
    let mut alice = connect_as(&srv, LOGIN).await;
    let (_, stored) = create(&mut alice).await;
    let mut bob = connect_as(&srv, BOB).await;
    assert!(listed(&mut bob, 2).await.contains(&stored));
    let (_, me) = rest(&srv, BOB, "GET", "/api/auth/me").await;
    let me: Value = serde_json::from_str(&me).unwrap();
    assert_eq!(me["role"], "admin");
    assert_eq!(me["deployment"]["mode"], "personal");
    // Metrics are opt-in in personal mode.
    let (st, _) = rest(&srv, BOB, "GET", "/metrics").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // A database copy on demand (SQLite; PostgreSQL is backed up by the database).
    let (st, body) = rest(&srv, BOB, "POST", "/api/db-backup").await;
    if neo_store::testing_on_postgres() {
        assert_eq!(st, StatusCode::CONFLICT, "{body}");
        return;
    }
    assert_eq!(st, StatusCode::OK, "{body}");
    let (_, body) = rest(&srv, BOB, "GET", "/api/db-backup").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["copies"].as_array().unwrap().len(), 1);
    // Everyone can export their own data.
    let (st, body) = rest(&srv, LOGIN, "GET", "/api/users/alice@example.com/export").await;
    assert_eq!(st, StatusCode::OK);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["sessions"][0]["id"], json!(stored));
}

async fn rest_json(
    srv: &Srv,
    login: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, String) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = resp.status();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, String::from_utf8_lossy(&b).into_owned())
}

/// `…_abc1` written `…_abc%31`: the isolation judges the id the handlers decode, not the raw path
/// (a raw unknown id used to pass, and the handler then served the decoded one).
#[tokio::test]
async fn a_percent_encoded_session_id_does_not_bypass_isolation() {
    let srv = enterprise().await;
    let mut alice = connect_as(&srv, LOGIN).await;
    let (_, stored) = create(&mut alice).await;
    let last = stored.chars().last().unwrap();
    let encoded = format!("{}%{:02X}", &stored[..stored.len() - 1], last as u32);
    // Every character encoded, too.
    let all: String = stored.bytes().map(|b| format!("%{b:02X}")).collect();

    for id in [&stored, &encoded, &all] {
        for (method, suffix) in [
            ("GET", "/export"),
            ("GET", "/messages"),
            ("PATCH", ""),
            ("DELETE", ""),
        ] {
            let (st, body) = rest(&srv, BOB, method, &format!("/api/sessions/{id}{suffix}")).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{method} {id}{suffix}: {body}");
        }
    }
    // A segment that does not decode to UTF-8 is refused, never "unknown, so allowed".
    let (st, _) = rest(&srv, BOB, "GET", "/api/sessions/%FF%FE/export").await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // The session survived, and its owner still reaches it through the encoded form.
    let mut again = connect_as(&srv, LOGIN).await;
    assert!(listed(&mut again, 7).await.contains(&stored));
    let (st, body) = rest(
        &srv,
        LOGIN,
        "GET",
        &format!("/api/sessions/{encoded}/export"),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let _ = alice.close(None).await;
}

/// `/api/fs/*` names a session workspace by `session_id` or `/workspace/<id>/…`: another login's is
/// answered like an unknown session (404, `ENOENT`), for reads and writes alike.
#[tokio::test]
async fn another_logins_workspace_is_out_of_reach_of_the_file_routes() {
    let srv = enterprise().await;
    let mut alice = connect_as(&srv, LOGIN).await;
    let (_, stored) = create(&mut alice).await;

    let (st, body) = rest_json(
        &srv,
        LOGIN,
        "POST",
        "/api/fs/write-text",
        json!({"path": "/workspace/notes.txt", "content": "secret plan", "session_id": stored}),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = rest(
        &srv,
        LOGIN,
        "GET",
        &format!("/api/fs/read-text?path=/workspace/notes.txt&session_id={stored}"),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(body.contains("\"text\""), "{body}");

    // Bob, by parameter or by path: never the content, never a write.
    for uri in [
        format!("/api/fs/read-text?path=/workspace/notes.txt&session_id={stored}"),
        format!("/api/fs/read-text?path=/workspace/{stored}/notes.txt"),
        format!("/api/fs/read-data-url?path=/workspace/notes.txt&session_id={stored}"),
        format!("/api/fs/download?path=/workspace/notes.txt&session_id={stored}"),
    ] {
        let (st, body) = rest(&srv, BOB, "GET", &uri).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{uri}: {body}");
        assert!(!body.contains("content of"), "{uri}: {body}");
    }
    let (st, body) = rest(
        &srv,
        BOB,
        "GET",
        &format!("/api/fs/list?path=/workspace/{stored}"),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(
        body.contains("ENOENT") && !body.contains("notes.txt"),
        "{body}"
    );
    let (st, _) = rest_json(
        &srv,
        BOB,
        "POST",
        "/api/fs/write-text",
        json!({"path": "/workspace/notes.txt", "content": "overwritten", "session_id": stored}),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // An administrator reaches it.
    let (st, body) = rest(
        &srv,
        BOSS,
        "GET",
        &format!("/api/fs/read-text?path=/workspace/notes.txt&session_id={stored}"),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let _ = alice.close(None).await;
}

#[tokio::test]
async fn a_phone_is_told_of_its_owners_conversations_only_where_each_sees_their_own() {
    use neo_server::push::web::Audience;
    let srv = enterprise().await;
    let mut alice = connect_as(&srv, LOGIN).await;
    let (_, stored) = create(&mut alice).await;
    let layer = &srv.state.sessions;
    assert_eq!(
        layer.push_audience(&stored).await,
        Audience::Person(LOGIN.into())
    );
    // A session of the server (scheduled task, board) can be opened by everyone.
    assert_eq!(layer.push_audience("nobody-s").await, Audience::Known);

    let srv = start_with(vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c).await;
    assert_eq!(
        srv.state.sessions.push_audience(&stored).await,
        Audience::Everyone
    );
}
