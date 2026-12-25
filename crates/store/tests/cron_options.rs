//! Options d'un job (migration 55) : `repeat`, `workdir`, `skills`, `context_from`.

use neo_store::{CronOptions, NewCronJob, Store};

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
async fn a_job_without_options_has_the_default_ones_and_counts_nothing() {
    let (s, _d) = store();
    let j = s.create_job(job("a")).await.unwrap();
    assert_eq!(s.cron_options(&j.id).await.unwrap(), CronOptions::default());
    assert!(!s.cron_count_run(&j.id).await.unwrap());
}

#[tokio::test]
async fn options_round_trip_and_an_empty_set_removes_the_row() {
    let (s, _d) = store();
    let j = s.create_job(job("a")).await.unwrap();
    let o = CronOptions {
        repeat_times: Some(3),
        repeat_done: 0,
        workdir: Some("@projects/app".into()),
        skills: vec!["a".into(), "b".into()],
        context_from: vec!["0123456789ab".into()],
        enabled_toolsets: vec!["file".into(), "web".into()],
        continuity: true,
        failure_deliver: Some("origin".into()),
        grace_minutes: Some(30),
        paused_reason: Some("waiting for the release".into()),
        script: Some("digest.py".into()),
        no_agent: true,
        monitor: Some("watch.sh".into()),
        monitor_hash: Some("abc123".into()),
        workspace: Some("veille".into()),
    };
    s.set_cron_options(&j.id, o.clone()).await.unwrap();
    assert_eq!(s.cron_options(&j.id).await.unwrap(), o);
    s.set_cron_options(&j.id, CronOptions::default())
        .await
        .unwrap();
    assert_eq!(s.cron_options(&j.id).await.unwrap(), CronOptions::default());
}

#[tokio::test]
async fn repeat_completes_on_the_last_allowed_run() {
    let (s, _d) = store();
    let j = s.create_job(job("a")).await.unwrap();
    s.set_cron_options(
        &j.id,
        CronOptions {
            repeat_times: Some(2),
            ..CronOptions::default()
        },
    )
    .await
    .unwrap();
    assert!(!s.cron_count_run(&j.id).await.unwrap());
    assert!(s.cron_count_run(&j.id).await.unwrap());
    assert_eq!(s.cron_options(&j.id).await.unwrap().repeat_done, 2);
}

#[tokio::test]
async fn options_go_with_their_job_and_are_bounded() {
    let (s, _d) = store();
    let j = s.create_job(job("a")).await.unwrap();
    s.set_cron_options(
        &j.id,
        CronOptions {
            workdir: Some("@x".into()),
            ..CronOptions::default()
        },
    )
    .await
    .unwrap();
    let too_many = CronOptions {
        skills: (0..9).map(|i| format!("s{i}")).collect(),
        ..CronOptions::default()
    };
    assert!(s.set_cron_options(&j.id, too_many).await.is_err());
    s.delete_job(&j.id).await.unwrap();
    assert_eq!(s.cron_options(&j.id).await.unwrap(), CronOptions::default());
}
