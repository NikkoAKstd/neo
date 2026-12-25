//! Kanban rules: creation status, parents, transitions, promotion, events, boards.

use neo_store::{
    KanbanBoardPatch, KanbanTaskEdit, NewKanbanBoard, NewKanbanTask, StatusChange, Store,
    StoreError,
};

fn open() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (dir, store)
}

fn new(title: &str, parents: &[&str]) -> NewKanbanTask {
    NewKanbanTask {
        board: "default".into(),
        title: title.into(),
        parents: parents.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_task_waits_for_its_parents_and_is_promoted_when_they_are_done() {
    let (_d, s) = open();
    let a = s.kanban_create_task(new("A", &[])).await.unwrap();
    assert!(a.id.starts_with("t_"));
    assert_eq!(a.status, "ready");
    let b = s.kanban_create_task(new("B", &[&a.id])).await.unwrap();
    assert_eq!(b.status, "todo");
    assert_eq!(
        (b.parents, s.kanban_get_task(&a.id).await.unwrap().children),
        (1, 1)
    );

    // B cannot be readied or completed while A is open
    let e = s
        .kanban_set_status(&b.id, "ready", StatusChange::default())
        .await
        .unwrap_err();
    assert!(
        matches!(&e, StoreError::Conflict(m) if m.contains(&a.id)),
        "{e}"
    );
    let e = s
        .kanban_set_status(&b.id, "done", StatusChange::default())
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)));

    let done = s
        .kanban_set_status(
            &a.id,
            "done",
            StatusChange {
                result: Some("ok".into()),
                summary: Some("did it".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (
            done.status.as_str(),
            done.result.as_deref(),
            done.latest_summary.as_deref()
        ),
        ("done", Some("ok"), Some("did it"))
    );
    assert!(done.completed_at.is_some());
    assert_eq!(
        s.kanban_get_task(&b.id).await.unwrap().status,
        "ready",
        "promoted"
    );
    let kinds: Vec<String> = s
        .kanban_events_since("default", 0)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert!(
        kinds.contains(&"completed".to_string()) && kinds.contains(&"promoted".to_string()),
        "{kinds:?}"
    );
}

#[tokio::test]
async fn statuses_obey_the_rules() {
    let (_d, s) = open();
    let t = s.kanban_create_task(new("T", &[])).await.unwrap();
    let triaged = s
        .kanban_create_task(NewKanbanTask {
            triage: true,
            ..new("idea", &[])
        })
        .await
        .unwrap();
    assert_eq!(triaged.status, "triage");

    let e = s
        .kanban_set_status(&t.id, "running", StatusChange::default())
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::InvalidContent(_)));
    let e = s
        .kanban_set_status(&t.id, "nonsense", StatusChange::default())
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::InvalidContent(_)));

    let blocked = s
        .kanban_set_status(
            &t.id,
            "blocked",
            StatusChange {
                reason: Some("need key".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (blocked.status.as_str(), blocked.block_reason.as_deref()),
        ("blocked", Some("need key"))
    );
    let back = s
        .kanban_set_status(&t.id, "ready", StatusChange::default())
        .await
        .unwrap();
    assert_eq!((back.status.as_str(), back.block_reason), ("ready", None));

    s.kanban_set_status(&t.id, "archived", StatusChange::default())
        .await
        .unwrap();
    let e = s
        .kanban_set_status(&t.id, "ready", StatusChange::default())
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)));
    // archived tasks are listed only on request
    assert_eq!(
        s.kanban_list_tasks("default", false, None)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        s.kanban_list_tasks("default", true, None)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(matches!(
        s.kanban_get_task("t_nope").await.unwrap_err(),
        StoreError::NotFound(_)
    ));
}

#[tokio::test]
async fn links_refuse_cycles_and_unlinking_frees_a_child() {
    let (_d, s) = open();
    let a = s.kanban_create_task(new("A", &[])).await.unwrap();
    let b = s.kanban_create_task(new("B", &[&a.id])).await.unwrap();
    assert!(matches!(
        s.kanban_link(&b.id, &a.id).await.unwrap_err(),
        StoreError::Conflict(_)
    ));
    assert!(matches!(
        s.kanban_link(&a.id, &a.id).await.unwrap_err(),
        StoreError::InvalidContent(_)
    ));
    assert!(s.kanban_unlink(&a.id, &b.id).await.unwrap());
    assert_eq!(s.kanban_get_task(&b.id).await.unwrap().status, "ready");
    assert!(!s.kanban_unlink(&a.id, &b.id).await.unwrap());
}

