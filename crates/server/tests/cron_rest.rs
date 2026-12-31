//! The REST surface of scheduled jobs (`/api/cron/*`), the one the app uses
//! (no `cron.*` RPC), compared with the recordings of the
//! Python server (`tests/contract/recorded/cron.jsonl`, line numbers in the
//! comments): shapes field by field, error texts verbatim.
#![cfg(unix)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_store::CronRunState;
use neo_testkit::assert_same_shape;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn recorded(line: usize) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/cron.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(&neo_testkit::with_our_names(
        text.lines().nth(line - 1).unwrap(),
    ))
    .unwrap();
    v["http"]["response"].clone()
}

struct Api {
    srv: Srv,
    token: String,
}

async fn api(routes: Vec<(&str, Vec<neo_testkit::Scripted>)>, enabled: bool) -> Api {
    let srv = start_with(routes, |c| c.cron.enabled = enabled).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    Api { srv, token }
}

impl Api {
    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.raw(method, uri, body, Some(&self.token)).await
    }

    async fn raw(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = neo_server::router(self.srv.state.clone())
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, v)
    }

    async fn create(&self, body: Value) -> Value {
        let (s, v) = self
            .send("POST", "/api/cron/jobs?profile=default", Some(body))
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }
}

const P: &str = "?profile=default";
/// Values that differ by nature (the heartbeat is a number only while the
/// scheduler runs; a test server here may have it off).
const IGNORE: &[&str] = &["scheduler_heartbeat_age_s"];

