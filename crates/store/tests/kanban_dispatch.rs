//! Kanban : prise d'une tâche par un worker, fins de run, échecs, reprise, triage, pièces jointes, import/export.

use neo_store::{
    FailureVerdict, NewKanbanChild, NewKanbanTask, NewSession, StatusChange, Store, StoreError,
};

fn open() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (dir, store)
}

fn new(title: &str, assignee: Option<&str>, parents: &[&str]) -> NewKanbanTask {
    NewKanbanTask {
        board: "default".into(),
        title: title.into(),
        assignee: assignee.map(str::to_owned),
        parents: parents.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

async fn session(s: &Store) -> String {
    s.create_session(NewSession {
        model: "m".into(),
        system_prompt: "p".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    })
    .await
    .unwrap()
    .id
    .0
}

#[tokio::test]
async fn a_claim_opens_a_run_and_only_one_worker_gets_the_task() {
    let (_d, s) = open();
    let t = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    assert_eq!(s.kanban_ready(10).await.unwrap().len(), 1);
    let claim = s
        .kanban_claim(&t.id, "coder")
        .await
        .unwrap()
        .expect("claimed");
    assert_eq!(claim.task.status, "running");
    assert_eq!(claim.run.status, "running");
    assert_eq!(claim.run.profile.as_deref(), Some("coder"));
    assert!(claim.task.last_heartbeat_at.is_some());
    // already taken: nobody else gets it
    assert!(s.kanban_claim(&t.id, "coder").await.unwrap().is_none());
    assert!(s.kanban_ready(10).await.unwrap().is_empty());

    let sess = session(&s).await;
    assert!(s
        .kanban_bind_session(&t.id, claim.run.id, &sess)
        .await
        .unwrap());
    let task = s.kanban_get_task(&t.id).await.unwrap();
    assert_eq!(task.worker_session.as_deref(), Some(sess.as_str()));
    assert_eq!(
        s.kanban_task_of_session(&sess).await.unwrap().unwrap().id,
        t.id
    );
    let kinds: Vec<String> = s
        .kanban_detail(&t.id)
        .await
        .unwrap()
        .events
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(
        kinds.contains(&"claimed".into()) && kinds.contains(&"spawned".into()),
        "{kinds:?}"
    );
}

#[tokio::test]
async fn completing_the_current_run_ends_it_and_promotes_children() {
    let (_d, s) = open();
    let a = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    let b = s
        .kanban_create_task(new("B", Some("coder"), &[&a.id]))
        .await
        .unwrap();
    assert_eq!(b.status, "todo");
    let c = s.kanban_claim(&a.id, "coder").await.unwrap().unwrap();
    let done = s
        .kanban_end_run_as(
            &a.id,
            c.run.id,
            "done",
            StatusChange {
                result: Some("full text".into()),
                summary: Some("short".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (done.status.as_str(), done.result.as_deref()),
        ("done", Some("full text"))
    );
    assert!(done.worker_session.is_none());
    let run = s.kanban_run(c.run.id).await.unwrap();
    assert_eq!(run.outcome.as_deref(), Some("completed"));
    assert_eq!(run.summary.as_deref(), Some("short"));
    assert!(run.ended_at.is_some());
    assert_eq!(s.kanban_get_task(&b.id).await.unwrap().status, "ready");
    // the run is no longer current: a late finish writes nothing
    assert!(s
        .kanban_end_run_as(&a.id, c.run.id, "blocked", StatusChange::default())
        .await
        .unwrap()
        .is_none());
    assert!(s
        .kanban_fail_run(&a.id, c.run.id, "failed", "x", 2)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn failures_retry_then_block_at_the_limit_and_a_success_resets_the_count() {
    let (_d, s) = open();
    let t = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    let c1 = s.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
    let v = s
        .kanban_fail_run(&t.id, c1.run.id, "failed", "boom", 2)
        .await
        .unwrap();
    assert_eq!(v, Some(FailureVerdict::Retry { failures: 1 }));
    let after = s.kanban_get_task(&t.id).await.unwrap();
    assert_eq!(
        (
            after.status.as_str(),
            after.consecutive_failures,
            after.last_failure_error.as_deref()
        ),
        ("ready", 1, Some("boom"))
    );
    let r1 = s.kanban_run(c1.run.id).await.unwrap();
    assert_eq!(
        (r1.outcome.as_deref(), r1.error.as_deref()),
        (Some("failed"), Some("boom"))
    );

    let c2 = s.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
    let v = s
        .kanban_fail_run(&t.id, c2.run.id, "timed_out", "too long", 2)
        .await
        .unwrap();
    assert_eq!(v, Some(FailureVerdict::GaveUp { failures: 2 }));
    let blocked = s.kanban_get_task(&t.id).await.unwrap();
    assert_eq!(blocked.status, "blocked");
    assert!(blocked
        .block_reason
        .unwrap()
        .contains("gave up after 2 failures"));
    let kinds: Vec<String> = s
        .kanban_detail(&t.id)
        .await
        .unwrap()
        .events
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(
        kinds.contains(&"failed".into()) && kinds.contains(&"gave_up".into()),
        "{kinds:?}"
    );

    // unblocked by hand, then it works: the counter is cleared
    s.kanban_set_status(&t.id, "ready", StatusChange::default())
        .await
        .unwrap();
    let c3 = s.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
    s.kanban_end_run_as(&t.id, c3.run.id, "done", StatusChange::default())
        .await
        .unwrap();
    assert_eq!(
        s.kanban_get_task(&t.id).await.unwrap().consecutive_failures,
        0
    );
}

#[tokio::test]
async fn reclaim_ends_the_run_so_the_worker_can_no_longer_write() {
    let (_d, s) = open();
    let t = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    let c = s.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
    s.kanban_reclaim(&t.id, Some("stuck")).await.unwrap();
    let run = s.kanban_run(c.run.id).await.unwrap();
    assert_eq!(run.outcome.as_deref(), Some("reclaimed"));
    assert_eq!(run.summary.as_deref(), Some("stuck"));
    assert!(!s
        .kanban_heartbeat(&t.id, Some(c.run.id), None, false)
        .await
        .unwrap());
    assert!(s
        .kanban_fail_run(&t.id, c.run.id, "failed", "late", 2)
        .await
        .unwrap()
        .is_none());
    assert_eq!(s.kanban_get_task(&t.id).await.unwrap().status, "ready");
}

#[tokio::test]
async fn heartbeat_touches_the_task_and_the_run_and_writes_an_event_only_when_asked() {
    let (_d, s) = open();
    let t = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    let c = s.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
    assert!(s
        .kanban_heartbeat(&t.id, Some(c.run.id), None, false)
        .await
        .unwrap());
    async fn beats(s: &Store, id: &str) -> usize {
        let d = s.kanban_detail(id).await.unwrap();
        d.events.iter().filter(|e| e.kind == "heartbeat").count()
    }
    assert_eq!(beats(&s, &t.id).await, 0);
    assert!(s
        .kanban_heartbeat(&t.id, None, Some("halfway"), true)
        .await
        .unwrap());
    assert_eq!(beats(&s, &t.id).await, 1);
    // a run of another worker is not this one
    assert!(!s
        .kanban_heartbeat(&t.id, Some(c.run.id + 99), None, false)
        .await
        .unwrap());
}

#[tokio::test]
async fn orphan_runs_are_requeued_without_counting_a_failure() {
    let (_d, s) = open();
    let a = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    let b = s
        .kanban_create_task(new("B", Some("coder"), &[]))
        .await
        .unwrap();
    let ca = s.kanban_claim(&a.id, "coder").await.unwrap().unwrap();
    let cb = s.kanban_claim(&b.id, "coder").await.unwrap().unwrap();
    let rec = s
        .kanban_recover_orphans("interrompu par redémarrage", std::slice::from_ref(&b.id))
        .await
        .unwrap();
    assert_eq!(rec, vec![a.id.clone()]);
    let ta = s.kanban_get_task(&a.id).await.unwrap();
    assert_eq!((ta.status.as_str(), ta.consecutive_failures), ("ready", 0));
    let ra = s.kanban_run(ca.run.id).await.unwrap();
    assert_eq!(ra.outcome.as_deref(), Some("interrupted"));
    assert_eq!(s.kanban_get_task(&b.id).await.unwrap().status, "running");
    assert_eq!(s.kanban_run(cb.run.id).await.unwrap().status, "running");
    // releasing on shutdown is the same, for a single run
    assert!(s
        .kanban_release_run(&b.id, cb.run.id, "arrêt")
        .await
        .unwrap());
    assert_eq!(s.kanban_get_task(&b.id).await.unwrap().status, "ready");
}

#[tokio::test]
async fn waiting_runs_count_as_live() {
    let (_d, s) = open();
    let t = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    let c = s.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
    s.kanban_run_waiting(c.run.id, true).await.unwrap();
    assert_eq!(
        s.kanban_run(c.run.id).await.unwrap().status,
        "waiting_approval"
    );
    assert_eq!(s.kanban_active_runs(None).await.unwrap().len(), 1);
    assert!(s
        .kanban_heartbeat(&t.id, Some(c.run.id), None, false)
        .await
        .unwrap());
    s.kanban_reclaim(&t.id, None).await.unwrap();
    assert_eq!(s.kanban_run(c.run.id).await.unwrap().status, "ended");
    assert!(s.kanban_active_runs(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn specify_promotes_a_triage_task_and_keeps_waiting_for_open_parents() {
    let (_d, s) = open();
    let mut n = new("rough idea", None, &[]);
    n.triage = true;
    let t = s.kanban_create_task(n).await.unwrap();
    assert_eq!(t.status, "triage");
    assert!(s
        .kanban_specify(
            &t.id,
            Some("Tight title".into()),
            Some("**Goal** x".into()),
            Some("coder".into()),
            "specifier"
        )
        .await
        .unwrap());
    let t = s.kanban_get_task(&t.id).await.unwrap();
    assert_eq!(
        (t.status.as_str(), t.title.as_str(), t.assignee.as_deref()),
        ("ready", "Tight title", Some("coder"))
    );
    // not in triage any more
    assert!(!s
        .kanban_specify(&t.id, None, None, None, "x")
        .await
        .unwrap());

    let p = s
        .kanban_create_task(new("parent", None, &[]))
        .await
        .unwrap();
    let mut n = new("child idea", None, &[&p.id]);
    n.triage = true;
    let c = s.kanban_create_task(n).await.unwrap();
    s.kanban_specify(&c.id, None, Some("spec".into()), None, "specifier")
        .await
        .unwrap();
    assert_eq!(s.kanban_get_task(&c.id).await.unwrap().status, "todo");
}

#[tokio::test]
async fn decompose_builds_the_graph_atomically_and_the_root_waits_for_it() {
    let (_d, s) = open();
    let mut n = new("big", None, &[]);
    n.triage = true;
    n.tenant = Some("acme".into());
    let root = s.kanban_create_task(n).await.unwrap();
    let kids = vec![
        NewKanbanChild {
            title: "research".into(),
            assignee: Some("coder".into()),
            ..Default::default()
        },
        NewKanbanChild {
            title: "write".into(),
            body: Some("do it".into()),
            assignee: Some("coder".into()),
            parents: vec![0],
        },
    ];
    // a cycle writes nothing
    let cyc = vec![
        NewKanbanChild {
            title: "a".into(),
            parents: vec![1],
            ..Default::default()
        },
        NewKanbanChild {
            title: "b".into(),
            parents: vec![0],
            ..Default::default()
        },
    ];
    let e = s
        .kanban_decompose(&root.id, None, cyc, "d", true)
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::InvalidContent(_)), "{e}");
    assert_eq!(
        s.kanban_list_tasks("default", false, None)
            .await
            .unwrap()
            .len(),
        1
    );

    let ids = s
        .kanban_decompose(&root.id, Some("boss".into()), kids, "decomposer", true)
        .await
        .unwrap()
        .expect("decomposed");
    assert_eq!(ids.len(), 2);
    let first = s.kanban_get_task(&ids[0]).await.unwrap();
    let second = s.kanban_get_task(&ids[1]).await.unwrap();
    assert_eq!(
        (first.status.as_str(), second.status.as_str()),
        ("ready", "todo")
    );
    assert_eq!(first.tenant.as_deref(), Some("acme"));
    let root = s.kanban_get_task(&root.id).await.unwrap();
    assert_eq!(
        (root.status.as_str(), root.assignee.as_deref(), root.parents),
        ("todo", Some("boss"), 2)
    );
    // once is enough
    assert!(s
        .kanban_decompose(
            &root.id,
            None,
            vec![NewKanbanChild {
                title: "x".into(),
                ..Default::default()
            }],
            "d",
            true
        )
        .await
        .unwrap()
        .is_none());

    // finishing the graph wakes the root
    let c0 = s.kanban_claim(&ids[0], "coder").await.unwrap().unwrap();
    s.kanban_end_run_as(&ids[0], c0.run.id, "done", StatusChange::default())
        .await
        .unwrap();
    let c1 = s.kanban_claim(&ids[1], "coder").await.unwrap().unwrap();
    s.kanban_end_run_as(&ids[1], c1.run.id, "done", StatusChange::default())
        .await
        .unwrap();
    assert_eq!(s.kanban_get_task(&root.id).await.unwrap().status, "ready");
}

#[tokio::test]
async fn attachments_are_described_listed_and_removed() {
    let (_d, s) = open();
    let t = s.kanban_create_task(new("A", None, &[])).await.unwrap();
    let a = s
        .kanban_add_attachment(
            &t.id,
            "report.pdf",
            "1-report.pdf",
            Some("application/pdf"),
            42,
            "dashboard",
        )
        .await
        .unwrap();
    assert_eq!((a.filename.as_str(), a.size), ("report.pdf", 42));
    assert_eq!(s.kanban_attachments(&t.id).await.unwrap().len(), 1);
    assert_eq!(
        s.kanban_attachment(a.id).await.unwrap().stored_name,
        "1-report.pdf"
    );
    let gone = s.kanban_delete_attachment(a.id).await.unwrap();
    assert_eq!(gone.stored_name, "1-report.pdf");
    assert!(matches!(
        s.kanban_attachment(a.id).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        s.kanban_add_attachment("t_nope", "x", "x", None, 1, "u")
            .await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn stats_count_by_status_and_assignee() {
    let (_d, s) = open();
    s.kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    s.kanban_create_task(new("B", Some("coder"), &[]))
        .await
        .unwrap();
    let mut n = new("C", None, &[]);
    n.triage = true;
    s.kanban_create_task(n).await.unwrap();
    let st = s.kanban_stats("default").await.unwrap();
    assert_eq!(
        st.by_status,
        vec![("ready".to_string(), 2), ("triage".to_string(), 1)]
    );
    assert_eq!(
        st.by_assignee,
        vec![("coder".to_string(), vec![("ready".to_string(), 2)])]
    );
    assert!(st.oldest_ready_age_seconds.unwrap() >= 0);
}

#[tokio::test]
async fn a_board_exports_and_imports_as_a_new_board_with_fresh_ids() {
    let (_d, s) = open();
    let a = s
        .kanban_create_task(new("A", Some("coder"), &[]))
        .await
        .unwrap();
    let b = s
        .kanban_create_task(new("B", Some("coder"), &[&a.id]))
        .await
        .unwrap();
    s.kanban_add_comment(&b.id, "me", "hello").await.unwrap();
    let c = s.kanban_claim(&a.id, "coder").await.unwrap().unwrap(); // A is running
    let archive = s.kanban_export_board("default").await.unwrap();
    assert_eq!(archive["counts"]["tasks"], 2);

    let (slug, tasks, parked) = s
        .kanban_import_board(archive.clone(), Some("copy".into()))
        .await
        .unwrap();
    assert_eq!((slug.as_str(), tasks, parked), ("copy", 2, 1));
    let list = s.kanban_list_tasks("copy", false, None).await.unwrap();
    assert_eq!(list.len(), 2);
    assert!(
        list.iter().all(|t| t.id != a.id && t.id != b.id),
        "ids are remade"
    );
    let ta = list.iter().find(|t| t.title == "A").unwrap();
    let tb = list.iter().find(|t| t.title == "B").unwrap();
    assert_eq!(
        ta.status, "blocked",
        "a running task has no worker after an import"
    );
    assert_eq!((tb.parents, tb.comment_count), (1, 1));
    // the original is untouched
    assert_eq!(s.kanban_get_task(&a.id).await.unwrap().status, "running");
    // a taken slug gets a suffix
    let (slug2, _, _) = s
        .kanban_import_board(archive, Some("copy".into()))
        .await
        .unwrap();
    assert_eq!(slug2, "copy-2");
    // not an archive
    assert!(s
        .kanban_import_board(serde_json::json!({"x": 1}), None)
        .await
        .is_err());
    let _ = c;
}
