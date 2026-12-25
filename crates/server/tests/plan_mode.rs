//! Plan mode (`config.set plan_mode`): the session may only read; `exit_plan_mode` shows the plan (a
//! `clarify` card, qid `plan_mode`) and only an approval turns the write tools back on.
#![cfg(unix)]

mod support;

use serde_json::{json, Value};
use support::*;

fn is_plan_card(f: &Value) -> bool {
    f["method"] == "clarify"
        && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
        && f["params"]["questions"][0]["qid"] == "plan_mode"
}

async fn turn_on(c: &mut Client, rt: &str) {
    let r = call(
        c,
        20,
        "config.set",
        json!({"session_id": rt, "key": "plan_mode", "value": "on"}),
    )
    .await;
    assert_eq!(r["result"]["value"], true, "{r}");
}

fn results(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"]["result"].to_string())
        .collect()
}

#[tokio::test]
async fn a_writing_tool_is_refused_in_plan_mode_and_the_model_is_told() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call("t1", "shell_exec", json!({"command": "touch x"})),
            text("done"),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    turn_on(&mut c, &rt).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let r = results(&frames);
    assert!(r[0].contains("plan mode is on"), "{r:?}");
    // The reminder rides on the model request, never in the history.
    let req = srv.fake.requests();
    assert!(req[0]["messages"].to_string().contains("Plan mode is ON"));
}

#[tokio::test]
async fn an_approved_plan_leaves_plan_mode_and_a_comment_keeps_it() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call("t1", "exit_plan_mode", json!({"plan": "1. read\n2. write"})),
            tool_call(
                "t2",
                "exit_plan_mode",
                json!({"plan": "1. read\n2. write\n3. test"}),
            ),
            text("done"),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    turn_on(&mut c, &rt).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let frames = read_until(&mut c, is_plan_card).await;
    let req = frames.last().unwrap().clone();
    let q = &req["params"]["questions"][0];
    assert_eq!(q["choices"], json!(["approve", "keep planning"]));
    assert!(q["question"].as_str().unwrap().contains("2. write"));
    // A comment is not an approval.
    let r = call(
        &mut c,
        3,
        "clarify.lock",
        json!({"request_id": req["id"], "question_id": "plan_mode", "answer": "add a test step"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "ok", "{r}");
    assert!(srv.state.sessions.plan_modes.is_on(&stored));
    let frames = read_until(&mut c, is_plan_card).await;
    let req = frames.last().unwrap().clone();
    let r = call(
        &mut c,
        4,
        "clarify.lock",
        json!({"request_id": req["id"], "question_id": "plan_mode", "answer": "approve"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "ok", "{r}");
    let frames = read_until(&mut c, is_idle).await;
    assert!(!srv.state.sessions.plan_modes.is_on(&stored));
    let out = results(&frames);
    assert!(
        out[0].contains("approved") && out[0].contains("true"),
        "{out:?}"
    );
    // The first answer was a comment, so the plan was submitted twice before the approval.
    assert_eq!(out.len(), 1, "{out:?}");
}

#[tokio::test]
async fn the_setting_needs_a_session_and_a_boolean() {
    let srv = start(vec![("go", vec![text("hi")])]).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let bad = call(
        &mut c,
        21,
        "config.set",
        json!({"session_id": rt, "key": "plan_mode", "value": "maybe"}),
    )
    .await;
    assert!(bad["error"].is_object(), "{bad}");
    let none = call(
        &mut c,
        22,
        "config.set",
        json!({"key": "plan_mode", "value": "on"}),
    )
    .await;
    assert!(none["error"].is_object(), "{none}");
}
