//! The trace of a turn: every model call, tool, approval and sub-agent hangs where it happened, and
//! holds no content.

mod support;

use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use neo_server::router;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn submit_go(c: &mut Client, rt: &str) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
}

/// Reads to the end of the turn, approving every card.
async fn finish(c: &mut Client) {
    loop {
        let f = next_json(c).await;
        if is_card(&f) {
            let rt = f["params"]["session_id"].clone();
            send(
                c,
                30,
                "approval.respond",
                json!({"session_id": rt, "choice": "once", "request_id": f["params"]["request_id"]}),
            )
            .await;
        } else if is_idle(&f) {
            return;
        }
    }
}

/// The spans of the newest trace of the session, once `done` holds (they are written behind).
async fn spans(c: &mut Client, session: &str, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    for _ in 0..200 {
        let r = call(c, 70, "trace.list", json!({"session_id": session})).await;
        if let Some(t) = r["result"]["traces"].as_array().and_then(|t| t.last()) {
            let r = call(
                c,
                71,
                "trace.get",
                json!({"session_id": session, "trace_id": t["trace_id"]}),
            )
            .await;
            let spans = r["result"]["spans"].as_array().unwrap().clone();
            if done(&spans) {
                return spans;
            }
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("the spans never came");
}

fn one<'a>(spans: &'a [Value], name: &str) -> &'a Value {
    spans
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no span {name:?} in {spans:#?}"))
}

fn parent_name<'a>(spans: &'a [Value], span: &Value) -> &'a str {
    spans
        .iter()
        .find(|s| s["span_id"] == span["parent_id"])
        .and_then(|s| s["name"].as_str())
        .unwrap_or("(none)")
}

fn has_turn(spans: &[Value]) -> bool {
    spans.iter().any(|s| s["kind"] == "turn")
}

#[tokio::test]
async fn a_turn_is_one_tree_under_the_id_of_its_run_with_no_content() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call(
                "w1",
                "write_file",
                json!({"path": "private-name.txt", "content": "private-content"}),
            ),
            text("private-answer"),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    finish(&mut c).await;

    let spans = spans(&mut c, &stored, has_turn).await;
    let turn = one(&spans, "neo.turn");
    let tool = one(&spans, "tool write_file");
    let approval = one(&spans, "approval write_file");
    assert_eq!(parent_name(&spans, tool), "neo.turn", "{spans:#?}");
    assert_eq!(parent_name(&spans, approval), "tool write_file");
    assert_eq!(approval["attributes"]["neo.approval.decision"], "once");
    assert_eq!(tool["attributes"]["gen_ai.tool.call.id"], "w1");
    assert_eq!(turn["status"], "ok");
    assert!(turn["parent_id"].is_null());
    let models: Vec<&Value> = spans.iter().filter(|s| s["kind"] == "model").collect();
    assert_eq!(models.len(), 2, "{spans:#?}");
    for m in &models {
        assert_eq!(parent_name(&spans, m), "neo.turn");
        assert!(m["attributes"]["gen_ai.usage.input_tokens"].is_u64(), "{m}");
    }

    // The trace is the run.
    let runs = call(&mut c, 72, "run.list", json!({"session_id": stored})).await;
    let traces = call(&mut c, 73, "trace.list", json!({"session_id": stored})).await;
    assert_eq!(
        runs["result"]["runs"][0]["run_id"],
        traces["result"]["traces"][0]["trace_id"]
    );
    let all = serde_json::to_string(&spans).unwrap();
    for secret in ["private-name", "private-content", "private-answer"] {
        assert!(!all.contains(secret), "{secret}: {all}");
    }
}

