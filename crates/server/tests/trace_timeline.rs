//! What a piece of work went through is found under its own id after a restart: the pieces recorded by each
//! process, the restart between them, and what is missing said as such. No content anywhere.

mod support;

use std::time::Duration;

use neo_core::fan_out::TOOL as FAN_OUT;
use neo_server::log::Logger;
use neo_store::config::Config;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

type Routes = Vec<(&'static str, Vec<Scripted>)>;

fn on(cfg: &mut Config) {
    cfg.delegation.workflow.enabled = true;
    cfg.delegation.fan_out.concurrency = 1;
}

/// What `neo-server` does when it starts, in its order.
async fn as_the_server(srv: &Srv) {
    let state = &srv.state;
    let quiet = Logger::with_sink(|_| {});
    let runs = state.sessions.runs.get().unwrap();
    runs.recover().await;
    neo_server::tracing::settle(&state.store, &runs.owners(), None, true).await;
    state.sessions.workflows().unwrap().recover().await;
    let fan_out = state.sessions.fan_out().unwrap();
    fan_out.resume(&state.governance, &quiet).await;
    srv.subagents()
        .resume_reports(&state.governance, &quiet)
        .await;
}

async fn first_server(routes: Routes) -> Srv {
    let srv = start_with(routes, on).await;
    as_the_server(&srv).await;
    srv
}

/// Another server on the same data. `stop`: the first is stopped as by an update; else left as by a crash.
async fn next_server(srv: Srv, stop: bool, routes: Routes) -> Srv {
    if stop {
        srv.state.shutdown.cancel();
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    // The calls under way of a server that was killed never end, not even in error.
    std::mem::forget(srv.fake);
    let srv = start_in(srv._dir, routes, on).await;
    as_the_server(&srv).await;
    srv
}

async fn go(c: &mut Client, rt: &str) {
    let go = json!({"session_id": rt, "text": "go"});
    send(c, 2, "prompt.submit", go).await;
}

async fn allow(c: &mut Client, rt: &str) {
    let card = read_until(c, is_card).await.pop().unwrap();
    let id = &card["params"]["request_id"];
    let yes = json!({"session_id": rt, "choice": "once", "request_id": id});
    send(c, 90, "approval.respond", yes).await;
}

async fn timeline(c: &mut Client, session: &str, id: &str) -> Value {
    let p = json!({"session_id": session, "id": id});
    let r = call(c, 60, "trace.timeline", p).await;
    r["result"]["timeline"].clone()
}

/// The timeline of `id`, once it is `status`.
async fn until(c: &mut Client, session: &str, id: &str, status: &str, pieces: usize) -> Value {
    let mut t = Value::Null;
    for _ in 0..200 {
        t = timeline(c, session, id).await;
        if t["status"] == status && t["segments"].as_array().unwrap().len() >= pieces {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("not {status} with {pieces} pieces: {t:#}");
}

fn of_kind<'a>(t: &'a Value, kind: &str) -> Vec<&'a Value> {
    let all = t["segments"].as_array().unwrap();
    all.iter().filter(|s| s["kind"] == kind).collect()
}

fn follows(later: &Value, earlier: &Value) -> bool {
    later["before"]["state"] == "linked"
        && later["before"]["trace_id"] == earlier["trace_id"]
        && later["before"]["span_id"] == earlier["span_id"]
}

/// Starts a workflow of two tasks, the second waiting for the first, cut while the first works.
/// `(server, session, run)`.
async fn a_workflow_at_work() -> (Srv, String, String) {
    let args = json!({"title": "private-title", "tasks": [
        {"id": "a", "goal": "private-goal one", "check": {"expect": ["private-result"]}},
        {"id": "b", "goal": "private-goal two", "needs": ["a"]},
    ]});
    let srv = first_server(vec![
        ("private-goal one", vec![Scripted::Hang("…".into())]),
        (
            "go",
            vec![tool_call("w", "workflow", args), text("Dispatched.")],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    go(&mut c, &rt).await;
    allow(&mut c, &rt).await;
    let frames = read_until(&mut c, |f| is_event(f, "tool.complete")).await;
    let run = tool_result(&frames)["run_id"].as_str().unwrap().to_owned();
    read_until(&mut c, is_idle).await;
    eventually("the first task is at work", || {
        !srv.fake.requests_for("private-goal one").is_empty()
    })
    .await;
    (srv, stored, run)
}

fn the_rest() -> Routes {
    vec![
        ("private-goal one", vec![text("private-result")]),
        ("private-goal two", vec![text("private-result")]),
        ("go", vec![text("Reported.")]),
    ]
}

async fn resume(c: &mut Client, stored: &str, run: &str) {
    let r = call(c, 3, "session.resume", json!({"session_id": stored})).await;
    let rt = &r["result"]["session_id"];
    let r = call(
        c,
        51,
        "workflow.resume",
        json!({"session_id": rt, "run_id": run}),
    )
    .await;
    assert_eq!(r["result"]["run_id"], run, "{r}");
}

async fn a_workflow_goes_on(stop: bool) {
    let (srv, stored, run) = a_workflow_at_work().await;
    let mut c = connect(&srv).await;
    let t = timeline(&mut c, &stored, &run).await;
    assert_eq!(
        (&t["status"], &t["restarts"]),
        (&json!("running"), &json!(0))
    );

    let srv = next_server(srv, stop, the_rest()).await;
    let mut c = connect(&srv).await;
    let t = timeline(&mut c, &stored, &run).await;
    assert_eq!(t["status"], "interrupted", "{t:#}");
    let cut = of_kind(&t, "workflow")[0];
    assert_eq!(cut["status"], "interrupted");

    resume(&mut c, &stored, &run).await;
    // The turn, the workflow and its agent; then the workflow, two agents and the turn that reads the report.
    let t = until(&mut c, &stored, &run, "over", 7).await;
    assert_eq!(t["restarts"], 1, "{t:#}");
    let [before, after] = of_kind(&t, "workflow")[..] else {
        panic!("{t:#}");
    };
    assert_eq!(
        (&before["work_id"], &after["work_id"]),
        (&json!(run), &json!(run))
    );
    assert_ne!(before["trace_id"], after["trace_id"], "a new trace, linked");
    assert!(follows(after, before), "{t:#}");
    assert_eq!(after["after_restart"], true);
    assert_eq!(
        (&after["cause"], &after["status"]),
        (&json!("resume"), &json!("ok"))
    );
    let agents = of_kind(&t, "subagent");
    assert_eq!(agents.len(), 3, "{t:#}");
    assert!(
        follows(agents[1], agents[0]),
        "the task that was cut: {t:#}"
    );
    assert!(agents[2]["before"].is_null(), "the one that waited: {t:#}");
    let turns = of_kind(&t, "turn");
    assert!(
        follows(turns[1], after) && turns[1]["cause"] == "report",
        "{t:#}"
    );
    // The same from the first trace, or from the last.
    for id in [&before["trace_id"], &turns[1]["trace_id"]] {
        let same = timeline(&mut c, &stored, id.as_str().unwrap()).await;
        assert_eq!(same["flow"], t["flow"]);
    }

    // The resumed trace leaves as a tree of its own with an OTLP link.
    let id = neo_store::SessionId(stored.clone());
    let trace = after["trace_id"].as_str().unwrap();
    let spans = srv.state.store.trace_get(&id, trace).await.unwrap();
    let doc = neo_server::telemetry::document_of_rows("neo", &spans);
    let all = doc["resourceSpans"][0]["scopeSpans"][0]["spans"]
        .as_array()
        .unwrap();
    let root = all.iter().find(|s| s["name"] == "workflow").unwrap();
    assert_eq!(root["links"][0]["traceId"], before["trace_id"], "{doc:#}");
    assert_eq!(root["links"][0]["spanId"], before["span_id"]);
    assert!(root.get("parentSpanId").is_none());

    let everything = format!("{t}{doc}");
    assert!(!everything.contains("private-"), "{everything}");
}

#[tokio::test]
async fn a_workflow_resumed_after_an_update_is_one_timeline_under_its_id() {
    a_workflow_goes_on(true).await;
}

#[tokio::test]
async fn a_workflow_resumed_after_a_crash_is_one_timeline_under_its_id() {
    a_workflow_goes_on(false).await;
}

#[tokio::test]
async fn an_earlier_trace_that_is_gone_is_said_not_made_up() {
    for (days, state) in [(0i64, "missing"), (30, "expired")] {
        let (srv, stored, run) = a_workflow_at_work().await;
        let srv = next_server(srv, true, the_rest()).await;
        let store = &srv.state.store;
        // Everything known of the first server is gone, as with traces off or after `retention_days`.
        store.segments_prune(i64::MAX).await.unwrap();
        store.trace_prune(i64::MAX).await.unwrap();
        let age = days * 86_400_000;
        let sql = "UPDATE workflow_runs SET created_at = created_at - ?1 WHERE id = ?2";
        store.exec_for_tests(sql, &[&age, &run]).unwrap();
        let mut c = connect(&srv).await;
        assert!(timeline(&mut c, &stored, &run).await.is_null());
        resume(&mut c, &stored, &run).await;
        let t = until(&mut c, &stored, &run, "over", 4).await;
        let w = of_kind(&t, "workflow")[0];
        assert_eq!(w["before"]["state"], state, "{t:#}");
        assert!(w["before"]["trace_id"].is_null());
        assert_eq!(t["complete"], false);
        let r = call(&mut c, 61, "trace.list", json!({"session_id": stored})).await;
        let list = r["result"]["traces"].as_array().unwrap();
        assert!(list.iter().any(|t| t["origin"] == state), "{r:#}");
    }
}

#[tokio::test]
async fn a_turn_cut_by_a_crash_shows_as_interrupted_and_leads_to_the_one_that_goes_on() {
    let read = tool_call("r", "read_file", json!({"path": "a.txt"}));
    let srv = first_server(vec![("go", vec![read])]).await;
    let hang = &srv.daemon.runner.hang;
    hang.lock().unwrap().insert("read_file".into());
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    go(&mut c, &rt).await;
    eventually("the read starts", || !srv.daemon.execs().is_empty()).await;

    let srv = next_server(srv, false, vec![("go", vec![text("Read.")])]).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 50, "run.list", json!({"session_id": stored})).await;
    let run = r["result"]["runs"][0]["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(&mut c, 61, "trace.list", json!({"session_id": stored})).await;
    let first = &r["result"]["traces"][0];
    assert_eq!(first["trace_id"], run, "{r}");
    assert_eq!(first["status"], "interrupted", "{r}");
    assert!(first["duration_us"].is_null(), "nobody knows when: {r}");

    let p = json!({"session_id": stored, "run_id": run});
    let r = call(&mut c, 51, "run.resume", p).await;
    assert_eq!(r["result"]["status"], "streaming", "{r}");
    let t = until(&mut c, &stored, &run, "over", 2).await;
    let [cut, next] = of_kind(&t, "turn")[..] else {
        panic!("{t:#}");
    };
    assert!(follows(next, cut) && next["cause"] == "resume", "{t:#}");
    assert_eq!(next["after_restart"], true);
    assert_eq!(cut["duration_us"], Value::Null);
    assert_eq!(t["complete"], false, "the spans that were open are lost");
}

#[tokio::test]
async fn a_sub_agent_cut_at_work_is_followed_by_the_turn_that_is_told_and_by_its_continuation() {
    let srv = first_server(vec![
        ("private-goal", vec![Scripted::Hang("…".into())]),
        (
            "go",
            vec![
                delegate(json!([{"goal": "private-goal"}])),
                text("Dispatched."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let id = tool_result(&frames)["subagent_ids"][0]
        .as_str()
        .unwrap_or_else(|| panic!("{frames:#?}"))
        .to_owned();
    eventually("the agent is at work", || {
        !srv.fake.requests_for("private-goal").is_empty()
    })
    .await;

    let again = json!({"action": "continue", "subagent_id": id});
    let srv = next_server(
        srv,
        false,
        vec![
            ("private-goal", vec![text("done")]),
            (
                "go",
                vec![
                    tool_call("s", "delegate_task", again),
                    text("Told."),
                    text("Reported."),
                ],
            ),
        ],
    )
    .await;
    let mut c = connect(&srv).await;
    let t = until(&mut c, &stored, &id, "over", 5).await;
    let agents = of_kind(&t, "subagent");
    assert_eq!(agents[0]["status"], "interrupted", "{t:#}");
    assert!(follows(agents[1], agents[0]), "{t:#}");
    let turns = of_kind(&t, "turn");
    assert!(follows(turns[1], agents[0]), "{t:#}");
    assert!(turns[1]["after_restart"] == true && turns[1]["cause"] == "report");
    assert!(follows(turns[2], agents[1]), "{t:#}");
    assert_eq!(turns[2]["after_restart"], false);
}

#[tokio::test]
async fn agents_that_waited_in_the_queue_keep_the_thread_after_a_restart() {
    let args = json!({"title": "Job", "phases": [
        {"name": "do", "goal": "Do {item}", "items": ["first", "second", "third"]},
    ]});
    let write = tool_call("w", "write_file", write("x.txt"));
    let srv = first_server(vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", vec![write]),
        (
            "go",
            vec![tool_call("f", FAN_OUT, args), text("Dispatched.")],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let on = json!({"session_id": rt, "key": "fan_out", "value": "on"});
    call(&mut c, 20, "config.set", on).await;
    let frames = submit(&mut c, &rt).await;
    let run = tool_result(&frames)["run_id"].as_str().unwrap().to_owned();
    card(&mut c, &frames).await;

    // "Do third" never started: only the next server knows it as an agent.
    let srv = next_server(
        srv,
        false,
        vec![
            ("Do second", vec![text("second is done")]),
            ("Do third", vec![text("third is done")]),
            ("go", vec![text("Here it is.")]),
        ],
    )
    .await;
    let mut c = connect(&srv).await;
    // Turn, run, two agents; run, two agents, turn.
    let t = until(&mut c, &stored, &run, "over", 8).await;
    let [before, after] = of_kind(&t, "fan_out")[..] else {
        panic!("{t:#}");
    };
    assert!(
        follows(after, before) && after["after_restart"] == true,
        "{t:#}"
    );
    let agents = of_kind(&t, "subagent");
    assert_eq!(agents.len(), 4, "{t:#}");
    assert!(follows(agents[2], agents[1]), "{t:#}");
    assert!(agents[3]["trace_id"] == after["trace_id"] && agents[3]["before"].is_null());
    assert!(follows(of_kind(&t, "turn")[1], after), "{t:#}");
}

#[tokio::test]
async fn the_timeline_of_another_conversation_is_not_known() {
    let srv = first_server(vec![("go", vec![text("hello")])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let r = call(&mut c, 61, "trace.list", json!({"session_id": stored})).await;
    let trace = r["result"]["traces"][0]["trace_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(timeline(&mut c, &stored, &trace).await.is_object());
    let (_, other) = create(&mut c).await;
    assert!(timeline(&mut c, &other, &trace).await.is_null());
}

#[tokio::test]
async fn a_job_the_agent_scheduled_leads_back_to_the_call_that_created_it_after_a_restart() {
    let job = json!({"action": "create", "name": "Digest", "prompt": "private-prompt", "schedule": "every 2h"});
    let srv = first_server(vec![(
        "go",
        vec![tool_call("j", "cronjob_manage", job), text("Scheduled.")],
    )])
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    go(&mut c, &rt).await;
    allow(&mut c, &rt).await;
    read_until(&mut c, is_idle).await;
    let id = srv.state.store.list_jobs().await.unwrap()[0].id.clone();
    let work = format!("cron:{id}");
    let made = timeline(&mut c, &stored, &work).await;
    let made = of_kind(&made, "job")[0].clone();

    srv.state.shutdown.cancel();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let due = "UPDATE cron_jobs SET next_run_at = next_run_at - 7200000 WHERE id = ?1";
    srv.state.store.exec_for_tests(due, &[&id]).unwrap();
    let routes = vec![("private-prompt", vec![text("private-digest")])];
    let srv = start_in(srv._dir, routes, |c| c.cron.enabled = true).await;
    let mut run = None;
    for _ in 0..200 {
        run = srv.state.store.runs_for(&id, 5).await.unwrap().pop();
        if run.as_ref().is_some_and(|r| r.finished_at.is_some()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let of_the_run = run.unwrap().session_id.unwrap();
    let mut c = connect(&srv).await;
    let p = json!({"session_id": of_the_run});
    let r = call(&mut c, 61, "trace.list", p).await;
    let trace = r["result"]["traces"][0]["trace_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let t = timeline(&mut c, &of_the_run, &trace).await;
    let turn = of_kind(&t, "turn")[0];
    assert!(follows(turn, &made), "{t:#}\n{made:#}");
    assert_eq!(
        turn["before"]["session_id"], stored,
        "the other conversation"
    );
    assert_eq!(
        (&turn["cause"], &turn["after_restart"]),
        (&json!("schedule"), &json!(true))
    );
    assert!(!t.to_string().contains("private-"), "{t:#}");
}
