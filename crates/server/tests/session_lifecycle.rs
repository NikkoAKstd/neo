//! Cycle de vie des sessions attendu par hermex (`session.delete|most_recent|active_list|close|
//! cwd.set|events.since`, `approval.pending`, `request.answer`), file `queued` et corrections
//! (`session.steer|redirect|branch|undo`) et tâches à côté (`prompt.btw|background`,
//! `session.control`), sur un vrai WebSocket.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const LOGIN: &str = "alice@example.com";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Srv {
    addr: SocketAddr,
    state: AppState,
    _fake: FakeLlm,
    _dir: tempfile::TempDir,
}

fn text(chunks: &[&str]) -> Scripted {
    Scripted::Text(chunks.iter().map(|s| s.to_string()).collect())
}

async fn start(script: Vec<Scripted>) -> Srv {
    start_with(script, Duration::ZERO, |_| {}).await
}

async fn start_with(
    script: Vec<Scripted>,
    delay: Duration,
    tune: impl FnOnce(&mut AppState),
) -> Srv {
    let fake = FakeLlm::start_with_delay(script, delay);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let mut state = AppState::build(store, Arc::new(cfg), dir.path());
    tune(&mut state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        state,
        _fake: fake,
        _dir: dir,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn connect(srv: &Srv) -> Client {
    let id = Identity {
        login: LOGIN.into(),
    };
    let ticket = srv
        .state
        .auth
        .tokens
        .mint_ticket(&id, now())
        .unwrap()
        .as_str()
        .to_owned();
    let url = format!("ws://{}/api/ws?ticket={}", srv.addr, ticket);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ready = next_json(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready");
    c
}

async fn next_json(c: &mut Client) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), c.next())
            .await
            .expect("timed out waiting for a frame")
            .expect("connection ended")
            .expect("ws error");
        match m {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message {other:?}"),
        }
    }
}

async fn send(c: &mut Client, id: i64, method: &str, params: Value) {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
}

/// Sends a request and returns its response frame (events seen meanwhile are
/// dropped).
async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    send(c, id, method, params).await;
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

/// Reads frames until `pred` matches; returns every frame up to and
/// including the match.
async fn read_until(c: &mut Client, mut pred: impl FnMut(&Value) -> bool) -> Vec<Value> {
    let mut out = Vec::new();
    loop {
        let f = next_json(c).await;
        let done = pred(&f);
        out.push(f);
        if done {
            return out;
        }
    }
}

fn etype(f: &Value) -> &str {
    f["params"]["type"].as_str().unwrap_or("")
}

fn is_event(f: &Value, kind: &str) -> bool {
    f["method"] == "event" && etype(f) == kind
}

fn is_session_info_idle(f: &Value) -> bool {
    is_event(f, "session.info") && f["params"]["payload"]["running"] == false
}

