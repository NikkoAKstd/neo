//! The agent remembers on its own: every `memory.review_interval` turns a separate review reads the
//! conversation and the current memory, and writes what is worth keeping with the `memory` tool;
//! the person is told in the conversation. `session.learn` runs the same review on demand.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_store::SessionId;
use serde_json::{json, Value};
use support::*;

fn text(s: &str) -> neo_testkit::Scripted {
    neo_testkit::Scripted::Text(vec![s.to_string()])
}

async fn run_turn(c: &mut Client, rt: &str) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    loop {
        if is_idle(&next_json(c).await) {
            return;
        }
    }
}

fn remember() -> Value {
    json!({"target": "user", "operations": [{"action": "add", "content": "Prefers short answers in French."}]})
}

async fn notes(srv: &Srv, stored: &str) -> Vec<String> {
    let (msgs, _) = srv
        .state
        .store
        .last_messages(&SessionId(stored.into()), 50)
        .await
        .unwrap();
    msgs.into_iter().map(|m| m.content).collect()
}

#[tokio::test]
async fn a_review_saves_a_fact_the_person_never_asked_to_remember_and_says_so() {
    let srv = start_with(
        vec![
            (
                "Current memory",
                vec![tool_call("m1", "memory", remember()), text("saved a note")],
            ),
            ("go", vec![text("hello")]),
        ],
        |c| c.memory.review_interval = 1,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    run_turn(&mut c, &rt).await;
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    let note = loop {
        if let Some(n) = notes(&srv, &stored)
            .await
            .into_iter()
            .find(|m| m.contains("Remembered"))
        {
            break n;
        }
        assert!(tokio::time::Instant::now() < end, "no note");
        tokio::time::sleep(Duration::from_millis(30)).await;
    };
    assert!(
        note.contains("user: Prefers short answers") && note.contains("Memory page"),
        "{note}"
    );
    let file = std::fs::read_to_string(srv._dir.path().join("memories/USER.md")).unwrap();
    assert!(file.contains("Prefers short answers in French."), "{file}");
    // The reviewer had only the memory tool and read the conversation as data.
    let req = &srv.fake.requests_for("Current memory")[0];
    assert_eq!(offered(req), ["memory"]);
    let first = serde_json::to_string(&req["messages"]).unwrap();
    assert!(
        first.contains("DATA") && first.contains("<memory"),
        "{first}"
    );
}

#[tokio::test]
async fn the_review_is_off_when_the_interval_is_zero_and_session_learn_still_works() {
    let srv = start_with(
        vec![
            (
                "Current memory",
                vec![tool_call("m1", "memory", remember()), text("ok")],
            ),
            ("go", vec![text("hello")]),
            ("Conversation to review", vec![text("nothing to save")]),
        ],
        |c| c.memory.review_interval = 0,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    run_turn(&mut c, &rt).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(srv.fake.requests_for("Current memory").is_empty());
    let r = call(&mut c, 50, "session.learn", json!({"session_id": rt})).await;
    let res = &r["result"];
    assert_eq!(
        res["remembered"][0], "user: Prefers short answers in French.",
        "{r}"
    );
    let file = std::fs::read_to_string(srv._dir.path().join("memories/USER.md")).unwrap();
    assert!(file.contains("Prefers short answers"), "{file}");
}
