//! Outils d'agent kanban_* : un worker modifie sa tâche, l'orchestrateur manipule le tableau.

mod support;

use std::time::Duration;

use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{KanbanTask, NewKanbanTask, Store};
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

async fn srv(routes: Vec<(&str, Vec<Scripted>)>) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    for n in ["coder", "boss"] {
        reg.create(
            NewProfile {
                name: n.into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    }
    let s = start_in(dir, routes, |_| {}).await;
    s.state.kanban.set_retry_delay(Duration::ZERO);
    tokio::spawn(s.state.kanban.clone().run());
    eventually("active", || s.state.kanban.active()).await;
    s
}

async fn new(s: &Srv, title: &str) -> KanbanTask {
    s.state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: title.into(),
            assignee: Some("coder".into()),
            ..Default::default()
        })
        .await
        .unwrap()
}

async fn until(store: &Store, id: &str, pred: impl Fn(&KanbanTask) -> bool) -> KanbanTask {
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let t = store.kanban_get_task(id).await.unwrap();
        if pred(&t) {
            return t;
        }
        assert!(tokio::time::Instant::now() < end, "timeout: {t:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_worker_completes_its_own_task_with_a_handoff_and_its_final_answer_does_not_override_it()
{
    let s = srv(vec![(
        "Tool done",
        vec![
            tool_call(
                "c1",
                "kanban_complete",
                json!({"summary": "did it", "metadata": {"files": 2}}),
            ),
            text("this final answer is ignored"),
        ],
    )])
    .await;
    let t = new(&s, "Tool done").await;
    s.state.kanban.nudge();
    let d = until(&s.state.store, &t.id, |t| t.status == "done").await;
    assert_eq!(
        (d.result.as_deref(), d.latest_summary.as_deref()),
        (Some("did it"), Some("did it"))
    );
    eventually("worker gone", || s.state.kanban.running_workers() == 0).await;
    let after = s.state.store.kanban_get_task(&t.id).await.unwrap();
    assert_eq!(after.result.as_deref(), Some("did it"));
    let run = &s.state.store.kanban_detail(&t.id).await.unwrap().runs[0];
    assert_eq!(
        (run.outcome.as_deref(), run.metadata.clone()),
        (Some("completed"), Some(json!({"files": 2})))
    );
    // the worker was offered its tools, not the orchestrator's
    let offered = offered(&s.fake.requests_for("Tool done")[0]);
    for n in [
        "kanban_show",
        "kanban_complete",
        "kanban_block",
        "kanban_comment",
        "kanban_create",
        "kanban_heartbeat",
    ] {
        assert!(offered.contains(&n.to_owned()), "{n} in {offered:?}");
    }
    for n in ["kanban_list", "kanban_unblock"] {
        assert!(!offered.contains(&n.to_owned()), "{n} in {offered:?}");
    }
}

#[tokio::test]
async fn a_worker_blocks_comments_creates_and_links_but_only_on_its_own_card() {
    let s = srv(vec![(
        "Tool busy",
        vec![
            tool_call("c1", "kanban_comment", json!({"body": "progress note"})),
            tool_call(
                "c2",
                "kanban_create",
                json!({"title": "Sub job", "assignee": "coder", "workspace_path": "/etc"}),
            ),
            tool_call("c3", "kanban_heartbeat", json!({"note": "alive"})),
            tool_call(
                "c4",
                "kanban_comment",
                json!({"task_id": "t_other", "body": "x"}),
            ),
            tool_call(
                "c5",
                "kanban_block",
                json!({"reason": "need a decision", "kind": "needs_input"}),
            ),
            text("stopped"),
        ],
    )])
    .await;
    let t = new(&s, "Tool busy").await;
    // another task the worker must not touch
    let other = s
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "Elsewhere".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    s.state.kanban.nudge();
    let b = until(&s.state.store, &t.id, |t| t.status == "blocked").await;
    assert_eq!(b.block_reason.as_deref(), Some("need a decision"));
    let d = s.state.store.kanban_detail(&t.id).await.unwrap();
    assert_eq!(d.comments[0].body, "progress note");
    assert!(d.comments[0].author.starts_with("worker:"));
    assert!(d.events.iter().any(|e| e.kind == "heartbeat"));
    assert_eq!(d.runs[0].outcome.as_deref(), Some("blocked"));
    // the created card is on the board, created by this worker, with no client-chosen workspace
    let all = s
        .state
        .store
        .kanban_list_tasks("default", false, None)
        .await
        .unwrap();
    let sub = all.iter().find(|x| x.title == "Sub job").unwrap();
    assert_eq!(
        sub.created_by.as_deref(),
        Some(format!("worker:{}", t.id).as_str())
    );
    assert!(sub.workspace_path.is_none());
    assert_eq!(
        s.state
            .store
            .kanban_detail(&other.id)
            .await
            .unwrap()
            .comments
            .len(),
        0
    );
    // the refused call was reported to the model as a tool error
    let reqs = s.fake.requests_for("Tool busy");
    let last = serde_json::to_string(&reqs.last().unwrap()["messages"]).unwrap();
    assert!(
        last.contains("task_not_found")
            || last.contains("not found")
            || last.contains("only act on its own"),
        "{last}"
    );
}

#[tokio::test]
async fn a_worker_cannot_use_orchestrator_tools_or_complete_without_a_handoff() {
    let s = srv(vec![(
        "Tool limits",
        vec![
            tool_call("c1", "kanban_complete", json!({})),
            tool_call(
                "c2",
                "kanban_comment",
                json!({"task_id": "t_ffffffff", "body": "x"}),
            ),
            text("gave up"),
        ],
    )])
    .await;
    let t = new(&s, "Tool limits").await;
    s.state.kanban.nudge();
    // the model's own final answer completes the task
    let d = until(&s.state.store, &t.id, |t| t.status == "done").await;
    assert_eq!(d.result.as_deref(), Some("gave up"));
    let msgs =
        serde_json::to_string(&s.fake.requests_for("Tool limits").last().unwrap()["messages"])
            .unwrap();
    assert!(
        msgs.contains("at least one of summary or result is required"),
        "{msgs}"
    );
}

#[tokio::test]
async fn the_orchestrator_profile_manipulates_the_board_by_tools() {
    let s = srv(vec![(
        "go",
        vec![
            tool_call(
                "o1",
                "kanban_create",
                json!({"title": "Plan A", "assignee": "nobody"}),
            ),
            tool_call("o2", "kanban_list", json!({"limit": 5})),
            tool_call(
                "o3",
                "kanban_comment",
                json!({"task_id": "PLACEHOLDER", "body": "from boss"}),
            ),
            text("board handled"),
        ],
    )])
    .await;
    s.state
        .store
        .kanban_update_settings(Some("boss".into()), None, Some(false), None)
        .await
        .unwrap();
    // a task the orchestrator can unblock and link later
    let mut c = connect(&s).await;
    let r = call(
        &mut c,
        1,
        "session.create",
        json!({"profile": "boss", "source": "desktop"}),
    )
    .await;
    let (rt, stored) = (
        r["result"]["session_id"].as_str().unwrap().to_owned(),
        r["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    let rec = s
        .state
        .store
        .get_session(&neo_store::SessionId(stored))
        .await
        .unwrap();
    assert!(
        rec.tools_json.contains("kanban_list") && rec.tools_json.contains("kanban_unblock"),
        "{}",
        rec.tools_json
    );
    assert!(!rec.tools_json.contains("kanban_complete"));
    // a session of another profile has none
    let r = call(
        &mut c,
        2,
        "session.create",
        json!({"profile": "coder", "source": "desktop"}),
    )
    .await;
    let other = s
        .state
        .store
        .get_session(&neo_store::SessionId(
            r["result"]["stored_session_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        ))
        .await
        .unwrap();
    assert!(
        !other.tools_json.contains("kanban_"),
        "{}",
        other.tools_json
    );

    // `PLACEHOLDER` cannot be known in advance: the comment call is refused (unknown task), the rest works
    let frames = submit(&mut c, &rt).await;
    let done = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(done["params"]["payload"]["text"], "board handled");
    let all = s
        .state
        .store
        .kanban_list_tasks("default", false, None)
        .await
        .unwrap();
    let plan = all.iter().find(|t| t.title == "Plan A").unwrap();
    assert_eq!(plan.created_by.as_deref(), Some("orchestrator"));
    let results: Vec<Value> = frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"].clone())
        .collect();
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(results[1].to_string().contains("Plan A"), "{}", results[1]);
}

#[tokio::test]
async fn kanban_tools_are_not_offered_to_sub_agents() {
    assert!(neo_core::forbidden_for_child("kanban_complete"));
    assert!(neo_core::forbidden_for_child("kanban_create"));
}

#[tokio::test]
async fn a_worker_attaches_an_inline_file_and_a_loopback_url_is_refused() {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(b"report body\n");
    let s = srv(vec![(
        "Tool attach",
        vec![
            tool_call(
                "c1",
                "kanban_attach",
                json!({"filename": "dir/report.txt", "content_base64": data, "content_type": "text/plain"}),
            ),
            tool_call("c2", "kanban_attach", json!({"filename": "bad.bin", "content_base64": "***"})),
            tool_call("c3", "kanban_attach_url", json!({"url": "http://127.0.0.1:9/secret"})),
            tool_call("c4", "kanban_complete", json!({"summary": "attached"})),
            text("done"),
        ],
    )])
    .await;
    let t = new(&s, "Tool attach").await;
    s.state.kanban.nudge();
    until(&s.state.store, &t.id, |t| t.status == "done").await;
    let list = s.state.store.kanban_attachments(&t.id).await.unwrap();
    assert_eq!(list.len(), 1, "{list:?}");
    // Only the leaf of the name is kept; the bytes are the ones sent.
    assert_eq!(list[0].filename, "report.txt");
    assert_eq!(list[0].size, 12);
    assert_eq!(list[0].content_type.as_deref(), Some("text/plain"));
    let reqs = s.fake.requests_for("Tool attach");
    let last = serde_json::to_string(&reqs.last().unwrap()["messages"]).unwrap();
    assert!(last.contains("not valid base64"), "{last}");
    assert!(last.contains("could not be downloaded"), "{last}");
}

#[tokio::test]
async fn request_changes_leaves_the_requested_changes_on_the_task() {
    let s = srv(vec![(
        "Tool review",
        vec![
            tool_call("c1", "kanban_request_changes", json!({})),
            tool_call(
                "c2",
                "kanban_request_changes",
                json!({"reason": "rename the function"}),
            ),
            text("done"),
        ],
    )])
    .await;
    let t = new(&s, "Tool review").await;
    s.state.kanban.nudge();
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let d = s.state.store.kanban_detail(&t.id).await.unwrap();
        // The comment is written first, then the run ends: wait for both.
        if d.comments
            .iter()
            .any(|c| c.body.contains("rename the function"))
            && (d.runs[0].outcome.is_some() || d.task.status != "running")
        {
            break;
        }
        assert!(tokio::time::Instant::now() < end, "no comment: {d:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The first call had no reason: refused with a message that says what to give.
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while s.fake.requests_for("Tool review").len() < 2 {
        assert!(
            tokio::time::Instant::now() < end,
            "the second model request never came"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let reqs = s.fake.requests_for("Tool review");
    let second = serde_json::to_string(&reqs[1]["messages"]).unwrap();
    assert!(second.contains("reason"), "{second}");
}
