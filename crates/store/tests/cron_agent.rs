//! Provenance d'un job de l'agent (migration 15) : `created_by`, `created_by_session`,
//! création en pause en une seule écriture. Cas : upstream `tests/cron/test_atomic_paused_creation.py`.

use neo_store::{CronJobState, JobOrigin, NewCronJob, Store};

fn job(name: &str) -> NewCronJob {
    NewCronJob {
        name: name.into(),
        prompt: "p".into(),
        schedule: "every 60m".into(),
        timezone: "UTC".into(),
        deliver: "local".into(),
        model: None,
        provider: None,
        base_url: None,
        next_run_at: Some(5_000),
    }
}

fn store() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (Store::open(&dir.path().join("neo.db")).unwrap(), dir)
}

#[tokio::test]
async fn a_job_made_without_origin_is_a_user_job() {
    let (s, _d) = store();
    let j = s.create_job(job("a")).await.unwrap();
    assert_eq!(
        (j.created_by.as_str(), j.created_by_session.as_deref()),
        ("user", None)
    );
    assert!(j.enabled && j.state == CronJobState::Scheduled);
    assert_eq!(j.next_run_at, Some(5_000));
}

#[tokio::test]
async fn an_agent_job_records_its_session_and_survives_reading() {
    let (s, _d) = store();
    let j = s
        .create_job_with(
            job("b"),
            JobOrigin {
                agent_session: Some("20260101_000000_abcdef".into()),
                profile: None,
                origin_session: None,
                paused: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(j.created_by, "agent");
    let again = s.get_job(&j.id).await.unwrap();
    assert_eq!(
        again.created_by_session.as_deref(),
        Some("20260101_000000_abcdef")
    );
    assert_eq!(s.list_jobs().await.unwrap()[0].created_by, "agent");
    // An empty session id is refused, nothing is written.
    let bad = s
        .create_job_with(
            job("c"),
            JobOrigin {
                agent_session: Some(" ".into()),
                profile: None,
                origin_session: None,
                paused: false,
                ..Default::default()
            },
        )
        .await;
    assert!(bad.is_err());
    assert_eq!(s.list_jobs().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_job_born_paused_is_never_due() {
    // Upstream `test_paused_creation_is_inert_until_operator_action`.
    let (s, _d) = store();
    let j = s
        .create_job_with(
            job("p"),
            JobOrigin {
                agent_session: Some("s1".into()),
                profile: None,
                origin_session: None,
                paused: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!j.enabled);
    assert_eq!(j.state, CronJobState::Paused);
    assert!(j.paused_at.is_some());
    assert_eq!(j.next_run_at, None, "no due time while paused");
}
