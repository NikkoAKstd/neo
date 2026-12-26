//! A fan-out run outlives its server: the next one goes on with it, and nothing done is paid twice.

mod support;

use std::time::Duration;

use neo_core::fan_out::TOOL;
use neo_server::log::Logger;
use neo_store::config::Config;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

type Routes = Vec<(&'static str, Vec<Scripted>)>;

fn one_at_a_time(cfg: &mut Config) {
    cfg.delegation.fan_out.concurrency = 1;
}

fn waiting() -> Scripted {
    tool_call("w", "write_file", write("x.txt"))
}

/// What `neo-server` does when it starts.
async fn resume(srv: &Srv) {
    let runs = srv.state.sessions.fan_out().unwrap();
    runs.resume(&srv.state.governance, &Logger::with_sink(|_| {}))
        .await;
}

async fn server(routes: Routes) -> Srv {
    let srv = start_with(routes, one_at_a_time).await;
    resume(&srv).await;
    srv
}

/// Another server on the same data. `stop`: the first one is stopped as by an update; else it is left
/// where it was, as after a crash.
async fn next_server(srv: Srv, stop: bool, routes: Routes) -> Srv {
    if stop {
        srv.state.shutdown.cancel();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let srv = start_in(srv._dir, routes, one_at_a_time).await;
    resume(&srv).await;
    srv
}

/// The conversation that spreads "first", "second" and "third", then writes a report.
fn go() -> (&'static str, Vec<Scripted>) {
    (
        "go",
        vec![
            tool_call(
                "call_f",
                TOOL,
                json!({"title": "Job", "phases": [
                    {"name": "do", "goal": "Do {item}", "items": ["first", "second", "third"]},
                    {"name": "report", "goal": "Write the report"},
                ]}),
            ),
            text("Dispatched."),
        ],
    )
}

/// Starts the run and waits for the card of the second agent. `(session, run)`.
async fn until_the_second(srv: &Srv) -> (String, String) {
    let mut c = connect(srv).await;
    let (rt, stored) = create(&mut c).await;
    call(
        &mut c,
        20,
        "config.set",
        json!({"session_id": rt, "key": "fan_out", "value": "on"}),
    )
    .await;
    let frames = submit(&mut c, &rt).await;
    let run = tool_result(&frames)["run_id"].as_str().unwrap().to_owned();
    card(&mut c, &frames).await;
    (stored, run)
}

fn runs(srv: &Srv, stored: &str) -> Vec<Value> {
    srv.state.sessions.fan_out().unwrap().list(stored)
}

async fn saved(srv: &Srv) -> usize {
    srv.state.store.fan_out_unfinished().await.unwrap().len()
}

/// The report the conversation reads.
async fn delivered(srv: &Srv) -> String {
    eventually("the report turn", || {
        !srv.fake.requests_for("go").is_empty()
    })
    .await;
    user_messages(&srv.fake.requests_for("go")[0])
        .pop()
        .unwrap()
}

async fn nothing_saved(srv: &Srv) {
    for _ in 0..100 {
        if saved(srv).await == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the run is still saved");
}

async fn goes_on_after(stop: bool) {
    let first = server(vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", vec![waiting()]),
        go(),
    ])
    .await;
    let (stored, run) = until_the_second(&first).await;

    // "Do first" has no route: asking it again would fail.
    let srv = next_server(
        first,
        stop,
        vec![
            ("Do second", vec![text("second is done")]),
            ("Do third", vec![text("third is done")]),
            ("Write the report", vec![text("All three.")]),
            ("go", vec![text("Here it is.")]),
        ],
    )
    .await;
    let report = delivered(&srv).await;
    assert!(report.contains("All three."), "{report}");
    assert!(report.contains("the server restarted"), "{report}");
    assert!(
        report.contains("4 agent(s), 4 completed"),
        "nothing is missing: {report}"
    );
    assert!(srv.fake.requests_for("Do first").is_empty());
    let writer = &srv.fake.requests_for("Write the report")[0];
    let read = user_messages(writer).join("\n");
    for done in ["first is done", "second is done", "third is done"] {
        assert!(read.contains(done), "{done}: {read}");
    }
    // The second one goes on from its own call, whose effect is unknown.
    let second = &srv.fake.requests_for("Do second")[0];
    assert!(second.to_string().contains("write_file"), "{second}");
    let told = user_messages(second);
    assert!(told[0].starts_with("Do second"), "{told:?}");
    assert!(
        told.last().unwrap().contains("server restarted"),
        "{told:?}"
    );
    assert!(user_messages(&srv.fake.requests_for("Do third")[0]).len() == 1);

    let r = &runs(&srv, &stored)[0];
    assert_eq!(
        (&r["run_id"], &r["status"]),
        (&json!(run), &json!("completed"))
    );
    nothing_saved(&srv).await;
}

#[tokio::test]
async fn after_a_stop_the_agents_go_on_where_they_were() {
    goes_on_after(true).await;
}

#[tokio::test]
async fn after_a_crash_too() {
    goes_on_after(false).await;
}

#[tokio::test]
async fn an_agent_done_just_before_the_crash_is_not_run_again() {
    let first = server(vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", vec![waiting()]),
        go(),
    ])
    .await;
    let (stored, _) = until_the_second(&first).await;
    // The task is written, the run did not have the time to say so.
    let id = runs(&first, &stored)[0]["phases"][0]["agents"][1]["subagent_id"]
        .as_str()
        .unwrap()
        .to_owned();
    first
        .state
        .store
        .subagent_task_finish(&id, "completed", "second was done", None, None, 1)
        .await
        .unwrap();
    let srv = next_server(
        first,
        false,
        vec![
            ("Do third", vec![text("third is done")]),
            ("Write the report", vec![text("All three.")]),
            ("go", vec![text("Here it is.")]),
        ],
    )
    .await;
    assert!(delivered(&srv).await.contains("4 completed"));
    assert!(srv.fake.requests_for("Do second").is_empty());
    let writer = &srv.fake.requests_for("Write the report")[0];
    assert!(writer.to_string().contains("second was done"));
}

#[tokio::test]
async fn a_report_not_delivered_yet_is_delivered_by_the_next_server() {
    let first = server(vec![
        ("Do", vec![text("d1"), text("d2"), text("d3")]),
        ("Write the report", vec![waiting(), text("All three.")]),
        (
            "go",
            [go().1, vec![tool_call("p", "write_file", write("y.txt"))]].concat(),
        ),
    ])
    .await;
    let mut c = connect(&first).await;
    let (rt, stored) = create(&mut c).await;
    call(
        &mut c,
        20,
        "config.set",
        json!({"session_id": rt, "key": "fan_out", "value": "on"}),
    )
    .await;
    let frames = submit(&mut c, &rt).await;
    let of_the_agent = card(&mut c, &frames).await["params"]["request_id"].clone();
    // The conversation is busy: it waits on a card of its own.
    send(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "and this"}),
    )
    .await;
    read_until(&mut c, is_card).await;
    call(
        &mut c,
        4,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": of_the_agent}),
    )
    .await;
    eventually("the run is over", || {
        runs(&first, &stored)[0]["status"] == "completed"
    })
    .await;
    assert_eq!(saved(&first).await, 1, "kept until it is delivered");

    let srv = next_server(first, true, vec![("go", vec![text("Here it is.")])]).await;
    let report = delivered(&srv).await;
    assert!(report.contains("All three."), "{report}");
    assert_eq!(srv.fake.requests().len(), 1, "no agent works again");
    nothing_saved(&srv).await;
}