#[tokio::test]
async fn every_route_requires_a_bearer() {
    let a = api(vec![], false).await;
    for (m, uri) in [
        ("GET", "/api/cron/jobs"),
        ("POST", "/api/cron/jobs"),
        ("GET", "/api/cron/jobs/abc"),
        ("PUT", "/api/cron/jobs/abc"),
        ("DELETE", "/api/cron/jobs/abc"),
        ("POST", "/api/cron/jobs/abc/pause"),
        ("POST", "/api/cron/jobs/abc/resume"),
        ("POST", "/api/cron/jobs/abc/trigger"),
        ("GET", "/api/cron/jobs/abc/runs"),
        ("GET", "/api/cron/delivery-targets"),
    ] {
        let (s, _) = a.raw(m, uri, Some(json!({})), None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
        let (s, _) = a.raw(m, uri, Some(json!({})), Some("nope")).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
    }
}

#[tokio::test]
async fn the_app_flow_matches_the_recording() {
    let a = api(
        vec![("Say hello", vec![text("hello"), text("hello again")])],
        false,
    )
    .await;

    // 1, 2: targets (at least `local`), empty list.
    let (s, v) = a
        .send("GET", &format!("/api/cron/delivery-targets{P}"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_same_shape(&v, &recorded(1), &[]);
    assert_eq!(v["targets"][0]["id"], "local");
    let (s, v) = a.send("GET", &format!("/api/cron/jobs{P}"), None).await;
    assert_eq!((s, v), (StatusCode::OK, json!([])));

    // 4-7: creation, the four recorded schedules.
    let job = a
        .create(
            json!({"name":"Rapport","prompt":"Say hello","schedule":"every 1h","deliver":"local"}),
        )
        .await;
    assert_same_shape(&job, &recorded(4), IGNORE);
    assert_eq!(job["schedule"], recorded(4)["schedule"]);
    assert_eq!(job["schedule_display"], "every 60m");
    assert_eq!(
        (job["enabled"].clone(), job["state"].clone()),
        (json!(true), json!("scheduled"))
    );
    assert_eq!(job["id"].as_str().unwrap().len(), 12);
    let id = job["id"].as_str().unwrap().to_owned();
    let cron5 = a
        .create(json!({"name":"Cron 5 champs","prompt":"Say hello","schedule":"*/15 * * * *","deliver":"local"}))
        .await;
    assert_same_shape(&cron5, &recorded(6), IGNORE);
    assert_eq!(cron5["schedule"], recorded(6)["schedule"]);
    let short = a
        .create(json!({"name":"Une fois","prompt":"Say hello","schedule":"30m","deliver":"local"}))
        .await;
    assert_eq!(short["schedule"], recorded(7)["schedule"]);
    // 11: any delivery string is accepted.
    let anywhere = a
        .create(json!({"name":"Livraison inconnue","prompt":"Say hello","schedule":"every 1h","deliver":"nowhere"}))
        .await;
    assert_eq!(anywhere["deliver"], "nowhere");

    // 8, 9, 10: refusals, verbatim.
    let (s, v) = a
        .send("POST", &format!("/api/cron/jobs{P}"), Some(json!({"name":"Mauvais","prompt":"Say hello","schedule":"n'importe quoi","deliver":"local"})))
        .await;
    assert_eq!((s, v), (StatusCode::BAD_REQUEST, recorded(8)));
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs{P}"),
            Some(json!({"name":"Sans prompt","schedule":"every 1h","deliver":"local"})),
        )
        .await;
    assert_eq!((s, v), (StatusCode::BAD_REQUEST, recorded(9)));
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs{P}"),
            Some(json!({"name":"Sans planification","prompt":"Say hello"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_same_shape(&v, &recorded(10), &["input"]);
    assert_eq!(v["detail"][0]["loc"], json!(["body", "schedule"]));

    // 12, 13, 14, 15: list, one job, unknown job, no runs yet.
    let (s, list) = a.send("GET", &format!("/api/cron/jobs{P}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 4);
    // Item by item, against the recorded job of the same name (the shape
    // rule compares one actual item with every expected one).
    let rec12 = recorded(12);
    for item in list.as_array().unwrap() {
        let twin = rec12
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == item["name"])
            .unwrap_or_else(|| panic!("no recorded twin for {item}"));
        assert_same_shape(item, twin, IGNORE);
    }
    let (s, v) = a
        .send("GET", &format!("/api/cron/jobs/{id}{P}"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_same_shape(&v, &recorded(13), IGNORE);
    let (s, v) = a
        .send("GET", &format!("/api/cron/jobs/no-such-job{P}"), None)
        .await;
    assert_eq!((s, v), (StatusCode::NOT_FOUND, recorded(14)));
    let (s, v) = a
        .send("GET", &format!("/api/cron/jobs/{id}/runs{P}"), None)
        .await;
    assert_eq!((s, v), (StatusCode::OK, recorded(15)));

    // 16, 17: a manual run is synchronous and reports its outcome.
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/trigger{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_same_shape(&v, &recorded(16), IGNORE);
    assert_eq!(v["last_status"], "ok");
    assert!(v["last_run_at"].is_string());
    let (_, v) = a
        .send("GET", &format!("/api/cron/jobs/{id}{P}"), None)
        .await;
    assert_same_shape(&v, &recorded(17), IGNORE);

    // 18: the run is listed as its session.
    let (s, v) = a
        .send("GET", &format!("/api/cron/jobs/{id}/runs{P}"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["limit"], 20);
    // Values we cannot have: a working directory (none), the usage anchor.
    assert_same_shape(&v, &recorded(18), &["cwd"]);
    let row = &v["runs"][0];
    assert_eq!(row["source"], "cron");
    assert_eq!(row["cron_job_id"], id.as_str());
    assert_eq!(row["end_reason"], "cron_complete");
    assert!(row["title"].as_str().unwrap().starts_with("Rapport · "));
    assert!(row["preview"]
        .as_str()
        .unwrap()
        .starts_with("[IMPORTANT: You are running as a scheduled cron job."));
    let session = row["id"].as_str().unwrap().to_owned();

    // 19: and in the session list with its source.
    let (_, v) = a
        .send(
            "GET",
            "/api/profiles/sessions?source=cron&profile=default",
            None,
        )
        .await;
    assert_eq!(v["sessions"][0]["id"], session.as_str());

    // 25: unknown job.
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/no-such-job/trigger{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!((s, v), (StatusCode::NOT_FOUND, recorded(25)));

    // 26, 27: pause; the list shows the latest execution.
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/pause{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_same_shape(&v, &recorded(26), IGNORE);
    assert_eq!(
        (v["enabled"].clone(), v["state"].clone()),
        (json!(false), json!("paused"))
    );
    assert!(v["paused_at"].is_string());
    let (_, list) = a.send("GET", &format!("/api/cron/jobs{P}"), None).await;
    let mine = list
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == id.as_str())
        .unwrap()
        .clone();
    let rec27 = &recorded(27)[0];
    assert_same_shape(&mine, rec27, IGNORE);
    assert_eq!(mine["latest_execution"]["status"], "completed");

    // 28: a manual run of a paused job resumes it first.
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/trigger{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_same_shape(&v, &recorded(28), IGNORE);
    assert_eq!(
        (v["enabled"].clone(), v["state"].clone()),
        (json!(true), json!("scheduled"))
    );
    let (_, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/pause{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(v["state"], "paused");

    // 29: resume.
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/resume{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_same_shape(&v, &recorded(29), IGNORE);
    assert_eq!(
        (v["enabled"].clone(), v["paused_at"].clone()),
        (json!(true), Value::Null)
    );

    // 30, 31, 32: update.
    let (s, v) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/{id}{P}"),
            Some(json!({"updates":{"name":"Renomme","schedule":"every 2h"}})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_same_shape(&v, &recorded(30), IGNORE);
    assert_eq!(v["name"], "Renomme");
    assert_eq!(v["schedule"], recorded(30)["schedule"]);
    let (s, v) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/{id}{P}"),
            Some(json!({"updates":{"schedule":"bogus"}})),
        )
        .await;
    assert_eq!((s, v), (StatusCode::BAD_REQUEST, recorded(31)));
    let (s, v) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/no-such-job{P}"),
            Some(json!({"updates":{"name":"x"}})),
        )
        .await;
    assert_eq!((s, v), (StatusCode::NOT_FOUND, recorded(32)));

    // 33, 34: delete, twice.
    let (s, v) = a
        .send("DELETE", &format!("/api/cron/jobs/{id}{P}"), None)
        .await;
    assert_eq!((s, v), (StatusCode::OK, recorded(33)));
    let (s, v) = a
        .send("DELETE", &format!("/api/cron/jobs/{id}{P}"), None)
        .await;
    assert_eq!((s, v), (StatusCode::NOT_FOUND, recorded(34)));
    // The sessions of its two runs stay (the app: "Chats from its past
    // runs stay").
    let (_, v) = a
        .send(
            "GET",
            "/api/profiles/sessions?source=cron&profile=default",
            None,
        )
        .await;
    assert_eq!(v["total"], 2);
}

#[tokio::test]
async fn triggering_a_job_whose_run_is_live_is_a_conflict() {
    let a = api(
        vec![(
            "job-busy",
            vec![tool_call("w", "write_file", write("b.txt")), text("done")],
        )],
        false,
    )
    .await;
    a.srv
        .state
        .cron
        .set_trigger_wait(Duration::from_millis(200));
    let job = a
        .create(json!({"name":"Busy","prompt":"job-busy","schedule":"every 1h"}))
        .await;
    let id = job["id"].as_str().unwrap();
    // The run parks on its card: the trigger answers after its bounded
    // wait, the job not run yet.
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/trigger{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["last_status"], Value::Null);
    // How long it takes to reach its card depends on the machine.
    let parked = async {
        let state = |runs: Vec<neo_store::CronRun>| runs.first().map(|r| r.state);
        while state(a.srv.state.store.runs_for(id, 5).await.unwrap())
            != Some(CronRunState::WaitingApproval)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), parked)
        .await
        .expect("the run parks on its card");
    // A second one while it is live: the recorded 409.
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/trigger{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(
        v,
        json!({"detail":"Job is already running or was claimed by another scheduler"})
    );
    // The list shows the live run.
    let (_, list) = a.send("GET", &format!("/api/cron/jobs{P}"), None).await;
    assert_eq!(list[0]["live_execution"]["status"], "waiting_approval");
    assert_eq!(a.srv.state.store.runs_for(id, 5).await.unwrap().len(), 1);
}

#[tokio::test]
async fn resume_never_resurrects_a_completed_one_shot() {
    let a = api(vec![], false).await;
    let job = a
        .create(json!({"name":"Once","prompt":"p","schedule":"in 30m"}))
        .await;
    assert_eq!(job["schedule"]["kind"], "once");
    assert_eq!(job["deliver"], "local", "the default target");
    let id = job["id"].as_str().unwrap();
    a.srv.state.store.complete_job(id).await.unwrap();
    let (s, v) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/resume{P}"),
            Some(json!({"profile":"default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["state"], "completed");
    assert_eq!(v["next_run_at"], Value::Null);
}

#[tokio::test]
async fn creation_and_update_validate_their_input() {
    let a = api(vec![], false).await;
    let post = |body: Value| a.send("POST", "/api/cron/jobs", Some(body));
    // Blank prompt: the recorded refusal.
    let (s, v) = post(json!({"name":"x","prompt":"  ","schedule":"every 1h"})).await;
    assert_eq!((s, v), (StatusCode::BAD_REQUEST, recorded(9)));
    // Wrong types and a non-object body are FastAPI 422s.
    let (s, _) = post(json!({"prompt":"p","schedule":5})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = post(json!(["p"])).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // Another profile does not exist.
    let (s, _) = a
        .send(
            "POST",
            "/api/cron/jobs?profile=other",
            Some(json!({"prompt":"p","schedule":"every 1h"})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // A missing name is derived from the prompt.
    let j = a
        .create(json!({"prompt":"Check the mail","schedule":"every 1h"}))
        .await;
    assert_eq!(j["name"], "Check the mail");
    let id = j["id"].as_str().unwrap();
    // `updates` is required; a blank prompt is refused; unknown keys ignored.
    let (s, _) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/{id}"),
            Some(json!({"name":"x"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/{id}"),
            Some(json!({"updates":{"prompt":""}})),
        )
        .await;
    assert_eq!((s, v), (StatusCode::BAD_REQUEST, recorded(9)));
    let (s, v) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/{id}"),
            Some(json!({"updates":{"deliver":"origin","whatever":1}})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["deliver"], "origin");
    // A runs limit is echoed (clamped).
    let (s, v) = a
        .send("GET", &format!("/api/cron/jobs/{id}/runs?limit=5"), None)
        .await;
    assert_eq!((s, v), (StatusCode::OK, json!({"runs": [], "limit": 5})));
}

/// The scheduler wakes up on a change: a job created due soon runs without
/// any periodic tick.
#[tokio::test]
async fn a_new_job_wakes_the_scheduler() {
    let a = api(vec![("job-soon", vec![text("on time")])], true).await;
    let job = a
        .create(json!({"name":"Soon","prompt":"job-soon","schedule":"every 1h"}))
        .await;
    let id = job["id"].as_str().unwrap().to_owned();
    // Bring it forward through the store (the REST API only schedules in
    // the future) and tell the scheduler, as every route does.
    a.srv
        .state
        .store
        .set_next_run(&id, Some(chrono_now_ms() + 200))
        .await
        .unwrap();
    a.srv.state.cron.wake();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let runs = a.srv.state.store.runs_for(&id, 5).await.unwrap();
        if runs
            .first()
            .is_some_and(|r| r.state == CronRunState::Succeeded)
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{runs:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (_, v) = a.send("GET", &format!("/api/cron/jobs/{id}"), None).await;
    assert!(v["scheduler_heartbeat_age_s"].is_number(), "{v}");
}

fn chrono_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

// ------------------------------------------------ trigger of a paused job

/// A job created through the store, then paused `paused_for_ms` ago with
/// its `next_run_at` left where it was (`stale_due`, in the past).
async fn paused_job(a: &Api, prompt: &str, stale_due: i64, paused_at: i64) -> String {
    let st = &a.srv.state.store;
    let job = st
        .create_job(neo_store::NewCronJob {
            name: "Paused".into(),
            prompt: prompt.into(),
            schedule: "every 60m".into(),
            timezone: "UTC".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            // Due only once paused: the loop must never see it enabled
            // and overdue before the trigger.
            next_run_at: None,
        })
        .await
        .unwrap();
    st.set_enabled(&job.id, false, paused_at).await.unwrap();
    st.set_next_run(&job.id, Some(stale_due)).await.unwrap();
    a.srv.state.cron.wake();
    job.id
}

async fn trigger(a: &Api, id: &str) -> (StatusCode, Value) {
    a.send(
        "POST",
        &format!("/api/cron/jobs/{id}/trigger{P}"),
        Some(json!({"profile": "default"})),
    )
    .await
}

/// (a) Paused for 2 h: the trigger runs it exactly once, notes no
/// skipped/missed occurrence, and schedules it in the future again.
#[tokio::test]
async fn triggering_a_job_paused_for_two_hours_runs_it_once() {
    let a = api(
        vec![("job-paused", vec![text("ran"), text("again?")])],
        true,
    )
    .await;
    let two_h = 2 * 3_600_000;
    let id = paused_job(
        &a,
        "job-paused",
        chrono_now_ms() - two_h,
        chrono_now_ms() - two_h,
    )
    .await;
    let (s, v) = trigger(&a, &id).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["last_status"], "ok", "{v}");
    assert_eq!(v["state"], "scheduled");
    // Let the loop look at the jobs again after the run.
    let n = a.srv.state.cron.iterations();
    a.srv.state.cron.wake();
    while a.srv.state.cron.iterations() <= n {
        tokio::task::yield_now().await;
    }
    let runs = a.srv.state.store.runs_for(&id, 10).await.unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].state, CronRunState::Succeeded);
    let job = a.srv.state.store.get_job(&id).await.unwrap();
    assert!(job.next_run_at.unwrap() > chrono_now_ms(), "{job:?}");
    assert_eq!(job.state, neo_store::CronJobState::Scheduled);
}

/// (b) A paused job whose run is live: 409, and the job is STILL paused
/// with its fields unchanged.
#[tokio::test]
async fn a_refused_trigger_leaves_a_paused_job_paused() {
    let a = api(
        vec![(
            "job-live",
            vec![tool_call("w", "write_file", write("p.txt")), text("done")],
        )],
        false,
    )
    .await;
    a.srv
        .state
        .cron
        .set_trigger_wait(Duration::from_millis(100));
    let job = a
        .create(json!({"name":"Live","prompt":"job-live","schedule":"every 1h"}))
        .await;
    let id = job["id"].as_str().unwrap().to_owned();
    let (s, _) = trigger(&a, &id).await;
    assert_eq!(s, StatusCode::OK);
    assert!(a.srv.state.store.runs_for(&id, 5).await.unwrap()[0]
        .state
        .is_live());
    let (s, _) = a
        .send(
            "POST",
            &format!("/api/cron/jobs/{id}/pause{P}"),
            Some(json!({})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let before = a.srv.state.store.get_job(&id).await.unwrap();
    let (s, v) = trigger(&a, &id).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    let after = a.srv.state.store.get_job(&id).await.unwrap();
    assert_eq!(after.state, neo_store::CronJobState::Paused);
    assert!(!after.enabled);
    assert_eq!(after.next_run_at, before.next_run_at);
    assert_eq!(after.paused_at, before.paused_at);
}

/// (c) The loop looking at the jobs while the trigger is under way (made
/// to happen right there through the trigger hook) never starts a second
/// run: the user's trigger gets its run, and nothing is skipped.
#[tokio::test]
async fn a_loop_wake_up_during_trigger_cannot_start_a_second_run() {
    let a = api(vec![("job-race", vec![text("once"), text("twice?")])], true).await;
    let cron = a.srv.state.cron.clone();
    let hook: neo_server::cron::TriggerHook = Arc::new(move || {
        let cron = cron.clone();
        Box::pin(async move {
            let n = cron.iterations();
            cron.wake();
            while cron.iterations() <= n {
                tokio::task::yield_now().await;
            }
        })
    });
    a.srv.state.cron.set_trigger_hook(hook);
    // Due 10 min ago (inside the catch-up window), paused since.
    let ten_min = 10 * 60_000;
    let id = paused_job(
        &a,
        "job-race",
        chrono_now_ms() - ten_min,
        chrono_now_ms() - ten_min,
    )
    .await;
    let (s, v) = trigger(&a, &id).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["last_status"], "ok", "{v}");
    let runs = a.srv.state.store.runs_for(&id, 10).await.unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(a.srv.fake.requests_for("job-race").len(), 1);
}

#[tokio::test]
async fn a_room_is_a_delivery_target_and_a_missing_room_is_refused() {
    let a = api(vec![], false).await;
    a.srv
        .state
        .store
        .create_room(
            "room-1",
            "Daily",
            vec![json!({"member_id": "m1", "profile": "default", "handle": "default"})],
            "neo",
        )
        .await
        .unwrap();
    let (s, v) = a
        .send("GET", &format!("/api/cron/delivery-targets{P}"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    let ids: Vec<&str> = v["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert!(ids.contains(&"room:room-1"), "{ids:?}");
    // A job may deliver to it; a room that does not exist is refused (on creation and on update).
    let job = a
        .create(json!({"name":"R","prompt":"x","schedule":"every 1h","deliver":"room:room-1"}))
        .await;
    assert_eq!(job["deliver"], "room:room-1");
    let (s, _) = a
        .send(
            "POST",
            &format!("/api/cron/jobs{P}"),
            Some(json!({"name":"R","prompt":"x","schedule":"every 1h","deliver":"room:ghost"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let id = job["id"].as_str().unwrap();
    let (s, _) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/{id}{P}"),
            Some(json!({"updates": {"deliver": "room:ghost"}})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn a_job_names_a_shared_workspace_its_profile_is_in() {
    let a = api(vec![], false).await;
    a.srv
        .state
        .store
        .create_shared("default", "work")
        .await
        .unwrap();
    a.srv
        .state
        .store
        .create_shared("coder", "theirs")
        .await
        .unwrap();
    let body = |w: &str| json!({"name":"W","prompt":"x","schedule":"every 1h","workspace": w});
    // Unknown, or owned by a profile the job's profile is not in: refused.
    for bad in ["ghost", "theirs"] {
        let (s, v) = a
            .send("POST", &format!("/api/cron/jobs{P}"), Some(body(bad)))
            .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {v}");
    }
    let job = a.create(body("work")).await;
    assert_eq!(job["workspace"], "work");
    let id = job["id"].as_str().unwrap();
    // It is returned by the list and cleared by an empty value; a bad one on update is refused too.
    let (_, list) = a.send("GET", &format!("/api/cron/jobs{P}"), None).await;
    assert_eq!(list[0]["workspace"], "work");
    let put = |w: &str| json!({"updates": {"workspace": w}});
    let (s, _) = a
        .send(
            "PUT",
            &format!("/api/cron/jobs/{id}{P}"),
            Some(put("theirs")),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v) = a
        .send("PUT", &format!("/api/cron/jobs/{id}{P}"), Some(put("")))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["workspace"].is_null(), "{v}");
}

/// "08:30" means 08:30 where the person is: the caller's zone wins over the server's, on creation and on
/// update, and the job says which one it is read in.
#[tokio::test]
async fn a_job_is_read_in_the_callers_time_zone() {
    let a = api(vec![], false).await;
    let job = a
        .create(
            json!({"name": "n", "prompt": "p", "schedule": "30 8 * * *", "timezone": "Asia/Tokyo"}),
        )
        .await;
    // Our own screens ask for the zone and the scheduler's state; the recorded contract carries neither.
    assert!(job.get("timezone").is_none());
    let (_, rows) = a.send("GET", "/api/cron/jobs?details=1", None).await;
    assert_eq!(rows[0]["timezone"], "Asia/Tokyo");
    assert_eq!(rows[0]["scheduler_enabled"], false);
    let next = job["next_run_at"].as_str().unwrap();
    assert!(
        next.contains("T08:30:00") && next.ends_with("+09:00"),
        "{next}"
    );

    // The zone alone re-reads the same schedule; the schedule alone keeps the job's zone.
    let uri = format!("/api/cron/jobs/{}", job["id"].as_str().unwrap());
    let (st, v) = a
        .send(
            "PUT",
            &uri,
            Some(json!({"updates": {"timezone": "Asia/Kolkata"}})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let next = v["next_run_at"].as_str().unwrap();
    assert!(
        next.contains("T08:30:00") && next.ends_with("+05:30"),
        "{next}"
    );
    let (_, v) = a
        .send(
            "PUT",
            &uri,
            Some(json!({"updates": {"schedule": "0 9 * * *"}})),
        )
        .await;
    let next = v["next_run_at"].as_str().unwrap();
    assert!(
        next.contains("T09:00:00") && next.ends_with("+05:30"),
        "{next}"
    );

    let (st, _) = a
        .send(
            "POST",
            "/api/cron/jobs",
            Some(json!({"prompt": "p", "schedule": "every 1h", "timezone": "Mars/Olympus"})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
}
