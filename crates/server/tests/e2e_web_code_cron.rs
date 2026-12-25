//! Acceptance, end to end over a real WebSocket and REST: the real agent
//! with a scripted `FakeLlm`, the real tool client and the REAL daemon
//! connection loop with a fake runner (`support`), so this runs everywhere
//! (the real `python3`/network paths are covered by `e2e_tools.rs` and
//! `verify-isolation.sh`, Linux only).
//!
//! 1. One turn calls `web_fetch`, then `delegate_task` (2 children), then
//!    `execute_code` (a sensitive nested call gets its own card, marked
//!    `via execute_code`); the children's results come back in a delivery
//!    turn.
//! 2. A job created through the REST surface (`/api/cron/jobs`, the app's
//!    way: no `cron.*` RPC) runs as a `cron` session listed in the app.
//! 3. A job whose tool needs an approval parks, then is approved through
//!    `approval.respond` (from another connection) and succeeds.
//! 4. Reconnecting while the run waits republishes its card (in the
//!    `session.resume` result, same request id, never duplicated).
#![cfg(unix)]

mod support;

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_store::{CronRun, CronRunState};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn now_ms() -> i64 {
    now() * 1000
}

async fn rest(srv: &Srv, token: &str, method: &str, uri: &str, body: Option<Value>) -> Value {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = neo_server::router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "{method} {uri}");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn token(srv: &Srv) -> String {
    srv.state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access
}

