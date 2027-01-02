//! Kanban : la boucle qui lance les workers (tâche `ready` assignée -> tour d'agent en arrière-plan
//! dans une session du profil assigné -> `done` / échec / `blocked`), reprise, reclaim, concurrence.

mod support;

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::Config;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{KanbanTask, NewKanbanTask, SessionId, Store};
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const K: &str = "/api/plugins/kanban";

fn profiles(dir: &std::path::Path) {
    let reg = ProfileRegistry::new(dir);
    for name in ["coder", "writer"] {
        reg.create(
            NewProfile {
                name: name.into(),
                description: Some(format!("the {name}")),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    }
}

async fn kanban_srv(routes: Vec<(&str, Vec<Scripted>)>, tune: impl FnOnce(&mut Config)) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    profiles(dir.path());
    let srv = start_in(dir, routes, tune).await;
    srv.state.kanban.set_retry_delay(Duration::ZERO);
    tokio::spawn(srv.state.kanban.clone().run());
    eventually("the dispatcher is active", || srv.state.kanban.active()).await;
    srv
}

async fn rest(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(format!("{K}{uri}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn new(title: &str, assignee: &str) -> NewKanbanTask {
    NewKanbanTask {
        board: "default".into(),
        title: title.into(),
        assignee: Some(assignee.into()),
        ..Default::default()
    }
}

/// The task once `pred` holds (at most 10 s).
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

async fn kinds(store: &Store, id: &str) -> Vec<String> {
    store
        .kanban_detail(id)
        .await
        .unwrap()
        .events
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

/// The pending approval card of the worker session `stored`, read through `session.resume`.
async fn pending_card(c: &mut Client, stored: &str) -> (String, Value) {
    let r = call(c, 50, "session.resume", json!({"session_id": stored})).await;
    (
        r["result"]["session_id"].as_str().unwrap().to_owned(),
        r["result"]["pending_approval"].clone(),
    )
}

#[tokio::test]
async fn a_ready_assigned_task_is_worked_in_a_session_of_its_profile_and_done() {
    let srv = kanban_srv(
        vec![("Write the report", vec![text("The report is written.")])],
        |_| {},
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            body: Some("Cover the Q3 numbers.".into()),
            workspace_path: Some("/work/dir".into()),
            // Held until the comment is there: the dispatcher's own tick could claim it before.
            hold: true,
            ..new("Write the report", "coder")
        })
        .await
        .unwrap();
    srv.state
        .store
        .kanban_add_comment(&t.id, "alice", "use bullet points")
        .await
        .unwrap();
    srv.state
        .store
        .kanban_set_status(&t.id, "ready", Default::default())
        .await
        .unwrap();
    srv.state.kanban.nudge();

    let done = task_until(&srv.state.store, &t.id, "done", |t| t.status == "done").await;
    assert_eq!(done.result.as_deref(), Some("The report is written."));
    assert_eq!(
        done.latest_summary.as_deref(),
        Some("The report is written.")
    );
    assert!(done.worker_session.is_none() && done.completed_at.is_some());

    let detail = srv.state.store.kanban_detail(&t.id).await.unwrap();
    assert_eq!(detail.runs.len(), 1);
    let run = &detail.runs[0];
    assert_eq!(
        (
            run.status.as_str(),
            run.outcome.as_deref(),
            run.profile.as_deref()
        ),
        ("ended", Some("completed"), Some("coder"))
    );
    let k = kinds(&srv.state.store, &t.id).await;
    for want in ["claimed", "spawned", "completed"] {
        assert!(k.contains(&want.to_owned()), "{k:?}");
    }

    // The worker's session: the assigned profile, source kanban, cwd = the task's workspace.
    let stored = run.session_id.clone().unwrap();
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.clone()))
        .await
        .unwrap();
    assert_eq!(rec.profile, "coder");
    assert_eq!(rec.cwd.as_deref(), Some("/work/dir"));
    assert!(rec.title.as_deref().unwrap().starts_with("kanban"));
    let mut c = connect(&srv).await;
    let list = call(&mut c, 3, "session.list", json!({})).await;
    let row = list["result"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == stored.as_str())
        .unwrap()
        .clone();
    assert_eq!(row["source"], "kanban");

    // The prompt carries the title, body and comments.
    let req = &srv.fake.requests_for("Write the report")[0];
    let first = user_messages(req)[0].clone();
    for want in [
        t.id.as_str(),
        "Cover the Q3 numbers.",
        "use bullet points",
        "comment from `alice`",
    ] {
        assert!(first.contains(want), "{want} in {first}");
    }
    assert_eq!(srv.state.sessions.limiter.available(), 2);
    assert_eq!(srv.state.kanban.running_workers(), 0);

    // The worker log is the transcript of its session.
    let (st, log) = rest(&srv, "GET", &format!("/tasks/{}/log", t.id), None).await;
    assert_eq!(st, StatusCode::OK, "{log}");
    assert_eq!(log["exists"], true);
    let content = log["content"].as_str().unwrap();
    assert!(
        content.contains("=== run ") && content.contains("coder"),
        "{content}"
    );
    assert!(
        content.contains("[user]") && content.contains("Cover the Q3 numbers."),
        "{content}"
    );
    assert!(
        content.contains("[assistant]\nThe report is written."),
        "{content}"
    );
    assert_eq!(
        (log["truncated"].as_bool(), log["size_bytes"].as_u64()),
        (Some(false), Some(content.len() as u64))
    );
    let (_, short) = rest(&srv, "GET", &format!("/tasks/{}/log?tail=20", t.id), None).await;
    assert_eq!(short["truncated"], true);
    assert_eq!(short["content"].as_str().unwrap().len(), 20);
    assert_eq!(short["size_bytes"], log["size_bytes"]);
    assert!(content.ends_with(short["content"].as_str().unwrap()));
    let (st, _) = rest(&srv, "GET", &format!("/tasks/{}/log?tail=0", t.id), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // a task that never ran has no log
    let idle = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            triage: true,
            ..new("Idle", "coder")
        })
        .await
        .unwrap();
    let (_, none) = rest(&srv, "GET", &format!("/tasks/{}/log", idle.id), None).await;
    assert_eq!(
        (
            none["exists"].as_bool(),
            none["size_bytes"].as_u64(),
            none["content"].as_str()
        ),
        (Some(false), Some(0), Some(""))
    );
}

