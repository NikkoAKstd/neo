//! `session.compress`, `session.context_breakdown`, `session.mutate`, a branch made through
//! `session.create`, and `GET /api/sessions/search` (formes lues par hermes-conduit).

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::{NewMessage, Role, SessionId};
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn ok(r: &Value) -> &Value {
    assert!(r.get("error").is_none(), "{r}");
    &r["result"]
}

async fn say(srv: &Srv, stored: &str, role: Role, text: &str) {
    srv.state
        .store
        .append_message(
            &SessionId(stored.into()),
            NewMessage {
                role,
                content: text.into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
}

/// A session with `turns` user/assistant pairs.
async fn chat(srv: &Srv, c: &mut Client, turns: usize) -> (String, String) {
    let (rt, stored) = create(c).await;
    for i in 1..=turns {
        say(
            srv,
            &stored,
            Role::User,
            &format!("question {i} about recycling"),
        )
        .await;
        say(srv, &stored, Role::Assistant, &format!("answer {i}")).await;
    }
    (rt, stored)
}

#[tokio::test]
async fn compress_replaces_old_turns_by_a_hidden_summary() {
    let srv = start(vec![(
        "Conversation to summarize",
        vec![text("They discussed recycling.")],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = chat(&srv, &mut c, 3).await;
    let r = call(
        &mut c,
        2,
        "session.compress",
        json!({"session_id": rt, "focus_topic": "glass"}),
    )
    .await;
    let res = ok(&r);
    assert_eq!(res["status"], "compressed", "{res}");
    assert_eq!(res["removed"], 2);
    assert_eq!(res["messages"].as_array().unwrap().len(), 4, "{res}");
    assert!(res["summary"]["headline"].is_string() && res["summary"]["token_line"].is_string());
    assert_eq!(res["summary"]["note"], "Focus: glass");

    let rows = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].display_kind.as_deref(), Some("hidden"));
    assert!(rows[0].content.contains("They discussed recycling."));
    assert_eq!(rows[1].content, "question 2 about recycling");
}

#[tokio::test]
async fn a_failed_summary_says_which_model_and_why() {
    let srv = start(vec![(
        "Conversation to summarize",
        vec![Scripted::Status(401)],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = chat(&srv, &mut c, 3).await;
    let r = call(&mut c, 2, "session.compress", json!({"session_id": rt})).await;
    assert_eq!(
        r["error"]["message"], "the summary could not be made (model fake-model: auth)",
        "{r}"
    );
}

#[tokio::test]
async fn a_short_chat_is_not_compressed() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _) = chat(&srv, &mut c, 1).await;
    let r = call(&mut c, 2, "session.compress", json!({"session_id": rt})).await;
    assert_eq!(ok(&r)["status"], "aborted");
}

#[tokio::test]
async fn the_context_breakdown_has_the_fields_the_gauge_reads() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _) = chat(&srv, &mut c, 2).await;
    let r = call(
        &mut c,
        2,
        "session.context_breakdown",
        json!({"session_id": rt}),
    )
    .await;
    let res = ok(&r);
    let cats = res["categories"].as_array().unwrap();
    assert!(cats
        .iter()
        .all(|c| c["id"].is_string() && c["label"].is_string() && c["tokens"].is_u64()));
    assert!(res["context_max"].as_u64().unwrap() > 0);
    assert!(res["context_used"].as_u64().unwrap() > 0);
    assert_eq!(res["context_used"], res["estimated_total"]);
    assert!(res["context_percent"].as_f64().unwrap() > 0.0);
    assert_eq!(res["model"], "fake-model");
}

#[tokio::test]
async fn mutate_renames_pins_archives_and_moves() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = chat(&srv, &mut c, 1).await;
    let r = call(
        &mut c,
        2,
        "session.mutate",
        json!({
        "session_id": rt, "operation": "rename", "payload": {"title": "Trash talk"},
        "request_id": "r1", "expected_revision": 0}),
    )
    .await;
    assert_eq!(ok(&r)["title"], "Trash talk");
    assert!(ok(&r)["revision"].is_i64());
    assert_eq!(ok(&r)["execution_generation"], 0);

    ok(&call(
        &mut c,
        3,
        "session.mutate",
        json!({"session_id": rt, "operation": "pin", "payload": {"pinned": true}}),
    )
    .await);
    ok(&call(
        &mut c,
        4,
        "session.mutate",
        json!({"session_id": rt, "operation": "archive", "payload": {"archived": true}}),
    )
    .await);
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.clone()))
        .await
        .unwrap();
    assert_eq!(
        (rec.title.as_deref(), rec.pinned, rec.archived),
        (Some("Trash talk"), true, true)
    );

    let r = call(
        &mut c,
        5,
        "session.mutate",
        json!({"session_id": rt, "operation": "workspace", "payload": {"cwd": "/work/app"}}),
    )
    .await;
    assert_eq!(ok(&r)["cwd"], "/work/app");

    let r = call(
        &mut c,
        6,
        "session.mutate",
        json!({"session_id": rt, "operation": "explode", "payload": {}}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4120);
    let r = call(
        &mut c,
        7,
        "session.mutate",
        json!({"session_id": rt, "operation": "pin", "payload": {}}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602);
}

#[tokio::test]
async fn mutate_branches_through_a_message() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = chat(&srv, &mut c, 2).await;
    let rows = srv
        .state
        .store
        .load_messages(&SessionId(stored.clone()))
        .await
        .unwrap();
    let through = rows[1].id; // the first answer
    let r = call(
        &mut c,
        2,
        "session.mutate",
        json!({
        "session_id": rt, "operation": "branch",
        "payload": {"title": "Fork", "through_message_id": through}}),
    )
    .await;
    let branch = ok(&r)["branched_session_id"].as_str().unwrap().to_owned();
    assert_ne!(branch, stored);
    let copied = srv
        .state
        .store
        .load_messages(&SessionId(branch.clone()))
        .await
        .unwrap();
    assert_eq!(copied.len(), 2);
    assert_eq!(copied[1].content, "answer 1");
    let rec = srv
        .state
        .store
        .get_session(&SessionId(branch))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("Fork"));
    // the parent is untouched
    assert_eq!(
        srv.state
            .store
            .load_messages(&SessionId(stored))
            .await
            .unwrap()
            .len(),
        4
    );
}

