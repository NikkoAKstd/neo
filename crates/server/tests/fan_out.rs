//! The fan-out: `fan_out` spreads a job over many sub-agents, phase after phase, and only its report
//! reaches the conversation.

mod support;

use std::time::Duration;

use neo_core::fan_out::{keyword, NAME, TOOL};
use serde_json::{json, Value};
use support::*;

fn fan_out(args: Value) -> neo_testkit::Scripted {
    tool_call("call_f", TOOL, args)
}

async fn turn(c: &mut Client, rt: &str, on: &str) -> Value {
    call(
        c,
        20,
        "config.set",
        json!({"session_id": rt, "key": "fan_out", "value": on}),
    )
    .await
}

async fn say(c: &mut Client, rt: &str, text: &str) -> Vec<Value> {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": text}),
    )
    .await;
    read_until(c, is_idle).await
}

fn is_over(f: &Value) -> bool {
    is_event(f, "fan_out.update")
        && !["running", "paused"].contains(&f["params"]["payload"]["status"].as_str().unwrap())
}

/// The last state of the run, once it is over.
async fn over(c: &mut Client, seen: &[Value]) -> Value {
    let last = match seen.iter().find(|f| is_over(f)) {
        Some(f) => f.clone(),
        None => read_until(c, is_over).await.pop().unwrap(),
    };
    last["params"]["payload"].clone()
}

