//! Workflows: a graph of dependent tasks, each run by a sub-agent. A task starts once those it needs
//! completed and passed their check; a restart or a failure is taken up again only when asked.

mod support;

use std::time::Duration;

use neo_store::config::Config;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

type Routes = Vec<(&'static str, Vec<Scripted>)>;

const TOOL: &str = "workflow";

fn on(cfg: &mut Config) {
    cfg.delegation.workflow.enabled = true;
}

fn graph(args: Value) -> Scripted {
    tool_call("call_w", TOOL, args)
}

/// The parent: asks for `args`, then reads the report.
fn parent(args: Value) -> (&'static str, Vec<Scripted>) {
    (
        "go",
        vec![graph(args), text("Dispatched."), text("Reported.")],
    )
}

/// Submits `go`, approves the card of the graph. `(runtime, stored, run_id, card)`.
async fn launch(c: &mut Client) -> (String, String, String, Value) {
    let (rt, stored) = create(c).await;
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let frames = read_until(c, |f| is_card(f) || is_idle(f)).await;
    let card = frames.last().unwrap().clone();
    assert!(is_card(&card), "{frames:#?}");
    answer(c, &rt, &card, "once").await;
    let frames = read_until(c, |f| is_event(f, "tool.complete")).await;
    let run = tool_result(&frames)["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("no run: {frames:#?}"))
        .to_owned();
    (rt, stored, run, card)
}

/// Answers a card, without waiting: the frames after it are the test's to read.
async fn answer(c: &mut Client, rt: &str, card: &Value, choice: &str) {
    send(
        c,
        90,
        "approval.respond",
        json!({"session_id": rt, "choice": choice, "request_id": card["params"]["request_id"]}),
    )
    .await;
}

/// The check command of a task asks like any command: allowed once.
async fn allow_check(c: &mut Client, rt: &str, command: &str) {
    let card = read_until(c, is_card).await.pop().unwrap();
    assert_eq!(card["params"]["command"], command, "{card}");
    let why = card["params"]["description"].as_str().unwrap();
    assert!(
        why.starts_with("workflow wf_") && why.contains("check of"),
        "{why}"
    );
    answer(c, rt, &card, "once").await;
}

/// What the parent reads when its `n`th request arrives.
async fn report(srv: &Srv, n: usize) -> String {
    eventually("the report turn", || srv.fake.requests_for("go").len() >= n).await;
    user_messages(srv.fake.requests_for("go").last().unwrap())
        .last()
        .unwrap()
        .clone()
}

/// The newest run of the session, as `workflow.list` gives it.
async fn latest(c: &mut Client, rt: &str) -> Value {
    let r = call(c, 50, "workflow.list", json!({"session_id": rt})).await;
    r["result"]["runs"][0].clone()
}

fn task<'a>(run: &'a Value, id: &str) -> &'a Value {
    run["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .unwrap()
}

fn pipeline() -> Value {
    json!({"title": "Ship the fix", "tasks": [
        {"id": "plan", "goal": "Plan the change",
         "output_schema": {"type": "object", "properties": {"steps": {"type": "array", "items": {"type": "string"}}}, "required": ["steps"]}},
        {"id": "implement", "goal": "Implement the plan", "needs": ["plan"],
         "check": {"expect": ["implemented"]}},
        {"id": "test", "goal": "Write the tests", "needs": ["implement"],
         "check": {"command": "cargo test"}},
        {"id": "review", "goal": "Summarise what was shipped", "needs": ["test"],
         "check": {"review": "Names every step of the plan"}},
    ]})
}

#[tokio::test]
async fn off_by_default_there_is_no_tool() {
    let srv = start(vec![("go", vec![text("hi")])]).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    assert!(!offered(&srv.fake.requests_for("go")[0]).contains(&TOOL.to_owned()));
}

#[tokio::test]
async fn planner_implementer_tester_reviewer_each_checked_before_the_next() {
    let routes: Routes = vec![
        (
            "Review the deliverable",
            vec![text(r#"{"approved": true, "reasons": "both steps"}"#)],
        ),
        (
            "Plan the change",
            vec![text(r#"{"steps": ["one", "two"]}"#)],
        ),
        ("Implement the plan", vec![text("implemented both steps")]),
        ("Write the tests", vec![text("tests written")]),
        ("Summarise what", vec![text("shipped one and two")]),
        parent(pipeline()),
    ];
    let srv = start_with(routes, on).await;
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "shell_exec".into(),
        (true, "4 passed\n[exit code 0]".into()),
    );
    let mut c = connect(&srv).await;
    let (rt, _, id, card) = launch(&mut c).await;
    let shown = card.to_string();
    for part in ["4 task(s)", "implement (after plan)", "cargo test"] {
        assert!(shown.contains(part), "{shown}");
    }
    assert!(srv.daemon.execs().is_empty());
    allow_check(&mut c, &rt, "cargo test").await;

    let text = report(&srv, 3).await;
    assert!(text.contains(&format!("run {id}, completed")), "{text}");
    assert!(text.contains("4 completed, 0 failed"), "{text}");
    assert!(text.contains("checked by command"), "{text}");
    assert!(text.contains("checked by review"), "{text}");

    // Each task read the deliverables of those it needs.
    let asked = &srv.fake.requests_for("Implement the plan")[0];
    assert!(user_messages(asked)[0].contains(r#"{"steps":["one","two"]}"#));
    // The command ran through the shell tool; the reviewer could only read.
    let ran: Vec<Value> = srv
        .daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == "shell_exec")
        .map(|(_, _, a)| a)
        .collect();
    assert_eq!(ran.len(), 1, "{ran:?}");
    assert_eq!(ran[0]["command"], "cargo test");
    let tools = offered(&srv.fake.requests_for("Review the deliverable")[0]);
    assert!(!tools.is_empty());
    assert!(
        tools
            .iter()
            .all(|t| ["read_file", "list_dir", "search_files"].contains(&t.as_str())),
        "{tools:?}"
    );
    // A task cannot start a graph of its own.
    let tools = offered(&srv.fake.requests_for("Plan the change")[0]);
    assert!(!tools.contains(&TOOL.to_owned()) && !tools.contains(&"delegate_task".to_owned()));

    let run = latest(&mut c, &rt).await;
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(task(&run, "test")["verified"], true);
    assert!(run["tokens"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn independent_tasks_run_together_and_a_failed_check_blocks_only_what_waits() {
    let waiting = || vec![tool_call("w", "write_file", write("x.txt")), text("green")];
    let routes: Routes = vec![
        ("Do the left", waiting()),
        ("Do the right", waiting()),
        parent(json!({"title": "Two sides", "tasks": [
            {"id": "left", "goal": "Do the left", "check": {"expect": ["green"]}},
            {"id": "right", "goal": "Do the right", "check": {"expect": ["blue"]}},
            {"id": "after-left", "goal": "Follow the left", "needs": ["left"]},
            {"id": "after-right", "goal": "Follow the right", "needs": ["right"]},
        ]})),
        ("Follow the left", vec![text("followed")]),
    ];
    let srv = start_with(routes, on).await;
    let mut c = connect(&srv).await;
    let (rt, stored, _, _) = launch(&mut c).await;
    // Both at work at once, each waiting for its own approval.
    let subs = srv.subagents().clone();
    eventually("both at work", || subs.list(&stored).len() == 2).await;
    for _ in 0..2 {
        let card = read_until(&mut c, is_card).await.pop().unwrap();
        answer(&mut c, &rt, &card, "once").await;
    }
    let text = report(&srv, 3).await;
    assert!(text.contains("partial"), "{text}");
    assert!(
        text.contains("check `expect` failed: missing: blue"),
        "{text}"
    );
    assert!(text.contains("it needs `right`"), "{text}");
    assert!(srv.fake.requests_for("Follow the right").is_empty());
    let run = latest(&mut c, &rt).await;
    assert_eq!(task(&run, "after-left")["status"], "completed", "{run}");
    assert_eq!(task(&run, "after-left")["verified"], false);
    assert_eq!(task(&run, "right")["status"], "failed");
    assert_eq!(task(&run, "after-right")["status"], "skipped");
}

/// A task that starts writes the run, and one that ends makes the supervisor write it: with many at the
/// same moment, neither may wait for the other for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tasks_that_start_and_end_at_the_same_moment_do_not_block_the_run() {
    const CHAINS: usize = 6;
    const RUNS: usize = 8;
    let tasks: Vec<Value> = (0..CHAINS)
        .flat_map(|i| {
            [
                json!({"id": format!("a{i}"), "goal": "Step one", "check": {"expect": ["one"]}}),
                json!({"id": format!("b{i}"), "goal": "Step two", "needs": [format!("a{i}")]}),
            ]
        })
        .collect();
    for _ in 0..RUNS {
        let routes: Routes = vec![
            ("Step one", (0..CHAINS).map(|_| text("one")).collect()),
            ("Step two", (0..CHAINS).map(|_| text("two")).collect()),
            parent(json!({"title": "Many", "tasks": tasks})),
        ];
        let srv = start_with(routes, |c| {
            on(c);
            c.delegation.workflow.concurrency = CHAINS;
        })
        .await;
        let mut c = connect(&srv).await;
        let (rt, _, _, _) = launch(&mut c).await;
        report(&srv, 3).await;
        let run = latest(&mut c, &rt).await;
        assert_eq!(run["status"], "completed", "{run}");
    }
}

#[tokio::test]
async fn a_retry_is_told_why_and_a_failing_command_is_not_taken_on_its_word() {
    let routes: Routes = vec![
        ("Paint it", vec![text("red"), text("green")]),
        ("Say it works", vec![text("it works, all tests pass")]),
        parent(json!({"title": "Retry", "tasks": [
            {"id": "paint", "goal": "Paint it", "retries": 1, "check": {"expect": ["green"]}},
            {"id": "claim", "goal": "Say it works", "check": {"command": "make test"}},
            {"id": "ship", "goal": "Ship it", "needs": ["claim"]},
        ]})),
    ];
    let srv = start_with(routes, on).await;
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "shell_exec".into(),
        (false, "1 failed\n[exit code 1]".into()),
    );
    let mut c = connect(&srv).await;
    let (rt, _, _, _) = launch(&mut c).await;
    allow_check(&mut c, &rt, "make test").await;
    let text = report(&srv, 3).await;
    assert!(text.contains("check `command` failed"), "{text}");
    assert!(srv.fake.requests_for("Ship it").is_empty());
    let second = &srv.fake.requests_for("Paint it")[1];
    assert!(
        user_messages(second)[0].contains("did not pass: check `expect` failed"),
        "{second}"
    );
    let run = latest(&mut c, &rt).await;
    assert_eq!(task(&run, "paint")["status"], "completed", "{run}");
    assert_eq!(task(&run, "paint")["attempts"], 2);
    assert_eq!(task(&run, "claim")["attempts"], 1);
}

#[tokio::test]
async fn a_limit_stops_the_run_and_resume_goes_on_from_what_completed() {
    let routes: Routes = vec![
        ("First step", vec![text("first done")]),
        ("Second step", vec![text("second done")]),
        parent(
            json!({"title": "Budget", "limits": {"max_tokens": 1}, "tasks": [
                {"id": "a", "goal": "First step", "check": {"expect": ["done"]}},
                {"id": "b", "goal": "Second step", "needs": ["a"]},
            ]}),
        ),
    ];
    let srv = start_with(routes, on).await;
    let mut c = connect(&srv).await;
    let (rt, _, id, _) = launch(&mut c).await;
    let text = report(&srv, 3).await;
    assert!(text.contains("limit of 1 tokens"), "{text}");
    assert!(srv.fake.requests_for("Second step").is_empty());
    let run = latest(&mut c, &rt).await;
    assert_eq!(run["status"], "limit", "{run}");

    // The same limit: refused. A wider one: only what did not complete runs.
    let resume = |limits: Value| json!({"session_id": rt, "run_id": id, "limits": limits});
    let r = call(
        &mut c,
        51,
        "workflow.resume",
        resume(json!({"max_tokens": 1})),
    )
    .await;
    assert!(
        r["error"]["message"].as_str().unwrap().contains("wider"),
        "{r}"
    );
    let r = call(
        &mut c,
        52,
        "workflow.resume",
        resume(json!({"max_tokens": 100000})),
    )
    .await;
    assert_eq!(r["result"]["run_id"], id, "{r}");
    eventually("the second task ran", || {
        !srv.fake.requests_for("Second step").is_empty()
    })
    .await;
    report(&srv, 4).await;
    assert_eq!(
        srv.fake.requests_for("First step").len(),
        1,
        "not run again"
    );
    assert_eq!(latest(&mut c, &rt).await["status"], "completed");
}

#[tokio::test]
async fn a_cancelled_run_reports_what_completed() {
    let routes: Routes = vec![
        ("Quick one", vec![text("quick done")]),
        ("Slow one", vec![Scripted::Hang("…".into())]),
        parent(json!({"title": "Stop me", "tasks": [
            {"id": "quick", "goal": "Quick one"},
            {"id": "slow", "goal": "Slow one"},
        ]})),
    ];
    let srv = start_with(routes, on).await;
    let mut c = connect(&srv).await;
    let (rt, _, id, _) = launch(&mut c).await;
    eventually("both started", || {
        !srv.fake.requests_for("Slow one").is_empty()
            && !srv.fake.requests_for("Quick one").is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let r = call(
        &mut c,
        51,
        "workflow.cancel",
        json!({"session_id": rt, "run_id": id}),
    )
    .await;
    assert_eq!(r["result"]["found"], true, "{r}");
    let text = report(&srv, 3).await;
    assert!(text.contains("cancelled"), "{text}");
    assert!(text.contains("quick done"), "{text}");
    let run = latest(&mut c, &rt).await;
    assert_eq!(task(&run, "quick")["status"], "completed", "{run}");
    assert_eq!(task(&run, "slow")["status"], "cancelled");
}

#[tokio::test]
async fn a_restart_leaves_the_run_interrupted_until_someone_resumes_it() {
    let routes: Routes = vec![
        ("Before the restart", vec![text("kept")]),
        ("Across the restart", vec![Scripted::Hang("…".into())]),
        parent(json!({"title": "Long", "tasks": [
            {"id": "a", "goal": "Before the restart", "check": {"expect": ["kept"]}},
            {"id": "b", "goal": "Across the restart", "needs": ["a"]},
        ]})),
    ];
    let srv = start_with(routes, on).await;
    let mut c = connect(&srv).await;
    let (_, stored, id, _) = launch(&mut c).await;
    eventually("the second task is at work", || {
        !srv.fake.requests_for("Across the restart").is_empty()
    })
    .await;
    srv.state.shutdown.cancel();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let routes: Routes = vec![
        ("Across the restart", vec![text("done after all")]),
        ("go", vec![text("Reported.")]),
    ];
    let srv = start_in(srv._dir, routes, on).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 3, "session.resume", json!({"session_id": stored})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let run = latest(&mut c, &rt).await;
    assert_eq!(run["status"], "interrupted", "{run}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(srv.fake.requests().is_empty(), "nothing starts on its own");

    let r = call(
        &mut c,
        51,
        "workflow.resume",
        json!({"session_id": rt, "run_id": id}),
    )
    .await;
    assert_eq!(r["result"]["run_id"], id, "{r}");
    let text = report(&srv, 1).await;
    assert!(text.contains("completed"), "{text}");
    // Only the task that was cut ran again, told that part of it may be done.
    assert!(srv.fake.requests_for("Before the restart").is_empty());
    let again = &srv.fake.requests_for("Across the restart")[0];
    let told = user_messages(again);
    assert!(told.last().unwrap().contains("was cut"), "{told:?}");
}

#[tokio::test]
async fn a_refused_graph_starts_nothing() {
    let routes: Routes = vec![(
        "go",
        vec![
            graph(json!({"title": "No", "tasks": [{"id": "a", "goal": "Anything"}]})),
            text("Not then."),
        ],
    )];
    let srv = start_with(routes, on).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let card = read_until(&mut c, is_card).await.pop().unwrap();
    answer(&mut c, &rt, &card, "deny").await;
    read_until(&mut c, is_idle).await;
    assert!(srv.subagents().list(&stored).is_empty());
    assert!(latest(&mut c, &rt).await.is_null());
}

fn on_and_alone(cfg: &mut neo_store::config::Config) {
    on(cfg);
    cfg.delegation.workflow.auto_resume = true;
}

/// Starts the graph of `agent` (the script of its only task), stops the server while it works, and
/// starts another one, which recovers as `neo-server` does. Returns it and the runs it resumed.
async fn cut_and_restarted(agent: Vec<Scripted>, hang: Option<&str>) -> (Srv, String, usize) {
    let routes: Routes = vec![
        ("The long work", agent),
        parent(json!({"title": "Alone", "tasks": [{"id": "a", "goal": "The long work"}]})),
    ];
    let srv = start_with(routes, on_and_alone).await;
    if let Some(tool) = hang {
        srv.daemon
            .runner
            .hang
            .lock()
            .unwrap()
            .insert(tool.to_owned());
    }
    let mut c = connect(&srv).await;
    let (rt, stored, _, _) = launch(&mut c).await;
    if hang.is_some() {
        // The write of the agent asks, like any other.
        let card = read_until(&mut c, is_card).await.pop().unwrap();
        answer(&mut c, &rt, &card, "once").await;
    }
    eventually("the task is at work", || match hang {
        Some(tool) => srv
            .daemon
            .runner
            .execs
            .lock()
            .unwrap()
            .iter()
            .any(|(_, t, _)| t == tool),
        None => !srv.fake.requests_for("The long work").is_empty(),
    })
    .await;
    srv.state.shutdown.cancel();
    tokio::time::sleep(Duration::from_millis(400)).await;

    let routes: Routes = vec![
        ("The long work", vec![text("finished")]),
        ("go", vec![text("Reported.")]),
    ];
    let srv = start_in(srv._dir, routes, on_and_alone).await;
    let workflows = srv.state.sessions.workflows().expect("workflows are on");
    let resumed = workflows.recover().await;
    (srv, stored, resumed)
}

#[tokio::test]
async fn a_cut_graph_goes_on_by_itself_when_no_effect_was_in_doubt() {
    let (srv, _, resumed) = cut_and_restarted(vec![Scripted::Hang("…".into())], None).await;
    assert_eq!(resumed, 1);
    let text = report(&srv, 1).await;
    assert!(text.contains("completed"), "{text}");
}

#[tokio::test]
async fn a_cut_graph_waits_for_a_person_when_a_write_was_going_on() {
    let writes = vec![tool_call(
        "w1",
        "write_file",
        json!({"path": "a.txt", "content": "x"}),
    )];
    let (srv, stored, resumed) = cut_and_restarted(writes, Some("write_file")).await;
    assert_eq!(resumed, 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(srv.fake.requests().is_empty(), "nothing starts on its own");
    let mut c = connect(&srv).await;
    let r = call(&mut c, 3, "session.resume", json!({"session_id": stored})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    assert_eq!(latest(&mut c, &rt).await["status"], "interrupted");
}

#[tokio::test]
async fn an_agent_is_stopped_at_work_when_the_run_has_nothing_left() {
    // A call of the fake model costs 11 tokens: the first one already passes the limit of the run.
    let routes: Routes = vec![
        (
            "Spend it all",
            vec![
                tool_call("r1", "read_file", json!({"path": "a.txt"})),
                text("Done: nothing. Left: all of it."),
            ],
        ),
        parent(json!({"title": "Small", "limits": {"max_tokens": 5},
            "tasks": [{"id": "a", "goal": "Spend it all"}]})),
    ];
    let srv = start_with(routes, on).await;
    let mut c = connect(&srv).await;
    launch(&mut c).await;
    let text = report(&srv, 3).await;
    assert!(text.contains("stopped at work"), "{text}");
    assert!(
        srv.daemon.runner.execs.lock().unwrap().is_empty(),
        "the call was refused"
    );
}