#[tokio::test]
async fn comments_edits_deletion_and_idempotency() {
    let (_d, s) = open();
    let t = s
        .kanban_create_task(NewKanbanTask {
            idempotency_key: Some("k1".into()),
            ..new("T", &[])
        })
        .await
        .unwrap();
    let again = s
        .kanban_create_task(NewKanbanTask {
            idempotency_key: Some("k1".into()),
            ..new("T2", &[])
        })
        .await
        .unwrap();
    assert_eq!(again.id, t.id);

    s.kanban_add_comment(&t.id, "conduit", "hello")
        .await
        .unwrap();
    assert!(s.kanban_add_comment(&t.id, "conduit", "  ").await.is_err());
    let e = s
        .kanban_edit_task(
            &t.id,
            KanbanTaskEdit {
                title: Some("New".into()),
                priority: Some(5),
                assignee: Some("coder".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (
            e.title.as_str(),
            e.priority,
            e.assignee.as_deref(),
            e.comment_count
        ),
        ("New", 5, Some("coder"), 1)
    );
    let cleared = s
        .kanban_edit_task(
            &t.id,
            KanbanTaskEdit {
                assignee: Some(String::new()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(cleared.assignee, None);
    assert!(s
        .kanban_edit_task(
            &t.id,
            KanbanTaskEdit {
                title: Some(" ".into()),
                ..Default::default()
            }
        )
        .await
        .is_err());

    let d = s.kanban_detail(&t.id).await.unwrap();
    assert_eq!(
        (d.comments.len(), d.comments[0].body.as_str()),
        (1, "hello")
    );
    assert!(d.events.iter().any(|e| e.kind == "created"));

    s.kanban_delete_task(&t.id).await.unwrap();
    assert!(matches!(
        s.kanban_get_task(&t.id).await.unwrap_err(),
        StoreError::NotFound(_)
    ));
    let last = s
        .kanban_events_since("default", 0)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        (last.kind.as_str(), last.task_id.as_deref()),
        ("deleted", Some(t.id.as_str()))
    );
}

#[tokio::test]
async fn boards_are_created_switched_and_archived() {
    let (_d, s) = open();
    let (boards, current) = s.kanban_boards(false).await.unwrap();
    assert_eq!((boards.len(), current.as_str()), (1, "default"));
    let b = s
        .kanban_create_board(NewKanbanBoard {
            slug: "work".into(),
            name: Some("Work".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(b.name, "Work");
    assert!(matches!(
        s.kanban_create_board(NewKanbanBoard {
            slug: "work".into(),
            ..Default::default()
        })
        .await
        .unwrap_err(),
        StoreError::Conflict(_)
    ));
    assert!(matches!(
        s.kanban_create_board(NewKanbanBoard {
            slug: "Bad Slug".into(),
            ..Default::default()
        })
        .await
        .unwrap_err(),
        StoreError::InvalidContent(_)
    ));
    let u = s
        .kanban_update_board(
            "work",
            KanbanBoardPatch {
                icon: Some("🛠".into()),
                description: Some("d".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (u.icon.as_deref(), u.description.as_str()),
        (Some("🛠"), "d")
    );

    s.kanban_switch_board("work").await.unwrap();
    assert_eq!(s.kanban_boards(false).await.unwrap().1, "work");
    // a task lives on its board; a parent from another board is refused
    let on_default = s.kanban_create_task(new("D", &[])).await.unwrap();
    let e = s
        .kanban_create_task(NewKanbanTask {
            board: "work".into(),
            ..new("W", &[&on_default.id])
        })
        .await
        .unwrap_err();
    assert!(matches!(e, StoreError::InvalidContent(_)));
    s.kanban_archive_board("work").await.unwrap();
    assert_eq!(s.kanban_boards(false).await.unwrap().1, "default");
    assert!(matches!(
        s.kanban_archive_board("default").await.unwrap_err(),
        StoreError::Conflict(_)
    ));
    assert!(matches!(
        s.kanban_create_task(NewKanbanTask {
            board: "work".into(),
            ..new("x", &[])
        })
        .await
        .unwrap_err(),
        StoreError::NotFound(_)
    ));
}

#[tokio::test]
async fn bulk_status_reports_each_task_and_settings_round_trip() {
    let (_d, s) = open();
    let a = s.kanban_create_task(new("A", &[])).await.unwrap();
    let b = s.kanban_create_task(new("B", &[&a.id])).await.unwrap();
    let r = s
        .kanban_bulk_status(
            &[a.id.clone(), b.id.clone(), "t_nope".into()],
            "done",
            StatusChange::default(),
        )
        .await
        .unwrap();
    assert!(r[0].1.is_ok());
    assert!(
        r[1].1.is_ok(),
        "B can complete once A is done in the same batch: {:?}",
        r[1]
    );
    assert!(r[2].1.is_err());

    let st = s.kanban_settings().await.unwrap();
    assert_eq!(
        (
            st.auto_decompose,
            st.auto_promote_children,
            st.orchestrator_profile.as_str()
        ),
        (true, true, "")
    );
    let st = s
        .kanban_update_settings(
            Some("boss".into()),
            Some("coder".into()),
            Some(false),
            Some(false),
        )
        .await
        .unwrap();
    assert_eq!(
        (
            st.orchestrator_profile.as_str(),
            st.default_assignee.as_str(),
            st.auto_decompose,
            st.auto_promote_children
        ),
        ("boss", "coder", false, false)
    );
}