#[tokio::test]
async fn a_child_runs_when_its_parent_is_done_and_reads_its_result() {
    let srv = kanban_srv(
        vec![
            // The child's prompt quotes its parent: its route goes first (the first match wins).
            ("Summarize data", vec![text("summary done")]),
            ("Gather data", vec![text("42 rows found")]),
        ],
        |_| {},
    )
    .await;
    let p = srv
        .state
        .store
        .kanban_create_task(new("Gather data", "coder"))
        .await
        .unwrap();
    let mut child = new("Summarize data", "writer");
    child.parents = vec![p.id.clone()];
    let c = srv.state.store.kanban_create_task(child).await.unwrap();
    assert_eq!(c.status, "todo");
    srv.state.kanban.nudge();
    task_until(&srv.state.store, &c.id, "child done", |t| {
        t.status == "done"
    })
    .await;
    let first = user_messages(&srv.fake.requests_for("Summarize data")[0])[0].clone();
    assert!(
        first.contains("## Parent task results") && first.contains("42 rows found"),
        "{first}"
    );
    assert_eq!(
        srv.state.store.kanban_detail(&c.id).await.unwrap().runs[0]
            .profile
            .as_deref(),
        Some("writer")
    );
}

/// A worker runs on `routing.kanban`; when the provider refuses that model's key (403) the run is
/// retried on the model the assigned profile chats with, and the task completes.
#[tokio::test]
async fn a_403_on_the_routed_model_is_retried_on_the_profile_model() {
    let srv = kanban_srv(
        vec![(
            "Forbidden job",
            vec![
                Scripted::Error {
                    status: 403,
                    body: "{\"error\":{\"message\":\"no access\"}}".into(),
                },
                Scripted::Text(vec!["all done".into()]),
            ],
        )],
        |c| {
            c.models.insert(
                "routed".into(),
                neo_store::config::ModelEntry {
                    provider: "default".into(),
                    model: "routed-id".into(),
                    ..Default::default()
                },
            );
            c.routing.kanban = Some("routed".into());
        },
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("Forbidden job", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let done = task_until(&srv.state.store, &t.id, "done", |t| t.status == "done").await;
    assert_eq!(done.consecutive_failures, 0);
    let d = srv.state.store.kanban_detail(&t.id).await.unwrap();
    assert_eq!(d.runs.len(), 1, "one run, two attempts: {:?}", d.runs);
    let sid = d.runs[0].session_id.clone().unwrap();
    let rec = srv.state.store.get_session(&SessionId(sid)).await.unwrap();
    assert_ne!(rec.model, "routed", "the retry runs on the profile's model");
}

#[tokio::test]
async fn failures_are_retried_then_the_task_is_blocked() {
    let srv = kanban_srv(
        vec![(
            "Flaky job",
            (0..12).map(|_| Scripted::Status(500)).collect(),
        )],
        |_| {},
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("Flaky job", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let blocked = task_until(&srv.state.store, &t.id, "blocked", |t| {
        t.status == "blocked"
    })
    .await;
    assert_eq!(
        blocked.consecutive_failures, 2,
        "kanban.max_failures defaults to 2"
    );
    assert!(blocked.last_failure_error.is_some());
    assert!(blocked
        .block_reason
        .as_deref()
        .unwrap()
        .contains("gave up after 2 failures"));
    let d = srv.state.store.kanban_detail(&t.id).await.unwrap();
    assert_eq!(d.runs.len(), 2);
    assert!(
        d.runs
            .iter()
            .all(|r| r.outcome.as_deref() == Some("failed") && r.error.is_some()),
        "{:?}",
        d.runs
    );
    let k = kinds(&srv.state.store, &t.id).await;
    assert!(
        k.contains(&"failed".to_owned()) && k.contains(&"gave_up".to_owned()),
        "{k:?}"
    );
    // blocked tasks are left alone
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        srv.state
            .store
            .kanban_detail(&t.id)
            .await
            .unwrap()
            .runs
            .len(),
        2
    );
}

#[tokio::test]
async fn max_failures_is_configurable() {
    let srv = kanban_srv(
        vec![("One shot", (0..4).map(|_| Scripted::Status(500)).collect())],
        |c| c.kanban.max_failures = 1,
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("One shot", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let b = task_until(&srv.state.store, &t.id, "blocked", |t| {
        t.status == "blocked"
    })
    .await;
    assert_eq!(b.consecutive_failures, 1);
    assert_eq!(
        srv.state
            .store
            .kanban_detail(&t.id)
            .await
            .unwrap()
            .runs
            .len(),
        1
    );
}

#[tokio::test]
async fn an_unknown_assignee_fails_the_task_without_a_session() {
    let srv = kanban_srv(vec![], |c| c.kanban.max_failures = 1).await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("Orphan", "nobody"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let b = task_until(&srv.state.store, &t.id, "blocked", |t| {
        t.status == "blocked"
    })
    .await;
    assert!(
        b.last_failure_error.as_deref().unwrap().contains("profile"),
        "{b:?}"
    );
}

#[tokio::test]
async fn a_worker_approval_parks_like_a_cron_run_and_the_answer_lets_it_finish() {
    let srv = kanban_srv(
        vec![(
            "Write a file",
            vec![
                tool_call("w", "write_file", write("out.txt")),
                text("file written"),
            ],
        )],
        |_| {},
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("Write a file", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    // Parked on the card: the run says so and holds no turn slot.
    let parked = task_until(&srv.state.store, &t.id, "worker session", |t| {
        t.worker_session.is_some()
    })
    .await;
    let stored = parked.worker_session.unwrap();
    let store = srv.state.store.clone();
    let tid = t.id.clone();
    eventually("run waiting_approval", || {
        let d = futures::executor::block_on(store.kanban_detail(&tid)).unwrap();
        d.runs
            .first()
            .is_some_and(|r| r.status == "waiting_approval")
    })
    .await;
    assert_eq!(srv.state.sessions.limiter.available(), 2);
    assert!(srv.daemon.execs().is_empty());

    let mut c = connect(&srv).await;
    let (runtime, card) = pending_card(&mut c, &stored).await;
    assert_eq!(card["pattern_key"], "write_file:out.txt", "{card}");
    assert_eq!(card["timeout_s"], 1800);
    let r = call(
        &mut c,
        51,
        "approval.respond",
        json!({"session_id": runtime, "choice": "once", "request_id": card["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1);
    let done = task_until(&srv.state.store, &t.id, "done", |t| t.status == "done").await;
    assert_eq!(done.result.as_deref(), Some("file written"));
    assert_eq!(srv.daemon.execs().len(), 1);
    assert_eq!(
        srv.state.store.kanban_detail(&t.id).await.unwrap().runs[0].status,
        "ended"
    );
}

#[tokio::test]
async fn an_unanswered_approval_blocks_the_task_for_a_human_without_counting_a_failure() {
    let srv = kanban_srv(
        vec![(
            "Needs a yes",
            vec![
                tool_call("w", "write_file", write("x.txt")),
                text("could not write"),
            ],
        )],
        |_| {},
    )
    .await;
    srv.state
        .kanban
        .set_approval_timeout(Duration::from_millis(300));
    let t = srv
        .state
        .store
        .kanban_create_task(new("Needs a yes", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let b = task_until(&srv.state.store, &t.id, "blocked", |t| {
        t.status == "blocked"
    })
    .await;
    assert!(
        b.block_reason
            .as_deref()
            .unwrap()
            .contains("approval expired"),
        "{b:?}"
    );
    assert_eq!(b.consecutive_failures, 0);
    assert!(srv.daemon.execs().is_empty());
}

#[tokio::test]
async fn reclaim_interrupts_the_running_worker_and_it_writes_nothing_afterwards() {
    let srv = kanban_srv(
        vec![(
            "Long job",
            vec![tool_call("w", "write_file", write("l.txt")), text("never")],
        )],
        |_| {},
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("Long job", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let parked = task_until(&srv.state.store, &t.id, "worker session", |t| {
        t.worker_session.is_some()
    })
    .await;
    let stored = parked.worker_session.unwrap();
    eventually("a turn runs", || {
        srv.state
            .sessions
            .registry
            .running_by_stored(&stored)
            .is_some()
    })
    .await;

    // Unassign first so the reclaimed task is not started again, then reclaim.
    let (st, _) = rest(
        &srv,
        "POST",
        &format!("/tasks/{}/reassign", t.id),
        Some(json!({"profile": "", "reclaim_first": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    eventually("the turn was interrupted", || {
        srv.state
            .sessions
            .registry
            .running_by_stored(&stored)
            .is_none()
    })
    .await;
    eventually("the worker is gone", || {
        srv.state.kanban.running_workers() == 0
    })
    .await;
    let after = srv.state.store.kanban_get_task(&t.id).await.unwrap();
    assert_eq!(
        (after.status.as_str(), after.consecutive_failures),
        ("ready", 0)
    );
    assert!(after.assignee.is_none());
    let run = &srv.state.store.kanban_detail(&t.id).await.unwrap().runs[0];
    assert_eq!(run.outcome.as_deref(), Some("reclaimed"));
    assert!(srv.daemon.execs().is_empty());
    assert_eq!(srv.state.sessions.limiter.available(), 2);
}

#[tokio::test]
async fn a_status_change_of_a_running_task_stops_its_worker() {
    let srv = kanban_srv(
        vec![(
            "Stuck job",
            vec![tool_call("w", "write_file", write("s.txt")), text("never")],
        )],
        |_| {},
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("Stuck job", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let parked = task_until(&srv.state.store, &t.id, "worker session", |t| {
        t.worker_session.is_some()
    })
    .await;
    let stored = parked.worker_session.unwrap();
    eventually("a turn runs", || {
        srv.state
            .sessions
            .registry
            .running_by_stored(&stored)
            .is_some()
    })
    .await;
    let (st, r) = rest(
        &srv,
        "PATCH",
        &format!("/tasks/{}", t.id),
        Some(json!({"status": "blocked", "block_reason": "stop it"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    eventually("the turn was interrupted", || {
        srv.state
            .sessions
            .registry
            .running_by_stored(&stored)
            .is_none()
    })
    .await;
    eventually("the worker is gone", || {
        srv.state.kanban.running_workers() == 0
    })
    .await;
    let after = srv.state.store.kanban_get_task(&t.id).await.unwrap();
    assert_eq!(
        (after.status.as_str(), after.block_reason.as_deref()),
        ("blocked", Some("stop it"))
    );
    let run = &srv.state.store.kanban_detail(&t.id).await.unwrap().runs[0];
    assert_eq!(run.outcome.as_deref(), Some("blocked"));
}

#[tokio::test]
async fn a_worker_over_its_runtime_is_stopped_and_counted_as_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    profiles(dir.path());
    let fake = FakeLlm::start_with_delay(
        vec![Scripted::Text(
            (0..40).map(|i| format!("chunk {i} ")).collect(),
        )],
        Duration::from_millis(100),
    );
    let srv = start_in_with(dir, fake, |c| c.kanban.max_failures = 1).await;
    tokio::spawn(srv.state.kanban.clone().run());
    eventually("active", || srv.state.kanban.active()).await;
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            max_runtime_seconds: Some(1),
            ..new("Slow job", "coder")
        })
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let b = task_until(&srv.state.store, &t.id, "blocked", |t| {
        t.status == "blocked"
    })
    .await;
    assert!(
        b.last_failure_error
            .as_deref()
            .unwrap()
            .contains("maximum runtime of 1 s"),
        "{b:?}"
    );
    let run = &srv.state.store.kanban_detail(&t.id).await.unwrap().runs[0];
    assert_eq!(run.outcome.as_deref(), Some("timed_out"));
    eventually("the worker is gone", || {
        srv.state.kanban.running_workers() == 0
    })
    .await;
    assert_eq!(srv.state.sessions.limiter.available(), 2);
}

#[tokio::test]
async fn at_most_max_concurrent_workers_run_at_once() {
    let srv = kanban_srv(
        vec![
            (
                "Job A",
                vec![tool_call("a", "write_file", write("a.txt")), text("a")],
            ),
            (
                "Job B",
                vec![tool_call("b", "write_file", write("b.txt")), text("b")],
            ),
        ],
        |c| c.kanban.max_concurrent = 1,
    )
    .await;
    let a = srv
        .state
        .store
        .kanban_create_task(new("Job A", "coder"))
        .await
        .unwrap();
    let b = srv
        .state
        .store
        .kanban_create_task(new("Job B", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    // One is parked on its card (still a worker), the other waits.
    eventually("one worker", || srv.state.kanban.running_workers() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(srv.state.kanban.running_workers(), 1);
    let sa = srv.state.store.kanban_get_task(&a.id).await.unwrap();
    let sb = srv.state.store.kanban_get_task(&b.id).await.unwrap();
    let mut states = [sa.status, sb.status];
    states.sort();
    assert_eq!(states, ["ready".to_owned(), "running".to_owned()]);
}

#[tokio::test]
async fn running_tasks_left_by_a_dead_process_are_put_back_to_ready_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    profiles(dir.path());
    let id = {
        let store = Store::open(&dir.path().join("neo.db")).unwrap();
        // No assignee: once back to ready nobody starts it again, so the state can be read.
        let t = store
            .kanban_create_task(NewKanbanTask {
                board: "default".into(),
                title: "Interrupted".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        store
            .kanban_set_status(&t.id, "ready", Default::default())
            .await
            .unwrap();
        store
            .kanban_edit_task(
                &t.id,
                neo_store::KanbanTaskEdit {
                    assignee: Some("coder".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        store.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
        store
            .kanban_edit_task(&t.id, Default::default())
            .await
            .unwrap();
        t.id
    };
    // The same data directory, a new process: the recovery runs before anything starts.
    let srv = start_in(
        dir,
        vec![("Interrupted", vec![text("done after restart")])],
        |c| c.kanban.dispatch = true,
    )
    .await;
    tokio::spawn(srv.state.kanban.clone().run());
    let t = task_until(&srv.state.store, &id, "done again", |t| t.status == "done").await;
    assert_eq!(t.consecutive_failures, 0);
    let runs = srv.state.store.kanban_detail(&id).await.unwrap().runs;
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs[0].outcome.as_deref(), Some("interrupted"));
    assert!(runs[0].error.as_deref().unwrap().contains("restart"));
    assert_eq!(runs[1].outcome.as_deref(), Some("completed"));
}

#[tokio::test]
async fn the_dispatcher_is_off_with_the_setting_and_the_app_is_told_when_creating_a_task() {
    let dir = tempfile::tempdir().unwrap();
    profiles(dir.path());
    let srv = start_in(dir, vec![], |c| c.kanban.dispatch = false).await;
    tokio::spawn(srv.state.kanban.clone().run());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!srv.state.kanban.active());
    let (_, r) = rest(
        &srv,
        "POST",
        "/tasks",
        Some(json!({"title": "x", "assignee": "coder"})),
    )
    .await;
    assert!(r["warning"].as_str().unwrap().contains("dispatcher"), "{r}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        srv.state
            .store
            .kanban_get_task(r["task"]["id"].as_str().unwrap())
            .await
            .unwrap()
            .status,
        "ready"
    );
    let (_, d) = rest(&srv, "POST", "/dispatch", Some(json!({}))).await;
    assert_eq!(d["dispatching"], false);
}

#[tokio::test]
async fn with_the_dispatcher_on_there_is_no_warning_and_dispatch_wakes_the_loop() {
    let srv = kanban_srv(vec![("Wake me", vec![text("awake")])], |c| {
        c.kanban.tick_s = 3600
    })
    .await;
    let (_, r) = rest(
        &srv,
        "POST",
        "/tasks",
        Some(json!({"title": "Wake me", "assignee": "coder"})),
    )
    .await;
    assert!(r.get("warning").is_none(), "{r}");
    let id = r["task"]["id"].as_str().unwrap().to_owned();
    // Created through the REST: the loop is woken (a new ready task).
    task_until(&srv.state.store, &id, "done", |t| t.status == "done").await;
    // The end of a worker wakes the loop once more (to look for the next task): let that pass
    // finish, else a task made right now could be taken by it and not by the tick.
    tokio::time::sleep(Duration::from_millis(500)).await;
    // A task made behind its back waits for the tick (an hour) until /dispatch wakes the loop.
    let quiet = srv
        .state
        .store
        .kanban_create_task(new("Wake me", "coder"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        srv.state
            .store
            .kanban_get_task(&quiet.id)
            .await
            .unwrap()
            .status,
        "ready"
    );
    srv.fake.requests(); // the second answer is not scripted: the worker fails, which is fine here
    let (_, d) = rest(&srv, "POST", "/dispatch", Some(json!({}))).await;
    assert_eq!(d["dispatching"], true);
    task_until(&srv.state.store, &quiet.id, "claimed", |t| {
        t.status != "ready"
    })
    .await;
}

#[tokio::test]
async fn an_unassigned_ready_task_goes_to_the_default_assignee() {
    let srv = kanban_srv(vec![("No owner", vec![text("handled")])], |_| {}).await;
    let (st, _) = rest(
        &srv,
        "PUT",
        "/orchestration",
        Some(json!({"default_assignee": "writer"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "No owner".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let done = task_until(&srv.state.store, &t.id, "done", |t| t.status == "done").await;
    assert_eq!(done.assignee.as_deref(), Some("writer"));
}

#[tokio::test]
async fn a_clean_shutdown_puts_the_running_task_back_to_ready_without_a_failure() {
    let srv = kanban_srv(
        vec![(
            "Shutdown job",
            vec![tool_call("w", "write_file", write("z.txt")), text("never")],
        )],
        |_| {},
    )
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(new("Shutdown job", "coder"))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    task_until(&srv.state.store, &t.id, "worker session", |t| {
        t.worker_session.is_some()
    })
    .await;
    srv.state.shutdown.cancel();
    let back = task_until(&srv.state.store, &t.id, "ready again", |t| {
        t.status == "ready"
    })
    .await;
    assert_eq!(back.consecutive_failures, 0);
    let run = &srv.state.store.kanban_detail(&t.id).await.unwrap().runs[0];
    assert_eq!(run.outcome.as_deref(), Some("interrupted"));
    assert!(
        run.error.as_deref().unwrap().contains("shutdown"),
        "{run:?}"
    );
}
