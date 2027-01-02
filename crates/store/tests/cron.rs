//! Cron storage: migration 0005, jobs, runs, retention.

use neo_store::{
    ArchivedFilter, CronJobPatch, CronJobState, CronRunState, NewCronJob, NewSession, SessionId,
    SessionOrder, SessionQuery, Store, StoreError,
};

fn open() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (dir, store)
}

fn job(name: &str) -> NewCronJob {
    NewCronJob {
        name: name.into(),
        prompt: "Say hello".into(),
        schedule: "every 60m".into(),
        timezone: "Europe/Paris".into(),
        deliver: "local".into(),
        model: None,
        provider: None,
        base_url: None,
        next_run_at: Some(1_000),
    }
}

fn session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "s".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

fn query() -> SessionQuery {
    SessionQuery {
        limit: 10,
        offset: 0,
        min_messages: 0,
        archived: ArchivedFilter::Exclude,
        order: SessionOrder::Recent,
    }
}

#[tokio::test]
async fn migration_5_applies_on_a_v4_database_without_loss() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neo.db");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(include_str!("../migrations/0001_init.sql"))
            .unwrap();
        c.execute_batch(include_str!("../migrations/0002_auth.sql"))
            .unwrap();
        c.execute_batch(include_str!("../migrations/0003_session_flags.sql"))
            .unwrap();
        c.execute_batch(include_str!("../migrations/0004_tool_messages.sql"))
            .unwrap();
        c.execute_batch(
            "INSERT INTO sessions (id, title, model, system_prompt, tools_json, created_at, updated_at) \
             VALUES ('20260101_000000_abcdef', 'old', 'm', 's', '[]', 1, 1);\
             INSERT INTO messages (session_id, rank, role, content, created_at) \
             VALUES ('20260101_000000_abcdef', 0, 'user', 'bonjour', 1);\
             PRAGMA user_version = 4;",
        )
        .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert!(neo_store::latest_version() >= 58);
    let rec = store
        .get_session(&SessionId("20260101_000000_abcdef".into()))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("old"));
    let page = store.session_page(query()).await.unwrap();
    assert_eq!(page.rows[0].preview, "bonjour");
    assert_eq!(page.rows[0].source, "desktop", "existing rows keep desktop");
    assert!(store.list_jobs().await.unwrap().is_empty());
}

