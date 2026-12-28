//! Table `subagent_tasks` : état durable, isolation par parent, reprise.

use neo_store::{Store, SubagentTaskRow, MAX_SUBAGENT_TASKS};

fn row(id: &str, parent: &str) -> SubagentTaskRow {
    SubagentTaskRow {
        id: id.into(),
        parent: parent.into(),
        delegation_id: "d1".into(),
        task_index: 0,
        goal: "g".into(),
        status: "running".into(),
        started_at: 0,
        ended_at: None,
        summary: String::new(),
        schema: Some("{\"type\":\"string\"}".into()),
        structured: None,
        structured_error: None,
        tool_count: 0,
    }
}

#[tokio::test]
async fn a_task_lives_from_running_to_its_result_and_belongs_to_its_parent() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    s.subagent_task_start(row("a", "p1")).await.unwrap();
    let r = s.subagent_task_get("p1", "a").await.unwrap().unwrap();
    assert_eq!((r.status.as_str(), r.ended_at), ("running", None));
    assert!(r.started_at > 0);
    s.subagent_task_finish("a", "completed", "done", Some("\"x\"".into()), None, 2)
        .await
        .unwrap();
    let r = s.subagent_task_get("p1", "a").await.unwrap().unwrap();
    assert_eq!(
        (
            r.status.as_str(),
            r.summary.as_str(),
            r.structured.as_deref(),
            r.tool_count
        ),
        ("completed", "done", Some("\"x\""), 2)
    );
    assert!(r.ended_at.is_some());
    assert!(
        s.subagent_task_get("p2", "a").await.unwrap().is_none(),
        "another parent never sees it"
    );
    assert_eq!(
        s.subagent_tasks_of("p1", Some("d1"), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(s
        .subagent_tasks_of("p1", Some("other"), 10)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn running_tasks_become_interrupted_once_and_finished_ones_are_untouched() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    s.subagent_task_start(row("a", "p")).await.unwrap();
    s.subagent_task_start(row("b", "p")).await.unwrap();
    s.subagent_task_finish("b", "completed", "ok", None, None, 0)
        .await
        .unwrap();
    assert_eq!(s.subagent_tasks_interrupt_running().await.unwrap(), 1);
    assert_eq!(
        s.subagent_task_get("p", "a").await.unwrap().unwrap().status,
        "interrupted"
    );
    assert_eq!(
        s.subagent_task_get("p", "b").await.unwrap().unwrap().status,
        "completed"
    );
    assert_eq!(s.subagent_tasks_interrupt_running().await.unwrap(), 0);
}

#[tokio::test]
async fn old_finished_rows_are_pruned_but_running_ones_stay() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    for i in 0..(MAX_SUBAGENT_TASKS + 20) {
        let id = format!("t{i}");
        s.subagent_task_start(row(&id, "p")).await.unwrap();
        s.subagent_task_finish(&id, "completed", "", None, None, 0)
            .await
            .unwrap();
    }
    s.subagent_task_start(row("live", "p")).await.unwrap();
    let all = s.subagent_tasks_of("p", None, 100).await.unwrap();
    assert!(all.iter().any(|r| r.id == "live"));
    let total: i64 = s
        .query_i64_for_tests("SELECT COUNT(*) FROM subagent_tasks", &[])
        .unwrap();
    assert!(total as usize <= MAX_SUBAGENT_TASKS + 1, "{total}");
}

#[tokio::test]
async fn a_result_is_owed_until_told_and_forgotten_with_its_conversation() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    let new = neo_store::NewSession {
        model: "m".into(),
        system_prompt: String::new(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    };
    let p = s.create_session(new).await.unwrap().id;
    for id in ["a", "b", "c"] {
        s.subagent_task_start(row(id, &p.0)).await.unwrap();
    }
    // `c` is a task nobody waits for in the background.
    s.subagent_owe(&p.0, vec!["a".into(), "b".into()])
        .await
        .unwrap();
    let ids = |rows: Vec<SubagentTaskRow>| rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
    let mut owed = ids(s.subagent_owed().await.unwrap());
    owed.sort();
    assert_eq!(owed, ["a", "b"]);
    s.subagent_owed_clear(vec!["a".into()]).await.unwrap();
    assert_eq!(ids(s.subagent_owed().await.unwrap()), ["b"]);
    s.delete_session(&p).await.unwrap();
    assert!(s.subagent_owed().await.unwrap().is_empty());
}
