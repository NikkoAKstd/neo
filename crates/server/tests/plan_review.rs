//! Plan validation (`config.set plan_review`): a session that asked for it is shown the plan the agent
//! writes (a `clarify` card, qid `plan_review`) BEFORE anything is stored, and the user accepts, edits or
//! rejects it. Off by default: the plan is validated outright. A plain status change never asks again.
#![cfg(unix)]

mod support;

use serde_json::{json, Value};
use support::*;

fn is_review(f: &Value) -> bool {
    f["method"] == "clarify"
        && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
        && f["params"]["questions"][0]["qid"] == "plan_review"
}

fn plan() -> Value {
    json!({"todos": [
        {"id": "1", "content": "read the code", "status": "in_progress"},
        {"id": "2", "content": "write the export", "status": "pending"}]})
}

async fn turn_on(c: &mut Client, rt: &str) {
    let r = call(
        c,
        20,
        "config.set",
        json!({"session_id": rt, "key": "plan_review", "value": "1"}),
    )
    .await;
    assert_eq!(r["result"]["value"], true, "{r}");
}

async fn answer(c: &mut Client, req: &Value, text: &str, id: i64) {
    let r = call(
        c,
        id,
        "clarify.lock",
        json!({"request_id": req["id"], "question_id": "plan_review", "answer": text}),
    )
    .await;
    assert_eq!(r["result"]["status"], "ok", "{r}");
}

fn completes(frames: &[Value]) -> Vec<Value> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"]["result"].clone())
        .collect()
}

fn list(r: &Value) -> Value {
    serde_json::from_str(r["output"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn the_setting_is_per_session_off_by_default_and_shown_in_the_info() {
    let srv = start(vec![("go", vec![text("hi")])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    assert!(!srv
        .state
        .store
        .session_plan_review(&neo_store::SessionId(stored.clone()))
        .await
        .unwrap());
    turn_on(&mut c, &rt).await;
    assert!(srv
        .state
        .store
        .session_plan_review(&neo_store::SessionId(stored.clone()))
        .await
        .unwrap());
    // Refused values and sessions.
    let bad = call(
        &mut c,
        21,
        "config.set",
        json!({"session_id": rt, "key": "plan_review", "value": "maybe"}),
    )
    .await;
    assert!(bad["error"].is_object(), "{bad}");
    let none = call(
        &mut c,
        22,
        "config.set",
        json!({"key": "plan_review", "value": "1"}),
    )
    .await;
    assert!(none["error"].is_object(), "{none}");
    let off = call(
        &mut c,
        23,
        "config.set",
        json!({"session_id": rt, "key": "plan_review", "value": "off"}),
    )
    .await;
    assert_eq!(off["result"]["value"], false);
    assert!(!srv
        .state
        .store
        .session_plan_review(&neo_store::SessionId(stored))
        .await
        .unwrap());
}

#[tokio::test]
async fn an_accepted_plan_is_stored_and_ticking_steps_off_does_not_ask_again() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call("t1", "todo_list", plan()),
            tool_call("t2", "todo_list", json!({"merge": true, "todos": [{"id": "1", "status": "completed"}, {"id": "2", "status": "in_progress"}]})),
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
    let frames = read_until(&mut c, is_review).await;
    let req = frames.last().unwrap().clone();
    let q = &req["params"]["questions"][0];
    assert_eq!(q["choices"], json!(["accept", "edit", "reject"]));
    let shown: Value = serde_json::from_str(q["question"].as_str().unwrap()).unwrap();
    assert_eq!(shown["steps"][1]["content"], "write the export");
    assert_eq!(shown["first"], true);
    // Nothing is stored while the card waits.
    assert_eq!(srv.state.store.todo_get(&stored).await.unwrap().revision, 0);
    answer(&mut c, &req, "accept", 3).await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(
        !frames.iter().any(is_review),
        "the status change asks nothing"
    );
    let r = completes(&frames);
    assert_eq!(list(&r[0])["review"], "accepted");
    assert_eq!(list(&r[1])["summary"]["completed"], 1);
    assert!(list(&r[1]).get("review").is_none());
    assert_eq!(srv.state.store.todo_get(&stored).await.unwrap().revision, 2);
}

#[tokio::test]
async fn an_edited_plan_replaces_the_agents_and_the_agent_is_told() {
    let srv = start(vec![(
        "go",
        vec![tool_call("t1", "todo_list", plan()), text("done")],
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
    let req = read_until(&mut c, is_review).await.pop().unwrap();
    let mine = json!({"decision": "edit", "steps": [
        {"id": "a", "content": "write the export only", "status": "in_progress"},
        {"id": "b", "content": "add tests", "status": "pending", "parent": "a"}]});
    answer(&mut c, &req, &mine.to_string(), 3).await;
    let frames = read_until(&mut c, is_idle).await;
    let out = list(&completes(&frames)[0]);
    assert_eq!(out["review"], "edited");
    assert!(out["note"].as_str().unwrap().contains("follow the plan"));
    assert_eq!(out["todos"].as_array().unwrap().len(), 2);
    assert_eq!(out["todos"][1]["parent"], "a");
    let stored_list = srv.state.store.todo_get(&stored).await.unwrap();
    assert!(stored_list.items_json.contains("write the export only"));
    assert!(!stored_list.items_json.contains("read the code"));
}

#[tokio::test]
async fn a_rejected_plan_writes_nothing_and_the_agent_gets_the_comment() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call("t1", "todo_list", plan()),
            text("ok, I will revise"),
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
    let req = read_until(&mut c, is_review).await.pop().unwrap();
    answer(
        &mut c,
        &req,
        r#"{"decision":"reject","comment":"too big, start with the parser"}"#,
        3,
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let r = &completes(&frames)[0];
    let error = r["error"].as_str().unwrap();
    assert!(
        error.contains("rejected") && error.contains("start with the parser"),
        "{r}"
    );
    assert_eq!(
        srv.state.store.todo_get(&stored).await.unwrap().revision,
        0,
        "nothing was written"
    );
}

#[tokio::test]
async fn without_the_setting_the_plan_is_validated_outright() {
    let srv = start(vec![(
        "go",
        vec![tool_call("t1", "todo_list", plan()), text("done")],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    assert!(!frames.iter().any(is_review));
    assert_eq!(srv.state.store.todo_get(&stored).await.unwrap().revision, 1);
}

#[tokio::test]
async fn an_unreadable_answer_writes_nothing() {
    let srv = start(vec![(
        "go",
        vec![tool_call("t1", "todo_list", plan()), text("done")],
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
    let req = read_until(&mut c, is_review).await.pop().unwrap();
    answer(&mut c, &req, "banana", 3).await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(completes(&frames)[0]["error"]
        .as_str()
        .unwrap()
        .contains("could not be validated"));
    assert_eq!(srv.state.store.todo_get(&stored).await.unwrap().revision, 0);
}