async fn create(c: &mut Client, id: i64) -> (String, String) {
    let r = call(
        c,
        id,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    (
        r["result"]["session_id"].as_str().unwrap().to_owned(),
        r["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

/// Runs one prompt to its end; returns the frames up to the final idle `session.info`.
async fn run_prompt(c: &mut Client, id: i64, session: &str, prompt: &str) -> Vec<Value> {
    send(
        c,
        id,
        "prompt.submit",
        json!({"session_id": session, "text": prompt}),
    )
    .await;
    read_until(c, is_session_info_idle).await
}

fn error_code(r: &Value) -> i64 {
    r["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error in {r}"))
}

#[tokio::test]
async fn delete_removes_a_stored_session_and_refuses_an_unknown_one() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = create(&mut c, 1).await;

    let r = call(
        &mut c,
        2,
        "session.delete",
        json!({"session_id": stored, "profile": "default"}),
    )
    .await;
    assert_eq!(r["result"], json!({"deleted": stored}), "{r}");
    let list = call(&mut c, 3, "session.list", json!({})).await;
    let ids: Vec<&str> = list["result"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["id"].as_str())
        .collect();
    assert!(!ids.contains(&stored.as_str()), "{ids:?}");

    let again = call(&mut c, 4, "session.delete", json!({"session_id": stored})).await;
    assert_eq!(error_code(&again), 4001, "{again}");
    let none = call(&mut c, 5, "session.delete", json!({})).await;
    assert_eq!(error_code(&none), -32602, "{none}");
}

#[tokio::test]
async fn delete_refuses_a_session_whose_turn_is_running() {
    let srv = start_with(vec![text(&["slow"])], Duration::from_millis(1500), |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hi"}),
    )
    .await;
    // The response of `prompt.submit` comes first; the turn then waits on the slow model.
    loop {
        let f = next_json(&mut c).await;
        if f.get("id") == Some(&json!(2)) {
            break;
        }
    }
    let r = call(&mut c, 3, "session.delete", json!({"session_id": stored})).await;
    assert_eq!(error_code(&r), 4023, "{r}");

    // While it runs, `session.active_list` reports it.
    let active = call(&mut c, 4, "session.active_list", json!({})).await;
    let rows = active["result"]["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{active}");
    assert_eq!(rows[0]["session_key"], stored);
    assert_eq!(rows[0]["source"], "desktop");
    assert_eq!(rows[0]["id"], rt);
    assert_eq!(rows[0]["status"], "running");
    assert_eq!(rows[0]["waiting_for"], json!(null));
    assert_eq!(rows[0]["profile"], "default");
    assert_eq!(rows[0]["tool"], json!(null), "it only writes");
    assert_eq!(rows[0]["helpers"], 0);
}

#[tokio::test]
async fn most_recent_names_the_latest_session_or_null() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let none = call(&mut c, 1, "session.most_recent", json!({})).await;
    assert_eq!(none["result"], json!({"session_id": null}), "{none}");

    let (_rt, stored) = create(&mut c, 2).await;
    let r = call(
        &mut c,
        3,
        "session.most_recent",
        json!({"profile": "default"}),
    )
    .await;
    assert_eq!(r["result"]["session_id"], stored, "{r}");
    for k in ["title", "started_at", "source"] {
        assert!(r["result"].get(k).is_some(), "{k} missing in {r}");
    }
}

#[tokio::test]
async fn active_list_is_empty_when_nothing_runs() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let _ = create(&mut c, 1).await;
    let r = call(&mut c, 2, "session.active_list", json!({})).await;
    assert_eq!(r["result"], json!({"sessions": []}), "{r}");
}

#[tokio::test]
async fn close_releases_an_idle_runtime_and_ignores_an_unknown_one() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let r = call(&mut c, 2, "session.close", json!({"session_id": rt})).await;
    assert_eq!(r["result"], json!({"closed": true, "messages": []}), "{r}");
    // The runtime id is gone; the stored session stays.
    let again = call(&mut c, 3, "session.close", json!({"session_id": rt})).await;
    assert_eq!(again["result"]["closed"], false, "{again}");
    let resumed = call(&mut c, 4, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(resumed["result"]["resumed"], stored, "{resumed}");
}

#[tokio::test]
async fn cwd_set_updates_the_session_and_refuses_an_empty_cwd() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c, 1).await;
    let r = call(
        &mut c,
        2,
        "session.cwd.set",
        json!({"session_id": rt, "cwd": "/tmp/work"}),
    )
    .await;
    assert_eq!(r["result"]["cwd"], "/tmp/work", "{r}");
    let empty = call(
        &mut c,
        3,
        "session.cwd.set",
        json!({"session_id": rt, "cwd": "  "}),
    )
    .await;
    assert_eq!(error_code(&empty), 4016, "{empty}");
}

