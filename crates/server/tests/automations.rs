//! Automatisations : un événement du serveur lance une tâche planifiée, sans modèle entre les deux.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_store::config::AutomationRule;
use neo_store::{CronRunState, JobOrigin, NewCronJob, Store};
use serde_json::json;
use support::*;

async fn job_in(dir: &std::path::Path) -> String {
    let store = Store::open(&dir.join("neo.db")).unwrap();
    let job = store
        .create_job_with(
            NewCronJob {
                name: "Réaction".into(),
                prompt: "react: faire".into(),
                schedule: "every 60m".into(),
                timezone: "Europe/Paris".into(),
                deliver: "local".into(),
                model: None,
                provider: None,
                base_url: None,
                next_run_at: Some(now() * 1000 + 86_400_000),
            },
            JobOrigin::default(),
        )
        .await
        .unwrap();
    job.id
}

#[tokio::test]
async fn a_matching_event_launches_the_job_once_per_cooldown() {
    let dir = tempfile::tempdir().unwrap();
    let id = job_in(dir.path()).await;
    let j = id.clone();
    let srv = start_in(dir, vec![("react", vec![text("fait")])], move |c| {
        c.cron.enabled = true;
        c.automations = vec![AutomationRule {
            name: "relance".into(),
            on: "turn.failed".into(),
            status: Some("error".into()),
            run_job: j,
            ..AutomationRule::default()
        }];
    })
    .await;
    // Not the right status: nothing starts.
    srv.state
        .sessions
        .notify_webhook("turn.failed", json!({"status": "other"}), None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(srv.state.store.runs_for(&id, 5).await.unwrap().is_empty());
    srv.state
        .sessions
        .notify_webhook("turn.failed", json!({"status": "error"}), None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let runs = srv.state.store.runs_for(&id, 5).await.unwrap();
        if runs.iter().any(|x| x.state == CronRunState::Succeeded) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the rule's job never ran: {runs:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Within the cooldown a second event starts nothing more.
    srv.state
        .sessions
        .notify_webhook("turn.failed", json!({"status": "error"}), None);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(srv.state.store.runs_for(&id, 5).await.unwrap().len(), 1);
}

#[test]
fn invalid_rules_are_refused() {
    let mut c = neo_store::config::Config::default_for(std::path::Path::new("/tmp/x"));
    let ok = AutomationRule {
        name: "a".into(),
        on: "turn.failed".into(),
        run_job: "j".into(),
        ..AutomationRule::default()
    };
    c.automations = vec![ok.clone()];
    c.validate().unwrap();
    for bad in [
        AutomationRule {
            on: "nope".into(),
            ..ok.clone()
        },
        AutomationRule {
            name: "Bad Name".into(),
            ..ok.clone()
        },
        AutomationRule {
            run_job: "".into(),
            ..ok.clone()
        },
        AutomationRule {
            cooldown_s: 1,
            ..ok.clone()
        },
    ] {
        c.automations = vec![bad];
        assert!(c.validate().is_err());
    }
    c.automations = vec![ok.clone(), ok];
    assert!(c.validate().is_err(), "duplicate name");
}

#[test]
fn update_settings_are_validated() {
    let mut c = neo_store::config::Config::default_for(std::path::Path::new("/tmp/x"));
    c.update.check = true;
    c.update.auto_install = true;
    c.validate().unwrap();
    type U = neo_store::config::UpdateSettings;
    let cases: [fn(&mut U); 5] = [
        |u| u.repo = "no-slash".into(),
        |u| u.repo = "a/b c".into(),
        |u| u.check_interval_h = 0,
        |u| u.idle_min = 1,
        |u| u.check = false,
    ];
    for f in cases {
        let mut b = c.clone();
        f(&mut b.update);
        assert!(b.validate().is_err());
    }
}
