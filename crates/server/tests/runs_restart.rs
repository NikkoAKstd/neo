//! A turn cut short by the server: what is known of its calls, and going on without running one twice.

mod support;

use std::time::Duration;

use neo_server::log::Logger;
use neo_server::runs::Runs;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

type Routes = Vec<(&'static str, Vec<Scripted>)>;

fn runs(srv: &Srv) -> &std::sync::Arc<Runs> {
    srv.state.sessions.runs.get().expect("runs are recorded")
}

/// Another server on the same data, the first one left where it was (a crash) unless `stop`.
async fn next_server(srv: Srv, stop: bool, routes: Routes) -> Srv {
    if stop {
        srv.state.shutdown.cancel();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let srv = start_in(srv._dir, routes, |_| {}).await;
    // What `neo-server` does when it starts.
    runs(&srv).recover().await;
    srv
}

/// How many times the tool daemon was asked to run `tool`.
fn executed(srv: &Srv, tool: &str) -> usize {
    srv.daemon
        .runner
        .execs
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, t, _)| t == tool)
        .count()
}

fn hang(srv: &Srv, tool: &str) {
    srv.daemon
        .runner
        .hang
        .lock()
        .unwrap()
        .insert(tool.to_owned());
}

/// Submits `go`; `(client, runtime id, stored id)`.
async fn go(srv: &Srv) -> (Client, String, String) {
    let mut c = connect(srv).await;
    let (rt, stored) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    (c, rt, stored)
}

async fn allow(c: &mut Client, rt: &str) {
    let card = read_until(c, is_card).await.pop().unwrap();
    send(
        c,
        3,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
}

async fn list(c: &mut Client, session: &str) -> Vec<Value> {
    let r = call(c, 50, "run.list", json!({"session_id": session})).await;
    r["result"]["runs"].as_array().unwrap().clone()
}

fn statuses(run: &Value) -> Vec<(String, String)> {
    run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["tool"].as_str().unwrap().to_owned(),
                s["status"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.to_owned(), b.to_owned())
}

/// The `tool` messages of the last request the model got for `go`.
fn tool_messages(srv: &Srv) -> Vec<String> {
    srv.fake.requests_for("go").last().expect("a request")["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn write_call(id: &str, path: &str) -> Scripted {
    tool_call(id, "write_file", write(path))
}

/// Resumes `run` and reads the turn to its end, approving every card. Returns the number of cards.
async fn resume(c: &mut Client, session: &str, run: &str) -> usize {
    send(
        c,
        60,
        "run.resume",
        json!({"session_id": session, "run_id": run}),
    )
    .await;
    let mut cards = 0;
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(60)) {
            assert_eq!(f["result"]["status"], "streaming", "{f}");
        } else if is_card(&f) {
            cards += 1;
            let rt = f["params"]["session_id"].clone();
            send(
                c,
                61 + cards as i64,
                "approval.respond",
                json!({"session_id": rt, "choice": "once", "request_id": f["params"]["request_id"]}),
            )
            .await;
        } else if is_idle(&f) {
            return cards;
        }
    }
}

/// Cuts the server while `write_file` is running. Returns the next server, a client, the session.
async fn crash_during_write(routes: Routes) -> (Srv, Client, String) {
    let first = start(vec![("go", vec![write_call("w1", "out.txt")])]).await;
    hang(&first, "write_file");
    let (mut c, rt, stored) = go(&first).await;
    allow(&mut c, &rt).await;
    eventually("the write starts", || executed(&first, "write_file") == 1).await;
    drop(c);
    let srv = next_server(first, false, routes).await;
    let c = connect(&srv).await;
    (srv, c, stored)
}