#[tokio::test]
async fn events_since_reports_missed_events_as_truncated() {
    let srv = start(vec![text(&["hello"])]).await;
    let addr = srv.addr;
    let _ = addr;
    // The epoch `gateway.ready` announces, read on a connection of our own.
    let id = Identity {
        login: LOGIN.into(),
    };
    let ticket = srv
        .state
        .auth
        .tokens
        .mint_ticket(&id, now())
        .unwrap()
        .as_str()
        .to_owned();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("ws://{}/api/ws?ticket={}", srv.addr, ticket))
            .await
            .unwrap();
    let ready = next_json(&mut c).await;
    let epoch = ready["params"]["payload"]["replay_epoch"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!epoch.is_empty(), "{ready}");

    let (rt, _stored) = create(&mut c, 1).await;
    let fresh = call(
        &mut c,
        2,
        "session.events.since",
        json!({"session_id": rt, "last_seen": 0}),
    )
    .await;
    assert_eq!(fresh["result"]["latest_seq"], 0, "{fresh}");
    assert_eq!(fresh["result"]["truncated"], false);
    assert_eq!(fresh["result"]["epoch"], epoch);
    assert_eq!(fresh["result"]["events"], json!([]));

    let _ = run_prompt(&mut c, 3, &rt, "hi").await;
    let after = call(
        &mut c,
        4,
        "session.events.since",
        json!({"session_id": rt, "last_seen": 0}),
    )
    .await;
    let latest = after["result"]["latest_seq"].as_u64().unwrap();
    assert!(latest > 0, "{after}");
    assert_eq!(after["result"]["truncated"], true);
    let caught_up = call(
        &mut c,
        5,
        "session.events.since",
        json!({"session_id": rt, "last_seen": latest}),
    )
    .await;
    assert_eq!(caught_up["result"]["truncated"], false, "{caught_up}");
    assert_eq!(caught_up["result"]["open_requests"], json!([]));

    let bad = call(
        &mut c,
        6,
        "session.events.since",
        json!({"session_id": rt, "last_seen": "x"}),
    )
    .await;
    assert_eq!(error_code(&bad), -32602, "{bad}");
}

#[tokio::test]
async fn approval_pending_and_request_answer_with_nothing_open() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c, 1).await;
    let r = call(&mut c, 2, "approval.pending", json!({"session_id": rt})).await;
    assert_eq!(r["result"], json!({"approvals": []}), "{r}");

    let gone = call(
        &mut c,
        3,
        "request.answer",
        json!({"id": "srq-nope", "result": {"answer": "x"}}),
    )
    .await;
    assert_eq!(gone["result"], json!({"status": "expired"}), "{gone}");
    let bad = call(&mut c, 4, "request.answer", json!({"id": "srq-nope"})).await;
    assert_eq!(error_code(&bad), 4002, "{bad}");
}

// ------------------------------------------------------------------ queued prompts

/// `(role, content)` of the stored rows, oldest first.
async fn rows(srv: &Srv, stored: &str) -> Vec<(String, String)> {
    srv.state
        .store
        .load_messages(&neo_store::SessionId(stored.to_owned()))
        .await
        .unwrap()
        .into_iter()
        .map(|m| (m.role.as_str().to_owned(), m.content))
        .collect()
}

/// Submits `text` and waits for the response frame.
async fn submit(c: &mut Client, id: i64, rt: &str, text: &str, queued: bool) -> Value {
    let mut p = json!({"session_id": rt, "text": text});
    if queued {
        p["queued"] = json!(true);
    }
    call(c, id, "prompt.submit", p).await
}

/// Reads until `n` turns have completed and the session is idle again.
async fn until_turns_done(c: &mut Client, n: usize) {
    let mut done = 0;
    loop {
        let f = next_json(c).await;
        if is_event(&f, "message.complete") {
            done += 1;
        }
        if done >= n && is_session_info_idle(&f) {
            return;
        }
    }
}

