//! Inbound webhooks: the address of a job and its deliveries.

use neo_store::{HookAccept, NewCronJob, Store, StoreError};

async fn open() -> (tempfile::TempDir, Store, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let job = store
        .create_job(NewCronJob {
            name: "Alerts".into(),
            prompt: "Look".into(),
            schedule: "webhook".into(),
            timezone: "UTC".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            next_run_at: None,
        })
        .await
        .unwrap();
    (dir, store, job.id)
}

#[tokio::test]
async fn an_address_keeps_its_id_when_its_secret_is_renewed_and_goes_with_its_job() {
    let (_d, s, job) = open().await;
    assert!(s.cron_hook_of(&job).await.unwrap().is_none());
    let a = s.open_cron_hook(&job, "one", "ada", 5).await.unwrap();
    assert_eq!(
        (a.id.as_str(), a.generation, a.created_by.as_str()),
        ("one", 1, "ada")
    );
    let b = s.open_cron_hook(&job, "two", "bob", 9).await.unwrap();
    assert_eq!((b.id.as_str(), b.generation, b.created_at), ("one", 2, 5));
    assert_eq!(s.cron_hook("one").await.unwrap(), Some(b));
    assert!(s.cron_hook("two").await.unwrap().is_none());
    assert!(matches!(
        s.open_cron_hook("nope", "x", "ada", 1).await,
        Err(StoreError::NotFound(_))
    ));
    s.queue_hook_delivery(&job, None, "", "x", 5, 1)
        .await
        .unwrap();
    s.delete_job(&job).await.unwrap();
    assert!(s.cron_hook("one").await.unwrap().is_none());
    assert!(s.jobs_with_hook_deliveries().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_delivery_is_kept_once_taken_once_and_its_body_is_then_erased() {
    let (_d, s, job) = open().await;
    let put = |key: Option<&'static str>, body: &'static str, at: i64| {
        let (s, job) = (s.clone(), job.clone());
        async move {
            s.queue_hook_delivery(&job, key, "issues", body, 3, at)
                .await
                .unwrap()
        }
    };
    assert_eq!(put(Some("d1"), "first", 1).await, HookAccept::Queued);
    assert_eq!(put(Some("d1"), "again", 2).await, HookAccept::Repeated);
    // Without an id nothing tells two deliveries apart.
    assert_eq!(put(None, "second", 3).await, HookAccept::Queued);
    assert_eq!(put(None, "second", 4).await, HookAccept::Queued);
    assert_eq!(put(None, "fourth", 5).await, HookAccept::Full);
    assert_eq!(
        s.jobs_with_hook_deliveries().await.unwrap(),
        vec![job.clone()]
    );

    let two = s.take_hook_deliveries(&job, 2, 10).await.unwrap();
    let bodies: Vec<_> = two.iter().map(|d| d.body.as_str()).collect();
    assert_eq!(bodies, ["first", "second"]);
    assert_eq!(s.take_hook_deliveries(&job, 9, 11).await.unwrap().len(), 1);
    assert!(s
        .take_hook_deliveries(&job, 9, 12)
        .await
        .unwrap()
        .is_empty());
    assert!(s.jobs_with_hook_deliveries().await.unwrap().is_empty());
    // Taken: still recognised, no longer readable.
    assert_eq!(put(Some("d1"), "again", 13).await, HookAccept::Repeated);
    let list = s.hook_deliveries(&job, 10).await.unwrap();
    assert_eq!(list.len(), 3);
    assert!(list
        .iter()
        .all(|d| d.body.is_empty() && d.taken_at.is_some()));
    assert_eq!(s.purge_hook_deliveries(4).await.unwrap(), 2);
}

#[tokio::test]
async fn a_paused_job_keeps_its_deliveries_waiting_and_closing_forgets_them() {
    let (_d, s, job) = open().await;
    s.open_cron_hook(&job, "one", "ada", 5).await.unwrap();
    s.queue_hook_delivery(&job, None, "", "x", 5, 1)
        .await
        .unwrap();
    s.set_enabled(&job, false, 2).await.unwrap();
    assert!(s.jobs_with_hook_deliveries().await.unwrap().is_empty());
    s.resume_job(&job, None).await.unwrap();
    assert_eq!(s.jobs_with_hook_deliveries().await.unwrap().len(), 1);
    assert!(s.close_cron_hook(&job).await.unwrap());
    assert!(!s.close_cron_hook(&job).await.unwrap());
    assert!(s.jobs_with_hook_deliveries().await.unwrap().is_empty());
}
