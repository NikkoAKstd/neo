//! `prompt.submit` parameter handling: `display_kind:"hidden"`, the refusal
//! of unsupported params (shape oracle: the static fixture
//! `rpc.prompt.submit.unsupported_param_refusal`) and benign unknown keys.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::Request;
use futures::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use neo_server::auth::Identity;
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::{Role, SessionId, Store};
use neo_testkit::{assert_same_shape, FakeLlm, Scripted};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt;

const LOGIN: &str = "alice@example.com";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Srv {
    addr: SocketAddr,
    state: AppState,
    fake: FakeLlm,
    _dir: tempfile::TempDir,
}

fn text(chunks: &[&str]) -> Scripted {
    Scripted::Text(chunks.iter().map(|s| s.to_string()).collect())
}

async fn start(script: Vec<Scripted>) -> Srv {
    let fake = FakeLlm::start_with_delay(script, Duration::ZERO);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build(store, Arc::new(cfg), dir.path());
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
        fake,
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

fn is_event(f: &Value, kind: &str) -> bool {
    f["method"] == "event" && f["params"]["type"].as_str() == Some(kind)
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

// ------------------------------------------------------------------ tests

fn fixture() -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/fixtures/rpc.prompt.submit.unsupported_param_refusal.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(&neo_testkit::with_our_names(&text)).unwrap();
    v["frame"].clone()
}

async fn stored_rows(srv: &Srv, stored: &str) -> Vec<neo_store::MessageRecord> {
    srv.state
        .store
        .load_messages(&SessionId(stored.to_owned()))
        .await
        .unwrap()
}

/// Asserts `f` is the recorded refusal for `key`: same shape as the fixture,
/// code 4000, and the fixture's message text with OUR key.
fn assert_refusal(f: &Value, key: &str) {
    let oracle = fixture();
    assert_same_shape(f, &oracle, &["id"]);
    assert_eq!(f["error"]["code"], 4000);
    let expected = oracle["error"]["message"]
        .as_str()
        .unwrap()
        .replace("display_kind", key);
    assert_eq!(f["error"]["message"], expected.as_str());
    // What the app's `refusesUnknownParam` matches on.
    let m = f["error"]["message"].as_str().unwrap();
    assert!(m.contains("invalid params") && m.contains(key));
}

#[tokio::test]
async fn queued_true_on_an_idle_session_runs_the_turn_at_once() {
    // hermex sends `queued: true` with every prompt: idle, it is a plain submit.
    let srv = start(vec![text(&["fine"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hi", "queued": true}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming", "{r}");
    assert!(r["result"]["user_row_id"].is_i64(), "{r}");
    let frames = read_until(&mut c, is_session_info_idle).await;
    assert!(frames.iter().any(|f| is_event(f, "message.complete")));
    assert_eq!(
        stored_rows(&srv, &stored).await.len(),
        2,
        "user + assistant rows"
    );
}

#[tokio::test]
async fn each_unsupported_rewind_param_is_refused_in_the_recorded_shape() {
    // methods_prompt.py `_TRUNCATION_PARAMS`.
    for key in [
        "truncate_before_user_ordinal",
        "truncate_before_row_id",
        "truncate_before_message_id",
    ] {
        let srv = start(vec![text(&["fine"])]).await;
        let mut c = connect(&srv).await;
        let (rt, stored) = create(&mut c, 1).await;
        for (i, value) in [json!(1), json!("x"), json!(0), json!(true)]
            .into_iter()
            .enumerate()
        {
            let r = call(
                &mut c,
                10 + i as i64,
                "prompt.submit",
                json!({"session_id": rt, "text": "hi", key: value}),
            )
            .await;
            assert_refusal(&r, key);
        }
        assert!(stored_rows(&srv, &stored).await.is_empty(), "{key}");
        assert_eq!(srv.state.sessions.registry.running_count(), 0);
        assert!(srv.fake.requests().is_empty());
        // null counts as absent (Python: `is not None`).
        let r = call(
            &mut c,
            99,
            "prompt.submit",
            json!({"session_id": rt, "text": "hi", key: null}),
        )
        .await;
        assert_eq!(r["result"]["status"], "streaming", "{key}: null accepted");
    }
}

#[tokio::test]
async fn queued_false_and_unknown_benign_keys_are_ignored() {
    let srv = start(vec![text(&["a"]), text(&["b"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({
            "session_id": rt, "text": "one", "queued": false, "surface": "app",
            "title_preview": "t", "voice_turn": true, "prompt_id": "p-1",
            "submission_id": "s-1", "profile": "default", "hidden": true, "zzz": {"a": 1}
        }),
    )
    .await;
    let frames = read_until(&mut c, is_session_info_idle).await;
    let resp = frames.iter().find(|f| f["id"] == 2).expect("response");
    assert_eq!(resp["result"]["status"], "streaming");
    assert!(frames.iter().any(|f| is_event(f, "message.complete")));
    let rows = stored_rows(&srv, &stored).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].display_kind, None,
        "`hidden` key is not display_kind"
    );
    // `queued` absent is fine too.
    let frames = run_prompt(&mut c, 3, &rt, "two").await;
    assert!(frames.iter().any(|f| is_event(f, "message.complete")));
}

#[tokio::test]
async fn unknown_display_kind_values_are_ignored() {
    let srv = start((0..5).map(|i| text(&[&format!("r{i}")])).collect()).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let values = [
        json!("HIDDEN"),
        json!("shown"),
        json!(1),
        json!(null),
        json!({}),
    ];
    for (i, v) in values.into_iter().enumerate() {
        send(
            &mut c,
            10 + i as i64,
            "prompt.submit",
            json!({"session_id": rt, "text": format!("m{i}"), "display_kind": v}),
        )
        .await;
        read_until(&mut c, is_session_info_idle).await;
    }
    let rows = stored_rows(&srv, &stored).await;
    let users: Vec<_> = rows.iter().filter(|m| m.role == Role::User).collect();
    assert_eq!(users.len(), 5);
    assert!(users.iter().all(|m| m.display_kind.is_none()), "{users:?}");
}

/// Submits one hidden prompt and waits for its turn to end.
async fn hidden_session(c: &mut Client) -> (String, String) {
    let (rt, stored) = create(c, 1).await;
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "SECRET-HIDDEN", "display_kind": "hidden"}),
    )
    .await;
    read_until(c, is_session_info_idle).await;
    (rt, stored)
}

#[tokio::test]
async fn hidden_prompt_is_persisted_typed_and_excluded_from_preview_but_counted() {
    let srv = start(vec![text(&["reply"])]).await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = hidden_session(&mut c).await;
    let rows = stored_rows(&srv, &stored).await;
    assert_eq!(rows[0].role, Role::User);
    assert_eq!(rows[0].display_kind.as_deref(), Some("hidden"));
    assert_eq!(rows[1].display_kind, None);
    let l = call(&mut c, 3, "session.list", json!({})).await;
    let s = &l["result"]["sessions"][0];
    assert_eq!(s["message_count"], 2, "hidden counts");
    assert!(
        !s["preview"]
            .as_str()
            .unwrap_or("")
            .contains("SECRET-HIDDEN"),
        "{s}"
    );
}

#[tokio::test]
async fn hidden_prompt_is_sent_to_the_model() {
    let srv = start(vec![text(&["reply"])]).await;
    let mut c = connect(&srv).await;
    hidden_session(&mut c).await;
    let reqs = srv.fake.requests();
    assert_eq!(reqs.len(), 1);
    let msgs = reqs[0]["messages"].as_array().unwrap();
    assert!(
        msgs.iter()
            .any(|m| m["role"] == "user" && m["content"] == "SECRET-HIDDEN"),
        "{msgs:?}"
    );
}

#[tokio::test]
async fn hidden_prompt_does_not_set_the_auto_title() {
    let srv = start(vec![text(&["reply"]), text(&["reply2"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "SECRET-HIDDEN", "display_kind": "hidden"}),
    )
    .await;
    let frames = read_until(&mut c, is_session_info_idle).await;
    assert!(!frames.iter().any(|f| is_event(f, "session.title")));
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rec.title, None);
    // The next VISIBLE prompt titles the session.
    let frames = run_prompt(&mut c, 3, &rt, "Visible question").await;
    let ev = frames
        .iter()
        .find(|f| is_event(f, "session.title"))
        .unwrap();
    assert_eq!(ev["params"]["payload"]["title"], "Visible question");
}

#[tokio::test]
async fn hidden_rows_carry_display_kind_in_store_resume_and_rest() {
    let srv = start(vec![text(&["reply"]), text(&["reply2"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = hidden_session(&mut c).await;
    run_prompt(&mut c, 3, &rt, "visible").await;

    // Store layer.
    let ids = stored_rows(&srv, &stored).await;
    assert_eq!(ids[0].display_kind.as_deref(), Some("hidden"));

    // Public RPC surface: `session.resume` over the real WebSocket emits the
    // key only for hidden rows.
    let r = call(&mut c, 4, "session.resume", json!({"session_id": stored})).await;
    let rows = r["result"]["messages"].as_array().unwrap();
    assert_eq!(rows[0]["text"], "SECRET-HIDDEN");
    assert_eq!(rows[0]["display_kind"], "hidden");
    for row in &rows[1..] {
        assert!(row.get("display_kind").is_none(), "only hidden rows: {row}");
    }
    assert_eq!(r["result"]["message_count"], 4);

    // Public REST surface: Bearer `GET /api/sessions/{id}/messages` always
    // emits the key (null for visible rows).
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/sessions/{stored}/messages?limit=120&offset=0&order=oldest&include_compacted=true&inline_images=false&profile=default"
                ))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let rows = body["messages"].as_array().expect("messages array");
    assert_eq!(rows[0]["content"], "SECRET-HIDDEN", "{body}");
    assert_eq!(rows[0]["display_kind"], "hidden");
    for row in &rows[1..] {
        assert!(
            row.get("display_kind").is_some_and(Value::is_null),
            "visible rows carry a null key: {row}"
        );
    }
}

/// A planned restart: what is written meanwhile is kept, then handled once by the next start.
#[tokio::test]
async fn a_message_sent_while_a_restart_waits_is_kept_and_handled_once() {
    let srv = start(vec![text(&["after the restart"])]).await;
    let mut c = connect(&srv).await;
    let (live, stored) = create(&mut c, 1).await;
    let m = srv.state.sessions.maintenance.get().unwrap().clone();
    m.start(Duration::from_secs(60));

    let params = json!({"session_id": live, "text": "hello"});
    let r = call(&mut c, 2, "prompt.submit", params).await;
    assert_eq!(r["result"]["status"], "held", "{r}");
    assert!(srv.fake.requests().is_empty(), "no turn started");
    // The restart is called off (a real one reads the same file at start).
    srv.state.sessions.replay_held(m.cancel());
    read_until(&mut c, is_session_info_idle).await;
    assert_eq!(srv.fake.requests().len(), 1);
    assert!(m.take_held().is_empty());
}
