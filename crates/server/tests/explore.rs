//! `explore`: a read-only sub-agent answers in the same turn, and only its answer enters the
//! conversation of its parent.
#![cfg(unix)]

mod support;

use std::time::Duration;

use serde_json::{json, Value};
use support::*;

const NEEDLE: &str = "SENTINEL-FILE-TEXT";

fn ask(question: &str) -> neo_testkit::Scripted {
    tool_call(
        "x1",
        "explore",
        json!({"question": question, "where": "src/"}),
    )
}

fn results(frames: &[Value]) -> Vec<Value> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"].clone())
        .collect()
}

#[tokio::test]
async fn only_the_answer_comes_back_in_the_same_turn() {
    let srv = start(vec![
        (
            "where is the retry",
            vec![
                tool_call("r", "read_file", json!({"path": NEEDLE})),
                text("In `src/net.rs:42`."),
            ],
        ),
        ("go", vec![ask("where is the retry"), text("It is there.")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let done = frames
        .iter()
        .filter(|f| is_event(f, "message.complete"))
        .count();
    assert_eq!(done, 1, "one turn, no delivery later");

    // The parent: two calls of the model, and nothing of what the sub-agent opened.
    let parent = srv.fake.requests_for("go");
    assert_eq!(parent.len(), 2);
    let read = parent[1]["messages"].to_string();
    assert!(read.contains("In `src/net.rs:42`."), "{read}");
    assert!(!read.contains(NEEDLE), "{read}");

    // The sub-agent: its question, where to start, files to read and nothing else.
    let child = srv.fake.requests_for("where is the retry");
    assert_eq!(child.len(), 2);
    assert!(user_messages(&child[0])[0].contains("Start from: src/"));
    assert!(child[0]["messages"][0]
        .to_string()
        .contains("You only read"));
    let mut tools = offered(&child[0]);
    tools.sort();
    assert_eq!(tools, ["list_dir", "read_file", "search_files"]);

    // What it cost is the conversation's.
    let u = srv
        .state
        .store
        .session_usage(&neo_store::SessionId(stored))
        .await
        .unwrap();
    assert_eq!(u.calls, 4);
}

#[tokio::test]
async fn a_file_replaces_the_built_in_explorer() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("agents")).unwrap();
    std::fs::write(
        dir.path().join("agents/explore.md"),
        "---\ntools: [read, web]\n---\nSENTINEL-ROLE",
    )
    .unwrap();
    let srv = start_in(
        dir,
        vec![
            ("find it", vec![text("found")]),
            ("go", vec![ask("find it"), text("ok")]),
        ],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let child = &srv.fake.requests_for("find it")[0];
    let system = child["messages"][0].to_string();
    assert!(system.contains("SENTINEL-ROLE") && !system.contains("You only read"));
    assert!(offered(child).contains(&"web_fetch".to_owned()));
}

#[tokio::test]
async fn an_exploration_without_an_answer_is_an_error_the_model_reads() {
    let srv = start(vec![
        ("lost cause", vec![text("  ")]),
        ("go", vec![ask("lost cause"), ask("  "), text("ok")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let out = results(&submit(&mut c, &rt).await);
    assert!(out[0].to_string().contains("gave no answer"), "{out:?}");
    assert!(out[1].to_string().contains("non-empty"), "{out:?}");
}

#[tokio::test]
async fn stopping_the_turn_stops_the_exploration() {
    let srv = start(vec![
        (
            "slow question",
            vec![neo_testkit::Scripted::Hang("…".into())],
        ),
        ("go", vec![ask("slow question"), text("never")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    send(
        &mut c,
        50,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let reg = srv.subagents().clone();
    eventually("the exploration runs", || !reg.list(&stored).is_empty()).await;
    send(&mut c, 51, "session.interrupt", json!({"session_id": rt})).await;
    eventually("the exploration stops", || reg.list(&stored).is_empty()).await;
    let _ = frames_within(&mut c, Duration::from_millis(100)).await;
    assert_eq!(srv.fake.requests_for("go").len(), 1);
}