#[tokio::test]
async fn a_call_cut_while_running_is_unknown_and_blocks_the_resume() {
    let (srv, mut c, stored) =
        crash_during_write(vec![("go", vec![write_call("w2", "out.txt"), text("ok")])]).await;

    let run = list(&mut c, &stored).await.remove(0);
    assert_eq!(run["status"], "needs_reconciliation", "{run}");
    assert_eq!(statuses(&run), [pair("write_file", "unknown_outcome")]);
    let id = run["run_id"].as_str().unwrap().to_owned();

    let r = call(
        &mut c,
        51,
        "run.resume",
        json!({"session_id": stored, "run_id": id}),
    )
    .await;
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("reconcile"),
        "{r}"
    );
    // Saying nothing is not saying it did not happen.
    let r = call(
        &mut c,
        52,
        "run.reconcile",
        json!({"session_id": stored, "run_id": id, "step": 1}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");

    let r = call(
        &mut c,
        53,
        "run.reconcile",
        json!({"session_id": stored, "run_id": id, "step": 1, "happened": true, "note": "out.txt is there"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "interrupted", "{r}");

    // A client that opens the conversation is told of it.
    let r = call(&mut c, 59, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["interrupted_run"]["run_id"], id.as_str(), "{r}");

    // The model asks for the very same write again: no card, not run.
    assert_eq!(resume(&mut c, &stored, &id).await, 0);
    assert_eq!(executed(&srv, "write_file"), 0);
    let results = tool_messages(&srv);
    assert!(results[0].contains("outcome unknown"), "{results:?}");
    assert!(results[1].contains("already happened"), "{results:?}");
    let asked = user_messages(srv.fake.requests_for("go").last().unwrap());
    let prompt = asked.last().unwrap();
    assert!(prompt.contains("DID happen"), "{prompt}");
    assert!(prompt.contains("out.txt is there"), "{prompt}");

    let all = list(&mut c, &stored).await;
    assert_eq!(all[0]["status"], "completed");
    assert_eq!(all[0]["resumed_from"], id.as_str());
    assert_eq!(statuses(&all[0]), [pair("write_file", "not_run")]);
    assert_eq!(all[1]["status"], "resumed");
    // Once only.
    let r = call(
        &mut c,
        54,
        "run.resume",
        json!({"session_id": stored, "run_id": id}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
}

#[tokio::test]
async fn a_call_reported_not_done_is_asked_for_again_with_its_card() {
    let (srv, mut c, stored) =
        crash_during_write(vec![("go", vec![write_call("w2", "out.txt"), text("ok")])]).await;
    let id = list(&mut c, &stored).await[0]["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        &mut c,
        53,
        "run.reconcile",
        json!({"session_id": stored, "run_id": id, "step": 1, "happened": false}),
    )
    .await;
    // The approval given before the stop is not carried over.
    assert_eq!(resume(&mut c, &stored, &id).await, 1);
    assert_eq!(executed(&srv, "write_file"), 1);
}

#[tokio::test]
async fn a_completed_call_is_not_replayed_by_accident() {
    let first = start(vec![(
        "go",
        vec![write_call("w1", "a.txt"), write_call("w2", "b.txt")],
    )])
    .await;
    let (mut c, rt, stored) = go(&first).await;
    allow(&mut c, &rt).await;
    let second = read_until(&mut c, is_card).await.pop().unwrap();
    assert_eq!(executed(&first, "write_file"), 1);
    // The server dies while the second card waits: that call was never started.
    let _ = second;
    drop(c);

    let srv = next_server(
        first,
        false,
        vec![(
            "go",
            vec![
                write_call("x1", "a.txt"),
                write_call("x2", "b.txt"),
                text("done"),
            ],
        )],
    )
    .await;
    let mut c = connect(&srv).await;
    let run = list(&mut c, &stored).await.remove(0);
    assert_eq!(run["status"], "interrupted", "{run}");
    assert_eq!(
        statuses(&run),
        [
            pair("write_file", "succeeded"),
            pair("write_file", "not_run")
        ]
    );
    let id = run["run_id"].as_str().unwrap().to_owned();
    // One card: for `b.txt`. `a.txt` was done: refused before asking.
    assert_eq!(resume(&mut c, &stored, &id).await, 1);
    let execs = srv.daemon.runner.execs.lock().unwrap().clone();
    let paths: Vec<&str> = execs.iter().filter_map(|e| e.2["path"].as_str()).collect();
    assert_eq!(paths, ["b.txt"], "{execs:?}");
    let results = tool_messages(&srv);
    assert!(results[2].contains("already succeeded"), "{results:?}");
}

#[tokio::test]
async fn a_read_cut_short_can_be_resumed_at_once() {
    let first = start(vec![(
        "go",
        vec![tool_call("r1", "read_file", json!({"path": "a.txt"}))],
    )])
    .await;
    hang(&first, "read_file");
    let (c, _, stored) = go(&first).await;
    eventually("the read starts", || executed(&first, "read_file") == 1).await;
    drop(c);
    let srv = next_server(
        first,
        false,
        vec![(
            "go",
            vec![
                tool_call("r2", "read_file", json!({"path": "a.txt"})),
                text("done"),
            ],
        )],
    )
    .await;
    let mut c = connect(&srv).await;
    let run = list(&mut c, &stored).await.remove(0);
    assert_eq!(run["status"], "interrupted");
    assert_eq!(statuses(&run), [pair("read_file", "interrupted")]);
    let id = run["run_id"].as_str().unwrap().to_owned();
    assert_eq!(resume(&mut c, &stored, &id).await, 0);
    assert_eq!(executed(&srv, "read_file"), 1);
}

#[tokio::test]
async fn a_clean_stop_leaves_the_turn_to_be_resumed() {
    let first = start(vec![("go", vec![write_call("w1", "out.txt")])]).await;
    let (mut c, _, stored) = go(&first).await;
    read_until(&mut c, is_card).await;
    drop(c);
    let srv = next_server(first, true, vec![("go", vec![text("done")])]).await;
    let mut c = connect(&srv).await;
    let run = list(&mut c, &stored).await.remove(0);
    assert_eq!(run["status"], "interrupted", "{run}");
    assert_eq!(statuses(&run), [pair("write_file", "not_run")]);
    let id = run["run_id"].as_str().unwrap().to_owned();
    assert_eq!(resume(&mut c, &stored, &id).await, 0);
    assert_eq!(list(&mut c, &stored).await[0]["status"], "completed");
}

#[tokio::test]
async fn a_turn_the_person_stops_is_cancelled_not_resumable() {
    let srv = start(vec![("go", vec![write_call("w1", "out.txt")])]).await;
    hang(&srv, "write_file");
    let (mut c, rt, stored) = go(&srv).await;
    allow(&mut c, &rt).await;
    eventually("the write starts", || executed(&srv, "write_file") == 1).await;
    send(&mut c, 9, "session.interrupt", json!({"session_id": rt})).await;
    read_until(&mut c, is_idle).await;
    let run = list(&mut c, &stored).await.remove(0);
    assert_eq!(run["status"], "cancelled", "{run}");
    // Cut while it ran: what it did is not known, and can still be written down.
    assert_eq!(statuses(&run), [pair("write_file", "unknown_outcome")]);
    let id = run["run_id"].as_str().unwrap().to_owned();
    let r = call(
        &mut c,
        51,
        "run.resume",
        json!({"session_id": stored, "run_id": id}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
    let r = call(
        &mut c,
        52,
        "run.reconcile",
        json!({"session_id": stored, "run_id": id, "step": 1, "happened": false}),
    )
    .await;
    assert_eq!(r["result"]["status"], "cancelled", "{r}");
}

#[tokio::test]
async fn an_abandoned_or_overtaken_run_is_not_resumed() {
    let (srv, mut c, stored) =
        crash_during_write(vec![("go", vec![text("moving on"), text("unused")])]).await;
    let id = list(&mut c, &stored).await[0]["run_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Another session cannot see or touch it.
    let (other, _) = create(&mut c).await;
    let r = call(
        &mut c,
        55,
        "run.abandon",
        json!({"session_id": other, "run_id": id}),
    )
    .await;
    assert_eq!(r["error"]["message"], "no such run", "{r}");

    // The conversation goes on: the run is superseded.
    let r = call(&mut c, 56, "session.resume", json!({"session_id": stored})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    send(
        &mut c,
        57,
        "prompt.submit",
        json!({"session_id": rt, "text": "never mind"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    assert_eq!(executed(&srv, "write_file"), 0);
    // The model was told what is not known.
    assert!(tool_messages(&srv)[0].contains("outcome unknown"));
    let all = list(&mut c, &stored).await;
    assert_eq!(all[1]["status"], "superseded", "{all:?}");
    let r = call(
        &mut c,
        58,
        "run.resume",
        json!({"session_id": stored, "run_id": id}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
}

/// The server stopped between the claim of a resume and its turn: the run is not lost.
#[tokio::test]
async fn a_resume_that_never_started_can_be_asked_again() {
    use neo_store::RunStatus;
    let first = start(vec![(
        "go",
        vec![tool_call("r1", "read_file", json!({"path": "a.txt"}))],
    )])
    .await;
    hang(&first, "read_file");
    let (c, _rt, stored) = go(&first).await;
    eventually("the read starts", || executed(&first, "read_file") == 1).await;
    drop(c);
    let srv = next_server(first, false, vec![]).await;
    let mut c = connect(&srv).await;
    let run = list(&mut c, &stored).await[0]["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let store = srv.state.store.clone();
    assert!(store
        .run_set_status(&run, RunStatus::Interrupted, RunStatus::Resumed, None)
        .await
        .unwrap());
    drop(c);

    let srv = next_server(srv, false, vec![("go", vec![text("done")])]).await;
    let mut c = connect(&srv).await;
    assert_eq!(list(&mut c, &stored).await[0]["status"], "interrupted");
    resume(&mut c, &stored, &run).await;
    // Gone on with this time: another start does not reopen it.
    let srv = next_server(srv, false, vec![]).await;
    let (record, _) = srv.state.store.run_get(&run).await.unwrap().unwrap();
    assert_eq!(record.status, RunStatus::Resumed);
}

#[tokio::test]
async fn recovering_twice_writes_nothing_twice() {
    let (srv, mut c, stored) = crash_during_write(vec![("go", vec![text("unused")])]).await;
    let before = call(&mut c, 56, "session.resume", json!({"session_id": stored})).await;
    Runs::new(srv.state.store.clone(), Logger::with_sink(|_| {}))
        .recover()
        .await;
    let after = call(&mut c, 57, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(before["result"]["messages"], after["result"]["messages"]);
}

/// A terminal or an editor writes its own runs: the server leaves them alone while that process
/// lives, and closes them once it is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_turn_of_another_process_is_only_recovered_once_it_is_gone() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c).await;
    let store = srv.state.store.clone();
    let folder = tempfile::tempdir().unwrap();

    let terminal = Runs::new(store.clone(), Logger::stderr());
    terminal.own(folder.path());
    let context = neo_server::runs::RunContext::default();
    terminal.begin(&stored, 1, true, &context).await.unwrap();

    let server = Runs::new(store, Logger::stderr());
    server.in_folder(folder.path());
    let status = |runs: std::sync::Arc<Runs>, stored: String| async move {
        runs.list(&stored, 1).await.unwrap()[0].0.status.as_str()
    };
    server.recover().await;
    server.recover_gone(Some(&stored)).await;
    assert_eq!(status(server.clone(), stored.clone()).await, "running");

    // A folder that does not have the lock (another machine on the same database) says nothing.
    let elsewhere = tempfile::tempdir().unwrap();
    let other = Runs::new(srv.state.store.clone(), Logger::stderr());
    other.in_folder(elsewhere.path());
    other.recover().await;
    assert_eq!(status(other, stored.clone()).await, "running");

    // The process is gone with its turn open: its lock is free.
    drop(terminal);
    server.recover_gone(Some(&stored)).await;
    assert_eq!(status(server.clone(), stored.clone()).await, "interrupted");
}
