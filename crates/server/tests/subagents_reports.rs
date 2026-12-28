//! The results of `delegate_task` reach the conversation: after a restart too, and without waiting for the slowest.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_server::log::Logger;
use neo_testkit::Scripted;
use serde_json::json;
use support::*;

type Routes = Vec<(&'static str, Vec<Scripted>)>;

/// What `neo-server` does when it starts.
async fn resume(srv: &Srv) {
    srv.subagents()
        .resume_reports(&srv.state.governance, &Logger::with_sink(|_| {}))
        .await;
}

async fn server(routes: Routes) -> Srv {
    let srv = start(routes).await;
    resume(&srv).await;
    srv
}

/// Another server on the same data. `stop`: the first one is stopped as by an update; else it is left where it
/// was, as after a crash.
async fn next_server(srv: Srv, stop: bool, routes: Routes) -> Srv {
    if stop {
        srv.state.shutdown.cancel();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let srv = start_in(srv._dir, routes, |_| {}).await;
    resume(&srv).await;
    srv
}

fn waiting() -> Scripted {
    tool_call("w", "write_file", write("x.txt"))
}

fn delegates(goals: &[&str]) -> (&'static str, Vec<Scripted>) {
    let tasks: Vec<_> = goals.iter().map(|g| json!({"goal": g})).collect();
    (
        "go",
        vec![
            delegate(json!(tasks)),
            text("Dispatched."),
            text("First told."),
            text("Second told."),
        ],
    )
}

fn told(srv: &Srv) -> Vec<String> {
    srv.fake
        .requests_for("go")
        .iter()
        .filter_map(|r| {
            user_messages(r)
                .pop()
                .filter(|m| m.contains("[Subagent results"))
        })
        .collect()
}

#[tokio::test]
async fn a_result_the_server_could_not_deliver_is_delivered_by_the_next_one() {
    for stop in [true, false] {
        let srv = server(vec![
            ("child quick", vec![text("quick found it")]),
            ("child slow", vec![waiting()]),
            delegates(&["child quick", "child slow"]),
        ])
        .await;
        let mut c = connect(&srv).await;
        let (rt, _) = create(&mut c).await;
        let mut rx = srv.subagents().subscribe();
        let frames = submit(&mut c, &rt).await;
        card(&mut c, &frames).await;
        completion(&mut rx).await;
        assert!(told(&srv).is_empty());

        let srv = next_server(srv, stop, vec![("go", vec![text("Told.")])]).await;
        eventually("the conversation is told", || !told(&srv).is_empty()).await;
        let report = told(&srv).remove(0);
        assert!(report.contains("quick found it"), "{report}");
        assert!(report.contains("status: interrupted"), "{report}");
        assert!(report.contains("action=continue"), "{report}");
        eventually("the turn ends", || {
            srv.state.sessions.registry.running_turns().is_empty()
        })
        .await;

        // Told once: the server after that one has nothing to say.
        let srv = next_server(srv, true, vec![("go", vec![text("Again.")])]).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(told(&srv).is_empty());
    }
}

#[tokio::test]
async fn a_slow_subagent_does_not_hold_back_the_others() {
    let srv = server(vec![
        ("child quick", vec![text("quick found it")]),
        ("child slow", vec![waiting(), text("slow found it")]),
        delegates(&["child slow", "child quick"]),
    ])
    .await;
    srv.subagents().set_report_after(Duration::from_millis(300));
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let card = card(&mut c, &frames).await;

    eventually("the quick one is told", || told(&srv).len() == 1).await;
    let first = told(&srv).remove(0);
    assert!(first.contains("quick found it"), "{first}");
    assert!(first.contains("1 other task(s) of this delegation still run"));
    assert!(srv.subagents().awaited(&stored));

    eventually("the session is free", || {
        srv.state.sessions.registry.running_turns().is_empty()
    })
    .await;
    send(
        &mut c,
        70,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    eventually("the slow one is told", || told(&srv).len() == 2).await;
    let last = told(&srv).remove(1);
    assert!(last.contains("slow found it"), "{last}");
    assert!(!last.contains("quick found it"), "told once: {last}");
    assert!(last.contains("came in an earlier message"), "{last}");
    eventually("nothing left", || !srv.subagents().awaited(&stored)).await;
    let owed = || async { srv.state.store.subagent_owed().await.unwrap() };
    for _ in 0..50 {
        if owed().await.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("still owed: {:?}", owed().await);
}

/// Stopped by a person, or deleted: nothing is said of it later.
#[tokio::test]
async fn what_a_person_stopped_or_deleted_is_not_told_after_a_restart() {
    for delete in [false, true] {
        let srv = server(vec![
            ("child slow", vec![waiting()]),
            delegates(&["child slow"]),
        ])
        .await;
        let mut c = connect(&srv).await;
        let (rt, stored) = create(&mut c).await;
        let frames = submit(&mut c, &rt).await;
        card(&mut c, &frames).await;
        if !delete {
            call(&mut c, 60, "session.interrupt", json!({"session_id": rt})).await;
            eventually("child gone", || srv.subagents().list(&stored).is_empty()).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let srv = {
            srv.state.shutdown.cancel();
            tokio::time::sleep(Duration::from_millis(300)).await;
            if delete {
                let id = neo_store::SessionId(stored.clone());
                srv.state.store.delete_session(&id).await.unwrap();
            }
            next_server(srv, false, vec![("go", vec![text("Told.")])]).await
        };
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(told(&srv).is_empty(), "delete={delete}");
        assert!(srv.state.store.subagent_owed().await.unwrap().is_empty());
    }
}
