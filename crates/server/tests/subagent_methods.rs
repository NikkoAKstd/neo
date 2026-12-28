//! `subagent.list|steer|interrupt|tail` and the `subagent.*` events, over a
//! real WebSocket. Shapes: `docs/fr/contributing/contract/tier1.md` « Sous-agents »,
//! fixtures `tests/contract/recorded/subagent_{delegate,control}.jsonl`.
//! Helpers: `tests/support` (shared with `subagents.rs`).
#![cfg(unix)]

mod support;

use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

/// A child that stays alive: its `write_file` waits for a card answer.
fn blocked(goal_needle: &str) -> (String, Vec<Scripted>) {
    (
        goal_needle.to_owned(),
        vec![tool_call("w", "write_file", write("s.txt")), text("S done")],
    )
}

fn parent_route<'a>(needle: &'a str, goal: &str) -> (&'a str, Vec<Scripted>) {
    (
        needle,
        vec![delegate(json!([{ "goal": goal }])), text("ok"), text("fin")],
    )
}

async fn submit_text(c: &mut Client, rt: &str, t: &str) -> Vec<Value> {
    send(c, 2, "prompt.submit", json!({"session_id": rt, "text": t})).await;
    read_until(c, is_idle).await
}

fn types(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| f["method"] == "event")
        .map(|f| f["params"]["type"].as_str().unwrap().to_owned())
        .collect()
}

fn index_of(frames: &[Value], pred: impl Fn(&Value) -> bool) -> usize {
    frames
        .iter()
        .position(pred)
        .unwrap_or_else(|| panic!("frame not found in {frames:#?}"))
}

fn sub_event<'a>(frames: &'a [Value], kind: &str, id: &str) -> &'a Value {
    find(frames, |f| {
        is_event(f, kind) && f["params"]["payload"]["subagent_id"] == id
    })
}

