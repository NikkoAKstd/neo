//! Cron par profil : les runs d'un job s'ouvrent dans le profil du job (persona, politique gelée),
//! un profil disparu laisse un run ignoré (jamais un run sous la politique globale), la création
//! REST et l'outil de l'agent posent le profil.
#![cfg(unix)]

mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{CronJob, CronRun, CronRunState, JobOrigin, NewCronJob, SessionId, Store};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn make_profile(dir: &std::path::Path, name: &str, soul: &str, yaml: &str) {
    let reg = ProfileRegistry::new(dir);
    reg.create(
        NewProfile {
            name: name.into(),
            soul: Some(soul.into()),
            ..Default::default()
        },
        &[],
    )
    .unwrap();
    std::fs::write(reg.dir(name).join("config.yaml"), yaml).unwrap();
}

async fn due_job(srv: &Srv, prompt: &str, profile: Option<&str>) -> CronJob {
    let job = srv
        .state
        .store
        .create_job_with(
            NewCronJob {
                name: "Rapport".into(),
                prompt: prompt.into(),
                schedule: "every 60m".into(),
                timezone: "Europe/Paris".into(),
                deliver: "local".into(),
                model: None,
                provider: None,
                base_url: None,
                next_run_at: Some(now_ms() - 1_000),
            },
            JobOrigin {
                profile: profile.map(str::to_owned),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    srv.state.cron.wake();
    job
}

async fn first_run(store: &Store, job: &str) -> CronRun {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let runs = store.runs_for(job, 5).await.unwrap();
        if let Some(r) = runs.first().filter(|r| r.finished_at.is_some()) {
            return r.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out: {runs:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_run_opens_in_the_profile_of_its_job_with_its_persona_and_a_frozen_policy() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "careful",
        "Persona du profil careful.",
        "approvals:\n  mode: manual\n",
    );
    let srv = start_in(
        dir,
        vec![("job-p", vec![text("fait")]), ("job-d", vec![text("fait")])],
        |c| c.cron.enabled = true,
    )
    .await;
    let job = due_job(&srv, "job-p: rapport", Some("careful")).await;
    let run = first_run(&srv.state.store, &job.id).await;
    assert_eq!(run.state, CronRunState::Succeeded, "{run:?}");
    let sid = SessionId(run.session_id.clone().unwrap());
    let rec = srv.state.store.get_session(&sid).await.unwrap();
    assert_eq!(rec.profile, "careful");
    assert!(rec.system_prompt.contains("Persona du profil careful."));
    assert!(
        srv.state
            .store
            .session_policy(&sid)
            .await
            .unwrap()
            .is_some(),
        "la politique du profil est gelée avec la session du run"
    );

    // un job `default` ne change pas : session `default`, pas de persona, pas de politique gelée
    let d = due_job(&srv, "job-d: rapport", None).await;
    let run = first_run(&srv.state.store, &d.id).await;
    assert_eq!(run.state, CronRunState::Succeeded, "{run:?}");
    let sid = SessionId(run.session_id.clone().unwrap());
    let rec = srv.state.store.get_session(&sid).await.unwrap();
    assert_eq!(rec.profile, "default");
    assert!(!rec.system_prompt.contains("Persona du profil careful."));
    assert!(srv
        .state
        .store
        .session_policy(&sid)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_job_of_a_missing_profile_is_skipped_never_run_under_the_global_policy() {
    let srv = start_with(vec![("job-x", vec![text("fait")])], |c| {
        c.cron.enabled = true
    })
    .await;
    let job = due_job(&srv, "job-x: rapport", Some("ghost")).await;
    let run = first_run(&srv.state.store, &job.id).await;
    assert_eq!(run.state, CronRunState::Skipped, "{run:?}");
    assert!(run.error.unwrap_or_default().contains("no longer exists"));
    assert!(
        srv.fake.requests_for("job-x").is_empty(),
        "le modèle n'a pas été appelé"
    );
}

#[tokio::test]
async fn rest_creation_stores_the_profile_and_refuses_an_unknown_one() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "careful",
        "Persona.",
        "approvals:\n  mode: manual\n",
    );
    let srv = start_in(dir, vec![], |_| {}).await;
    let r = rest(&srv).await;
    let (s, v) = r
        .send(
            "POST",
            "/api/cron/jobs",
            Some(json!({"prompt": "rapport", "schedule": "every 60m", "profile": "careful"})),
        )
        .await;
    assert_eq!(s.as_u16(), 200, "{v}");
    let job = srv
        .state
        .store
        .list_jobs()
        .await
        .unwrap()
        .into_iter()
        .find(|j| j.id == v["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(job.profile, "careful");
    let (s, _) = r
        .send(
            "POST",
            "/api/cron/jobs",
            Some(json!({"prompt": "rapport", "schedule": "every 60m", "profile": "ghost"})),
        )
        .await;
    assert_eq!(s.as_u16(), 404);
}

struct Rest {
    app: axum::Router,
    token: String,
}

async fn rest(srv: &Srv) -> Rest {
    Rest {
        app: router(srv.state.clone()),
        token: srv
            .state
            .auth
            .tokens
            .issue(LOGIN, now())
            .await
            .unwrap()
            .access,
    }
}

impl Rest {
    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token));
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = self
            .app
            .clone()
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
}

#[tokio::test]
async fn the_messages_of_a_run_of_another_profile_stay_readable_from_the_job_list() {
    // The cron routes list every job under `default`, so the app reads a run's session with
    // `profile=default` even when the job (and its session) belong to another profile.
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "veille",
        "Persona veille.",
        "approvals:\n  mode: manual\n",
    );
    let srv = start_in(dir, vec![("job-v", vec![text("fait")])], |c| {
        c.cron.enabled = true
    })
    .await;
    let job = due_job(&srv, "job-v: rapport", Some("veille")).await;
    let run = first_run(&srv.state.store, &job.id).await;
    let sid = run.session_id.clone().unwrap();
    let r = rest(&srv).await;

    for profile in ["default", "veille"] {
        let (st, v) = r
            .send(
                "GET",
                &format!("/api/sessions/{sid}/messages?profile={profile}"),
                None,
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{profile}: {v}");
        assert_eq!(v["profile"], "veille", "the real profile is reported");
        assert!(!v["messages"].as_array().unwrap().is_empty());
    }
    // The exception is the run's session only: `rest_messages_are_scoped_to_the_profile` (profiles.rs)
    // keeps an ordinary session of another profile a 404.
}

#[tokio::test]
async fn job_rows_carry_their_own_profile_and_a_named_profile_narrows_the_list() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "veille",
        "Persona veille.",
        "approvals:\n  mode: manual\n",
    );
    let srv = start_in(dir, vec![], |c| c.cron.enabled = false).await;
    // Created paused-far-in-the-future jobs: nothing runs in this test.
    let mk = |name: &str, profile: Option<&str>| {
        let store = srv.state.store.clone();
        let name = name.to_owned();
        let profile = profile.map(str::to_owned);
        async move {
            store
                .create_job_with(
                    NewCronJob {
                        name,
                        prompt: "p".into(),
                        schedule: "every 60m".into(),
                        timezone: "Europe/Paris".into(),
                        deliver: "local".into(),
                        model: None,
                        provider: None,
                        base_url: None,
                        next_run_at: Some(now_ms() + 3_600_000),
                    },
                    JobOrigin {
                        profile,
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
        }
    };
    let own = mk("Perso", None).await;
    let watch = mk("Veille", Some("veille")).await;
    let r = rest(&srv).await;

    let names = |v: &Value| {
        let mut n: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|j| j["name"].as_str().unwrap().to_owned())
            .collect();
        n.sort();
        n
    };
    // The whole list (what the app asks for): every row says whose it is.
    let (st, all) = r.send("GET", "/api/cron/jobs", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(names(&all), ["Perso", "Veille"]);
    let row = |id: &str| {
        all.as_array()
            .unwrap()
            .iter()
            .find(|j| j["id"] == id)
            .unwrap()
            .clone()
    };
    for (job, profile) in [(&own, "default"), (&watch, "veille")] {
        let j = row(&job.id);
        assert_eq!(j["profile"], profile);
        assert_eq!(j["profile_name"], profile);
        assert_eq!(j["is_default_profile"], profile == "default");
    }
    // A named profile lists its own jobs; `default` and `all` keep the whole list.
    let (_, v) = r.send("GET", "/api/cron/jobs?profile=veille", None).await;
    assert_eq!(names(&v), ["Veille"]);
    for q in ["default", "all"] {
        let (st, v) = r
            .send("GET", &format!("/api/cron/jobs?profile={q}"), None)
            .await;
        assert_eq!(
            (st, names(&v)),
            (
                StatusCode::OK,
                vec!["Perso".to_owned(), "Veille".to_owned()]
            ),
            "{q}"
        );
    }
    // An unknown profile is still a 404.
    let (st, _) = r.send("GET", "/api/cron/jobs?profile=ghost", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Per-job routes take the profile the row announced.
    let id = &watch.id;
    for (method, uri, body) in [
        ("GET", format!("/api/cron/jobs/{id}?profile=veille"), None),
        (
            "GET",
            format!("/api/cron/jobs/{id}/runs?profile=veille"),
            None,
        ),
        (
            "POST",
            format!("/api/cron/jobs/{id}/pause?profile=veille"),
            Some(json!({"profile": "veille"})),
        ),
        (
            "POST",
            format!("/api/cron/jobs/{id}/resume?profile=veille"),
            Some(json!({"profile": "veille"})),
        ),
    ] {
        let (st, v) = r.send(method, &uri, body).await;
        assert_eq!(st, StatusCode::OK, "{method} {uri}: {v}");
    }
    let (_, v) = r
        .send("GET", &format!("/api/cron/jobs/{id}?profile=veille"), None)
        .await;
    assert_eq!(v["profile"], "veille");
}