#[tokio::test]
async fn a_pause_holds_through_a_restart_and_a_stop_too() {
    let first = server(vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", vec![waiting()]),
        go(),
    ])
    .await;
    let (stored, run) = until_the_second(&first).await;
    let f = first.state.sessions.fan_out().unwrap();
    assert!(f.pause(&stored, &run, true));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let srv = next_server(first, true, vec![("go", vec![text("Partial.")])]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&srv, &stored)[0]["status"], "paused");
    assert!(srv.fake.requests().is_empty(), "nothing is spent");
    // Stopped now: what the first server did is reported.
    let f = srv.state.sessions.fan_out().unwrap();
    assert!(f.stop(&stored, &run));
    let report = delivered(&srv).await;
    assert!(report.contains("stopped by the user"), "{report}");
    assert!(report.contains("first is done"), "{report}");
    assert!(report.contains("third (skipped)"), "{report}");
    nothing_saved(&srv).await;
}

#[tokio::test]
async fn a_run_that_never_gets_further_waits_for_a_person() {
    let mut srv = server(vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", vec![waiting()]),
        go(),
    ])
    .await;
    let (stored, run) = until_the_second(&srv).await;
    for _ in 0..3 {
        srv = next_server(srv, true, vec![("Do second", vec![waiting()])]).await;
        let fake = &srv.fake;
        eventually("the second agent is back", || {
            !fake.requests_for("Do second").is_empty()
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(runs(&srv, &stored)[0]["status"], "running");
    }
    let srv = next_server(
        srv,
        true,
        vec![
            ("Do", vec![text("d2"), text("d3")]),
            ("Write the report", vec![text("At last.")]),
            ("go", vec![text("Here it is.")]),
        ],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = runs(&srv, &stored)[0].clone();
    assert_eq!(r["status"], "paused", "{r}");
    assert!(r["notes"][0].as_str().unwrap().contains("Resume it"), "{r}");
    assert!(srv.fake.requests().is_empty());
    let f = srv.state.sessions.fan_out().unwrap();
    assert!(f.pause(&stored, &run, false));
    assert_eq!(runs(&srv, &stored)[0]["notes"], json!([]));
    assert!(delivered(&srv).await.contains("At last."));
}

#[tokio::test]
async fn a_closed_account_spends_nothing_more() {
    let first = server(vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", vec![waiting()]),
        go(),
    ])
    .await;
    let (stored, _) = until_the_second(&first).await;
    let store = &first.state.store;
    store
        .session_claim(&neo_store::SessionId(stored.clone()), LOGIN)
        .await
        .unwrap();
    store.user_set_disabled(LOGIN, true).await.unwrap();
    let srv = next_server(first, true, vec![]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&srv, &stored)[0]["status"], "paused");
    assert!(srv.fake.requests().is_empty());
}

#[tokio::test]
async fn an_interrupted_session_leaves_nothing_behind() {
    let srv = server(vec![
        ("Do first", vec![text("first is done")]),
        ("Do second", vec![waiting()]),
        go(),
    ])
    .await;
    let (stored, _) = until_the_second(&srv).await;
    assert_eq!(saved(&srv).await, 1);
    srv.subagents().interrupt_parent(&stored);
    nothing_saved(&srv).await;
    assert_eq!(srv.fake.requests_for("go").len(), 2, "no report turn");
}