async fn runs_until(srv: &Srv, job: &str, pred: impl Fn(&CronRun) -> bool) -> Vec<CronRun> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let runs = srv.state.store.runs_for(job, 20).await.unwrap();
        if runs.first().is_some_and(&pred) {
            return runs;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out; runs of {job}: {runs:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Creates a job through REST, then makes it due now (the scheduler wakes).
async fn create_due_job(srv: &Srv, name: &str, prompt: &str) -> String {
    let t = token(srv).await;
    let job = rest(
        srv,
        &t,
        "POST",
        "/api/cron/jobs?profile=default",
        Some(json!({"name": name, "prompt": prompt, "schedule": "every 60m", "deliver": "local"})),
    )
    .await;
    let id = job["id"].as_str().unwrap().to_owned();
    srv.state
        .store
        .set_next_run(&id, Some(now_ms() - 1_000))
        .await
        .unwrap();
    srv.state.cron.wake();
    id
}

async fn answer(c: &mut Client, n: i64, rt: &str, card: &Value) {
    let r = call(
        c,
        100 + n,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

#[tokio::test]
async fn one_turn_fetches_the_web_delegates_to_two_children_and_runs_code() {
    let code = json!([
        {"tool": "read_file", "args": {"path": "a.txt"}},
        {"tool": "write_file", "args": write("out.txt")},
    ])
    .to_string();
    let srv = start(vec![
        ("child A", vec![text("A is done")]),
        ("child B", vec![text("B is done")]),
        (
            "go",
            vec![
                tool_call("w", "web_fetch", json!({"url": "https://example.com/news"})),
                delegate(json!([{"goal": "child A"}, {"goal": "child B"}])),
                tool_call("x", "execute_code", json!({ "code": code })),
                text("Dispatched."),
                text("All done."),
            ],
        ),
    ])
    .await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;

    // The turn: two cards on the way (the script's, then its write), both
    // answered here, until the parent is idle.
    let mut frames = Vec::new();
    let mut cards: Vec<Value> = Vec::new();
    loop {
        let f = next_json(&mut c).await;
        let idle = is_idle(&f);
        if is_card(&f) {
            answer(&mut c, cards.len() as i64, &rt, &f).await;
            cards.push(f.clone());
        }
        frames.push(f);
        if idle {
            break;
        }
    }
    assert_eq!(cards.len(), 2, "{cards:#?}");
    assert_eq!(cards[0]["params"]["pattern_key"], "execute_code");
    assert_eq!(cards[1]["params"]["pattern_key"], "write_file:out.txt");
    let desc = cards[1]["params"]["description"].as_str().unwrap();
    // The card also says what the context read (provenance of approvals): the prefix comes first.
    assert!(desc.contains("via execute_code: "), "{desc}");

    let results: Vec<Value> = frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"].clone())
        .collect();
    let names: Vec<&str> = results
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["web_fetch", "delegate_task", "execute_code"]);
    assert_eq!(results[1]["result"]["status"], "dispatched");
    assert_eq!(results[1]["result"]["count"], 2);
    let page = results[0]["result"].to_string();
    assert!(page.contains("hello from the web"), "{page}");
    let out = results[2]["result"].to_string();
    assert!(out.contains("wrote"), "{out}");

    // Delivery turn with both children's results.
    let tail = read_until(&mut c, |f| is_event(f, "message.complete")).await;
    assert_eq!(
        tail.last().unwrap()["params"]["payload"]["text"],
        "All done."
    );
    let parent = srv.fake.requests_for("go");
    assert_eq!(parent.len(), 5);
    let delivered = user_messages(&parent[4]).join("\n");
    assert!(delivered.contains("A is done"), "{delivered}");
    assert!(delivered.contains("B is done"), "{delivered}");

    // The daemon ran the three tools of the parent and the script's calls,
    // all in the parent's workspace.
    let tools: Vec<String> = srv.daemon.execs().into_iter().map(|e| e.1).collect();
    assert_eq!(
        tools,
        ["web_fetch", "execute_code", "read_file", "write_file"]
    );
    assert!(srv.daemon.execs().iter().all(|e| e.0 == "p_default"));
}

#[tokio::test]
async fn a_job_created_through_rest_runs_and_its_session_is_listed() {
    let srv = start_with(vec![("job-news", vec![text("digest ready")])], |c| {
        c.cron.enabled = true
    })
    .await;
    let id = create_due_job(&srv, "Veille", "job-news: summarize").await;
    let runs = runs_until(&srv, &id, |r| r.finished_at.is_some()).await;
    assert_eq!(runs[0].state, CronRunState::Succeeded, "{:?}", runs[0]);
    let stored = runs[0].session_id.clone().unwrap();

    // The app's views: the REST run list and the session list.
    let t = token(&srv).await;
    let listed = rest(
        &srv,
        &t,
        "GET",
        &format!("/api/cron/jobs/{id}/runs?profile=default"),
        None,
    )
    .await;
    assert!(listed.to_string().contains(&stored), "{listed}");
    let mut c = connect(&srv).await;
    let list = call(&mut c, 3, "session.list", json!({})).await;
    let row = list["result"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == stored.as_str())
        .expect("cron session listed")
        .clone();
    assert_eq!(row["source"], "cron");
    assert!(row["title"].as_str().unwrap().starts_with("Veille · "));
}

#[tokio::test]
async fn a_cron_run_waits_for_its_card_survives_a_reconnect_and_is_approved() {
    let srv = start_with(
        vec![(
            "job-write",
            vec![
                tool_call("w", "write_file", write("cron.txt")),
                text("written"),
            ],
        )],
        |c| c.cron.enabled = true,
    )
    .await;
    let id = create_due_job(&srv, "Ecriture", "job-write").await;
    let runs = runs_until(&srv, &id, |r| r.state == CronRunState::WaitingApproval).await;
    let stored = runs[0].session_id.clone().unwrap();
    assert!(
        srv.daemon.execs().is_empty(),
        "nothing runs before the card"
    );

    // First connection sees the card, then drops.
    let mut c1 = connect(&srv).await;
    let r1 = call(&mut c1, 50, "session.resume", json!({"session_id": stored})).await;
    let card1 = r1["result"]["pending_approval"].clone();
    assert_eq!(card1["pattern_key"], "write_file:cron.txt", "{r1}");
    drop(c1);

    // A new connection: the same card is republished, once.
    let mut c2 = connect(&srv).await;
    let (r2, before) =
        call_frames(&mut c2, 51, "session.resume", json!({"session_id": stored})).await;
    assert!(
        !before.iter().any(is_card),
        "the card must not also be sent as a frame: {before:#?}"
    );
    let res = &r2["result"];
    assert_eq!(res["pending_approval"]["request_id"], card1["request_id"]);
    assert_eq!(res["open_requests"].as_array().unwrap().len(), 1, "{res}");
    let rt = res["session_id"].as_str().unwrap().to_owned();

    // Nor shortly after the response.
    let after = frames_within(&mut c2, Duration::from_millis(300)).await;
    assert!(
        !after.iter().any(is_card),
        "the card must not be re-sent as a frame: {after:#?}"
    );

    // Approved from this connection: the run resumes and succeeds.
    let r = call(
        &mut c2,
        52,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card1["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
    let runs = runs_until(&srv, &id, |r| r.finished_at.is_some()).await;
    assert_eq!(runs[0].state, CronRunState::Succeeded, "{:?}", runs[0]);
    assert_eq!(srv.daemon.execs().len(), 1);
    assert_eq!(srv.state.sessions.limiter.available(), 2);
}