#[tokio::test]
async fn create_copies_the_messages_of_a_historical_fork() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.create", json!({
        "cols": 96, "source": "desktop", "parent_session_id": "p", "title": "Fork",
        "messages": [{"role": "user", "content": "hi"}, {"role": "assistant", "content": "hello"}]})).await;
    let res = ok(&r);
    assert_eq!(res["message_count"], 2);
    let stored = res["stored_session_id"].as_str().unwrap();
    let rows = srv
        .state
        .store
        .load_messages(&SessionId(stored.into()))
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    let r = call(
        &mut c,
        2,
        "session.create",
        json!({
        "parent_session_id": "p", "messages": [{"role": "system", "content": "x"}]}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32602);
}

async fn rest_get(srv: &Srv, uri: &str) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn search_finds_chats_by_what_was_said_in_them() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, a) = chat(&srv, &mut c, 1).await;
    let (_, b) = create(&mut c).await;
    say(&srv, &b, Role::User, "completely unrelated gardening talk").await;

    let (st, body) = rest_get(&srv, "/api/sessions/search?q=Recycling&limit=60").await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let rows = body["results"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{body}");
    assert_eq!(rows[0]["session_id"], a.as_str());
    assert!(
        rows[0]["snippet"]
            .as_str()
            .unwrap()
            .contains(">>>recycling<<<")
            || rows[0]["snippet"]
                .as_str()
                .unwrap()
                .contains(">>>Recycling<<<")
    );
    assert!(rows[0]["last_active"].is_f64() && rows[0]["session_started"].is_f64());

    // every word must be there
    let (_, body) = rest_get(&srv, "/api/sessions/search?q=recycling+gardening").await;
    assert!(body["results"].as_array().unwrap().is_empty());
    // the closest ones are apart, with the word they lack
    assert_eq!(body["closest"]["missing"], "gardening");
    assert_eq!(body["closest"]["results"][0]["session_id"], a.as_str());
    // wildcards are plain characters
    let (_, body) = rest_get(&srv, "/api/sessions/search?q=%25").await;
    assert!(body["results"].as_array().unwrap().is_empty());
    // a blank query is an empty list; excluded sources are left out
    let (_, body) = rest_get(&srv, "/api/sessions/search?q=").await;
    assert!(body["results"].as_array().unwrap().is_empty());
    let (_, body) = rest_get(
        &srv,
        "/api/sessions/search?q=recycling&exclude_sources=desktop",
    )
    .await;
    assert!(body["results"].as_array().unwrap().is_empty());
    // no token: refused
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .uri("/api/sessions/search?q=x")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

/// A long chat (about 12 000 estimated tokens) whose messages are dated `idle_min` minutes ago.
async fn long_idle_chat(srv: &Srv, c: &mut Client, idle_min: i64) -> (String, String) {
    let (rt, stored) = create(c).await;
    let filler = "recycling glass and paper ".repeat(300);
    for i in 1..=3 {
        say(srv, &stored, Role::User, &format!("question {i} {filler}")).await;
        say(
            srv,
            &stored,
            Role::Assistant,
            &format!("answer {i} {filler}"),
        )
        .await;
    }
    let past = chrono::Utc::now().timestamp_millis() - idle_min * 60_000;
    srv.state
        .store
        .exec_for_tests(
            "UPDATE messages SET created_at = ?1 WHERE session_id = ?2",
            &[&past, &stored],
        )
        .unwrap();
    (rt, stored)
}

#[tokio::test]
async fn a_long_chat_resumed_after_a_pause_is_summarised_before_the_turn() {
    let srv = start_with(
        vec![
            (
                "Conversation to summarize",
                vec![text("They discussed recycling at length.")],
            ),
            // After the summary the first user message is no longer « question 1 ».
            ("recycling", vec![text("Welcome back.")]),
        ],
        |c| c.compression.resume_idle_minutes = 30,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = long_idle_chat(&srv, &mut c, 45).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "I am back"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    let rows = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(
        rows[0].display_kind.as_deref(),
        Some("hidden"),
        "summary first"
    );
    assert!(rows[0]
        .content
        .contains("They discussed recycling at length."));
    assert!(rows.iter().any(|r| r.content == "I am back"));
    assert!(rows.iter().any(|r| r.content == "Welcome back."));
    assert!(
        !rows.iter().any(|r| r.content.starts_with("question 1 ")),
        "old turns replaced"
    );
}

#[tokio::test]
async fn a_recent_or_disabled_resume_keeps_the_history() {
    for (minutes, idle) in [(30, 10), (0, 600)] {
        let srv = start_with(
            vec![
                ("Conversation to summarize", vec![text("SHOULD NOT APPEAR")]),
                ("question 1", vec![text("Hello again.")]),
            ],
            |c| c.compression.resume_idle_minutes = minutes,
        )
        .await;
        let mut c = connect(&srv).await;
        let (rt, stored) = long_idle_chat(&srv, &mut c, idle).await;
        send(
            &mut c,
            2,
            "prompt.submit",
            json!({"session_id": rt, "text": "I am back"}),
        )
        .await;
        read_until(&mut c, is_idle).await;
        let rows = srv
            .state
            .store
            .load_messages(&SessionId(stored))
            .await
            .unwrap();
        assert!(
            rows[0].content.starts_with("question 1 "),
            "minutes={minutes} idle={idle}"
        );
        assert!(!rows.iter().any(|r| r.content.contains("SHOULD NOT APPEAR")));
    }
}
