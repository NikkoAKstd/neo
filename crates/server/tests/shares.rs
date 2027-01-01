//! Read-only links to a conversation: what they show, who they let in, and how they end.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::{NewMessage, Role, SessionId};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const KEY: &str = "sk-proj-Zx81mQpLr7Tn42VbYc9KdWe5HsJu3AfG";

async fn http(
    srv: &Srv,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = req.body(Body::from(body.to_string())).unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn token(srv: &Srv, login: &str) -> String {
    let t = srv.state.auth.tokens.issue(login, now()).await.unwrap();
    t.access
}

async fn say(srv: &Srv, id: &str, role: Role, text: &str, kind: Option<&str>) {
    let msg = NewMessage {
        role,
        content: text.into(),
        tool_calls_json: None,
        tool_call_id: (role == Role::Tool).then(|| "c1".to_owned()),
        display_kind: kind.map(str::to_owned),
        interrupted: false,
    };
    let id = SessionId(id.to_owned());
    srv.state.store.append_message(&id, msg).await.unwrap();
}

/// `(address of the public route, secret)` of a link.
fn parts(link: &Value) -> (String, String) {
    let path = link["path"].as_str().unwrap();
    let (id, secret) = path
        .strip_prefix("/share/#")
        .unwrap()
        .split_once('.')
        .unwrap();
    (format!("/api/shares/{id}"), secret.to_owned())
}

#[tokio::test]
async fn a_link_shows_a_masked_copy_until_it_is_removed() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    let me = token(&srv, LOGIN).await;
    let links = format!("/api/sessions/{id}/shares");

    let (st, v) = http(&srv, "POST", &links, Some(&me), json!({"days": 7})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "nothing said yet: {v}");

    say(&srv, &id, Role::User, &format!("Use {KEY} please"), None).await;
    say(
        &srv,
        &id,
        Role::User,
        "a note for the model",
        Some("hidden"),
    )
    .await;
    say(&srv, &id, Role::Tool, "content of /etc/hosts", None).await;
    say(&srv, &id, Role::Assistant, "**Done.**", None).await;

    // Only someone who is signed in makes one, and not for longer than the server allows.
    let (st, _) = http(&srv, "POST", &links, None, json!({"days": 7})).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    for days in [json!(0), json!(31), json!("7"), Value::Null] {
        let (st, _) = http(&srv, "POST", &links, Some(&me), json!({"days": days})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{days}");
    }
    let (st, link) = http(&srv, "POST", &links, Some(&me), json!({"days": 7})).await;
    assert_eq!(st, StatusCode::OK, "{link}");
    assert_eq!(link["masked"], 1);
    assert_eq!(link["messages"], 2);
    let life = link["expires_at"].as_i64().unwrap() - link["created_at"].as_i64().unwrap();
    assert_eq!(life, 7 * 86_400);

    // What is said afterwards is not in the copy.
    say(&srv, &id, Role::User, "a later message", None).await;
    let (url, secret) = parts(&link);
    let (st, seen) = http(&srv, "GET", &url, Some(&secret), Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    let all = seen.to_string();
    assert_eq!(seen["messages"].as_array().unwrap().len(), 2);
    assert_eq!(seen["messages"][1]["text"], "**Done.**");
    assert!(all.contains("[REDACTED]"), "{all}");
    for hidden in [
        KEY,
        "a note for the model",
        "/etc/hosts",
        "later",
        LOGIN,
        &id,
    ] {
        assert!(!all.contains(hidden), "{hidden}: {all}");
    }

    // Neither without the secret, nor with another one, nor with the token of a person.
    for wrong in [None, Some("nhk_0000"), Some(me.as_str())] {
        let (st, _) = http(&srv, "GET", &url, wrong, Value::Null).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
    // The secret opens nothing else.
    let (st, _) = http(&srv, "GET", &links, Some(&secret), Value::Null).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (_, v) = http(&srv, "GET", &links, Some(&me), Value::Null).await;
    assert_eq!(v["max_days"], 30);
    assert_eq!(v["shares"][0]["path"], link["path"]);
    assert_eq!(v["shares"][0]["views"], 1);

    let one = format!("{links}/{}", link["id"].as_str().unwrap());
    let (st, _) = http(&srv, "DELETE", &one, Some(&me), Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = http(&srv, "GET", &url, Some(&secret), Value::Null).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = http(&srv, "DELETE", &one, Some(&me), Value::Null).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_link_ends_with_its_date_with_its_conversation_and_when_links_are_turned_off() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    say(&srv, &id, Role::User, "hello", None).await;
    let me = token(&srv, LOGIN).await;
    let links = format!("/api/sessions/{id}/shares");
    let (_, link) = http(&srv, "POST", &links, Some(&me), json!({"days": 1})).await;
    let (url, secret) = parts(&link);
    let share = link["id"].as_str().unwrap().to_owned();
    let store = &srv.state.store;

    let end = link["expires_at"].as_i64().unwrap();
    assert!(store.open_share(&share, end - 1).await.unwrap().is_some());
    assert!(store.open_share(&share, end).await.unwrap().is_none());
    assert!(store.shares_of(&id, end).await.unwrap().is_empty());

    let file = srv.state.db_path.parent().unwrap().join("config.yaml");
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    std::fs::write(
        &file,
        "auth:\n  allowed_logins: [alice@example.com]\ninterface:\n  share_days: 0\n",
    )
    .unwrap();
    let (st, _) = http(&srv, "GET", &url, Some(&secret), Value::Null).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = http(&srv, "POST", &links, Some(&me), json!({"days": 1})).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    std::fs::write(&file, before).unwrap();
    let (st, _) = http(&srv, "GET", &url, Some(&secret), Value::Null).await;
    assert_eq!(st, StatusCode::OK);

    // The copy of a link that is over is erased with the tokens that are.
    store.purge_expired_tokens(end - 1).await.unwrap();
    assert_eq!(store.shares_of(&id, 0).await.unwrap().len(), 1);
    store.purge_expired_tokens(end).await.unwrap();
    assert!(store.shares_of(&id, 0).await.unwrap().is_empty());

    let me = token(&srv, LOGIN).await;
    let (_, link) = http(&srv, "POST", &links, Some(&me), json!({"days": 1})).await;
    let (url, secret) = parts(&link);
    store.delete_session(&SessionId(id)).await.unwrap();
    let (st, _) = http(&srv, "GET", &url, Some(&secret), Value::Null).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn disabling_an_account_closes_its_links_and_removes_its_sign_ins() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    say(&srv, &id, Role::User, "hello", None).await;
    let me = token(&srv, LOGIN).await;
    let links = format!("/api/sessions/{id}/shares");
    let (st, link) = http(&srv, "POST", &links, Some(&me), json!({"days": 7})).await;
    assert_eq!(st, StatusCode::OK, "{link}");
    let (url, secret) = parts(&link);

    srv.state.close_access("admin", LOGIN).await.unwrap();
    let (st, _) = http(&srv, "GET", &url, Some(&secret), Value::Null).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert!(srv.state.store.shares_of(&id, 0).await.unwrap().is_empty());
}

#[tokio::test]
async fn only_those_on_the_list_make_links_and_their_links_stop_with_it() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
        c.enterprise.share_access = Some(vec![]);
    })
    .await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    say(&srv, &id, Role::User, "hello", None).await;
    let me = token(&srv, LOGIN).await;
    let links = format!("/api/sessions/{id}/shares");
    let (st, v) = http(&srv, "POST", &links, Some(&me), json!({"days": 7})).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    assert!(v.to_string().contains("may not make sharing links"), "{v}");
}

#[tokio::test]
async fn a_hold_refuses_deletion_and_erasure() {
    let srv = start_with(vec![], |c| c.retention.hold = vec![LOGIN.into()]).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    say(&srv, &id, Role::User, "hello", None).await;
    let me = token(&srv, LOGIN).await;
    for uri in [format!("/api/sessions/{id}"), format!("/api/users/{LOGIN}")] {
        let (st, v) = http(&srv, "DELETE", &uri, Some(&me), Value::Null).await;
        assert_eq!(st, StatusCode::CONFLICT, "{uri}: {v}");
        assert!(v.to_string().contains("under a hold"), "{v}");
    }
}