/// Waits (via a `subagent.list` poll) until the session's child has made
/// its `write_file` call.
async fn wait_blocked(c: &mut Client, rt: &str) -> Value {
    for n in 0..200 {
        let r = call(c, 500 + n, "subagent.list", json!({"session_id": rt})).await;
        if let Some(s) = r["result"]["subagents"].as_array() {
            if s.first().is_some_and(|s| s["last_tool"] == "write_file") {
                return r;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the child never reached its tool call");
}

// ------------------------------------------------------------ events

/// Two children, recorded order: all `spawn_requested`, then each `start`,
/// the children's own events, a `complete` each, then the one
/// `status.update` « Subagent Tasks Completed » before the delivery turn.
#[tokio::test]
async fn events_follow_the_recorded_order_and_shape() {
    let srv = start(vec![
        (
            "child A",
            vec![
                tool_call("ca", "read_file", json!({"path": "a.txt"})),
                text("A found it"),
            ],
        ),
        ("child B", vec![text("B result")]),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child A"}, {"goal": "child B"}])),
                text("Dispatched."),
                text("All done."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let mut frames = submit(&mut c, &rt).await;
    frames.extend(read_until(&mut c, |f| is_event(f, "message.complete")).await);

    let ids: Vec<String> = tool_result(&frames)["subagent_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let sp0 = index_of(&frames, |f| {
        is_event(f, "subagent.spawn_requested") && f["params"]["payload"]["task_index"] == 0
    });
    let sp1 = index_of(&frames, |f| {
        is_event(f, "subagent.spawn_requested") && f["params"]["payload"]["task_index"] == 1
    });
    let st0 = index_of(&frames, |f| {
        is_event(f, "subagent.start") && f["params"]["payload"]["task_index"] == 0
    });
    let st1 = index_of(&frames, |f| {
        is_event(f, "subagent.start") && f["params"]["payload"]["task_index"] == 1
    });
    assert!(sp0 < sp1 && sp1 < st0.min(st1), "spawn_requested first");
    let status = index_of(&frames, |f| is_event(f, "status.update"));
    for id in &ids {
        let start = index_of(&frames, |f| {
            is_event(f, "subagent.start") && f["params"]["payload"]["subagent_id"] == id.as_str()
        });
        let done = index_of(&frames, |f| {
            is_event(f, "subagent.complete") && f["params"]["payload"]["subagent_id"] == id.as_str()
        });
        assert!(
            start < done && done < status,
            "{id}: start < complete < status"
        );
    }
    // Delivery turn starts after the status line.
    let delivery_start = frames
        .iter()
        .rposition(|f| is_event(f, "message.start"))
        .unwrap();
    assert!(status < delivery_start, "{:?}", types(&frames));

    // `seq` strictly increases over every session event.
    let seqs: Vec<u64> = frames
        .iter()
        .filter(|f| f["method"] == "event" && f["params"]["session_id"] == rt.as_str())
        .filter_map(|f| f["params"]["seq"].as_u64())
        .collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");

    // Payload shape (recorded): common keys, `delegation_id` from `start`.
    let sp = sub_event(&frames, "subagent.spawn_requested", &ids[0]);
    let p = &sp["params"]["payload"];
    assert_eq!(p["goal"], "child A");
    assert_eq!(p["task_count"], 2);
    assert_eq!(p["task_index"], 0);
    assert_eq!(p["depth"], 0);
    assert_eq!(p["model"], "fake-model");
    assert_eq!(p["tool_count"], 0);
    assert_eq!(p["text"], "child A");
    assert!(p["child_session_id"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));
    assert!(p["toolsets"].is_array());
    assert!(p.get("delegation_id").is_none(), "{p}");
    let p = &sub_event(&frames, "subagent.start", &ids[0])["params"]["payload"];
    assert!(p["delegation_id"].as_str().unwrap().starts_with("deleg_"));

    let tool = &sub_event(&frames, "subagent.tool", &ids[0])["params"]["payload"];
    assert_eq!(tool["tool_name"], "read_file");
    assert_eq!(tool["tool_preview"], "a.txt");
    assert_eq!(tool["text"], "a.txt");
    assert_eq!(tool["tool_count"], 1);
    let prog = &sub_event(&frames, "subagent.progress", &ids[0])["params"]["payload"];
    assert!(
        prog["text"]
            .as_str()
            .unwrap()
            .ends_with("[set 1 · 1/2] read_file")
            || prog["text"].as_str().unwrap().contains("1/2] read_file"),
        "{prog}"
    );

    let done = &sub_event(&frames, "subagent.complete", &ids[0])["params"]["payload"];
    assert_eq!(done["status"], "completed");
    assert_eq!(done["summary"], "A found it");
    assert_eq!(done["text"], "A found it");
    for k in [
        "duration_seconds",
        "input_tokens",
        "output_tokens",
        "reasoning_tokens",
        "api_calls",
    ] {
        assert!(done[k].is_number(), "{k} in {done}");
    }
    assert_eq!(done["output_tail"][0]["tool"], "read_file");
    assert_eq!(done["output_tail"][0]["is_error"], false);

    let s = &frames[status]["params"]["payload"];
    assert_eq!(s["kind"], "process");
    assert_eq!(
        s["text"],
        "Subagent Tasks Completed: child A; child B (2 tasks)"
    );
}

/// The turn that ends while a child runs reports it in
/// `usage.active_subagents`; once it is over the count is 0 again.
#[tokio::test]
async fn usage_reports_the_active_children() {
    let (needle, script) = blocked("child S");
    let srv = start(vec![
        (needle.as_str(), script),
        parent_route("go", "child S"),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let done = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(done["params"]["payload"]["usage"]["active_subagents"], 1);
}

/// An interrupted child: `subagent.complete` `interrupted` then the
/// singular « Subagent Task Interrupted » status line; it leaves `subagents`
/// and shows in `delegations` (recorded: `subagent_control.jsonl:70`).
#[tokio::test]
async fn interrupt_ends_the_child_and_it_moves_to_delegations() {
    let (needle, script) = blocked("child S");
    let srv = start(vec![
        (needle.as_str(), script),
        parent_route("go", "child S"),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let listed = wait_blocked(&mut c, &rt).await;
    let row = &listed["result"]["subagents"][0];
    let id = row["subagent_id"].as_str().unwrap().to_owned();
    // Recorded row shape.
    assert_eq!(row["parent_id"], Value::Null);
    assert_eq!(row["depth"], 0);
    assert_eq!(row["goal"], "child S");
    assert_eq!(row["model"], "fake-model");
    assert_eq!(row["status"], "running");
    assert_eq!(row["tool_count"], 1);
    assert_eq!(row["accepting_steer"], true);
    assert!(row["started_at"].is_f64());
    assert!(row["delegation_id"].as_str().unwrap().starts_with("deleg_"));
    assert!(row["child_session_id"].as_str().is_some());
    assert_eq!(listed["result"]["delegations"], json!([]));

    let r = call(
        &mut c,
        10,
        "subagent.interrupt",
        json!({"session_id": rt, "subagent_id": id}),
    )
    .await;
    assert_eq!(r["result"], json!({"found": true, "subagent_id": id}));
    let frames = read_until(&mut c, |f| is_event(f, "status.update")).await;
    let done = sub_event(&frames, "subagent.complete", &id);
    assert_eq!(done["params"]["payload"]["status"], "interrupted");
    assert_eq!(
        frames.last().unwrap()["params"]["payload"]["text"],
        "Subagent Task Interrupted: child S"
    );

    let r = call(&mut c, 11, "subagent.list", json!({"session_id": rt})).await;
    assert_eq!(r["result"]["subagents"], json!([]));
    let d = &r["result"]["delegations"][0];
    assert_eq!(d["status"], "interrupted");
    assert_eq!(d["goal"], "child S");
    assert_eq!(d["task_index"], 0);
    assert_eq!(d["error"], Value::Null);
    assert!(d["delegation_id"].as_str().unwrap().starts_with("deleg_"));
    assert!(d["dispatched_at"].is_f64() && d["completed_at"].is_f64());
    // Already finished: not found (result, not an error).
    let r = call(
        &mut c,
        12,
        "subagent.interrupt",
        json!({"session_id": rt, "subagent_id": id}),
    )
    .await;
    assert_eq!(r["result"], json!({"found": false, "subagent_id": id}));
}

// ------------------------------------------------------------ steer / tail

/// Recorded results and errors of `steer` and `tail`, and a steering text
/// that reaches the child's next model call.
#[tokio::test]
async fn steer_and_tail_follow_the_recorded_results() {
    let (needle, script) = blocked("child S");
    let srv = start(vec![
        (needle.as_str(), script),
        parent_route("go", "child S"),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let card = card(&mut c, &frames).await;
    let listed = wait_blocked(&mut c, &rt).await;
    let id = listed["result"]["subagents"][0]["subagent_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let r = call(
        &mut c,
        20,
        "subagent.steer",
        json!({"session_id": rt, "subagent_id": id, "text": "please hurry"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"status": "queued", "subagent_id": id, "text": "please hurry"})
    );
    let r = call(
        &mut c,
        21,
        "subagent.steer",
        json!({"session_id": rt, "subagent_id": id, "text": "   "}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4002);
    assert_eq!(r["error"]["message"], "text is required");
    let r = call(
        &mut c,
        22,
        "subagent.steer",
        json!({"session_id": rt, "text": "hi"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4000);
    assert_eq!(r["error"]["message"], "subagent_id required");
    let r = call(
        &mut c,
        23,
        "subagent.steer",
        json!({"session_id": rt, "subagent_id": "nope", "text": "hi"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"status": "rejected", "subagent_id": "nope", "text": "hi"})
    );

    // tail: recorded shape, bounded.
    let r = call(
        &mut c,
        24,
        "subagent.tail",
        json!({"session_id": rt, "subagent_id": id}),
    )
    .await;
    let t = &r["result"];
    assert_eq!(t["subagent_id"], id.as_str());
    assert_eq!(t["available"], true);
    assert_eq!(t["truncated"], false);
    let body = t["text"].as_str().unwrap();
    assert!(body.len() <= 16 * 1024);
    assert!(body.contains("write_file"), "{body}");
    let r = call(
        &mut c,
        25,
        "subagent.tail",
        json!({"session_id": rt, "subagent_id": "nope"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"subagent_id": "nope", "available": false, "text": "", "truncated": false})
    );
    let r = call(&mut c, 26, "subagent.tail", json!({"session_id": rt})).await;
    assert_eq!(r["error"]["code"], 4000);
    let r = call(&mut c, 27, "subagent.interrupt", json!({"session_id": rt})).await;
    assert_eq!(r["error"]["code"], 4000);

    // The steering text reaches the child's next step.
    call(
        &mut c,
        70,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    read_until(&mut c, |f| is_event(f, "status.update")).await;
    let reqs = srv.fake.requests_for("child S");
    let last = reqs[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"], "please hurry");

    // A finished child: rejected, like an unknown one.
    let r = call(
        &mut c,
        28,
        "subagent.steer",
        json!({"session_id": rt, "subagent_id": id, "text": "late"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "rejected");
}

// ------------------------------------------------------------ authorization

/// `session_id` must be a live session; anything else is `4001`.
#[tokio::test]
async fn unknown_or_stored_session_ids_are_refused_with_4001() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = create(&mut c).await;
    for (n, sid) in ["no-such-session", stored.as_str()].into_iter().enumerate() {
        for (m, method) in [
            "subagent.list",
            "subagent.tail",
            "subagent.steer",
            "subagent.interrupt",
        ]
        .into_iter()
        .enumerate()
        {
            let r = call(
                &mut c,
                (100 + n * 10 + m) as i64,
                method,
                json!({"session_id": sid, "subagent_id": "x", "text": "t"}),
            )
            .await;
            assert_eq!(r["error"]["code"], 4001, "{method} {sid}: {r}");
            assert_eq!(
                r["error"]["message"],
                "session not found or not owned by this transport"
            );
        }
    }
}

/// `list` shows only the caller's children; another session's child cannot
/// be steered, interrupted or read, and answers as an unknown id would.
#[tokio::test]
async fn a_session_cannot_control_another_sessions_child() {
    let srv = start(vec![
        ("child one", blocked("child one").1),
        ("child two", blocked("child two").1),
        parent_route("go1", "child one"),
        parent_route("go2", "child two"),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt1, _) = create(&mut c).await;
    submit_text(&mut c, &rt1, "go1").await;
    let (rt2, _) = create(&mut c).await;
    submit_text(&mut c, &rt2, "go2").await;
    let one = wait_blocked(&mut c, &rt1).await;
    let two = wait_blocked(&mut c, &rt2).await;
    let id1 = one["result"]["subagents"][0]["subagent_id"]
        .as_str()
        .unwrap();
    let id2 = two["result"]["subagents"][0]["subagent_id"]
        .as_str()
        .unwrap();
    assert_ne!(id1, id2);
    assert_eq!(one["result"]["subagents"].as_array().unwrap().len(), 1);
    assert_eq!(one["result"]["subagents"][0]["goal"], "child one");
    assert_eq!(two["result"]["subagents"][0]["goal"], "child two");

    // Session 1 reaches for session 2's child.
    let r = call(
        &mut c,
        40,
        "subagent.steer",
        json!({"session_id": rt1, "subagent_id": id2, "text": "evil"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "rejected", "{r}");
    let r = call(
        &mut c,
        41,
        "subagent.interrupt",
        json!({"session_id": rt1, "subagent_id": id2}),
    )
    .await;
    assert_eq!(r["result"], json!({"found": false, "subagent_id": id2}));
    let r = call(
        &mut c,
        42,
        "subagent.tail",
        json!({"session_id": rt1, "subagent_id": id2}),
    )
    .await;
    assert_eq!(r["result"]["available"], false);
    assert_eq!(r["result"]["text"], "");

    // Nothing happened to it.
    let two = call(&mut c, 43, "subagent.list", json!({"session_id": rt2})).await;
    assert_eq!(two["result"]["subagents"][0]["status"], "running");
    // Its owner can.
    let r = call(
        &mut c,
        44,
        "subagent.steer",
        json!({"session_id": rt2, "subagent_id": id2, "text": "fine"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "queued");
}

// ------------------------------------------------------------ roster

/// `subagent.roster` : les conversations qui ont des enfants en cours, du profil demandé seulement.
#[tokio::test]
async fn roster_counts_running_children_per_conversation_of_the_profile() {
    let (needle, script) = blocked("child S");
    let srv = start(vec![
        (needle.as_str(), script),
        parent_route("go", "child S"),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let idle = call(&mut c, 1, "subagent.roster", json!({"profile": "default"})).await;
    assert_eq!(idle["result"], json!({"sessions": []}), "{idle}");

    submit(&mut c, &rt).await;
    let _ = wait_blocked(&mut c, &rt).await;
    let r = call(&mut c, 2, "subagent.roster", json!({"profile": "default"})).await;
    assert_eq!(
        r["result"],
        json!({"sessions": [{"session_id": stored, "subagents": 1, "background": 0}]}),
        "{r}"
    );
    // No profile: the default one. Another profile never learns this conversation.
    let r = call(&mut c, 3, "subagent.roster", json!({})).await;
    assert_eq!(r["result"]["sessions"].as_array().unwrap().len(), 1, "{r}");
    let r = call(&mut c, 4, "subagent.roster", json!({"profile": "nobody"})).await;
    assert_eq!(r["error"]["code"], -32602, "{r}");
}

// ------------------------------------------------------------ steps

/// What a child does can be read while it works and once it is over: each call with its arguments and its
/// output. Another session does not see it.
#[tokio::test]
async fn the_steps_of_a_child_show_its_calls_with_their_arguments_and_output() {
    let (needle, script) = blocked("child S");
    let srv = start(vec![
        (needle.as_str(), script),
        parent_route("go", "child S"),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let row = wait_blocked(&mut c, &rt).await;
    let id = row["result"]["subagents"][0]["subagent_id"].clone();
    let ask = json!({"session_id": rt, "subagent_id": id});
    let r = call(&mut c, 900, "subagent.steps", ask.clone()).await["result"].clone();
    assert_eq!(
        (&r["found"], &r["task"]["status"]),
        (&json!(true), &json!("running"))
    );
    assert_eq!((&r["from"], &r["total"]), (&json!(0), &json!(1)), "{r}");
    let step = &r["steps"][0];
    assert_eq!(
        (&step["name"], &step["status"]),
        (&json!("write_file"), &json!("running"))
    );
    assert_eq!(step["args"]["path"], "s.txt", "{r}");

    let (other, _) = create(&mut c).await;
    let r2 = call(
        &mut c,
        901,
        "subagent.steps",
        json!({"session_id": other, "subagent_id": id}),
    )
    .await;
    assert_eq!(r2["result"], json!({"found": false}));

    // It is stopped: its call has no result, and only what follows `from` is sent.
    call(&mut c, 902, "subagent.interrupt", ask.clone()).await;
    let mut last = Value::Null;
    for n in 0..200 {
        let next = json!({"session_id": rt, "subagent_id": id, "from": 0, "epoch": r["epoch"]});
        last = call(&mut c, 1000 + n, "subagent.steps", next).await["result"].clone();
        if last["task"]["status"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(last["task"]["status"], "interrupted", "{last}");
    assert_ne!(last["steps"][0]["status"], "running", "{last}");
    let next =
        json!({"session_id": rt, "subagent_id": id, "from": last["total"], "epoch": r["epoch"]});
    let r = call(&mut c, 1300, "subagent.steps", next).await["result"].clone();
    assert_eq!(
        (&r["from"], &r["steps"]),
        (&last["total"], &json!([])),
        "{r}"
    );
    // Another epoch: from the start again.
    let next = json!({"session_id": rt, "subagent_id": id, "from": 1, "epoch": "x"});
    let r = call(&mut c, 1301, "subagent.steps", next).await["result"].clone();
    assert_eq!(r["from"], 0, "{r}");
}