#[tokio::test]
async fn a_delegated_agent_hangs_under_the_call_that_started_it() {
    let srv = start(vec![
        (
            "go",
            vec![
                delegate(json!([{"goal": "child job"}])),
                text("delegated"),
                text("received"),
            ],
        ),
        ("child job", vec![text("child done")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    finish(&mut c).await;

    let r = call(&mut c, 74, "trace.list", json!({"session_id": stored})).await;
    let first = r["result"]["traces"].as_array().unwrap().last().unwrap()["trace_id"].clone();
    let mut tree = Vec::new();
    for _ in 0..200 {
        let r = call(
            &mut c,
            75,
            "trace.get",
            json!({"session_id": stored, "trace_id": first}),
        )
        .await;
        tree = r["result"]["spans"].as_array().unwrap().clone();
        if tree.iter().any(|s| s["kind"] == "subagent") && has_turn(&tree) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let child = tree
        .iter()
        .find(|s| s["kind"] == "subagent")
        .unwrap_or_else(|| panic!("{tree:#?}"));
    assert_eq!(parent_name(&tree, child), "tool delegate_task", "{tree:#?}");
    assert_eq!(child["status"], "ok");
    assert!(
        tree.iter()
            .any(|s| s["kind"] == "model" && s["parent_id"] == child["span_id"]),
        "{tree:#?}"
    );
}

#[tokio::test]
async fn a_failed_model_call_is_an_error_up_to_the_turn() {
    // No reply scripted: the model answers 500.
    let srv = start(vec![("go", vec![])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    finish(&mut c).await;
    let spans = spans(&mut c, &stored, has_turn).await;
    assert_eq!(one(&spans, "neo.turn")["status"], "error", "{spans:#?}");
    assert!(spans
        .iter()
        .any(|s| s["kind"] == "model" && s["status"] == "error"));
}

#[tokio::test]
async fn a_stopped_call_is_cancelled_not_failed() {
    let srv = start(vec![(
        "go",
        vec![tool_call("r1", "read_file", json!({"path": "a.txt"}))],
    )])
    .await;
    srv.daemon
        .runner
        .hang
        .lock()
        .unwrap()
        .insert("read_file".into());
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    eventually("the read starts", || !srv.daemon.execs().is_empty()).await;
    send(&mut c, 9, "session.interrupt", json!({"session_id": rt})).await;
    finish(&mut c).await;
    let spans = spans(&mut c, &stored, has_turn).await;
    assert_eq!(one(&spans, "tool read_file")["status"], "cancelled");
    assert_eq!(one(&spans, "neo.turn")["status"], "cancelled");
}

#[tokio::test]
async fn sampling_nothing_or_turning_traces_off_records_nothing() {
    for off in [true, false] {
        let srv = start_with(vec![("go", vec![text("hello")])], move |c| {
            if off {
                c.telemetry.traces = false;
            } else {
                c.telemetry.sample_percent = 0;
            }
        })
        .await;
        assert!(srv.state.sessions.tracing.get().is_none());
        let mut c = connect(&srv).await;
        let (rt, stored) = create(&mut c).await;
        submit_go(&mut c, &rt).await;
        finish(&mut c).await;
        let r = call(&mut c, 76, "trace.list", json!({"session_id": stored})).await;
        assert_eq!(r["result"]["traces"], json!([]), "{r}");
    }
}

#[tokio::test]
async fn a_rate_limited_call_shows_its_wait() {
    let srv = start(vec![("go", vec![Scripted::Status(429), text("hello")])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    finish(&mut c).await;
    let spans = spans(&mut c, &stored, has_turn).await;
    let retry = one(&spans, "wait before a retry");
    let model = spans
        .iter()
        .find(|s| s["span_id"] == retry["parent_id"])
        .unwrap();
    assert_eq!(model["kind"], "model");
    assert_eq!(model["attributes"]["neo.retries"], 1);
}

#[tokio::test]
async fn a_call_beside_the_turn_joins_its_trace() {
    let srv = start_with(vec![("go", vec![text("One"), text("Two")])], |c| {
        c.models.insert(
            "fast".into(),
            neo_store::config::ModelEntry {
                provider: "default".into(),
                model: "fast-id".into(),
                ..Default::default()
            },
        );
    })
    .await;
    let slot = json!({"scope": "auxiliary", "task": "title_generation", "provider": "default",
                      "model": "fast"});
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let request = Request::post("/api/model/set")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(slot.to_string()))
        .unwrap();
    let answer = router(srv.state.clone()).oneshot(request).await.unwrap();
    assert!(answer.status().is_success(), "{}", answer.status());
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    finish(&mut c).await;

    let two = |s: &[Value]| has_turn(s) && s.iter().filter(|s| s["kind"] == "model").count() == 2;
    let spans = spans(&mut c, &stored, two).await;
    let beside = one(&spans, "chat fast");
    assert_eq!(parent_name(&spans, beside), "neo.turn", "{spans:#?}");
    assert!(
        beside["attributes"]["gen_ai.usage.input_tokens"].is_u64(),
        "{beside}"
    );
}

#[tokio::test]
async fn a_review_after_the_turn_hangs_under_its_trace() {
    let srv = start_with(
        vec![
            ("Conversation to review", vec![text("Nothing to keep.")]),
            (
                "go",
                vec![
                    tool_call("l1", "list_files", json!({"path": "."})),
                    text("Listed."),
                ],
            ),
        ],
        |c| c.memory.review_interval = 1,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    finish(&mut c).await;

    let done = |s: &[Value]| s.iter().any(|s| s["name"] == "memory review");
    let spans = spans(&mut c, &stored, done).await;
    let review = one(&spans, "memory review");
    assert_eq!(parent_name(&spans, review), "neo.turn", "{spans:#?}");
    assert!(spans
        .iter()
        .any(|s| s["kind"] == "model" && s["parent_id"] == review["span_id"]));
}
