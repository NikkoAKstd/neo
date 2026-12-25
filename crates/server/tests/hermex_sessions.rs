//! Ce que hermex fait pour afficher et ouvrir une session : la liste REST `GET /api/sessions`, la
//! lecture d'une session, l'instantané de mutation, la reprise par RPC et la lecture des messages, et
//! le « Bot Chat » caché de chaque bot. Les requêtes reprennent celles de l'app (`NeoREST.swift`).
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

/// La liste de `NeoREST.sessionList` (sessions ordinaires, non archivées).
const LIST: &str = "/api/sessions?profile=default&order=recent&archived=exclude&limit=100&offset=0\
    &min_messages=1&exclude_sources=cron,kanban,oneshot,subagent,tool";

async fn http(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A session with one exchange ("hi" / "hello"), by its stored id.
async fn talked(c: &mut Client) -> (String, String) {
    let (rt, stored) = create(c).await;
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hi"}),
    )
    .await;
    let _ = read_until(c, is_idle).await;
    (rt, stored)
}

async fn srv() -> Srv {
    start(vec![("hi", vec![Scripted::Text(vec!["hello".into()])])]).await
}

use neo_testkit::Scripted;

fn code(r: &Value) -> i64 {
    r["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error in {r}"))
}

#[tokio::test]
async fn the_list_hermex_reads_is_served_under_api_sessions() {
    let srv = srv().await;
    let mut c = connect(&srv).await;
    let _empty = create(&mut c).await;
    let (_rt, stored) = talked(&mut c).await;

    let (st, v) = http(&srv, "GET", LIST, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    // The empty session is not listed (`min_messages=1`); the talked one is, as hermex decodes it.
    assert_eq!(v["total"], 1, "{v}");
    let rows = v["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{v}");
    let row = &rows[0];
    assert_eq!(row["id"], stored);
    assert_eq!(row["profile"], "default");
    assert_eq!(row["message_count"], 2);
    assert_eq!(row["preview"], "hi");
    assert!(
        row["started_at"].is_number() && row["last_active"].is_number(),
        "{row}"
    );
    assert_eq!(row["archived"], false);
    assert_eq!(row["pinned"], false);
    assert!(row["cwd"].is_null());
    // The same list as the one the app of hermes-conduit reads.
    let (_, other) = http(
        &srv,
        "GET",
        &LIST.replace("/api/sessions", "/api/profiles/sessions"),
        None,
    )
    .await;
    assert_eq!(v["sessions"], other["sessions"]);
    // Archived sessions are listed separately.
    let (_, archived) = http(
        &srv,
        "GET",
        &LIST.replace("archived=exclude", "archived=only"),
        None,
    )
    .await;
    assert_eq!(archived["total"], 0, "{archived}");
    // An unknown profile is a 404, as for the other routes.
    let (st, _) = http(
        &srv,
        "GET",
        &LIST.replace("profile=default", "profile=nobody"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn one_session_the_missing_mutation_snapshot_and_a_write_without_identity() {
    let srv = srv().await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = talked(&mut c).await;

    let (st, row) = http(
        &srv,
        "GET",
        &format!("/api/sessions/{stored}?profile=default"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{row}");
    assert_eq!(
        (row["id"].as_str(), row["profile"].as_str()),
        (Some(stored.as_str()), Some("default"))
    );
    assert_eq!(row["message_count"], 2);
    for missing in ["nope", &"x".repeat(200)] {
        let (st, v) = http(
            &srv,
            "GET",
            &format!("/api/sessions/{missing}?profile=default"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{v}");
        assert_eq!(v["detail"], "Session not found");
    }

    // No revision to name here: a 404 whose detail hermex reads as "write without an identity".
    for id in [stored.as_str(), "nope"] {
        let (st, snap) = http(
            &srv,
            "GET",
            &format!("/api/sessions/{id}/mutation-snapshot?profile=default"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{snap}");
        assert!(
            snap["detail"]
                .as_str()
                .unwrap()
                .starts_with("No such API endpoint"),
            "{snap}"
        );
    }

    // The write hermex then makes, without an identity (rename).
    let (st, done) = http(
        &srv,
        "PATCH",
        &format!("/api/sessions/{stored}"),
        Some(json!({"title": "Renamed", "profile": "default",
                    "request_id": "6f1d3c0e-0000-4000-8000-000000000001"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{done}");
    let (_, row) = http(
        &srv,
        "GET",
        &format!("/api/sessions/{stored}?profile=default"),
        None,
    )
    .await;
    assert_eq!(row["title"], "Renamed");
}

#[tokio::test]
async fn opening_a_session_goes_through_resume_replay_and_the_messages_page() {
    let srv = srv().await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = talked(&mut c).await;

    // `NeoCall.sessionResume`, as hermex sends it.
    let resumed = call(
        &mut c,
        10,
        "session.resume",
        json!({"profile": "default", "session_id": stored, "close_on_disconnect": false,
               "source": "hermex", "omit_messages": true}),
    )
    .await;
    let r = &resumed["result"];
    assert_eq!(r["session_key"], stored, "{resumed}");
    let runtime = r["session_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .expect("a runtime id")
        .to_owned();
    // The replay hermex asks for next.
    let since = call(
        &mut c,
        11,
        "session.events.since",
        json!({"session_id": runtime, "last_seen": 0}),
    )
    .await;
    let s = &since["result"];
    assert!(s["latest_seq"].as_i64().is_some_and(|n| n >= 0), "{since}");
    assert!(
        s["epoch"].as_str().is_some_and(|e| !e.is_empty()),
        "{since}"
    );
    assert!(
        s["truncated"].is_boolean() && s["events"].is_array(),
        "{since}"
    );
    let again = call(
        &mut c,
        12,
        "session.resume",
        json!({"profile": "default", "session_id": stored, "close_on_disconnect": false,
               "source": "hermex", "omit_messages": true}),
    )
    .await;
    assert_eq!(again["result"]["session_key"], stored);
    assert_eq!(again["result"]["session_id"], runtime);

    // The transcript page (`NeoREST.sessionMessages`).
    let (st, page) = http(
        &srv,
        "GET",
        &format!("/api/sessions/{stored}/messages?profile=default&order=latest&limit=100&offset=0&include_compacted=true"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{page}");
    let rows = page["messages"].as_array().unwrap();
    let roles: Vec<&str> = rows.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["user", "assistant"], "{page}");
    assert!(rows.iter().all(|m| m["id"].is_i64()), "{page}");
    // A session without messages answers 404 (hermex reads that as an empty page).
    let (_rt2, empty) = create(&mut c).await;
    let (st, _) = http(
        &srv,
        "GET",
        &format!("/api/sessions/{empty}/messages?profile=default&offset=0"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_bots_chat_is_hidden_found_by_title_and_created_when_missing() {
    let srv = srv().await;
    let mut c = connect(&srv).await;
    let find = json!({"profile": "default", "title": "Bot Chat", "include_hidden": true});

    // Not asked to look at hidden sessions, or another title: nothing found, nothing created.
    let r = call(
        &mut c,
        1,
        "session.list",
        json!({"profile": "default", "title": "Bot Chat"}),
    )
    .await;
    assert_eq!(r["result"], json!({"sessions": []}), "{r}");
    let r = call(
        &mut c,
        2,
        "session.list",
        json!({"profile": "default", "title": "Other", "include_hidden": true}),
    )
    .await;
    assert_eq!(r["result"], json!({"sessions": []}), "{r}");
    let r = call(
        &mut c,
        3,
        "session.list",
        json!({"title": "Bot Chat", "include_hidden": true}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"sessions": []}),
        "no profile, no chat to create: {r}"
    );
    let r = call(
        &mut c,
        4,
        "session.list",
        json!({"profile": "nobody", "title": "Bot Chat", "include_hidden": true}),
    )
    .await;
    assert_eq!(code(&r), -32602, "{r}");

    // The bot has no chat yet: it is created, hidden, and found again afterwards (one only).
    let first = call(&mut c, 5, "session.list", find.clone()).await;
    let rows = first["result"]["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{first}");
    let id = rows[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(rows[0]["resolved_id"], id.as_str());
    assert_eq!(rows[0]["title"], "Bot Chat");
    let second = call(&mut c, 6, "session.list", find.clone()).await;
    assert_eq!(
        second["result"]["sessions"].as_array().unwrap().len(),
        1,
        "{second}"
    );
    assert_eq!(second["result"]["sessions"][0]["id"], id.as_str());
    let rec = srv
        .state
        .store
        .get_session(&neo_store::SessionId(id.clone()))
        .await
        .unwrap();
    assert!(rec.hidden, "the chat of a bot is out of the session list");
    // ...and it never shows in the list of ordinary sessions.
    let (_, list) = http(&srv, "GET", LIST, None).await;
    assert_eq!(list["total"], 0, "{list}");

    // What `BotCreator` does for a new bot: `session.create` with the title and `hidden: true`.
    let made = call(
        &mut c,
        7,
        "session.create",
        json!({"profile": "default", "title": "Other chat", "hidden": true, "follow_profile_config": true, "source": "hermex"}),
    )
    .await;
    let stored = made["result"]["stored_session_id"]
        .as_str()
        .expect("stored id")
        .to_owned();
    let rec = srv
        .state
        .store
        .get_session(&neo_store::SessionId(stored))
        .await
        .unwrap();
    assert!(rec.hidden);
    assert_eq!(rec.title.as_deref(), Some("Other chat"));
    // A chat opened by its id resumes like any session.
    let resumed = call(
        &mut c,
        8,
        "session.resume",
        json!({"profile": "default", "session_id": id}),
    )
    .await;
    assert_eq!(resumed["result"]["session_key"], id.as_str(), "{resumed}");
}
