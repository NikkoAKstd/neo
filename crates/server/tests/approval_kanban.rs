//! Workers Kanban (sans humain) et politique d'approbation : le mode `off` et le yolo ne s'y
//! appliquent pas, `approvals.cron_mode` décide, le plancher tient toujours.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_core::{ApprovalMode, CronMode};
use neo_store::config::Config;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{KanbanTask, NewKanbanTask, Store};
use neo_testkit::Scripted;
use serde_json::json;
use support::*;

async fn kanban_srv(routes: Vec<(&str, Vec<Scripted>)>, tune: impl FnOnce(&mut Config)) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    ProfileRegistry::new(dir.path())
        .create(
            NewProfile {
                name: "coder".into(),
                description: Some("the coder".into()),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let srv = start_in(dir, routes, tune).await;
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("shell_exec".into(), (true, "ran ok".into()));
    srv.state.kanban.set_retry_delay(Duration::ZERO);
    tokio::spawn(srv.state.kanban.clone().run());
    eventually("the dispatcher is active", || srv.state.kanban.active()).await;
    srv
}

async fn task_until(
    store: &Store,
    id: &str,
    what: &str,
    pred: impl Fn(&KanbanTask) -> bool,
) -> KanbanTask {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let t = store.kanban_get_task(id).await.unwrap();
        if pred(&t) {
            return t;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}: {t:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn shell(cmd: &str) -> Scripted {
    tool_call("t1", "shell_exec", json!({ "command": cmd }))
}

fn shell_execs(srv: &Srv) -> Vec<String> {
    srv.daemon
        .execs()
        .into_iter()
        .filter(|(_, t, _)| t == "shell_exec")
        .map(|(_, _, a)| a["command"].as_str().unwrap_or("").to_owned())
        .collect()
}

async fn new_task(srv: &Srv, title: &str) -> KanbanTask {
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: title.into(),
            assignee: Some("coder".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    srv.state.kanban.nudge();
    t
}

#[tokio::test]
async fn a_worker_follows_cron_mode_deny_even_with_mode_off() {
    let srv = kanban_srv(
        vec![("Work A", vec![shell("rm -rf build"), text("tried")])],
        |c| {
            c.approvals.mode = ApprovalMode::Off;
            c.approvals.cron_mode = CronMode::Deny;
        },
    )
    .await;
    let t = new_task(&srv, "Work A").await;
    let done = task_until(&srv.state.store, &t.id, "done", |t| t.status == "done").await;
    assert_eq!(done.result.as_deref(), Some("tried"));
    assert!(shell_execs(&srv).is_empty());
    let told = srv.fake.requests()[1].to_string();
    assert!(
        told.contains("BLOCKED: this action needs an approval"),
        "{told}"
    );
}

#[tokio::test]
async fn a_worker_in_approve_mode_runs_but_never_crosses_the_floor() {
    let srv = kanban_srv(
        vec![(
            "Work B",
            vec![shell("rm -rf build"), shell("rm -rf /"), text("ok")],
        )],
        |c| c.approvals.cron_mode = CronMode::Approve,
    )
    .await;
    let t = new_task(&srv, "Work B").await;
    task_until(&srv.state.store, &t.id, "done", |t| t.status == "done").await;
    assert_eq!(shell_execs(&srv), ["rm -rf build"]);
    assert!(srv
        .fake
        .requests()
        .last()
        .unwrap()
        .to_string()
        .contains("BLOCKED (hardline)"));
}

#[tokio::test]
async fn a_worker_keeps_its_card_by_default_even_with_mode_off() {
    let srv = kanban_srv(
        vec![("Work C", vec![shell("rm -rf build"), text("ok")])],
        |c| c.approvals.mode = ApprovalMode::Off,
    )
    .await;
    let t = new_task(&srv, "Work C").await;
    let store = srv.state.store.clone();
    let tid = t.id.clone();
    eventually("run waiting_approval", || {
        let d = futures::executor::block_on(store.kanban_detail(&tid)).unwrap();
        d.runs
            .first()
            .is_some_and(|r| r.status == "waiting_approval")
    })
    .await;
    assert!(
        shell_execs(&srv).is_empty(),
        "nothing ran without an answer"
    );
}
