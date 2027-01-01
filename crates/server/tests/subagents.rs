//! Sub-agents end to end: `delegate_task` over a real WebSocket, the real
//! agent with a fake LLM that answers each conversation (parent, child A,
//! child B…) from its own script, the real tool client and the REAL daemon
//! connection loop with a fake runner (runs everywhere).
//!
//! Upstream behaviour (recorded, `subagent_delegate.jsonl`): the call
//! returns at once `{status:"dispatched", mode:"background", …}`, the parent
//! turn ends, the children run in the background, and once they are all done
//! a NEW parent turn (no `prompt.submit`) delivers their results. A child's
//! card is an ordinary `approval` addressed to the PARENT session.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_server::subagents::{SpawnError, SteerError, SubagentEventKind, SubagentStatus};
use neo_testkit::assert_same_shape;
use serde_json::{json, Value};
use support::*;
// ------------------------------------------------------------ tests

/// Two children run in the background; the call returns `dispatched` at
/// once, the parent turn ends, then a new parent turn delivers both
/// results.
#[tokio::test]
async fn two_children_run_in_parallel_and_their_results_reach_the_parent() {
    let srv = start(vec![
        (
            "child A",
            vec![
                tool_call("ca", "read_file", json!({"path": "a.txt"})),
                text("A found the answer"),
            ],
        ),
        ("child B", vec![text("B result")]),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child A"}, {"goal": "child B", "context": "ctx of B"}])),
                text("Dispatched."),
                text("All done."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;

    let r = tool_result(&frames);
    assert_eq!(r["status"], "dispatched", "{r}");
    assert_eq!(r["mode"], "background");
    assert_eq!(r["count"], 2);
    assert!(r["delegation_id"].as_str().unwrap().starts_with("deleg_"));
    assert_eq!(r["goals"], json!(["child A", "child B"]));
    let ids: Vec<&str> = r["subagent_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(
        ids[0].starts_with("sa-0-") && ids[1].starts_with("sa-1-"),
        "{ids:?}"
    );
    let done = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(done["params"]["payload"]["text"], "Dispatched.");

    // The delivery turn: a new parent turn without prompt.submit.
    let frames = read_until(&mut c, |f| is_event(f, "message.complete")).await;
    find(&frames, |f| is_event(f, "message.start"));
    let done = frames.last().unwrap();
    assert_eq!(done["params"]["payload"]["text"], "All done.");
    let parent = srv.fake.requests_for("go");
    assert_eq!(parent.len(), 3);
    let delivered = user_messages(&parent[2]).join("\n");
    assert!(delivered.contains("A found the answer"), "{delivered}");
    assert!(delivered.contains("B result"), "{delivered}");
    assert!(delivered.contains(ids[0]) && delivered.contains(ids[1]));

    // Each child: its own empty context, the goal (and context) as prompt,
    // and only the sub-agent tools.
    let a = srv.fake.requests_for("child A");
    assert_eq!(a.len(), 2);
    assert_eq!(user_messages(&a[0]), ["child A"]);
    let tools = offered(&a[0]);
    assert!(tools.contains(&"read_file".to_owned()), "{tools:?}");
    for t in ["delegate_task", "clarify", "execute_code"] {
        assert!(!tools.contains(&t.to_owned()), "{t} offered: {tools:?}");
    }
    let b = srv.fake.requests_for("child B");
    assert!(user_messages(&b[0])[0].contains("ctx of B"));
    // The child's tool ran in the parent's workspace.
    assert_eq!(
        srv.daemon.execs(),
        [(
            "p_default".into(),
            "read_file".into(),
            json!({"path": "a.txt"})
        )]
    );
    assert!(
        srv.subagents().list(&stored).is_empty(),
        "finished children leave the list"
    );
    // Not turns: their model calls share a gate of their own.
    assert_eq!(neo_server::subagents::CHILD_LLM_PERMITS, 2);
}

/// The parent's session lists its running children; a call over the cap
/// is a tool error; spawning beyond the cap is refused.
#[tokio::test]
async fn children_beyond_the_cap_are_refused() {
    let waiting = |n: &str| {
        (
            n.to_owned(),
            vec![tool_call("w", "write_file", write("x.txt"))],
        )
    };
    let (a, b, cc) = (waiting("child 1"), waiting("child 2"), waiting("child 3"));
    let srv = start(vec![
        (a.0.as_str(), a.1),
        (b.0.as_str(), b.1),
        (cc.0.as_str(), cc.1),
        (
            "go",
            vec![
                delegate(json!([{"goal": "x1"}, {"goal": "x2"}, {"goal": "x3"}, {"goal": "x4"}])),
                text("Too many."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let complete = find(&frames, |f| is_event(f, "tool.complete"));
    let r = complete["params"]["payload"]["result"].to_string();
    assert!(r.contains("1..=3"), "{r}");
    assert!(srv.subagents().list(&stored).is_empty());

    // Three children waiting on their cards fill the cap.
    let reg = srv.subagents();
    for n in 1..=3 {
        reg.spawn(&stored, format!("child {n}"), None)
            .await
            .unwrap();
    }
    eventually("three cards", || {
        reg.list(&stored)
            .iter()
            .filter(|i| i.status == SubagentStatus::Running)
            .count()
            == 3
    })
    .await;
    assert_eq!(
        reg.spawn(&stored, "child 4".into(), None)
            .await
            .unwrap_err(),
        SpawnError::TooMany { running: 3, max: 3 }
    );
    assert_eq!(reg.max_children(), 3);
    reg.interrupt_parent(&stored);
}

#[tokio::test]
async fn zero_tasks_and_bad_tasks_are_tool_errors() {
    let srv = start(vec![(
        "go",
        vec![
            delegate(json!([])),
            delegate(json!([{"goal": ""}])),
            tool_call("call_x", "delegate_task", json!({"tasks": "nope"})),
            text("Nothing."),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let results: Vec<String> = frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"]["result"].to_string())
        .collect();
    assert_eq!(results.len(), 3);
    assert!(
        results[0].contains("`tasks` must hold 1..=3 tasks"),
        "{}",
        results[0]
    );
    assert!(results[1].contains("goal"), "{}", results[1]);
    assert!(
        results[2].contains("`tasks` must be an array"),
        "{}",
        results[2]
    );
    assert!(srv.subagents().list(&stored).is_empty());
    assert_eq!(srv.fake.requests_for("go").len(), 4, "no delivery turn");
}

/// A child asking for `delegate_task` or `clarify` is told they are
/// unavailable (depth 1, nobody to ask), and goes on.
#[tokio::test]
async fn a_child_cannot_delegate_nor_clarify() {
    let srv = start(vec![
        (
            "child X",
            vec![
                tool_call(
                    "c1",
                    "delegate_task",
                    json!({"tasks": [{"goal": "deeper"}]}),
                ),
                tool_call("c2", "clarify", json!({"questions": [{"question": "?"}]})),
                text("X done"),
            ],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child X"}])),
                text("ok"),
                text("fin"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let mut rx = srv.subagents().subscribe();
    submit(&mut c, &rt).await;
    let ev = completion(&mut rx).await;
    let SubagentEventKind::Complete(res) = &ev.kind else {
        unreachable!()
    };
    assert_eq!(res.status, SubagentStatus::Completed);
    assert_eq!(res.summary, "X done");
    let x = srv.fake.requests_for("child X");
    assert_eq!(x.len(), 3);
    let tool_msgs: Vec<&str> = x[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_msgs,
        [
            "error: tool `delegate_task` is unavailable to a subagent",
            "error: tool `clarify` is unavailable to a subagent"
        ]
    );
    // Only one child ever existed: nothing deeper was spawned.
    assert_eq!(srv.fake.requests_for("deeper").len(), 0);
    let _ = stored;
}

/// A child's card is an `approval` on the PARENT session, marked
/// `sous-agent n`; the parent's answer unblocks the child, whose call runs
/// in the parent's workspace.
#[tokio::test]
async fn a_childs_card_reaches_the_parent_and_its_answer_unblocks_the_child() {
    let srv = start(vec![
        (
            "child W",
            vec![
                tool_call("w", "write_file", write("w.txt")),
                text("W wrote it"),
            ],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child W"}])),
                text("ok"),
                text("fin"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    // Upstream's arrives after the parent turn ended; here it may come
    // before when the child is quick (both are fine for the app).
    let card = card(&mut c, &frames).await;
    let p = &card["params"];
    assert_eq!(p["session_id"], rt);
    assert_eq!(
        p["command"],
        "write_file w.txt (create or replace, 2 bytes)"
    );
    assert_eq!(p["pattern_key"], "write_file:w.txt");
    let desc = p["description"].as_str().unwrap();
    assert!(desc.starts_with("sous-agent 1: "), "{desc}");
    assert!(
        srv.daemon.execs().is_empty(),
        "nothing runs before the answer"
    );

    let r = call(
        &mut c,
        50,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": p["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
    let frames = read_until(&mut c, |f| is_event(f, "request.cancel")).await;
    let cancel = &frames.last().unwrap()["params"]["payload"];
    assert_eq!(cancel["reason"], "resolved");
    assert_eq!(cancel["id"], card["id"]);
    // The delivery turn follows once the child is done.
    let frames = read_until(&mut c, |f| is_event(f, "message.complete")).await;
    assert_eq!(frames.last().unwrap()["params"]["payload"]["text"], "fin");
    assert_eq!(
        srv.daemon.execs(),
        [("p_default".into(), "write_file".into(), write("w.txt"))]
    );
    let delivered = user_messages(&srv.fake.requests_for("go")[2]).join("\n");
    assert!(delivered.contains("W wrote it"), "{delivered}");
}

fn recorded(file: &str, line: usize) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/{file}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(text.lines().nth(line - 1).unwrap()).unwrap();
    v["frame"].clone()
}

/// The parent turn is over, a child's card waits; a NEW connection resumes
/// the session (stored id, recorded `subagent_resume_approval.jsonl:30-31`)
/// and finds the card in the result (`status:"waiting"`,
/// `pending_approval`, `open_requests`, same id), without a re-sent frame;
/// answering it from there unblocks the child.
#[tokio::test]
async fn a_childs_pending_card_is_in_the_resume_result_and_can_be_answered() {
    let srv = start(vec![
        (
            "child R",
            vec![
                tool_call("w", "write_file", write("r.txt")),
                text("R wrote it"),
            ],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child R"}])),
                text("ok"),
                text("fin"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let card = card(&mut c, &frames).await;
    drop(c);

    let mut c2 = connect(&srv).await;
    let r = call(
        &mut c2,
        30,
        "session.resume",
        json!({"session_id": stored, "omit_messages": false, "cols": 96, "source": "desktop"}),
    )
    .await;
    let res = &r["result"];
    let want = recorded("subagent_resume_approval", 31)["result"].clone();
    assert_eq!(res["status"], "waiting", "{res}");
    assert_same_shape(&res["pending_approval"], &want["pending_approval"], &[]);
    assert_same_shape(&res["open_requests"], &want["open_requests"], &[]);
    let open = res["open_requests"].as_array().unwrap();
    assert_eq!(open.len(), 1, "one card, not duplicated");
    assert_eq!(open[0]["id"], card["id"]);
    assert_eq!(
        open[0]["params"]["request_id"],
        card["params"]["request_id"]
    );
    assert_eq!(
        res["pending_approval"]["request_id"],
        card["params"]["request_id"]
    );
    assert!(res["pending_approval"].get("session_id").is_none());
    let rt2 = res["session_id"].as_str().unwrap().to_owned();

    let a = call(
        &mut c2,
        31,
        "approval.respond",
        json!({"session_id": rt2, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(a["result"]["resolved"], 1, "{a}");
    let frames = read_until(&mut c2, |f| is_event(f, "message.complete")).await;
    assert!(
        !frames.iter().any(is_card),
        "the card is never re-sent as a frame"
    );
    assert_eq!(frames.last().unwrap()["params"]["payload"]["text"], "fin");
    assert_eq!(
        srv.daemon.execs(),
        [("p_default".into(), "write_file".into(), write("r.txt"))]
    );
}

/// The children are done while the parent turn still runs (it waits on its
/// own card), so their delivery waits for the parent to be idle;
/// `session.interrupt` then cancels that pending delivery: no hidden turn
/// starts when the interrupted turn ends.
#[tokio::test]
async fn session_interrupt_cancels_a_pending_delivery() {
    let srv = start(vec![
        ("child Q", vec![text("Q done")]),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child Q"}])),
                tool_call("pw", "write_file", write("p.txt")),
                text("second prompt answered"),
                text("must not be used"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let mut rx = srv.subagents().subscribe();
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    // The parent waits on its own card; the child completes meanwhile.
    read_until(&mut c, is_card).await;
    completion(&mut rx).await;

    send(&mut c, 3, "session.interrupt", json!({"session_id": rt})).await;
    read_until(&mut c, is_idle).await;
    // A prompt right after: it must find the session free and be the only
    // turn (a delivery would start at once, on the turn's end).
    let r = call(
        &mut c,
        4,
        "prompt.submit",
        json!({"session_id": rt, "text": "again"}),
    )
    .await;
    assert!(r.get("result").is_some(), "{r}");
    let frames = read_until(&mut c, is_idle).await;
    let starts = frames
        .iter()
        .filter(|f| is_event(f, "message.start"))
        .count();
    assert_eq!(starts, 1);
    let done = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(done["params"]["payload"]["text"], "second prompt answered");
    let parent = srv.fake.requests_for("go");
    assert_eq!(parent.len(), 3, "no delivery turn");
    assert!(parent
        .iter()
        .all(|r| !user_messages(r).join("\n").contains("Subagent results")));
}

/// `session.interrupt` of the parent stops its children and
/// withdraws their cards before its result; no delivery turn follows.
#[tokio::test]
async fn session_interrupt_stops_the_children_and_withdraws_their_cards() {
    let srv = start(vec![
        (
            "child I",
            vec![tool_call("w", "write_file", write("i.txt")), text("never")],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child I"}])),
                text("ok"),
                text("never"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let mut rx = srv.subagents().subscribe();
    let frames = submit(&mut c, &rt).await;
    let card = card(&mut c, &frames).await;
    assert_eq!(srv.subagents().list(&stored).len(), 1);

    send(&mut c, 60, "session.interrupt", json!({"session_id": rt})).await;
    let frames = read_until(&mut c, |f| f["id"] == 60).await;
    let cancel = find(&frames, |f| is_event(f, "request.cancel"));
    assert_eq!(cancel["params"]["payload"]["id"], card["id"]);
    assert_eq!(cancel["params"]["payload"]["reason"], "interrupted");
    assert_eq!(frames.last().unwrap()["result"]["status"], "interrupted");

    let ev = completion(&mut rx).await;
    let SubagentEventKind::Complete(res) = &ev.kind else {
        unreachable!()
    };
    assert_eq!(res.status, SubagentStatus::Interrupted);
    eventually("child gone", || srv.subagents().list(&stored).is_empty()).await;
    // A late answer finds nothing; nothing ran; no delivery turn.
    let r = call(
        &mut c,
        61,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(srv.daemon.execs().is_empty());
    assert_eq!(srv.fake.requests_for("go").len(), 2, "no delivery turn");
}

/// A child past its time limit (10 min, shortened here) ends with status
/// `timeout`; its card is withdrawn; the delivery turn reports it.
#[tokio::test]
async fn a_child_over_its_time_limit_ends_in_timeout() {
    let srv = start(vec![
        (
            "child T",
            vec![tool_call("w", "write_file", write("t.txt")), text("never")],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child T"}])),
                text("ok"),
                text("reported"),
            ],
        ),
    ])
    .await;
    assert_eq!(
        neo_server::subagents::CHILD_TIMEOUT,
        Duration::from_secs(600)
    );
    // Long enough for the child to raise its card on a loaded machine: it must time out while it waits there.
    srv.subagents().set_child_timeout(Duration::from_secs(3));
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let mut rx = srv.subagents().subscribe();
    let frames = submit(&mut c, &rt).await;
    let card = card(&mut c, &frames).await;
    let frames = read_until(&mut c, |f| is_event(f, "request.cancel")).await;
    assert_eq!(
        frames.last().unwrap()["params"]["payload"]["id"],
        card["id"]
    );
    let ev = completion(&mut rx).await;
    let SubagentEventKind::Complete(res) = &ev.kind else {
        unreachable!()
    };
    assert_eq!(res.status, SubagentStatus::Timeout);
    let frames = read_until(&mut c, |f| is_event(f, "message.complete")).await;
    assert_eq!(
        frames.last().unwrap()["params"]["payload"]["text"],
        "reported"
    );
    let delivered = user_messages(&srv.fake.requests_for("go")[2]).join("\n");
    assert!(delivered.contains("timeout"), "{delivered}");
    assert!(srv.daemon.execs().is_empty());
}

/// `steer` reaches the child's next model call; on a finished child it is
/// refused as `Finished`; `tail` is bounded and kept after the end.
#[tokio::test]
async fn steer_reaches_the_next_step_then_finished_and_tail_is_bounded() {
    let srv = start(vec![
        (
            "child S",
            vec![tool_call("w", "write_file", write("s.txt")), text("S done")],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child S"}])),
                text("ok"),
                text("fin"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let mut rx = srv.subagents().subscribe();
    let frames = submit(&mut c, &rt).await;
    let card = card(&mut c, &frames).await;
    let reg = srv.subagents();
    let info = reg.list(&stored).pop().unwrap();
    assert_eq!(info.goal, "child S");
    assert_eq!(info.number, 1);
    assert_eq!(info.last_tool.as_deref(), Some("write_file"));
    assert_eq!(
        reg.steer(&stored, &info.id.0, "   ".into()),
        Err(SteerError::Empty)
    );
    reg.steer(&stored, &info.id.0, "also check the README".into())
        .unwrap();
    assert_eq!(
        reg.steer(&stored, "sa-9-00000000", "x".into()),
        Err(SteerError::Unknown)
    );

    call(
        &mut c,
        70,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    completion(&mut rx).await;
    let s = srv.fake.requests_for("child S");
    assert_eq!(s.len(), 2);
    let last = s[1]["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"], "also check the README");

    assert_eq!(
        reg.steer(&stored, &info.id.0, "late".into()),
        Err(SteerError::Finished)
    );
    let tail = reg.tail(&stored, &info.id.0, 200).unwrap();
    assert!(!tail.is_empty() && tail.len() <= 200);
    assert!(tail.iter().any(|l| l.contains("write_file")), "{tail:?}");
    assert!(tail.iter().any(|l| l.contains("completed")), "{tail:?}");
    assert_eq!(reg.tail(&stored, &info.id.0, 1).unwrap().len(), 1);
    assert!(reg.tail(&stored, "sa-9-00000000", 10).is_none());
    assert!(reg.tail("other", &info.id.0, 10).is_none());
    assert_eq!(
        reg.steer("other", &info.id.0, "x".into()),
        Err(SteerError::Unknown)
    );
    assert!(!reg.interrupt("other", &info.id.0));
    assert_eq!(neo_server::subagents::TAIL_LINES, 200);
}

/// Events of a child: start, tool, complete, with the delegation facts.
#[tokio::test]
async fn a_childs_events_carry_its_identity() {
    let srv = start(vec![
        (
            "child E",
            vec![
                tool_call("r", "read_file", json!({"path": "e.txt"})),
                text("E done"),
            ],
        ),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child E"}])),
                text("ok"),
                text("fin"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let mut rx = srv.subagents().subscribe();
    submit(&mut c, &rt).await;
    let mut kinds = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = rx.recv().await.unwrap();
            assert_eq!(ev.parent, stored);
            assert_eq!(ev.goal, "child E");
            assert_eq!((ev.task_index, ev.task_count), (0, 1));
            assert!(ev.delegation_id.starts_with("deleg_"));
            let end = matches!(ev.kind, SubagentEventKind::Complete(_));
            kinds.push(ev.kind);
            if end {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(matches!(kinds[0], SubagentEventKind::SpawnRequested));
    assert!(matches!(kinds[1], SubagentEventKind::Start));
    assert!(kinds.iter().any(|k| matches!(k,
        SubagentEventKind::Tool { name, preview } if name == "read_file" && preview == "e.txt")));
    assert!(kinds
        .iter()
        .any(|k| matches!(k, SubagentEventKind::Text(t) if t == "E done")));
    let SubagentEventKind::Complete(res) = kinds.last().unwrap() else {
        unreachable!()
    };
    assert_eq!(res.status, SubagentStatus::Completed);
    assert_eq!(res.api_calls, 2);
    assert_eq!(res.output_tail.len(), 1);
    assert_eq!(res.output_tail[0].tool, "read_file");
    assert!(!res.output_tail[0].is_error);
}

/// `delegation.*` is changed in the config file only.
#[tokio::test]
async fn config_set_cannot_change_delegation() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let r = call(
        &mut c,
        80,
        "config.set",
        json!({"session_id": rt, "key": "delegation.max_children", "value": "5"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4002, "{r}");
    assert_eq!(srv.subagents().max_children(), 3);
}

/// `list`, `steer` and `stop` of upstream: an unknown (or another session's) subagent is the same
/// plain error, `list` answers like `status`, `images` is refused by name, and the action list in
/// the error is complete.
#[tokio::test]
async fn upstream_control_actions_are_served_and_unknown_targets_are_plain_errors() {
    let srv = start(vec![(
        "go",
        vec![
            tool_call("a1", "delegate_task", json!({"action": "list"})),
            tool_call(
                "a2",
                "delegate_task",
                json!({"action": "steer", "subagent_id": "sa-9-00000000", "message": "x"}),
            ),
            tool_call(
                "a3",
                "delegate_task",
                json!({"action": "stop", "subagent_id": "sa-9-00000000"}),
            ),
            tool_call(
                "a4",
                "delegate_task",
                json!({"action": "steer", "subagent_id": "sa-9-00000000"}),
            ),
            tool_call(
                "a5",
                "delegate_task",
                json!({"tasks": [{"goal": "g", "images": ["a.png"]}]}),
            ),
            tool_call("a6", "delegate_task", json!({"action": "fly"})),
            text("Nothing."),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let results: Vec<String> = frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"]["result"].to_string())
        .collect();
    assert_eq!(results.len(), 6, "{results:?}");
    assert!(results[0].contains("tasks"), "{}", results[0]);
    assert!(results[1].contains("unknown subagent"), "{}", results[1]);
    assert!(
        results[2].contains("unknown or already finished"),
        "{}",
        results[2]
    );
    assert!(
        results[3].contains("`message` is required"),
        "{}",
        results[3]
    );
    assert!(results[4].contains("images"), "{}", results[4]);
    assert!(
        results[5].contains("steer, stop, continue or agents"),
        "{}",
        results[5]
    );
    assert!(srv.subagents().list(&stored).is_empty());
}

/// `toolsets` of a task only narrows what the child is offered; an unknown one is a tool error,
/// and the other child keeps the full list.
#[tokio::test]
async fn a_task_can_restrict_its_child_to_some_toolsets() {
    let srv = start(vec![
        ("child narrow", vec![text("N done")]),
        ("child wide", vec![text("W done")]),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child narrow", "toolsets": ["web"]},
                                {"goal": "child wide"}])),
                tool_call(
                    "bad",
                    "delegate_task",
                    json!({"tasks": [{"goal": "x", "toolsets": ["root"]}]}),
                ),
                text("ok"),
                text("fin"),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let results: Vec<String> = frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"]["result"].to_string())
        .collect();
    assert!(results[1].contains("unknown toolset"), "{results:?}");
    // Wait for the delivery turn so both children have asked the model.
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while srv.fake.requests_for("child narrow").is_empty()
        || srv.fake.requests_for("child wide").is_empty()
    {
        assert!(tokio::time::Instant::now() < end, "children did not run");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let narrow = offered(&srv.fake.requests_for("child narrow")[0]);
    let wide = offered(&srv.fake.requests_for("child wide")[0]);
    assert!(narrow.contains(&"web_fetch".to_owned()), "{narrow:?}");
    for gone in [
        "read_file",
        "write_file",
        "shell_exec",
        "patch_file",
        "list_dir",
    ] {
        assert!(!narrow.contains(&gone.to_owned()), "{gone} in {narrow:?}");
    }
    assert!(
        wide.contains(&"read_file".to_owned()) && wide.contains(&"shell_exec".to_owned()),
        "{wide:?}"
    );
}

/// A parent must not take half a report for the whole result.
#[tokio::test]
async fn a_childs_report_cut_at_the_output_limit_is_told_to_the_parent() {
    let cut = |t: &str| neo_testkit::Scripted::OutputLimit {
        text: t.into(),
        calls: vec![],
    };
    let srv = start(vec![
        ("child A", vec![cut("one "), cut("two "), cut("three")]),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child A"}])),
                text("Dispatched."),
                text("All done."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    let last = srv.fake.requests_for("go").pop().unwrap();
    let seen = last["messages"].to_string();
    assert!(seen.contains("incomplete report"), "{seen}");
    assert!(seen.contains("one two three"), "{seen}");
}