#[tokio::test]
async fn job_crud_roundtrip() {
    let (_d, store) = open();
    let a = store.create_job(job("A")).await.unwrap();
    assert_eq!(a.id.len(), 12);
    assert!(a.id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!((a.state, a.enabled), (CronJobState::Scheduled, true));
    assert_eq!(a.next_run_at, Some(1_000));
    assert_eq!(a.last_run_at, None);
    let b = store.create_job(job("B")).await.unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(store.get_job(&a.id).await.unwrap(), a);
    let names: Vec<_> = store
        .list_jobs()
        .await
        .unwrap()
        .into_iter()
        .map(|j| j.name)
        .collect();
    assert_eq!(names, ["A", "B"], "creation order");

    let patch = CronJobPatch {
        name: Some("A2".into()),
        schedule: Some("0 7 * * *".into()),
        model: Some(Some("gpt".into())),
        next_run_at: Some(Some(5)),
        ..Default::default()
    };
    let u = store.update_job(&a.id, patch).await.unwrap();
    assert_eq!(u.name, "A2");
    assert_eq!(u.schedule, "0 7 * * *");
    assert_eq!(u.model.as_deref(), Some("gpt"));
    assert_eq!(u.prompt, "Say hello", "untouched");
    assert_eq!(u.next_run_at, Some(5));
    let u = store
        .update_job(
            &a.id,
            CronJobPatch {
                model: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(u.model, None);

    store.delete_job(&a.id).await.unwrap();
    assert!(matches!(
        store.get_job(&a.id).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.delete_job(&a.id).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.update_job(&a.id, CronJobPatch::default()).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn jobs_validate_their_text_fields() {
    let (_d, store) = open();
    for bad in [
        NewCronJob {
            name: String::new(),
            ..job("x")
        },
        NewCronJob {
            prompt: "a\0b".into(),
            ..job("x")
        },
        NewCronJob {
            schedule: " ".into(),
            ..job("x")
        },
    ] {
        assert!(matches!(
            store.create_job(bad).await,
            Err(StoreError::InvalidContent(_))
        ));
    }
}

#[tokio::test]
async fn pause_and_resume_follow_the_recorded_states() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let p = store.set_enabled(&j.id, false, 9_000).await.unwrap();
    assert_eq!((p.enabled, p.state), (false, CronJobState::Paused));
    assert_eq!(p.paused_at, Some(9_000));
    let r = store.set_enabled(&j.id, true, 9_500).await.unwrap();
    assert_eq!((r.enabled, r.state), (true, CronJobState::Scheduled));
    assert_eq!(r.paused_at, None);
    store.set_next_run(&j.id, Some(42)).await.unwrap();
    assert_eq!(store.get_job(&j.id).await.unwrap().next_run_at, Some(42));
    store.set_next_run(&j.id, None).await.unwrap();
    assert_eq!(store.get_job(&j.id).await.unwrap().next_run_at, None);
    let c = store.complete_job(&j.id).await.unwrap();
    assert_eq!((c.state, c.next_run_at), (CronJobState::Completed, None));
    assert!(matches!(
        store.set_enabled("ffffffffffff", true, 1).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_run_is_an_ordinary_session_marked_cron() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let run = store.begin_run(&j.id, session(), 100).await.unwrap();
    assert_eq!(run.state, CronRunState::Running);
    assert_eq!((run.started_at, run.finished_at), (100, None));
    let sid = run.session_id.clone().expect("session linked");
    let rec = store.get_session(&SessionId(sid.clone())).await.unwrap();
    assert_eq!(rec.model, "m");
    // The session list reports its source, so the REST layer can filter it.
    let page = store.session_page(query()).await.unwrap();
    let row = page.rows.iter().find(|r| r.id.0 == sid).unwrap();
    assert_eq!(row.source, "cron");

    // One live run per job.
    assert!(matches!(
        store.begin_run(&j.id, session(), 101).await,
        Err(StoreError::Conflict(_))
    ));
    store
        .set_run_state(run.id, CronRunState::WaitingApproval)
        .await
        .unwrap();
    assert!(matches!(
        store.begin_run(&j.id, session(), 102).await,
        Err(StoreError::Conflict(_))
    ));

    let done = store
        .finish_run(run.id, CronRunState::Failed, 250, Some("boom".into()))
        .await
        .unwrap();
    assert_eq!(done.state, CronRunState::Failed);
    assert_eq!(done.finished_at, Some(250));
    assert_eq!(done.error.as_deref(), Some("boom"));
    let j = store.get_job(&j.id).await.unwrap();
    assert_eq!(j.last_run_at, Some(100));
    assert_eq!(j.last_status.as_deref(), Some("failed"));
    assert_eq!(j.last_error.as_deref(), Some("boom"));

    let second = store.begin_run(&j.id, session(), 300).await.unwrap();
    store
        .finish_run(second.id, CronRunState::Succeeded, 400, None)
        .await
        .unwrap();
    let j = store.get_job(&j.id).await.unwrap();
    assert_eq!(j.last_status.as_deref(), Some("ok"));
    assert_eq!(j.last_error, None);

    let runs = store.runs_for(&j.id, 10).await.unwrap();
    assert_eq!(
        runs.iter().map(|r| r.started_at).collect::<Vec<_>>(),
        [300, 100],
        "newest first"
    );
    assert_eq!(store.runs_for(&j.id, 1).await.unwrap().len(), 1);
    assert!(matches!(
        store.finish_run(9999, CronRunState::Failed, 1, None).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn deleting_a_session_keeps_the_run_and_deleting_a_job_drops_its_runs() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let run = store.begin_run(&j.id, session(), 1).await.unwrap();
    store
        .finish_run(run.id, CronRunState::Succeeded, 2, None)
        .await
        .unwrap();
    store
        .delete_session(&SessionId(run.session_id.clone().unwrap()))
        .await
        .unwrap();
    let runs = store.runs_for(&j.id, 10).await.unwrap();
    assert_eq!((runs.len(), runs[0].session_id.clone()), (1, None));
    store.delete_job(&j.id).await.unwrap();
    assert!(store.runs_for(&j.id, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn purge_drops_finished_runs_older_than_the_cutoff_only() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let old = store.begin_run(&j.id, session(), 10).await.unwrap();
    store
        .finish_run(old.id, CronRunState::Succeeded, 20, None)
        .await
        .unwrap();
    let fresh = store.begin_run(&j.id, session(), 1_000).await.unwrap();
    store
        .finish_run(fresh.id, CronRunState::Succeeded, 2_000, None)
        .await
        .unwrap();
    // A live run started long ago is never purged.
    let live = store.begin_run(&j.id, session(), 5).await.unwrap();
    assert_eq!(store.purge_runs_older_than(1_500).await.unwrap(), 1);
    let ids: Vec<_> = store
        .runs_for(&j.id, 10)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert!(ids.contains(&fresh.id) && ids.contains(&live.id));
    assert!(!ids.contains(&old.id));
}

#[tokio::test]
async fn unfinished_runs_are_interrupted_at_startup() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let run = store.begin_run(&j.id, session(), 10).await.unwrap();
    store
        .set_run_state(run.id, CronRunState::WaitingApproval)
        .await
        .unwrap();
    assert_eq!(
        store
            .interrupt_unfinished_runs(77, "interrompu par redémarrage")
            .await
            .unwrap(),
        1
    );
    let r = &store.runs_for(&j.id, 1).await.unwrap()[0];
    assert_eq!(r.id, run.id);
    assert_eq!(
        (r.state, r.finished_at, r.error.as_deref()),
        (
            CronRunState::Interrupted,
            Some(77),
            Some("interrompu par redémarrage")
        )
    );
    // The job says so too.
    let j2 = store.get_job(&j.id).await.unwrap();
    assert_eq!(j2.last_status.as_deref(), Some("interrupted"));
    assert_eq!(j2.last_error.as_deref(), Some("interrompu par redémarrage"));
    assert_eq!(j2.last_run_at, Some(10));
    store.begin_run(&j.id, session(), 80).await.unwrap();
}

#[tokio::test]
async fn a_finished_run_cannot_be_finished_again() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let run = store.begin_run(&j.id, session(), 100).await.unwrap();
    store
        .finish_run(run.id, CronRunState::Succeeded, 200, None)
        .await
        .unwrap();
    let before = store.get_job(&j.id).await.unwrap();
    let err = store
        .finish_run(run.id, CronRunState::Failed, 300, Some("late".into()))
        .await;
    assert!(matches!(err, Err(StoreError::Conflict(_))), "{err:?}");
    let r = &store.runs_for(&j.id, 1).await.unwrap()[0];
    assert_eq!(
        (r.state, r.finished_at, r.error.clone()),
        (CronRunState::Succeeded, Some(200), None)
    );
    let after = store.get_job(&j.id).await.unwrap();
    assert_eq!(after, before, "job last_* untouched");
    // set_run_state refuses a finished run too.
    assert!(store
        .set_run_state(run.id, CronRunState::Running)
        .await
        .is_err());
}

#[tokio::test]
async fn interrupting_at_startup_never_flips_a_finished_run() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let run = store.begin_run(&j.id, session(), 100).await.unwrap();
    store
        .finish_run(run.id, CronRunState::Succeeded, 200, None)
        .await
        .unwrap();
    assert_eq!(store.interrupt_unfinished_runs(999, "x").await.unwrap(), 0);
    let r = &store.runs_for(&j.id, 1).await.unwrap()[0];
    assert_eq!(
        (r.state, r.finished_at),
        (CronRunState::Succeeded, Some(200))
    );
}

#[tokio::test]
async fn a_skipped_occurrence_is_noted_without_touching_the_job() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let live = store.begin_run(&j.id, session(), 100).await.unwrap();
    let skipped = store
        .skip_run(&j.id, 150, "previous run still in progress")
        .await
        .unwrap();
    assert_eq!(skipped.state, CronRunState::Skipped);
    assert_eq!(
        (skipped.started_at, skipped.finished_at, skipped.session_id),
        (150, Some(150), None)
    );
    assert_eq!(
        skipped.error.as_deref(),
        Some("previous run still in progress")
    );
    let after = store.get_job(&j.id).await.unwrap();
    assert_eq!(after.last_status, None, "a skip is not an outcome");
    // The live run is still live.
    store
        .finish_run(live.id, CronRunState::Succeeded, 200, None)
        .await
        .unwrap();
    assert!(matches!(
        store.skip_run("nope", 1, "x").await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn session_pages_filter_on_the_source() {
    use neo_store::{NewMessage, Role, SourceFilter};
    let (_d, store) = open();
    let desk = store.create_session(session()).await.unwrap();
    let j = store.create_job(job("A")).await.unwrap();
    let run = store.begin_run(&j.id, session(), 100).await.unwrap();
    let cron = SessionId(run.session_id.clone().unwrap());
    for s in [&desk.id, &cron] {
        store
            .append_message(
                s,
                NewMessage {
                    role: Role::User,
                    content: "hi".into(),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
    }
    let ids = |p: neo_store::SessionPage| {
        (
            p.total,
            p.rows
                .into_iter()
                .map(|r| (r.id.0, r.source))
                .collect::<Vec<_>>(),
        )
    };
    let all = ids(store.session_page(query()).await.unwrap());
    assert_eq!(all.0, 2);
    let f = |inc: &[&str], exc: &[&str]| SourceFilter {
        include: inc.iter().map(|s| s.to_string()).collect(),
        exclude: exc.iter().map(|s| s.to_string()).collect(),
        owner: None,
    };
    let no_cron = ids(store
        .session_page_filtered(query(), &f(&[], &["cron", "kanban", "tool", "oneshot"]))
        .await
        .unwrap());
    assert_eq!(
        no_cron,
        (1, vec![(desk.id.0.clone(), "desktop".to_owned())])
    );
    let only_cron = ids(store
        .session_page_filtered(query(), &f(&["cron"], &[]))
        .await
        .unwrap());
    assert_eq!(only_cron, (1, vec![(cron.0.clone(), "cron".to_owned())]));
    let none = ids(store
        .session_page_filtered(query(), &f(&["cron"], &["cron"]))
        .await
        .unwrap());
    assert_eq!(none.0, 0);
}

#[tokio::test]
async fn resume_job_moves_the_stale_due_time_in_the_same_write() {
    let (_d, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    store.set_enabled(&j.id, false, 500).await.unwrap();
    let r = store.resume_job(&j.id, Some(9_000)).await.unwrap();
    assert_eq!(
        (r.enabled, r.state, r.paused_at, r.next_run_at),
        (true, CronJobState::Scheduled, None, Some(9_000))
    );
    assert!(matches!(
        store.resume_job("nope", None).await,
        Err(StoreError::NotFound(_))
    ));
}

/// `retention.scheduled_days`: the conversations opened by scheduled tasks have a date of their own.
#[tokio::test]
async fn a_scheduled_run_follows_its_own_retention_duration() {
    let (_dir, store) = open();
    let j = store.create_job(job("A")).await.unwrap();
    let run = store.begin_run(&j.id, session(), 100).await.unwrap();
    store.create_session(session()).await.unwrap();
    let only = neo_store::Expiry {
        scheduled_before_ms: Some(i64::MAX),
        ..Default::default()
    };
    let gone = store.purge_sessions_before(only, vec![]).await.unwrap();
    assert_eq!(gone, vec![run.session_id.unwrap()]);
}
