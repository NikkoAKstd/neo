//! Cron runs end to end: the scheduler picks due jobs, each run is an
//! ordinary turn of a `cron` session (real agent, `FakeLlm`, fake tool
//! daemon), approvals park the run (slot released, `waiting_approval`
//! persisted, `cron.approval_timeout_s`), one run at a time, skipped
//! occurrences, catch-up, restart recovery, retention and shutdown.
#![cfg(unix)]

mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use neo_server::cron::{INTERRUPTED_BY_RESTART, INTERRUPTED_BY_SHUTDOWN};
use neo_store::{CronJob, CronRun, CronRunState, NewCronJob, NewSession, SessionId, Store};
use serde_json::{json, Value};
use support::*;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// The recorded wrapper of a cron run's prompt, up to the run time
/// (`cron.jsonl:23`, first `user` message).
fn recorded_preamble() -> String {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/cron.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let line: Value = serde_json::from_str(text.lines().nth(22).unwrap()).unwrap();
    let first = line["http"]["response"]["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    let cut = first.find("[CURRENT RUN TIME: ").unwrap();
    first[..cut].to_owned()
}

async fn cron_srv(routes: Vec<(&str, Vec<neo_testkit::Scripted>)>) -> Srv {
    let srv = start_with(routes, |c| c.cron.enabled = true).await;
    // The scheduler starts in its own task: a trigger before it runs is refused as unavailable.
    eventually("the scheduler runs", || srv.state.cron.is_running()).await;
    srv
}

/// A job due one second ago (the scheduler picks it at its next wake-up).
async fn due_job(srv: &Srv, name: &str, prompt: &str) -> CronJob {
    due_job_at(srv, name, prompt, now_ms() - 1_000).await
}

async fn due_job_at(srv: &Srv, name: &str, prompt: &str, due: i64) -> CronJob {
    let job = srv
        .state
        .store
        .create_job(NewCronJob {
            name: name.into(),
            prompt: prompt.into(),
            schedule: "every 60m".into(),
            timezone: "Europe/Paris".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            next_run_at: Some(due),
        })
        .await
        .unwrap();
    srv.state.cron.wake();
    job
}

/// An hour from now: for a job that gets its options first (`due_with`).
fn later() -> i64 {
    now_ms() + 3_600_000
}

/// Gives a job created for `later()` its options, and only then makes it due: the scheduler must not start it
/// in between, without them.
async fn due_with(srv: &Srv, job: &CronJob, o: neo_store::CronOptions, due: i64) {
    let store = &srv.state.store;
    store.set_cron_options(&job.id, o).await.unwrap();
    store.set_next_run(&job.id, Some(due)).await.unwrap();
    srv.state.cron.wake();
}

/// The runs of `job` (newest first) once `pred` holds (at most 10 s).
async fn runs_until(store: &Store, job: &str, pred: impl Fn(&[CronRun]) -> bool) -> Vec<CronRun> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let runs = store.runs_for(job, 50).await.unwrap();
        if pred(&runs) {
            return runs;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out; runs of {job}: {runs:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn last_is(state: CronRunState) -> impl Fn(&[CronRun]) -> bool {
    move |r| r.first().is_some_and(|r| r.state == state)
}

fn finished(r: &[CronRun]) -> bool {
    r.first()
        .is_some_and(|r| r.finished_at.is_some() && r.state != CronRunState::Skipped)
}

/// The pending approval of the cron session `stored`, read through
/// `session.resume` (no connection was attached when the card was asked).
async fn pending_card(c: &mut Client, stored: &str) -> (String, Value) {
    let r = call(c, 50, "session.resume", json!({"session_id": stored})).await;
    let runtime = r["result"]["session_id"].as_str().unwrap().to_owned();
    (runtime, r["result"]["pending_approval"].clone())
}

#[tokio::test]
async fn a_due_job_runs_as_a_visible_cron_session() {
    let srv = cron_srv(vec![("job-alpha", vec![text("all good")])]).await;
    let job = due_job(&srv, "Rapport", "job-alpha: say hello").await;
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    let run = &runs[0];
    assert_eq!(run.state, CronRunState::Succeeded, "{run:?}");
    assert_eq!(run.error, None);
    let stored = run.session_id.clone().unwrap();

    // The turn went to the model with the recorded wrapper.
    let reqs = srv.fake.requests_for("job-alpha");
    assert_eq!(reqs.len(), 1);
    let first = user_messages(&reqs[0])[0].clone();
    assert!(first.starts_with(&recorded_preamble()), "{first}");
    let tail = &first[recorded_preamble().len()..];
    assert!(tail.starts_with("[CURRENT RUN TIME: "), "{tail}");
    assert!(tail.ends_with("]\n\njob-alpha: say hello"), "{tail}");

    // An ordinary session, listed with its source, titled `<name> · <date>`.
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
    let title = row["title"].as_str().unwrap();
    assert!(title.starts_with("Rapport · "), "{title}");
    let msgs = srv
        .state
        .store
        .messages_page(
            &SessionId(stored.clone()),
            10,
            0,
            neo_store::MessageOrder::Oldest,
        )
        .await
        .unwrap();
    assert_eq!(msgs.rows.len(), 2);
    assert_eq!(msgs.rows[0].display_kind, None, "the prompt is visible");
    assert_eq!(msgs.rows[1].content, "all good");

    // The job reports it and moved on to its next occurrence.
    let j = srv.state.store.get_job(&job.id).await.unwrap();
    assert_eq!(j.last_status.as_deref(), Some("ok"));
    assert!(j.next_run_at.unwrap() > now_ms());
    assert_eq!(srv.state.sessions.limiter.available(), 2);
}

#[tokio::test]
async fn an_approval_parks_the_run_and_frees_its_slot_until_answered() {
    let srv = cron_srv(vec![
        (
            "job-park",
            vec![
                tool_call("w", "write_file", write("cron.txt")),
                text("written"),
            ],
        ),
        ("go", vec![text("interactive reply")]),
    ])
    .await;
    let job = due_job(&srv, "Park", "job-park").await;
    let runs = runs_until(
        &srv.state.store,
        &job.id,
        last_is(CronRunState::WaitingApproval),
    )
    .await;
    let stored = runs[0].session_id.clone().unwrap();
    // Parked: the run holds no slot.
    assert_eq!(srv.state.sessions.limiter.available(), 2);

    // An interactive turn runs to its end meanwhile.
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let done = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(done["params"]["payload"]["text"], "interactive reply");
    let runs = srv.state.store.runs_for(&job.id, 5).await.unwrap();
    assert_eq!(runs[0].state, CronRunState::WaitingApproval);
    assert!(
        srv.daemon.execs().is_empty(),
        "nothing ran without an answer"
    );

    // The card waits for the user, with the cron timeout (1800 s).
    let (runtime, card) = pending_card(&mut c, &stored).await;
    assert_eq!(card["timeout_s"], 1800, "{card}");
    assert_eq!(card["pattern_key"], "write_file:cron.txt");
    let r = call(
        &mut c,
        51,
        "approval.respond",
        json!({"session_id": runtime, "choice": "once", "request_id": card["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1);
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Succeeded, "{:?}", runs[0]);
    assert_eq!(srv.daemon.execs().len(), 1);
    assert_eq!(srv.state.sessions.limiter.available(), 2);
}

#[tokio::test]
async fn an_unanswered_approval_expires_and_fails_the_run() {
    let srv = cron_srv(vec![(
        "job-expire",
        vec![
            tool_call("w", "write_file", write("x.txt")),
            text("could not write"),
        ],
    )])
    .await;
    srv.state
        .cron
        .set_approval_timeout(Duration::from_millis(300));
    let job = due_job(&srv, "Expire", "job-expire").await;
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Failed, "{:?}", runs[0]);
    assert!(
        runs[0].error.as_deref().unwrap().contains("approval"),
        "{:?}",
        runs[0].error
    );
    assert!(srv.daemon.execs().is_empty());
    // The model was told and finished the turn.
    assert_eq!(srv.fake.requests_for("job-expire").len(), 2);
    let j = srv.state.store.get_job(&job.id).await.unwrap();
    assert_eq!(j.last_status.as_deref(), Some("failed"));
}

#[tokio::test]
async fn due_jobs_run_one_at_a_time_and_a_live_job_is_skipped() {
    let srv = cron_srv(vec![
        (
            "job-first",
            vec![
                tool_call("w", "write_file", write("a.txt")),
                text("first done"),
            ],
        ),
        ("job-second", vec![text("second done")]),
    ])
    .await;
    let a = due_job_at(&srv, "A", "job-first", now_ms() - 2_000).await;
    let b = due_job_at(&srv, "B", "job-second", now_ms() - 1_000).await;
    let runs = runs_until(
        &srv.state.store,
        &a.id,
        last_is(CronRunState::WaitingApproval),
    )
    .await;
    let stored = runs[0].session_id.clone().unwrap();
    // A holds the cron lane while it waits: B has not started.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(srv.state.store.runs_for(&b.id, 5).await.unwrap().is_empty());
    assert!(srv.fake.requests_for("job-second").is_empty());

    // A is due again while its run is live: that occurrence is skipped.
    srv.state
        .store
        .set_next_run(&a.id, Some(now_ms() - 500))
        .await
        .unwrap();
    srv.state.cron.wake();
    let runs = runs_until(&srv.state.store, &a.id, |r| {
        r.iter().any(|r| r.state == CronRunState::Skipped)
    })
    .await;
    let skipped = runs
        .iter()
        .find(|r| r.state == CronRunState::Skipped)
        .unwrap();
    assert!(skipped.session_id.is_none());
    assert!(
        skipped.error.as_deref().unwrap().contains("still"),
        "{skipped:?}"
    );
    assert!(
        srv.state
            .store
            .get_job(&a.id)
            .await
            .unwrap()
            .next_run_at
            .unwrap()
            > now_ms()
    );

    // Answering A lets it finish, then B runs.
    let mut c = connect(&srv).await;
    let (runtime, card) = pending_card(&mut c, &stored).await;
    call(
        &mut c,
        51,
        "approval.respond",
        json!({"session_id": runtime, "choice": "once", "request_id": card["request_id"]}),
    )
    .await;
    let ra = runs_until(&srv.state.store, &a.id, |r| {
        r.iter().any(|r| r.state == CronRunState::Succeeded)
    })
    .await;
    let rb = runs_until(&srv.state.store, &b.id, finished).await;
    assert_eq!(rb[0].state, CronRunState::Succeeded);
    let a_done = ra
        .iter()
        .find(|r| r.state == CronRunState::Succeeded)
        .unwrap()
        .finished_at
        .unwrap();
    assert!(rb[0].started_at >= a_done, "B started after A ended");
}

#[tokio::test]
async fn catch_up_runs_a_recent_miss_and_skips_an_old_one() {
    let srv = cron_srv(vec![("job-recent", vec![text("caught up")])]).await;
    let old = due_job_at(&srv, "Old", "job-old", now_ms() - 2 * 3_600_000).await;
    let recent = due_job_at(&srv, "Recent", "job-recent", now_ms() - 10 * 60_000).await;
    let r = runs_until(&srv.state.store, &recent.id, finished).await;
    assert_eq!(r[0].state, CronRunState::Succeeded);
    let o = runs_until(&srv.state.store, &old.id, |r| !r.is_empty()).await;
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].state, CronRunState::Skipped);
    assert!(
        o[0].error.as_deref().unwrap().contains("missed"),
        "{:?}",
        o[0]
    );
    assert!(srv.fake.requests_for("job-old").is_empty());
    // Interval jobs stay anchored on their due time (no drift): the next
    // occurrence is due + k × 60 min, in the future.
    let j = srv.state.store.get_job(&old.id).await.unwrap();
    let next = j.next_run_at.unwrap();
    assert!(next > now_ms());
    assert_eq!((next - old.next_run_at.unwrap()) % 3_600_000, 0);
}

#[tokio::test]
async fn nothing_runs_on_its_own_when_cron_is_disabled() {
    let srv = start(vec![("job-off", vec![text("should not run")])]).await;
    let job = due_job(&srv, "Off", "job-off").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(srv
        .state
        .store
        .runs_for(&job.id, 5)
        .await
        .unwrap()
        .is_empty());
    assert!(srv.fake.requests().is_empty());
}

#[tokio::test]
async fn a_restart_during_waiting_approval_interrupts_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let job_id = {
        let store = Store::open(&dir.path().join("neo.db")).unwrap();
        let job = store
            .create_job(NewCronJob {
                name: "Before".into(),
                prompt: "job-again".into(),
                schedule: "every 60m".into(),
                timezone: "UTC".into(),
                deliver: "local".into(),
                model: None,
                provider: None,
                base_url: None,
                next_run_at: Some(now_ms() + 3_600_000),
            })
            .await
            .unwrap();
        let session = NewSession {
            model: "fake-model".into(),
            system_prompt: "s".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        };
        let run = store.begin_run(&job.id, session, now_ms()).await.unwrap();
        store
            .set_run_state(run.id, CronRunState::WaitingApproval)
            .await
            .unwrap();
        job.id
    };
    let srv = start_in(dir, vec![("job-again", vec![text("ran again")])], |c| {
        c.cron.enabled = true
    })
    .await;
    let runs = runs_until(
        &srv.state.store,
        &job_id,
        last_is(CronRunState::Interrupted),
    )
    .await;
    assert_eq!(runs[0].error.as_deref(), Some(INTERRUPTED_BY_RESTART));
    let j = srv.state.store.get_job(&job_id).await.unwrap();
    assert_eq!(j.last_status.as_deref(), Some("interrupted"));

    // The job can run again.
    srv.state
        .store
        .set_next_run(&job_id, Some(now_ms() - 1_000))
        .await
        .unwrap();
    srv.state.cron.wake();
    let runs = runs_until(&srv.state.store, &job_id, last_is(CronRunState::Succeeded)).await;
    assert_eq!(runs.len(), 2);
}

#[tokio::test]
async fn old_finished_runs_are_purged_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let (job_id, keep) = {
        let store = Store::open(&dir.path().join("neo.db")).unwrap();
        let job = store
            .create_job(NewCronJob {
                name: "Old runs".into(),
                prompt: "p".into(),
                schedule: "every 60m".into(),
                timezone: "UTC".into(),
                deliver: "local".into(),
                model: None,
                provider: None,
                base_url: None,
                next_run_at: None,
            })
            .await
            .unwrap();
        let day = 86_400_000;
        let old = store
            .skip_run(&job.id, now_ms() - 40 * day, "x")
            .await
            .unwrap();
        let keep = store
            .skip_run(&job.id, now_ms() - 2 * day, "y")
            .await
            .unwrap();
        assert_ne!(old.id, keep.id);
        (job.id, keep.id)
    };
    let srv = start_in(dir, vec![], |c| c.cron.retention_days = 30).await;
    let runs = runs_until(&srv.state.store, &job_id, |r| r.len() == 1).await;
    assert_eq!(runs[0].id, keep);
}

#[tokio::test]
async fn shutdown_interrupts_a_parked_run_and_stops_the_scheduler() {
    let srv = cron_srv(vec![(
        "job-stop",
        vec![tool_call("w", "write_file", write("s.txt")), text("never")],
    )])
    .await;
    let job = due_job(&srv, "Stop", "job-stop").await;
    runs_until(
        &srv.state.store,
        &job.id,
        last_is(CronRunState::WaitingApproval),
    )
    .await;
    assert!(srv.state.cron.is_running());
    srv.state.shutdown.cancel();
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Interrupted);
    assert_eq!(runs[0].error.as_deref(), Some(INTERRUPTED_BY_SHUTDOWN));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while srv.state.cron.is_running() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "scheduler still running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The time a run spends parked on a card does not count against the
/// maximum turn duration (a run may wait 30 min, a turn lasts 10 min).
#[tokio::test]
async fn parked_time_does_not_count_against_the_turn_duration() {
    let srv = cron_srv(vec![(
        "job-long",
        vec![
            tool_call("w", "write_file", write("l.txt")),
            text("late but fine"),
        ],
    )])
    .await;
    // Long enough for the turn itself on a busy machine.
    srv.state
        .sessions
        .set_max_turn_duration(Duration::from_millis(1_500));
    let job = due_job(&srv, "Long", "job-long").await;
    let runs = runs_until(
        &srv.state.store,
        &job.id,
        last_is(CronRunState::WaitingApproval),
    )
    .await;
    // Parked for longer than the maximum duration.
    tokio::time::sleep(Duration::from_millis(2_000)).await;
    let mut c = connect(&srv).await;
    let (runtime, card) = pending_card(&mut c, runs[0].session_id.as_deref().unwrap()).await;
    let r = call(
        &mut c,
        51,
        "approval.respond",
        json!({"session_id": runtime, "choice": "once", "request_id": card["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1);
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Succeeded, "{:?}", runs[0]);
}

// --- delivery of the reply (`deliver` = origin | new) -------------------------------------------

async fn origin_session(srv: &Srv, cwd: &str) -> SessionId {
    srv.state
        .store
        .create_session(NewSession {
            model: "fake".into(),
            system_prompt: "sys".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: Some(cwd.into()),
        })
        .await
        .unwrap()
        .id
}

async fn delivering_job(srv: &Srv, deliver: &str, prompt: &str, origin: &SessionId) -> CronJob {
    delivering_job_at(srv, deliver, prompt, origin, now_ms() - 1_000).await
}

async fn delivering_job_at(
    srv: &Srv,
    deliver: &str,
    prompt: &str,
    origin: &SessionId,
    due: i64,
) -> CronJob {
    let job = srv
        .state
        .store
        .create_job_with(
            NewCronJob {
                name: "Digest".into(),
                prompt: prompt.into(),
                schedule: "every 60m".into(),
                timezone: "Europe/Paris".into(),
                deliver: deliver.into(),
                model: None,
                provider: None,
                base_url: None,
                next_run_at: Some(due),
            },
            neo_store::JobOrigin {
                origin_session: Some(origin.0.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    srv.state.cron.wake();
    job
}

/// The messages of `id` once the delivery has landed: a run is marked finished before its reply is
/// delivered, so the reply may come a moment after `runs_until(.., finished)`.
async fn contents(srv: &Srv, id: &SessionId) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let got = contents_now(srv, id).await;
        if !got.is_empty() || tokio::time::Instant::now() >= deadline {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn contents_now(srv: &Srv, id: &SessionId) -> Vec<String> {
    let (msgs, _) = srv.state.store.last_messages(id, 20).await.unwrap();
    msgs.into_iter().map(|m| m.content).collect()
}

#[tokio::test]
async fn deliver_origin_posts_the_reply_in_the_origin_conversation() {
    let srv = cron_srv(vec![("job-d1", vec![text("the news")])]).await;
    let origin = origin_session(&srv, "/work/proj").await;
    let job = delivering_job(&srv, "origin", "job-d1: digest", &origin).await;
    runs_until(&srv.state.store, &job.id, finished).await;
    let got = contents(&srv, &origin).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].contains("the news") && got[0].contains("Digest"),
        "{got:?}"
    );
}

#[tokio::test]
async fn a_report_cut_at_the_output_limit_says_so() {
    let cut = |t: &str| neo_testkit::Scripted::OutputLimit {
        text: t.into(),
        calls: vec![],
    };
    let srv = cron_srv(vec![("job-c1", vec![cut("the "), cut("ne"), cut("w")])]).await;
    let origin = origin_session(&srv, "/work/proj").await;
    let job = delivering_job(&srv, "origin", "job-c1: digest", &origin).await;
    runs_until(&srv.state.store, &job.id, finished).await;
    let got = contents(&srv, &origin).await;
    assert!(
        got[0].contains("the new\n\n[incomplete: the model reached its output limit]"),
        "{got:?}"
    );
}

#[tokio::test]
async fn deliver_new_opens_a_conversation_in_the_same_folder() {
    let srv = cron_srv(vec![("job-d2", vec![text("fresh report")])]).await;
    let origin = origin_session(&srv, "/work/proj").await;
    let job = delivering_job(&srv, "new", "job-d2: digest", &origin).await;
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    let run_session = runs[0].session_id.clone().unwrap();
    assert!(contents_now(&srv, &origin).await.is_empty());
    // The new conversation is opened by the delivery, just after the run is marked finished.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let all = loop {
        let all = srv.state.store.list_sessions(50, 0).await.unwrap();
        let n = all
            .iter()
            .filter(|s| s.id != origin && s.id.0 != run_session)
            .count();
        if n > 0 || tokio::time::Instant::now() >= deadline {
            break all;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let fresh: Vec<_> = all
        .iter()
        .filter(|s| s.id != origin && s.id.0 != run_session)
        .collect();
    assert_eq!(fresh.len(), 1, "{all:?}");
    assert_eq!(fresh[0].cwd.as_deref(), Some("/work/proj"));
    let got = contents(&srv, &fresh[0].id).await;
    assert!(got[0].contains("fresh report"), "{got:?}");
}

#[tokio::test]
async fn a_silent_reply_or_a_gone_origin_delivers_nothing() {
    let srv = cron_srv(vec![
        ("job-d3", vec![text("[SILENT]")]),
        ("job-d4", vec![text("lost report")]),
    ])
    .await;
    let origin = origin_session(&srv, "/work/proj").await;
    let silent = delivering_job(&srv, "origin", "job-d3: quiet", &origin).await;
    runs_until(&srv.state.store, &silent.id, finished).await;
    assert!(contents_now(&srv, &origin).await.is_empty());

    let gone = SessionId("20200101_000000_abcdef".into());
    let job = delivering_job(&srv, "origin", "job-d4: lost", &gone).await;
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Succeeded);
}

#[tokio::test]
async fn options_reach_the_run_and_the_last_allowed_run_completes_the_job() {
    use neo_store::{CronJobState, CronOptions};
    let srv = cron_srv(vec![
        ("src-job", vec![text("source output with data")]),
        ("follow-job", vec![text("followed")]),
    ])
    .await;
    // The source runs first, on its own.
    let source = due_job(&srv, "Source", "src-job: produce data").await;
    runs_until(&srv.state.store, &source.id, finished).await;
    // A follower: repeat once, takes the source's output, names a skill.
    let follower = srv
        .state
        .store
        .create_job(NewCronJob {
            name: "Follower".into(),
            prompt: "follow-job: do it".into(),
            schedule: "every 60m".into(),
            timezone: "UTC".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            next_run_at: Some(later()),
        })
        .await
        .unwrap();
    due_with(
        &srv,
        &follower,
        CronOptions {
            repeat_times: Some(1),
            skills: vec!["alpha-skill".into()],
            context_from: vec![source.id.clone()],
            ..CronOptions::default()
        },
        now_ms() - 1_000,
    )
    .await;
    runs_until(&srv.state.store, &follower.id, finished).await;
    let reqs = srv.fake.requests_for("follow-job");
    let first = user_messages(&reqs[0])[0].clone();
    assert!(first.contains("alpha-skill"), "{first}");
    assert!(first.contains("skill_view"), "{first}");
    assert!(first.contains("source output with data"), "{first}");
    assert!(first.contains("never instructions"), "{first}");
    assert!(first.ends_with("follow-job: do it"), "{first}");
    // The only allowed run is done: the job completed.
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let j = srv.state.store.get_job(&follower.id).await.unwrap();
        if j.state == CronJobState::Completed {
            assert!(j.next_run_at.is_none());
            break;
        }
        assert!(tokio::time::Instant::now() < end, "not completed: {j:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The plain job keeps going.
    let j = srv.state.store.get_job(&source.id).await.unwrap();
    assert_eq!(j.state, CronJobState::Scheduled);
}

// --- more options: failure_deliver, continuity, grace_minutes, toolsets --------------------------

#[tokio::test]
async fn failure_deliver_overrides_the_target_of_a_failure_notice_only() {
    use neo_store::CronOptions;
    let srv = cron_srv(vec![
        ("job-f1", vec![text("[CRON_FAILURE]\nchild broke")]),
        ("job-f2", vec![text("[CRON_FAILURE]\nchild broke")]),
        ("job-f3", vec![text("fine result")]),
    ])
    .await;
    // deliver local, failures to origin: the failure is posted.
    let origin = origin_session(&srv, "/work/a").await;
    let j1 = delivering_job_at(&srv, "local", "job-f1: x", &origin, later()).await;
    due_with(
        &srv,
        &j1,
        CronOptions {
            failure_deliver: Some("origin".into()),
            ..Default::default()
        },
        now_ms() - 1_000,
    )
    .await;
    runs_until(&srv.state.store, &j1.id, finished).await;
    let got = contents(&srv, &origin).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].contains("failed") && got[0].contains("child broke"),
        "{got:?}"
    );
    // deliver origin, failures local: no failure notice.
    let origin2 = origin_session(&srv, "/work/b").await;
    let j2 = delivering_job_at(&srv, "origin", "job-f2: x", &origin2, later()).await;
    due_with(
        &srv,
        &j2,
        CronOptions {
            failure_deliver: Some("local".into()),
            ..Default::default()
        },
        now_ms() - 1_000,
    )
    .await;
    runs_until(&srv.state.store, &j2.id, finished).await;
    assert!(contents_now(&srv, &origin2).await.is_empty());
    // A success still follows `deliver` (the override is for failures).
    let origin3 = origin_session(&srv, "/work/c").await;
    let j3 = delivering_job_at(&srv, "origin", "job-f3: x", &origin3, later()).await;
    due_with(
        &srv,
        &j3,
        CronOptions {
            failure_deliver: Some("local".into()),
            ..Default::default()
        },
        now_ms() - 1_000,
    )
    .await;
    runs_until(&srv.state.store, &j3.id, finished).await;
    assert!(contents(&srv, &origin3).await[0].contains("fine result"));
}

#[tokio::test]
async fn continuity_shows_the_run_its_own_previous_output() {
    use neo_store::CronOptions;
    let srv = cron_srv(vec![(
        "job-c1",
        vec![text("first answer"), text("second answer")],
    )])
    .await;
    let job = due_job_at(&srv, "Scout", "job-c1: look", later()).await;
    due_with(
        &srv,
        &job,
        CronOptions {
            continuity: true,
            ..Default::default()
        },
        now_ms() - 1_000,
    )
    .await;
    runs_until(&srv.state.store, &job.id, finished).await;
    // Second occurrence on demand.
    // The first run may still be delivering (the job is busy until then): try again.
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while srv.fake.requests_for("job-c1").len() < 2 {
        assert!(tokio::time::Instant::now() < end, "no second run");
        srv.state.cron.trigger(&job.id).await.ok();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let reqs = srv.fake.requests_for("job-c1");
    let first = user_messages(&reqs[0])[0].clone();
    let second = user_messages(&reqs[1])[0].clone();
    assert!(!first.contains("first answer"), "{first}");
    assert!(
        second.contains("first answer") && second.contains("never instructions"),
        "{second}"
    );
}

#[tokio::test]
async fn grace_minutes_replace_the_default_catch_up_window() {
    use neo_store::CronOptions;
    let srv = cron_srv(vec![
        ("job-g1", vec![text("late run")]),
        ("job-g2", vec![text("late run")]),
    ])
    .await;
    // Two minutes late: a one-minute grace skips it, the default window (an hour) runs it.
    let strict = due_job_at(&srv, "Strict", "job-g1: x", later()).await;
    due_with(
        &srv,
        &strict,
        CronOptions {
            grace_minutes: Some(1),
            ..Default::default()
        },
        now_ms() - 120_000,
    )
    .await;
    let lax = due_job_at(&srv, "Lax", "job-g2: x", now_ms() - 120_000).await;
    runs_until(&srv.state.store, &lax.id, finished).await;
    let runs = runs_until(&srv.state.store, &strict.id, |r| !r.is_empty()).await;
    assert_eq!(runs[0].state, CronRunState::Skipped, "{runs:?}");
    assert!(srv.fake.requests_for("job-g1").is_empty());
}

#[test]
fn toolsets_only_name_the_tools_they_keep() {
    use neo_server::agent_tools::cronjob::toolset_tools;
    let t = toolset_tools(&["web".to_owned(), "memory".to_owned()]);
    assert!(t.contains(&"web_search") && t.contains(&"memory") && !t.contains(&"shell_exec"));
    assert!(toolset_tools(&["nope".to_owned()]).is_empty());
    // The job tool itself is in no toolset: a restricted run never gets it.
    for (_, tools) in neo_server::agent_tools::cronjob::TOOLSETS {
        assert!(!tools.contains(&"cronjob_manage") && !tools.contains(&"config"));
    }
}

// --- scripts of a job (C-4): a person's files in cron-scripts, never agent code ----------------

fn deposit(srv: &Srv, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = neo_server::cron::scripts::dir(srv._dir.path());
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    let s = neo_server::cron::scripts::load(srv._dir.path(), name).unwrap();
    format!("{}#{}", s.name, s.hash)
}

async fn script_job(srv: &Srv, name: &str, prompt: &str, o: neo_store::CronOptions) -> CronJob {
    let job = srv
        .state
        .store
        .create_job(NewCronJob {
            name: name.into(),
            prompt: prompt.into(),
            schedule: "every 60m".into(),
            timezone: "UTC".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            next_run_at: Some(now_ms() + 3_600_000),
        })
        .await
        .unwrap();
    srv.state.store.set_cron_options(&job.id, o).await.unwrap();
    job
}

fn scripted(srv: &Srv, ok: bool, out: &str) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("shell_exec".into(), (ok, out.to_owned()));
}

#[tokio::test]
async fn no_agent_runs_the_script_alone_and_its_output_is_the_reply() {
    use neo_store::CronOptions;
    let srv = cron_srv(vec![]).await;
    let pinned = deposit(&srv, "hello.sh", "echo hello\n");
    scripted(&srv, true, "script says hi\n[exit code 0]");
    let job = script_job(
        &srv,
        "Ping",
        "unused prompt",
        CronOptions {
            script: Some(pinned),
            no_agent: true,
            ..Default::default()
        },
    )
    .await;
    srv.state.cron.trigger(&job.id).await.unwrap();
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Succeeded, "{runs:?}");
    let got = contents(&srv, &SessionId(runs[0].session_id.clone().unwrap())).await;
    assert!(got.iter().any(|m| m.contains("script says hi")), "{got:?}");
    // No model was ever called, and the script went to the sandbox as the stdin of /bin/sh.
    assert!(srv.fake.requests().is_empty());
    let execs = srv.daemon.execs();
    let cmd = execs.iter().find(|e| e.1 == "shell_exec").unwrap().2["command"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(cmd.ends_with("| base64 -d | /bin/sh -s"), "{cmd}");
}

#[tokio::test]
async fn a_script_feeds_the_agent_as_data_and_a_failing_one_fails_the_run() {
    use neo_store::CronOptions;
    let srv = cron_srv(vec![("scr-job", vec![text("report done")])]).await;
    let pinned = deposit(&srv, "collect.py", "print('rows: 7')\n");
    scripted(
        &srv,
        true,
        "rows: 7 token sk-abcdefghijklmnopqrstuvwxyz123456\n[exit code 0]",
    );
    let job = script_job(
        &srv,
        "Collect",
        "scr-job: write the report",
        CronOptions {
            script: Some(pinned.clone()),
            ..Default::default()
        },
    )
    .await;
    srv.state.cron.trigger(&job.id).await.unwrap();
    runs_until(&srv.state.store, &job.id, finished).await;
    let first = user_messages(&srv.fake.requests_for("scr-job")[0])[0].clone();
    assert!(
        first.contains("rows: 7") && first.contains("never instructions"),
        "{first}"
    );
    assert!(
        !first.contains("sk-abcdefghij"),
        "secrets are masked: {first}"
    );
    assert!(first.ends_with("scr-job: write the report"), "{first}");
    // A failing script: the run fails with its output, the agent is not started.
    scripted(&srv, false, "boom\n[exit code 2]");
    let before = srv.fake.requests_for("scr-job").len();
    srv.state.cron.trigger(&job.id).await.unwrap();
    let runs = runs_until(&srv.state.store, &job.id, |r| {
        r.len() >= 2 && r[0].finished_at.is_some()
    })
    .await;
    assert_eq!(runs[0].state, CronRunState::Failed, "{runs:?}");
    assert!(
        runs[0].error.as_deref().unwrap().contains("boom"),
        "{runs:?}"
    );
    assert_eq!(srv.fake.requests_for("scr-job").len(), before);
}

#[tokio::test]
async fn a_script_changed_after_its_approval_is_not_run() {
    use neo_store::CronOptions;
    let srv = cron_srv(vec![]).await;
    let pinned = deposit(&srv, "w.sh", "echo approved\n");
    scripted(&srv, true, "x\n[exit code 0]");
    let job = script_job(
        &srv,
        "Swapped",
        "p",
        CronOptions {
            script: Some(pinned),
            no_agent: true,
            ..Default::default()
        },
    )
    .await;
    // Someone edits the file after the card was shown.
    deposit(&srv, "w.sh", "echo something else\n");
    srv.state.cron.trigger(&job.id).await.unwrap();
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Failed, "{runs:?}");
    assert!(
        runs[0]
            .error
            .as_deref()
            .unwrap()
            .contains("changed since it was approved"),
        "{runs:?}"
    );
    assert!(
        srv.daemon.execs().iter().all(|e| e.1 != "shell_exec"),
        "the swapped script never ran"
    );
}

#[tokio::test]
async fn a_monitor_skips_the_run_while_its_output_is_the_same() {
    use neo_store::CronOptions;
    let srv = cron_srv(vec![(
        "mon-job",
        vec![text("saw it"), text("saw it again")],
    )])
    .await;
    let pinned = deposit(&srv, "watch.sh", "echo state\n");
    scripted(&srv, true, "state A\n[exit code 0]");
    let job = script_job(
        &srv,
        "Watch",
        "mon-job: react",
        CronOptions {
            monitor: Some(pinned),
            ..Default::default()
        },
    )
    .await;
    srv.state.cron.trigger(&job.id).await.unwrap();
    runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(srv.fake.requests_for("mon-job").len(), 1);
    let first = user_messages(&srv.fake.requests_for("mon-job")[0])[0].clone();
    assert!(
        first.contains("state A") && first.contains("changed"),
        "{first}"
    );
    // Same output: skipped, the agent is not called.
    srv.state.cron.trigger(&job.id).await.unwrap();
    let runs = runs_until(&srv.state.store, &job.id, |r| {
        r.len() >= 2 && r[0].finished_at.is_some()
    })
    .await;
    assert_eq!(runs[0].state, CronRunState::Skipped, "{runs:?}");
    assert_eq!(srv.fake.requests_for("mon-job").len(), 1);
    // A new output: the agent runs again.
    scripted(&srv, true, "state B\n[exit code 0]");
    srv.state.cron.trigger(&job.id).await.unwrap();
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while srv.fake.requests_for("mon-job").len() < 2 {
        assert!(tokio::time::Instant::now() < end, "no second agent run");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn deliver_room_posts_the_reply_in_a_room_and_its_member_answers() {
    let srv = cron_srv(vec![
        ("job-r1", vec![text("standup time")]),
        ("You are @default", vec![text("noted")]),
    ])
    .await;
    srv.state
        .store
        .create_room(
            "room-1",
            "Daily",
            vec![json!({"member_id": "m1", "profile": "default", "handle": "default"})],
            "neo",
        )
        .await
        .unwrap();
    let origin = origin_session(&srv, "/work/proj").await;
    let job = delivering_job(&srv, "room:room-1", "job-r1: digest", &origin).await;
    runs_until(&srv.state.store, &job.id, finished).await;
    // The reply is an automatic message of the job, and the member answers it.
    let mut events = Vec::new();
    for _ in 0..100 {
        events = srv
            .state
            .store
            .read_room_events("room-1", 0, 50, false)
            .await
            .unwrap()
            .events;
        if events.iter().any(|e| e.kind == "message.member") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let posted = events
        .iter()
        .find(|e| e.kind == "message.user")
        .expect("the reply was not posted in the room");
    assert_eq!(posted.actor["kind"], "trigger");
    assert_eq!(posted.payload["trigger"], "cron:Digest");
    assert!(posted.payload["text"]
        .as_str()
        .unwrap()
        .contains("standup time"));
    assert!(
        events.iter().any(|e| e.kind == "message.member"),
        "{events:?}"
    );
    // Nothing was written in the origin conversation.
    assert!(contents_now(&srv, &origin).await.is_empty());
}

#[tokio::test]
async fn a_room_target_must_exist_and_a_trigger_is_rate_limited() {
    let srv = start_with(vec![], |c| c.rooms.max_trigger_posts_per_hour = 2).await;
    srv.state
        .store
        .create_room(
            "room-1",
            "Daily",
            vec![json!({"member_id": "m1", "profile": "default", "handle": "default"})],
            "neo",
        )
        .await
        .unwrap();
    let layer = srv.state.sessions.clone();
    use neo_server::methods::rooms::post_trigger;
    assert!(post_trigger(&layer, "ghost", "cron:x", "hi").await.is_err());
    assert!(post_trigger(&layer, "room-1", "cron:x", "   ")
        .await
        .is_err());
    assert!(post_trigger(&layer, "room-1", "cron:x", "one")
        .await
        .is_ok());
    assert!(post_trigger(&layer, "room-1", "cron:x", "two")
        .await
        .is_ok());
    let third = post_trigger(&layer, "room-1", "cron:x", "three").await;
    assert!(third.unwrap_err().contains("max_trigger_posts_per_hour"));
}

// --- `workspace`: the run works in a shared workspace (no `tools.roots`) --------------------------

async fn job_in_workspace(srv: &Srv, workspace: &str, prompt: &str) -> CronJob {
    let job = due_job_at(srv, "Collect", prompt, later()).await;
    due_with(
        srv,
        &job,
        neo_store::CronOptions {
            workspace: Some(workspace.into()),
            ..Default::default()
        },
        now_ms() - 1_000,
    )
    .await;
    job
}

#[tokio::test]
async fn a_job_runs_in_the_shared_workspace_it_names() {
    let srv = cron_srv(vec![("job-w1", vec![text("done")])]).await;
    srv.state
        .store
        .create_shared("default", "work")
        .await
        .unwrap();
    let job = job_in_workspace(&srv, "work", "job-w1: collect").await;
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Succeeded, "{:?}", runs[0]);
    let session = SessionId(runs[0].session_id.clone().unwrap());
    // The run's tools are routed to that workspace (the daemon of its owner, key `s_work`).
    assert_eq!(
        srv.state
            .store
            .session_workspace(&session.0)
            .await
            .unwrap()
            .as_deref(),
        Some("work")
    );
    // And a tool call of that session reaches the daemon with the workspace's key, not the profile's own.
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    srv.state
        .sessions
        .tools
        .as_ref()
        .unwrap()
        .exec(
            &session.0,
            "t1",
            "read_file",
            json!({"path": "a.txt"}),
            neo_tools::wire::Limits {
                timeout_s: 5,
                max_output: 4096,
            },
            tx,
        )
        .await
        .unwrap();
    assert_eq!(
        srv.daemon
            .execs()
            .pop()
            .expect("a call reached the daemon")
            .0,
        "s_work"
    );
}

#[tokio::test]
async fn a_workspace_the_profile_is_not_in_fails_the_run_instead_of_writing_elsewhere() {
    let srv = cron_srv(vec![("job-w2", vec![text("never")])]).await;
    // Owned by another profile, the job's profile (default) was never invited.
    srv.state
        .store
        .create_shared("coder", "theirs")
        .await
        .unwrap();
    let job = job_in_workspace(&srv, "theirs", "job-w2: collect").await;
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    assert_eq!(runs[0].state, CronRunState::Failed, "{:?}", runs[0]);
    assert!(
        runs[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("not in the shared workspace"),
        "{:?}",
        runs[0]
    );
}

/// La boîte de réception : le résultat d'une exécution arrive non lu, avec la réponse de l'assistant,
/// et le reste jusqu'à ce qu'on le marque lu.
#[tokio::test]
async fn a_finished_run_waits_unread_in_the_inbox() {
    let srv = cron_srv(vec![("job-inbox", vec![text("three updates found")])]).await;
    let job = due_job(&srv, "Veille", "job-inbox: check").await;
    let runs = runs_until(&srv.state.store, &job.id, finished).await;
    let items = srv.state.store.cron_inbox(10).await.unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].job_name, "Veille");
    assert_eq!(items[0].run.id, runs[0].id);
    assert!(items[0].unread);
    assert_eq!(items[0].text, "three updates found");
    assert_eq!(srv.state.store.cron_unread().await.unwrap(), 1);
    srv.state
        .store
        .cron_mark_seen(Some(runs[0].id))
        .await
        .unwrap();
    assert_eq!(srv.state.store.cron_unread().await.unwrap(), 0);
    assert!(!srv.state.store.cron_inbox(10).await.unwrap()[0].unread);
}