#[tokio::test]
async fn a_queued_prompt_runs_after_the_running_turn() {
    let srv = start_with(
        vec![text(&["first"]), text(&["second"])],
        Duration::from_millis(300),
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let one = submit(&mut c, 2, &rt, "one", true).await;
    assert_eq!(one["result"]["status"], "streaming", "{one}");
    let two = submit(&mut c, 3, &rt, "two", true).await;
    assert_eq!(two["result"], json!({"status": "queued"}), "{two}");
    until_turns_done(&mut c, 2).await;
    let r = rows(&srv, &stored).await;
    let seq: Vec<(&str, &str)> = r.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert_eq!(
        seq,
        [
            ("user", "one"),
            ("assistant", "first"),
            ("user", "two"),
            ("assistant", "second")
        ]
    );
}

#[tokio::test]
async fn prompts_queued_together_run_as_one_turn() {
    let srv = start_with(
        vec![text(&["first"]), text(&["second"])],
        Duration::from_millis(300),
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let _ = submit(&mut c, 2, &rt, "one", true).await;
    for (id, t) in [(3, "a"), (4, "b")] {
        let r = submit(&mut c, id, &rt, t, true).await;
        assert_eq!(r["result"]["status"], "queued", "{r}");
    }
    until_turns_done(&mut c, 2).await;
    let users: Vec<String> = rows(&srv, &stored)
        .await
        .into_iter()
        .filter(|(role, _)| role == "user")
        .map(|(_, content)| content)
        .collect();
    assert_eq!(users, ["one", "a\n\nb"]);
}

#[tokio::test]
async fn a_busy_submit_without_queued_is_still_refused() {
    let srv = start_with(vec![text(&["slow"])], Duration::from_millis(600), |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c, 1).await;
    let _ = submit(&mut c, 2, &rt, "one", false).await;
    let busy = submit(&mut c, 3, &rt, "two", false).await;
    assert_eq!(error_code(&busy), -32000, "{busy}");
}

#[tokio::test]
async fn interrupt_discards_the_queued_prompt() {
    let srv = start_with(
        vec![text(&["slow"]), text(&["never"])],
        Duration::from_millis(400),
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let _ = submit(&mut c, 2, &rt, "one", true).await;
    let q = submit(&mut c, 3, &rt, "later", true).await;
    assert_eq!(q["result"]["status"], "queued", "{q}");
    let stop = call(&mut c, 4, "session.interrupt", json!({"session_id": rt})).await;
    assert_eq!(stop["result"]["status"], "interrupted", "{stop}");
    // Long enough for the drain task to have retried (it polls every second).
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let users: Vec<String> = rows(&srv, &stored)
        .await
        .into_iter()
        .filter(|(role, _)| role == "user")
        .map(|(_, content)| content)
        .collect();
    assert_eq!(users, ["one"], "the queued prompt must not run");
}

#[tokio::test]
async fn resume_reports_the_waiting_prompt() {
    let srv = start_with(
        vec![text(&["slow"]), text(&["next"])],
        Duration::from_millis(500),
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let _ = submit(&mut c, 2, &rt, "one", true).await;
    let _ = submit(&mut c, 3, &rt, "later", true).await;
    let r = call(&mut c, 4, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["queued"], json!({"user": "later"}), "{r}");
    until_turns_done(&mut c, 2).await;
}

// ------------------------------------------------------------------ steer, redirect, branch, undo

/// Polls the stored rows until `pred` holds (at most 10 s) and returns them.
async fn wait_rows(
    srv: &Srv,
    stored: &str,
    pred: impl Fn(&[(String, String)]) -> bool,
) -> Vec<(String, String)> {
    for _ in 0..100 {
        let r = rows(srv, stored).await;
        if pred(&r) {
            return r;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("rows never matched: {:?}", rows(srv, stored).await);
}

fn pairs(r: &[(String, String)]) -> Vec<(&str, &str)> {
    r.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect()
}

#[tokio::test]
async fn undo_removes_the_last_turn_and_nothing_when_there_is_none() {
    let srv = start(vec![text(&["first"]), text(&["second"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let none = call(&mut c, 2, "session.undo", json!({"session_id": rt})).await;
    assert_eq!(none["result"], json!({"removed": 0}), "{none}");

    let _ = run_prompt(&mut c, 3, &rt, "one").await;
    let _ = run_prompt(&mut c, 4, &rt, "two").await;
    let r = call(&mut c, 5, "session.undo", json!({"session_id": rt})).await;
    assert_eq!(r["result"], json!({"removed": 2}), "{r}");
    let left = rows(&srv, &stored).await;
    assert_eq!(pairs(&left), [("user", "one"), ("assistant", "first")]);
    let r = call(&mut c, 6, "session.undo", json!({"session_id": rt})).await;
    assert_eq!(r["result"], json!({"removed": 2}), "{r}");
    assert!(rows(&srv, &stored).await.is_empty());
}

#[tokio::test]
async fn undo_is_refused_while_a_turn_runs() {
    let srv = start_with(vec![text(&["slow"])], Duration::from_millis(600), |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c, 1).await;
    let _ = submit(&mut c, 2, &rt, "one", false).await;
    let r = call(&mut c, 3, "session.undo", json!({"session_id": rt})).await;
    assert_eq!(error_code(&r), 4009, "{r}");
}

#[tokio::test]
async fn branch_copies_the_first_messages_into_a_new_session() {
    let srv = start(vec![text(&["first"]), text(&["second"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let empty = call(&mut c, 2, "session.branch", json!({"session_id": rt})).await;
    assert_eq!(error_code(&empty), 4008, "{empty}");

    let _ = run_prompt(&mut c, 3, &rt, "one").await;
    let _ = run_prompt(&mut c, 4, &rt, "two").await;
    let r = call(
        &mut c,
        5,
        "session.branch",
        json!({"session_id": rt, "name": "fork", "count": 2}),
    )
    .await;
    let res = &r["result"];
    assert_eq!(res["parent"], stored, "{r}");
    assert_eq!(res["title"], "fork");
    assert_eq!(res["message_count"], 2);
    assert_eq!(res["messages"].as_array().unwrap().len(), 2);
    let child = res["stored_session_id"].as_str().unwrap().to_owned();
    assert_ne!(child, stored);
    assert_ne!(res["session_id"], json!(rt));
    assert!(res["info"].is_object());
    assert_eq!(
        pairs(&rows(&srv, &child).await),
        [("user", "one"), ("assistant", "first")]
    );
    // The parent is untouched.
    assert_eq!(rows(&srv, &stored).await.len(), 4);

    // Without `count`: every message.
    let all = call(&mut c, 6, "session.branch", json!({"session_id": rt})).await;
    assert_eq!(all["result"]["message_count"], 4, "{all}");
    // The branch is a session of its own: it resumes.
    let resumed = call(&mut c, 7, "session.resume", json!({"session_id": child})).await;
    assert_eq!(resumed["result"]["resumed"], child, "{resumed}");
}

#[tokio::test]
async fn a_steer_the_turn_never_read_plays_as_the_next_turn() {
    let srv = start_with(
        vec![text(&["first"]), text(&["second"])],
        Duration::from_millis(300),
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;

    let idle = call(
        &mut c,
        2,
        "session.steer",
        json!({"session_id": rt, "text": "x"}),
    )
    .await;
    assert_eq!(
        idle["result"],
        json!({"status": "rejected", "text": "x"}),
        "{idle}"
    );

    let _ = submit(&mut c, 3, &rt, "one", false).await;
    // The model has the request: the loop already read its inbox (before the call), so the text
    // stays unread when this one-call turn ends.
    for _ in 0..100 {
        if !srv._fake.requests().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(srv._fake.requests().len(), 1, "the model call has started");
    let empty = call(
        &mut c,
        4,
        "session.steer",
        json!({"session_id": rt, "text": "  "}),
    )
    .await;
    assert_eq!(error_code(&empty), 4002, "{empty}");
    let r = call(
        &mut c,
        5,
        "session.steer",
        json!({"session_id": rt, "text": "careful"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"status": "queued", "text": "careful"}),
        "{r}"
    );
    // A one-call turn never reads its inbox: the text runs as the next turn.
    let r = wait_rows(&srv, &stored, |r| r.len() >= 4).await;
    assert_eq!(
        pairs(&r),
        [
            ("user", "one"),
            ("assistant", "first"),
            ("user", "careful"),
            ("assistant", "second")
        ]
    );
}

#[tokio::test]
async fn redirect_stops_the_turn_and_plays_the_new_text() {
    let srv = start_with(
        vec![text(&["slow"]), text(&["second"])],
        Duration::from_millis(400),
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let idle = call(
        &mut c,
        2,
        "session.redirect",
        json!({"session_id": rt, "text": "x"}),
    )
    .await;
    assert_eq!(idle["result"]["status"], "rejected", "{idle}");

    let _ = submit(&mut c, 3, &rt, "one", false).await;
    let r = call(
        &mut c,
        4,
        "session.redirect",
        json!({"session_id": rt, "text": "instead"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"status": "redirected", "text": "instead"}),
        "{r}"
    );
    // The interrupted turn ends first; wait for the redirected one to finish.
    let r = wait_rows(&srv, &stored, |r| {
        r.last().is_some_and(|(role, _)| role == "assistant")
    })
    .await;
    let users: Vec<&str> = r
        .iter()
        .filter(|(role, _)| role == "user")
        .map(|(_, c)| c.as_str())
        .collect();
    assert_eq!(users, ["one", "instead"]);
}

// ------------------------------------------------------------------ btw, background, control

#[tokio::test]
async fn btw_answers_over_a_snapshot_without_touching_the_conversation() {
    let srv = start(vec![text(&["first"]), text(&["a quick answer"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let _ = run_prompt(&mut c, 2, &rt, "one").await;
    let before = rows(&srv, &stored).await;

    let empty = call(
        &mut c,
        3,
        "prompt.btw",
        json!({"session_id": rt, "text": " "}),
    )
    .await;
    assert_eq!(error_code(&empty), 4012, "{empty}");
    let r = call(
        &mut c,
        4,
        "prompt.btw",
        json!({"session_id": rt, "text": "why?"}),
    )
    .await;
    let task = r["result"]["task_id"].as_str().expect("task_id").to_owned();
    assert!(task.starts_with("btw_"), "{r}");

    let frames = read_until(&mut c, |f| is_event(f, "btw.complete")).await;
    let done = &frames.last().unwrap()["params"]["payload"];
    assert_eq!(done["task_id"], task);
    assert_eq!(done["question"], "why?");
    assert_eq!(done["text"], "a quick answer");
    // The model saw the conversation and the question; the stored history did not change.
    let seen = srv._fake.requests().last().unwrap()["messages"].to_string();
    assert!(
        seen.contains("one") && seen.contains("first") && seen.contains("why?"),
        "{seen}"
    );
    assert_eq!(rows(&srv, &stored).await, before);
}

#[tokio::test]
async fn background_runs_a_whole_turn_in_a_session_of_its_own() {
    let srv = start(vec![text(&["background result"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    // Attach this connection to the parent so that it receives the completion event.
    let _ = call(&mut c, 2, "session.resume", json!({"session_id": stored})).await;

    let empty = call(&mut c, 3, "prompt.background", json!({"session_id": rt})).await;
    assert_eq!(error_code(&empty), 4012, "{empty}");
    let r = call(
        &mut c,
        4,
        "prompt.background",
        json!({"session_id": rt, "text": "do it"}),
    )
    .await;
    let task = r["result"]["task_id"].as_str().expect("task_id").to_owned();
    assert_ne!(task, stored);

    let frames = read_until(&mut c, |f| is_event(f, "background.complete")).await;
    let done = &frames.last().unwrap()["params"]["payload"];
    assert_eq!(done["task_id"], task);
    assert_eq!(done["text"], "background result");
    // The task is a session of its own, readable like any other.
    assert_eq!(
        pairs(&rows(&srv, &task).await),
        [("user", "do it"), ("assistant", "background result")]
    );
    assert!(
        rows(&srv, &stored).await.is_empty(),
        "the parent is untouched"
    );
}

#[tokio::test]
async fn control_reads_an_empty_snapshot_and_refuses_every_action() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c, 1).await;
    let r = call(&mut c, 2, "session.control.read", json!({"session_id": rt})).await;
    let ctl = &r["result"]["control"];
    assert_eq!(ctl["revision"], "", "{r}");
    assert!(ctl["goal"].is_null() && ctl["loop"].is_null() && ctl["heartbeat"].is_null());

    for (id, params) in [
        (3, json!({"session_id": rt})),
        (4, json!({"session_id": rt, "action": "goal.gate.add"})),
        (5, json!({"session_id": rt, "action": "nope"})),
        (
            6,
            json!({"session_id": rt, "action": "goal.pause", "args": 3}),
        ),
        (7, json!({"session_id": rt, "action": "goal.pause"})),
    ] {
        let r = call(&mut c, id, "session.control", params).await;
        assert_eq!(error_code(&r), 4004, "{r}");
    }
    let gone = call(
        &mut c,
        8,
        "session.control.read",
        json!({"session_id": "nope"}),
    )
    .await;
    assert_eq!(error_code(&gone), 4001, "{gone}");
}