/// The prompt the parent model reads when the run is over (its last request).
async fn delivered(srv: &Srv, requests: usize) -> String {
    eventually("the report turn", || {
        srv.fake.requests_for("go").len() >= requests
    })
    .await;
    user_messages(srv.fake.requests_for("go").last().unwrap())
        .last()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn off_by_default_the_tool_is_neither_offered_nor_run() {
    let srv = start(vec![(
        "go",
        vec![
            fan_out(json!({"phases": [{"goal": "x", "items": ["a"]}]})),
            text("ok"),
            text("hi"),
        ],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = say(&mut c, &rt, "go").await;
    let r = tool_result(&frames);
    assert!(r.to_string().contains(NAME), "{r}");
    assert!(srv.subagents().list(&stored).is_empty());
    assert!(!offered(&srv.fake.requests_for("go")[0]).contains(&TOOL.to_owned()));

    // Switched on for this session: offered, with its note, and the clients know.
    let r = turn(&mut c, &rt, "on").await;
    assert_eq!(r["result"]["value"], true, "{r}");
    say(&mut c, &rt, "again").await;
    let last = srv.fake.requests_for("go").pop().unwrap();
    assert!(offered(&last).contains(&TOOL.to_owned()));
    assert!(user_messages(&last).last().unwrap().contains("mode is ON"));
    let info = call(&mut c, 30, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(info["result"]["info"]["fan_out"], true, "{info}");
    let r = turn(&mut c, &rt, "off").await;
    assert_eq!(r["result"]["value"], false);
    assert!(turn(&mut c, &rt, "maybe").await["error"].is_object());
}

#[tokio::test]
async fn phases_feed_each_other_and_only_the_synthesis_comes_back() {
    let bugs = json!({"type": "object", "properties": {"bugs": {"type": "array", "items": {"type": "string"}}}, "required": ["bugs"]});
    let srv = start(vec![
        ("Read a.rs", vec![text(r#"{"bugs": ["bug-1", "bug-2"]}"#)]),
        ("Read b.rs", vec![text(r#"{"bugs": ["bug-2", "bug-3"]}"#)]),
        ("Check bug-1", vec![text("bug-1 is real SECRET-DETAIL")]),
        ("Check bug-2", vec![text("bug-2 is false")]),
        ("Check bug-3", vec![text("bug-3 is real")]),
        ("Write the report", vec![text("Two real bugs.")]),
        (
            "go",
            vec![
                fan_out(json!({"title": "Audit", "phases": [
                    {"name": "find", "goal": "Read {item}", "items": ["a.rs", "b.rs"], "output_schema": bugs},
                    {"name": "verify", "goal": "Check {item}", "items_from": "find"},
                    {"name": "report", "goal": "Write the report"},
                ]})),
                text("Dispatched."),
                text("Here it is."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    turn(&mut c, &rt, "on").await;
    let frames = say(&mut c, &rt, "go").await;
    let r = tool_result(&frames);
    assert_eq!(r["status"], "dispatched", "{r}");
    let run = over(&mut c, &frames).await;
    assert_eq!(run["status"], "completed", "{run}");
    let sizes: Vec<usize> = run["phases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["agents"].as_array().unwrap().len())
        .collect();
    // bug-2, found twice, is checked once.
    assert_eq!(sizes, [2, 3, 1], "{run}");
    assert!(run["phases"][1]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .all(|a| a["status"] == "completed" && a["subagent_id"].is_string()));

    let report = delivered(&srv, 3).await;
    assert!(report.contains("Two real bugs."), "{report}");
    assert!(
        !report.contains("SECRET-DETAIL"),
        "intermediate results stay out: {report}"
    );
    let writer = srv.fake.requests_for("Write the report");
    assert!(user_messages(&writer[0])[0].contains("SECRET-DETAIL"));
    // The children never get the tool themselves.
    assert!(!offered(&writer[0]).contains(&TOOL.to_owned()));

    // Every agent is a durable task of the run, and the run can be listed.
    let id = run["run_id"].as_str().unwrap();
    assert_eq!(srv.subagents().tasks(&stored, Some(id)).await.len(), 6);
    let l = call(&mut c, 31, "fan_out.list", json!({"session_id": rt})).await;
    assert_eq!(l["result"]["runs"][0]["run_id"], id, "{l}");
}

#[tokio::test]
async fn the_name_in_a_message_is_enough_for_one_turn_but_not_in_a_hidden_report() {
    let done = format!("the {} mode is over", keyword());
    let srv = start(vec![
        ("one item", vec![text(&done)]),
        (
            "go",
            vec![
                fan_out(json!({"phases": [{"goal": "one {item}", "items": ["item"]}]})),
                text("Dispatched."),
                text("Done."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = say(&mut c, &rt, &format!("go, mode {NAME} please")).await;
    assert_eq!(over(&mut c, &frames).await["status"], "completed");
    let report = delivered(&srv, 3).await;
    assert!(report.contains(&done), "{report}");
    let reqs = srv.fake.requests_for("go");
    assert!(offered(&reqs[0]).contains(&TOOL.to_owned()));
    // What a sub-agent wrote cannot switch the mode on.
    assert!(!offered(&reqs[2]).contains(&TOOL.to_owned()));
}

#[tokio::test]
async fn a_failed_agent_is_told_missing_and_a_limit_is_told_too() {
    let srv = start_with(
        vec![
            ("Read ok", vec![text(r#"["i1", "i2", "i3", "i4"]"#)]),
            // "Read broken" has no route: the model answers 500.
            ("Check i", vec![text("fine"), text("fine")]),
            (
                "go",
                vec![
                    fan_out(json!({"phases": [
                        {"name": "find", "goal": "Read {item}", "items": ["ok", "broken"],
                         "output_schema": {"type": "array", "items": {"type": "string"}}},
                        {"name": "verify", "goal": "Check {item}", "items_from": "find"},
                    ]})),
                    text("Dispatched."),
                    text("Done."),
                ],
            ),
        ],
        |cfg| cfg.delegation.fan_out.max_agents = 4,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    turn(&mut c, &rt, "on").await;
    let frames = say(&mut c, &rt, "go").await;
    let run = over(&mut c, &frames).await;
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["phases"][1]["agents"].as_array().unwrap().len(), 2);
    let report = delivered(&srv, 3).await;
    assert!(report.contains("- broken (failed)"), "{report}");
    // Why, not only that it failed: what the provider answered.
    let why = run["phases"][0]["agents"][1]["why"].as_str().unwrap();
    assert!(why.contains("server error"), "{why}");
    assert!(report.contains("server error"), "{report}");
    assert!(
        report.contains("2 of its 4 items were left out"),
        "{report}"
    );
}

/// Two agents wait on a card each, a third one is queued behind them.
async fn blocked_run(c: &mut Client, rt: &str) -> String {
    turn(c, rt, "on").await;
    let frames = say(c, rt, "go").await;
    tool_result(&frames)["run_id"].as_str().unwrap().to_owned()
}

fn blocked_routes() -> Vec<(&'static str, Vec<neo_testkit::Scripted>)> {
    let waiting = || vec![tool_call("w", "write_file", write("x.txt")), text("wrote")];
    vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", waiting()),
        ("Do third", waiting()),
        (
            "go",
            vec![
                fan_out(
                    json!({"phases": [{"goal": "Do {item}", "items": ["first", "second", "third"]}]}),
                ),
                text("Dispatched."),
                text("Partial."),
            ],
        ),
    ]
}

#[tokio::test]
async fn a_stopped_run_delivers_what_was_done() {
    let srv = start_with(blocked_routes(), |cfg| {
        cfg.delegation.fan_out.concurrency = 1
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let id = blocked_run(&mut c, &rt).await;
    let subs = srv.subagents().clone();
    eventually("the second agent waits", || {
        subs.list(&stored).iter().any(|i| i.goal == "Do second")
    })
    .await;
    // One at a time: the third one has not started.
    assert_eq!(subs.list(&stored).len(), 1);
    let p = call(
        &mut c,
        40,
        "fan_out.pause",
        json!({"session_id": rt, "run_id": id, "paused": true}),
    )
    .await;
    assert_eq!(p["result"]["found"], true, "{p}");
    let r = call(
        &mut c,
        41,
        "fan_out.stop",
        json!({"session_id": rt, "run_id": id}),
    )
    .await;
    assert_eq!(r["result"]["found"], true, "{r}");
    let report = delivered(&srv, 3).await;
    assert!(report.contains("stopped by the user"), "{report}");
    assert!(report.contains("first is done"), "{report}");
    assert!(report.contains("third (skipped)"), "{report}");
    let r = call(
        &mut c,
        42,
        "fan_out.stop",
        json!({"session_id": rt, "run_id": id}),
    )
    .await;
    assert_eq!(r["result"]["found"], false, "already over: {r}");
}

#[tokio::test]
async fn interrupting_the_session_ends_the_run_and_delivers_nothing() {
    let srv = start(blocked_routes()).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    blocked_run(&mut c, &rt).await;
    let subs = srv.subagents().clone();
    eventually("two agents wait", || subs.list(&stored).len() == 2).await;
    call(&mut c, 40, "session.interrupt", json!({"session_id": rt})).await;
    let run = subs.fan_out().unwrap();
    eventually("the run is over", || !run.running(&stored)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(srv.fake.requests_for("go").len(), 2, "no report turn");
}

#[tokio::test]
async fn a_large_run_asks_first() {
    let srv = start_with(blocked_routes(), |cfg| {
        cfg.delegation.fan_out.confirm_above = 2
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    turn(&mut c, &rt, "on").await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let card = read_until(&mut c, is_card).await.pop().unwrap();
    assert!(card.to_string().contains("3 subagents"), "{card}");
    assert!(srv.subagents().list(&stored).is_empty());
}

#[tokio::test]
async fn switched_off_in_the_config_it_does_not_exist() {
    let srv = start_with(vec![("go", vec![text("hi")])], |cfg| {
        cfg.delegation.fan_out.enabled = false;
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert!(turn(&mut c, &rt, "on").await["error"].is_object());
    say(&mut c, &rt, &format!("go in {NAME} mode")).await;
    assert!(!offered(&srv.fake.requests_for("go")[0]).contains(&TOOL.to_owned()));
}

#[tokio::test]
async fn someone_who_is_not_on_the_list_starts_no_run() {
    let srv = start_with(
        vec![(
            "go",
            vec![
                fan_out(json!({"phases": [{"goal": "x", "items": ["a"]}]})),
                text("ok"),
            ],
        )],
        |cfg| {
            cfg.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
            cfg.enterprise.workflow_access = Some(vec![]);
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = say(&mut c, &rt, &format!("go in {NAME} mode")).await;
    let r = tool_result(&frames);
    assert!(r.to_string().contains("enterprise.workflow_access"), "{r}");
    assert!(srv.subagents().list(&stored).is_empty());
}
