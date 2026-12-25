//! `todo_list` end to end: a fake model writes, merges and reads the list of its session; the list
//! is kept with the session (database), never asks for approval, and is bounded.
#![cfg(unix)]

mod support;

use serde_json::{json, Value};
use support::*;

fn results(frames: &[Value]) -> Vec<Value> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| {
            // The envelope of a tool result: `output` (the tool's JSON) and `error`.
            let r = &f["params"]["payload"]["result"];
            match r["output"].as_str().filter(|o| !o.is_empty()) {
                Some(o) => serde_json::from_str(o).unwrap_or_else(|_| json!({"raw": o})),
                None => json!({"raw": r["error"].as_str().unwrap_or_default()}),
            }
        })
        .collect()
}

#[tokio::test]
async fn a_session_writes_merges_and_reads_its_list_without_any_card() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call(
                "t1",
                "todo_list",
                json!({"todos": [
                {"id": "1", "content": "plan", "status": "in_progress"},
                {"id": "2", "content": "build", "status": "pending"}]}),
            ),
            tool_call(
                "t2",
                "todo_list",
                json!({"merge": true, "todos": [{"id": "1", "status": "completed"}]}),
            ),
            tool_call("t3", "todo_list", json!({})),
            tool_call("t4", "todo_list", json!({"todos": "not json"})),
            text("done"),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    assert!(
        !frames.iter().any(|f| is_event(f, "approval.request")),
        "no card"
    );
    let r = results(&frames);
    assert_eq!(r[0]["summary"]["in_progress"], 1, "{r:?}");
    assert_eq!(r[0]["revision"], 1);
    assert_eq!(r[1]["summary"]["completed"], 1);
    assert_eq!(r[1]["revision"], 2);
    // Reading changes nothing.
    assert_eq!(r[2]["revision"], 2);
    assert_eq!(r[2]["todos"][1]["content"], "build");
    assert!(
        r[3]["raw"].as_str().unwrap().contains("unparseable"),
        "{r:?}"
    );
    // Kept with the session in the database.
    let stored_list = srv.state.store.todo_get(&stored).await.unwrap();
    assert_eq!(stored_list.revision, 2);
    assert!(stored_list.items_json.contains("completed"));
}
