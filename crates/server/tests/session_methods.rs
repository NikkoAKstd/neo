//! Session methods and `prompt.submit` over a real WebSocket, with the real
//! agent talking to a scripted fake LLM. Wire shapes are compared with the
//! recordings of the Python server (`tests/contract/recorded/*.jsonl`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use neo_core::{AgentError, RepoError, TurnOutcome};
use neo_server::auth::Identity;
use neo_server::methods::{
    resolve_terminal, BeginError, RegistryError, SessionRegistry, Terminal, TurnEnd, TurnLimiter,
};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::{NewMessage, Role, SessionId, Store};
use neo_testkit::{assert_same_shape, FakeLlm, Scripted};

/// The recorded shapes come from upstream, which has no `info.workspace` (the workspace of the
/// session: an extension of this server, read by the apps that know it): drop it before comparing.
fn without_extensions(result: &serde_json::Value) -> serde_json::Value {
    let mut v = result.clone();
    if let Some(info) = v.get_mut("info").and_then(serde_json::Value::as_object_mut) {
        info.remove("workspace");
    }
    v
}
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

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

fn err_code(f: &Value) -> i64 {
    f["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("not an error: {f}"))
}

fn recorded(file: &str, line: usize) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/{file}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(text.lines().nth(line - 1).unwrap()).unwrap();
    v["frame"].clone()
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

// ---------------------------------------------------------------- shapes

#[tokio::test]
async fn create_then_list_returns_session_in_recorded_shape() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    // recorded: session_create_prompt_stream.jsonl:6
    assert_same_shape(
        &without_extensions(&r["result"]),
        &recorded("session_create_prompt_stream", 6)["result"],
        &[],
    );
    let runtime = r["result"]["session_id"].as_str().unwrap();
    let stored = r["result"]["stored_session_id"].as_str().unwrap();
    assert_eq!(runtime.len(), 8);
    assert!(runtime.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(runtime, stored);
    assert_eq!(r["result"]["info"]["model"], "fake-model");
    assert_eq!(r["result"]["message_count"], 0);

    let l = call(
        &mut c,
        2,
        "session.list",
        json!({"include_hidden": true, "limit": 200}),
    )
    .await;
    // recorded: session_list_resume_title.jsonl:29
    assert_same_shape(
        &l["result"],
        &recorded("session_list_resume_title", 29)["result"],
        &[],
    );
    let sessions = l["result"]["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["id"], stored);
    assert_eq!(sessions[0]["message_count"], 0);
    assert!(sessions[0]["_lineage_root_id"].is_null());
}

#[tokio::test]
async fn prompt_submit_streams_events_in_recorded_order() {
    let srv = start(vec![text(&["Hello ", "from ", "the ", "fake ", "model. "])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "Say hello"}),
    )
    .await;
    let frames = read_until(&mut c, is_session_info_idle).await;

    // The response comes first (recorded: stream.jsonl:8) ...
    assert_eq!(frames[0]["id"], 2);
    assert_same_shape(
        &frames[0]["result"],
        &recorded("session_create_prompt_stream", 8)["result"],
        &[],
    );
    assert_eq!(frames[0]["result"]["status"], "streaming");
    assert_eq!(frames[0]["result"]["user_row_id"], 1);

    // ... then message.start -> message.delta* -> message.complete.
    let core: Vec<&Value> = frames
        .iter()
        .filter(|f| ["message.start", "message.delta", "message.complete"].contains(&etype(f)))
        .collect();
    let kinds: Vec<&str> = core.iter().map(|f| etype(f)).collect();
    assert_eq!(
        kinds,
        vec![
            "message.start",
            "message.delta",
            "message.delta",
            "message.delta",
            "message.delta",
            "message.delta",
            "message.complete"
        ]
    );
    let volatile = ["seq", "turn_id"];
    // recorded: stream.jsonl:12, :17, :23
    assert_same_shape(
        &core[0]["params"],
        &recorded("session_create_prompt_stream", 12)["params"],
        &volatile,
    );
    assert_same_shape(
        &core[1]["params"],
        &recorded("session_create_prompt_stream", 17)["params"],
        &volatile,
    );
    assert_same_shape(
        &core[6]["params"],
        &recorded("session_create_prompt_stream", 23)["params"],
        &volatile,
    );
    for f in &core {
        assert_eq!(f["params"]["session_id"], rt.as_str());
    }
    // Same turn_id everywhere; offsets count UTF-16 units of the text so far.
    let turn = core[0]["params"]["payload"]["turn_id"].as_str().unwrap();
    let offsets: Vec<i64> = core[1..6]
        .iter()
        .map(|f| {
            assert_eq!(f["params"]["payload"]["turn_id"], turn);
            assert_eq!(f["params"]["payload"]["segment"], 0);
            f["params"]["payload"]["offset"].as_i64().unwrap()
        })
        .collect();
    assert_eq!(offsets, vec![0, 6, 11, 15, 20]);
    let done = &core[6]["params"]["payload"];
    assert_eq!(done["text"], "Hello from the fake model."); // trimmed, as recorded
    assert_eq!(done["status"], "complete");
    assert_eq!(done["persisted_turn"]["user_row_id"], 1);
    assert_eq!(done["persisted_turn"]["final_assistant_row_id"], 2);
    assert_eq!(done["usage"]["prompt"], 10);

    // Persisted in the store.
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(msgs[1].content, "Hello from the fake model. ");
    assert!(!msgs[1].interrupted);
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
}

#[tokio::test]
async fn first_prompt_sets_title_from_first_message_and_emits_session_title() {
    let srv = start(vec![text(&["ok"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let long = format!("Première ligne 日本語\nsecond   line {}", "é".repeat(80));
    let frames = run_prompt(&mut c, 2, &rt, &long).await;
    let ev = frames
        .iter()
        .find(|f| is_event(f, "session.title"))
        .expect("session.title");
    // recorded: stream.jsonl:13
    assert_same_shape(
        &ev["params"],
        &recorded("session_create_prompt_stream", 13)["params"],
        &["seq"],
    );
    assert_eq!(ev["params"]["payload"]["session_id"], stored.as_str());
    let title = ev["params"]["payload"]["title"].as_str().unwrap();
    assert_eq!(title.chars().count(), 50);
    assert!(
        title.starts_with("Première ligne 日本語 second line "),
        "{title}"
    );
    let l = call(&mut c, 3, "session.list", json!({})).await;
    assert_eq!(l["result"]["sessions"][0]["title"], title);
    assert_eq!(l["result"]["sessions"][0]["message_count"], 2);
    assert!(l["result"]["sessions"][0]["preview"]
        .as_str()
        .unwrap()
        .starts_with("Première"));
}

// ------------------------------------------------------------ concurrency

// ------------------------------------------------------------ runtime log

type Lines = Arc<std::sync::Mutex<Vec<String>>>;

/// Starts a server whose session layer logs into the returned buffer.
async fn start_logged(
    script: Vec<Scripted>,
    watchdog: Option<neo_server::stats::Watchdog>,
    refusal_interval: Option<Duration>,
) -> (Srv, Lines) {
    let lines: Lines = Arc::default();
    let sink = lines.clone();
    let srv = start_with(script, Duration::ZERO, move |s| {
        let mut layer =
            SessionLayer::with_limits(s.store.clone(), &s.config, s.agent.clone(), 8, 2)
                .with_supervisor(s.supervisor.clone())
                .with_logger(neo_server::log::Logger::with_sink(move |l| {
                    sink.lock().unwrap().push(l.to_owned());
                }));
        if let Some(w) = watchdog {
            layer = layer.with_watchdog(w);
        }
        if let Some(i) = refusal_interval {
            layer = layer.with_refusal_log_interval(i);
        }
        let layer = Arc::new(layer);
        let mut d = neo_server::ws::default_dispatcher();
        neo_server::methods::register(&mut d, layer.clone());
        s.dispatcher = Arc::new(d);
        s.sessions = layer;
    })
    .await;
    (srv, lines)
}

#[tokio::test]
async fn failed_turn_logs_one_fixed_line_without_any_prompt_text() {
    let (srv, lines) = start_logged(vec![Scripted::Status(500)], None, None).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    let secret = "TOPSECRET-PROMPT-7731";
    let frames = run_prompt(&mut c, 2, &rt, secret).await;
    assert!(frames.iter().any(|f| is_event(f, "error")));
    let got = lines.lock().unwrap().clone();
    assert_eq!(
        got,
        vec![format!(
            "neo-server: WARNING turn failed session={rt} class=the provider request failed cause=server_error"
        )]
    );
    for l in &got {
        // The identifier is random: it may hold a "500" of its own.
        let l = l.replace(&rt, "");
        for forbidden in [secret, "127.0.0.1", "fake error", "500"] {
            assert!(!l.contains(forbidden), "{forbidden} leaked: {l}");
        }
    }
}

#[tokio::test]
async fn successful_turn_logs_nothing() {
    let (srv, lines) = start_logged(vec![text(&["ok"])], None, None).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    run_prompt(&mut c, 2, &rt, "hello").await;
    assert!(lines.lock().unwrap().is_empty());
}

#[tokio::test]
async fn watchdog_refusals_are_logged_at_most_once_per_interval() {
    let over = || neo_server::stats::Watchdog::with_reader(1, Arc::new(|| Some(10)));
    let refused = |lines: &Lines| {
        lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("watchdog refused a turn"))
            .count()
    };
    let (srv, lines) = start_logged(vec![], Some(over()), None).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    for id in 2..5 {
        let r = call(
            &mut c,
            id,
            "prompt.submit",
            json!({"session_id": rt, "text": "PRIVATE-TEXT"}),
        )
        .await;
        assert_eq!(err_code(&r), -32001);
    }
    assert_eq!(refused(&lines), 1, "rate limited to one line");
    assert!(!lines.lock().unwrap().iter().any(|l| l.contains("PRIVATE")));

    // Without the rate limit every refusal is logged (the line is emitted).
    let (srv, lines) = start_logged(vec![], Some(over()), Some(Duration::ZERO)).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    for id in 2..5 {
        call(
            &mut c,
            id,
            "prompt.submit",
            json!({"session_id": rt, "text": "x"}),
        )
        .await;
    }
    assert_eq!(refused(&lines), 3);
}

#[tokio::test]
async fn full_registry_answers_overloaded_not_session_busy() {
    let script = vec![text(&["a ", "b ", "c ", "d "])];
    let srv = start_with(script, Duration::from_millis(80), |s| {
        let layer = Arc::new(
            SessionLayer::with_limits(s.store.clone(), &s.config, s.agent.clone(), 1, 2)
                .with_supervisor(s.supervisor.clone()),
        );
        let mut d = neo_server::ws::default_dispatcher();
        neo_server::methods::register(&mut d, layer.clone());
        s.dispatcher = Arc::new(d);
        s.sessions = layer;
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    // The only slot holds a running turn: it cannot be evicted.
    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hold"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming");
    let full = call(
        &mut c,
        3,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    assert_eq!(err_code(&full), -32001);
    assert_eq!(full["error"]["message"], "too many active sessions");
    let _ = read_until(&mut c, is_session_info_idle).await;
}

#[tokio::test]
async fn second_prompt_submit_on_same_session_is_rejected_busy() {
    let script = vec![text(&["a ", "b ", "c ", "d "]), text(&["never"])];
    let srv = start_with(script, Duration::from_millis(80), |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let first = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "one"}),
    )
    .await;
    assert_eq!(first["result"]["status"], "streaming");
    let second = call(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "two"}),
    )
    .await;
    assert_eq!(err_code(&second), -32000);
    assert_eq!(second["error"]["message"], "session busy");
    // The first turn is unaffected and the second prompt was never stored.
    let frames = read_until(&mut c, is_session_info_idle).await;
    assert!(frames.iter().any(|f| is_event(f, "message.complete")));
    let r = call(&mut c, 4, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["message_count"], 2);
    // Once idle, the session accepts a prompt again.
    let third = call(
        &mut c,
        5,
        "prompt.submit",
        json!({"session_id": rt, "text": "three"}),
    )
    .await;
    assert_eq!(third["result"]["status"], "streaming");
    read_until(&mut c, is_session_info_idle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn third_concurrent_turn_waits_when_two_are_running() {
    let script = vec![
        text(&["a ", "b ", "c ", "d "]),
        text(&["a ", "b ", "c ", "d "]),
        text(&["a ", "b "]),
    ];
    let srv = start_with(script, Duration::from_millis(60), |_| {}).await;
    // A slot is free BEFORE the end of its turn is told (see `turn.rs`): on a busy machine the third turn starts in
    // between. Here it always does, so that the test does not depend on the machine.
    srv.state.sessions.set_before_conclude_hook(Arc::new(|| {
        tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(200)))
    }));
    let mut c = connect(&srv).await;
    let mut ids = Vec::new();
    for i in 0..3 {
        ids.push(create(&mut c, i + 1).await.0);
    }
    for (i, rt) in ids.iter().enumerate() {
        send(
            &mut c,
            10 + i as i64,
            "prompt.submit",
            json!({"session_id": rt, "text": "go"}),
        )
        .await;
    }
    // Every submit is answered at once; the third turn then waits for a slot.
    let mut seen = 0;
    let frames = read_until(&mut c, |f| {
        if is_event(f, "message.complete") {
            seen += 1;
        }
        seen == 3
    })
    .await;
    let pos = |pred: &dyn Fn(&Value) -> bool| frames.iter().position(pred).unwrap();
    let first_complete = pos(&|f| is_event(f, "message.complete"));
    for id in [10, 11, 12] {
        assert!(
            pos(&|f| f["id"] == id) < first_complete,
            "submit {id} is answered before any turn ends"
        );
        let r = frames.iter().find(|f| f["id"] == id).unwrap();
        assert_eq!(r["result"]["status"], "streaming");
    }
    // Which turn gets a slot first is up to scheduling; the THIRD one to
    // start must come after one of the two others wrote its whole answer (its
    // `message.complete` may still be on its way).
    let starts: Vec<usize> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| is_event(f, "message.start"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(starts.len(), 3);
    let third_start = starts[2];
    let whole = ids.iter().any(|rt| {
        let text: String = frames[..third_start]
            .iter()
            .filter(|f| is_event(f, "message.delta") && f["params"]["session_id"] == rt.as_str())
            .filter_map(|f| f["params"]["payload"]["text"].as_str())
            .collect();
        text == "a b c d "
    });
    assert!(
        whole,
        "the third turn's first event waits until one of the two running turns finished"
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while srv.state.sessions.limiter.available() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("permits returned");
}

#[tokio::test]
async fn interrupt_stops_running_turn() {
    let chunks: Vec<&str> = vec!["slow "; 30];
    let srv = start_with(vec![text(&chunks)], Duration::from_millis(60), |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "SLOW please"}),
    )
    .await;
    read_until(&mut c, |f| is_event(f, "message.delta")).await;
    let r = call(&mut c, 3, "session.interrupt", json!({"session_id": rt})).await;
    // recorded: session_interrupt.jsonl:18
    assert_eq!(r["result"], recorded("session_interrupt", 18)["result"]);
    let frames = read_until(&mut c, is_session_info_idle).await;
    let done = frames
        .iter()
        .find(|f| is_event(f, "message.complete"))
        .expect("terminal frame");
    // recorded: session_interrupt.jsonl:20
    assert_same_shape(
        &done["params"],
        &recorded("session_interrupt", 20)["params"],
        &["seq"],
    );
    assert_eq!(done["params"]["payload"]["status"], "interrupted");
    assert_eq!(
        done["params"]["payload"]["persisted_turn"]["complete"],
        false
    );
    let partial = done["params"]["payload"]["text"].as_str().unwrap();
    assert!(partial.starts_with("slow") && partial.len() < 30 * 5);
    // The emitted text is trimmed (recorded: "slow" for the delta "slow ")...
    assert_eq!(partial, partial.trim());
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(msgs.len(), 2);
    assert!(msgs[1].interrupted);
    // ...while the persisted partial reply is stored untrimmed.
    assert_eq!(msgs[1].content.trim(), partial);
    assert!(msgs[1].content.ends_with(' '), "{:?}", msgs[1].content);
    // Idle again: interrupting is still answered, and a new prompt is accepted.
    let again = call(&mut c, 4, "session.interrupt", json!({"session_id": rt})).await;
    assert_eq!(again["result"]["status"], "interrupted");
}

// ---------------------------------------------------------------- history

#[tokio::test]
async fn resume_returns_history_from_store() {
    let srv = start(vec![text(&["Hello ", "there"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    run_prompt(&mut c, 2, &rt, "Say hello").await;

    // By stored id (what the app does after a restart) ...
    let r = call(
        &mut c,
        3,
        "session.resume",
        json!({"session_id": stored, "omit_messages": false, "cols": 96, "source": "desktop"}),
    )
    .await;
    // recorded: session_list_resume_title.jsonl:31. Inside `info` only the
    // keys whose value legitimately differs are ignored: `tools` / `skills`
    // (empty here: no tools), `turn_started_at` (null when idle) and
    // `usage` (the recording carries the cumulative usage of its turn; this
    // server reports the zero usage).
    assert_same_shape(
        &without_extensions(&r["result"]),
        &recorded("session_list_resume_title", 31)["result"],
        &["tools", "skills", "turn_started_at", "usage"],
    );
    let res = &r["result"];
    // The ignored `info` keys are still checked for TYPE against the
    // recording (all three are JSON objects there; only values may differ).
    let rec_info = recorded("session_list_resume_title", 31)["result"]["info"].clone();
    for key in ["tools", "skills", "usage"] {
        assert!(rec_info[key].is_object(), "recording: {key}");
        assert!(res["info"][key].is_object(), "info.{key}: {}", res["info"]);
    }
    assert_eq!(
        res["session_id"],
        rt.as_str(),
        "same runtime id as the live session"
    );
    assert_eq!(res["session_key"], stored.as_str());
    assert_eq!(res["resumed"], stored.as_str());
    assert_eq!(res["message_count"], 2);
    assert_eq!(res["messages_omitted"], false);
    assert_eq!(res["running"], false);
    assert_eq!(res["status"], "idle");
    let m = res["messages"].as_array().unwrap();
    assert_eq!(m[0]["role"], "user");
    assert_eq!(m[0]["text"], "Say hello");
    assert_eq!(m[0]["row_id"], 1);
    assert_eq!(m[1]["role"], "assistant");
    assert_eq!(m[1]["text"], "Hello there");
    assert_eq!(m[1]["row_id"], 2);
    assert!(m[1]["timestamp"].is_f64());
    assert_eq!(res["info"]["stored_session_id"], stored.as_str());
    assert_eq!(res["info"]["model"], "fake-model");
    assert_eq!(res["info"]["title"], "Say hello");

    // ... never by the live runtime id (recorded: resume_pending_approval.jsonl:29) ...
    let r = call(
        &mut c,
        4,
        "session.resume",
        json!({"session_id": rt, "omit_messages": true}),
    )
    .await;
    assert_eq!(r["error"], recorded("resume_pending_approval", 29)["error"]);
    // ... and without the messages.
    let r = call(
        &mut c,
        5,
        "session.resume",
        json!({"session_id": stored, "omit_messages": true}),
    )
    .await;
    assert_eq!(r["result"]["messages"], json!([]));
    assert_eq!(r["result"]["messages_omitted"], true);
    assert_eq!(r["result"]["message_count"], 2);

    // A fresh connection resumes the stored session too (new process view).
    let mut c2 = connect(&srv).await;
    let r = call(&mut c2, 1, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["messages"][1]["text"], "Hello there");
}

#[tokio::test]
async fn session_list_is_paginated_and_ordered() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let mut stored = Vec::new();
    for i in 0..3 {
        stored.push(create(&mut c, i + 1).await.1);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let ids = |r: &Value| -> Vec<String> {
        r["result"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let p1 = call(&mut c, 10, "session.list", json!({"limit": 2, "offset": 0})).await;
    let p2 = call(&mut c, 11, "session.list", json!({"limit": 2, "offset": 2})).await;
    assert_eq!(ids(&p1), vec![stored[2].clone(), stored[1].clone()]);
    assert_eq!(ids(&p2), vec![stored[0].clone()]);
    // Bad values are clamped / refused, never a panic.
    let big = call(&mut c, 12, "session.list", json!({"limit": 1_000_000})).await;
    assert_eq!(ids(&big).len(), 3);
    let bad = call(&mut c, 13, "session.list", json!({"limit": "many"})).await;
    assert_eq!(err_code(&bad), -32602);
    let neg = call(&mut c, 14, "session.list", json!({"offset": -1})).await;
    assert_eq!(err_code(&neg), -32602);
}

#[tokio::test]
async fn unicode_title_roundtrips() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let title = "Titre 👨‍👩‍👧‍👦 日本語 e\u{301} مرحبا";
    let r = call(
        &mut c,
        2,
        "session.title",
        json!({"session_id": rt, "title": title}),
    )
    .await;
    // recorded: session_list_resume_title.jsonl:27
    assert_same_shape(
        &r["result"],
        &recorded("session_list_resume_title", 27)["result"],
        &[],
    );
    assert_eq!(r["result"]["title"], title);
    assert_eq!(r["result"]["pending"], false);
    let l = call(&mut c, 3, "session.list", json!({})).await;
    assert_eq!(l["result"]["sessions"][0]["title"], title);
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some(title));
}

#[tokio::test]
async fn nul_in_title_is_rejected() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let r = call(
        &mut c,
        2,
        "session.title",
        json!({"session_id": rt, "title": "a\u{0}b"}),
    )
    .await;
    assert_eq!(err_code(&r), -32602);
    assert!(
        !r.to_string().contains("a\\u0000b"),
        "the title is not echoed"
    );
    let long = "x".repeat(257);
    let r = call(
        &mut c,
        3,
        "session.title",
        json!({"session_id": rt, "title": long}),
    )
    .await;
    assert_eq!(err_code(&r), -32602);
    let r = call(
        &mut c,
        4,
        "session.title",
        json!({"session_id": rt, "title": "   "}),
    )
    .await;
    assert_eq!(err_code(&r), -32602);
    let r = call(
        &mut c,
        5,
        "session.title",
        json!({"session_id": rt, "title": 5}),
    )
    .await;
    assert_eq!(err_code(&r), -32602);
    // Exactly 256 bytes is fine.
    let ok = "y".repeat(256);
    let r = call(
        &mut c,
        6,
        "session.title",
        json!({"session_id": rt, "title": ok}),
    )
    .await;
    assert_eq!(r["result"]["title"], ok.as_str());
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some(ok.as_str()));
}

// ------------------------------------------------------------- validation

#[tokio::test]
async fn oversized_prompt_is_rejected_with_invalid_params() {
    // DEFAULT transport limits: the frame limit (4 MiB) is above the text limit.
    let srv = start(vec![text(&["x"])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let big = "a".repeat(neo_store::MAX_MESSAGE_BYTES + 1);
    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": big}),
    )
    .await;
    assert_eq!(err_code(&r), -32602);
    assert_eq!(r["error"]["message"], "invalid text");
    assert!(r.to_string().len() < 300, "the text is not echoed");
    assert_eq!(
        srv.state
            .store
            .message_count(&SessionId(stored))
            .await
            .unwrap(),
        0
    );
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
    // Empty / NUL / wrong type; the connection stays open throughout.
    for (i, text) in [
        json!(""),
        json!("   "),
        json!("a\u{0}b"),
        json!(7),
        Value::Null,
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(
            &mut c,
            10 + i as i64,
            "prompt.submit",
            json!({"session_id": rt, "text": text}),
        )
        .await;
        assert_eq!(err_code(&r), -32602, "case {i}");
    }
    let r = call(&mut c, 20, "prompt.submit", json!({"session_id": rt})).await;
    assert_eq!(err_code(&r), -32602);
}

#[tokio::test]
async fn prompt_of_exactly_max_bytes_with_escaped_chars_is_accepted_on_the_wire() {
    // 1 MiB of `"`: each is `\"` in JSON, so the frame is ~2 MiB, above the old
    // 1 MiB transport limit, and must still reach the RPC layer.
    let srv = start(vec![text(&["ok"])]).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    let edge = "\"".repeat(neo_store::MAX_MESSAGE_BYTES);
    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": edge}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming", "{}", r["error"]);
    read_until(&mut c, is_session_info_idle).await;
    // One byte more: clean -32602, connection still open and usable.
    let over = "\"".repeat(neo_store::MAX_MESSAGE_BYTES + 1);
    let r = call(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": over}),
    )
    .await;
    assert_eq!(err_code(&r), -32602);
    assert_eq!(r["error"]["message"], "invalid text");
    let l = call(&mut c, 4, "session.list", json!({})).await;
    assert!(l["result"]["sessions"].is_array(), "connection still open");
}

#[tokio::test]
async fn frame_above_transport_limit_closes_with_1009() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    let huge = "a".repeat(neo_server::ws::limits::MAX_TRANSPORT_MESSAGE_BYTES + 1);
    // The server may close while the frame is still being written.
    let frame = json!({"jsonrpc":"2.0","id":2,"method":"prompt.submit","params":{"session_id": rt, "text": huge}});
    let _ = c.send(Message::text(frame.to_string())).await;
    let code = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match c.next().await {
                Some(Ok(Message::Close(f))) => return f.map(|f| u16::from(f.code)),
                Some(Ok(_)) => continue,
                _ => return None,
            }
        }
    })
    .await
    .expect("closed");
    assert_eq!(code, Some(1009));
}

#[tokio::test]
async fn unknown_session_id_returns_error_not_panic() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let bad_ids = [
        json!("deadbeef"),
        json!("20990101_000000_abcdef"),
        json!(""),
        json!("../../etc/passwd"),
        json!("x".repeat(10_000)),
        json!(42),
        Value::Null,
    ];
    let mut id = 1;
    for method in [
        "session.resume",
        "session.title",
        "session.interrupt",
        "prompt.submit",
    ] {
        for sid in &bad_ids {
            id += 1;
            let r = call(
                &mut c,
                id,
                method,
                json!({"session_id": sid, "title": "t", "text": "hi"}),
            )
            .await;
            // Well-formed but unknown: the code/message the app recognises as a
            // lost session; malformed: invalid params.
            let well_formed = matches!(sid.as_str(), Some("deadbeef" | "20990101_000000_abcdef"));
            if well_formed {
                assert_eq!(err_code(&r), 4001, "{method} {sid:.30}");
                assert_eq!(r["error"]["message"], "session not found");
            } else {
                assert_eq!(err_code(&r), -32602, "{method} {sid:.30}");
            }
            assert!(r["error"]["message"].as_str().unwrap().len() < 80);
        }
        id += 1;
        let r = call(&mut c, id, method, json!(null)).await;
        assert_eq!(err_code(&r), -32602, "{method} without params");
    }
    // The connection and the layer are still healthy.
    let (_, _) = create(&mut c, 9999).await;
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
}

// ------------------------------------------------------ events / terminal

#[tokio::test]
async fn seq_is_monotonic_per_session_and_present_in_params() {
    let srv = start(vec![text(&["a ", "b "]), text(&["c ", "d "])]).await;
    let mut c = connect(&srv).await;
    let (rt_a, _) = create(&mut c, 1).await;
    let (rt_b, _) = create(&mut c, 2).await;
    let mut a = run_prompt(&mut c, 3, &rt_a, "one").await;
    a.extend(run_prompt(&mut c, 4, &rt_a, "two").await);
    let mut all = a;
    all.extend(run_prompt(&mut c, 5, &rt_b, "other").await);
    let seqs = |rt: &str| -> Vec<u64> {
        all.iter()
            .filter(|f| f["method"] == "event" && f["params"]["session_id"] == rt)
            .map(|f| {
                assert!(f.get("seq").is_none(), "seq lives inside params: {f}");
                f["params"]["seq"]
                    .as_u64()
                    .unwrap_or_else(|| panic!("no seq: {f}"))
            })
            .collect()
    };
    let (sa, sb) = (seqs(&rt_a), seqs(&rt_b));
    assert!(sa.len() > 10);
    assert_eq!(
        sa,
        (1..=sa.len() as u64).collect::<Vec<_>>(),
        "contiguous across turns"
    );
    assert_eq!(
        sb,
        (1..=sb.len() as u64).collect::<Vec<_>>(),
        "independent per session"
    );
    // Global events: session_id "" and no seq.
    let g = all
        .iter()
        .find(|f| is_event(f, "sessions.changed"))
        .expect("sessions.changed");
    assert_eq!(g["params"]["session_id"], "");
    assert!(g["params"].get("seq").is_none());
}

#[tokio::test]
async fn terminal_frame_is_emitted_when_turn_errors() {
    let srv = start(vec![Scripted::Status(500)]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    let frames = run_prompt(&mut c, 2, &rt, "will fail").await;
    let errors: Vec<&Value> = frames.iter().filter(|f| is_event(f, "error")).collect();
    assert_eq!(errors.len(), 1, "exactly one terminal frame");
    assert!(frames.iter().all(|f| !is_event(f, "message.complete")));
    let p = &errors[0]["params"];
    assert_eq!(p["session_id"], rt.as_str());
    let msg = p["payload"]["message"].as_str().unwrap();
    assert!(
        !msg.is_empty() && !msg.contains("fake error"),
        "no provider body: {msg}"
    );
    assert!(p["seq"].is_u64());
    // The user message is persisted, nothing else; the session is idle again.
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
    assert_eq!(srv.state.sessions.limiter.available(), 2);
}

#[test]
fn resolve_terminal_derives_the_terminal_from_the_return_value() {
    let done = TurnEnd::Returned(Ok(TurnOutcome::Completed {
        assistant_row_id: 7,
        row_ids: vec![7],
        usage: None,
        cut: false,
    }));
    let cut = TurnEnd::Returned(Ok(TurnOutcome::Interrupted {
        assistant_row_id: None,
        row_ids: vec![],
        usage: None,
    }));
    let repo = TurnEnd::Returned(Err(AgentError::Repo(RepoError::Other(
        "secret path".into(),
    ))));
    let panicked = TurnEnd::Panicked;

    // A terminal event seen on the stream always wins (exactly once).
    let seen = Terminal::Error("seen".into());
    assert_eq!(resolve_terminal(Some(seen.clone()), "x", &done), seen);

    // Completed without MessageComplete: complete with the streamed text.
    assert_eq!(
        resolve_terminal(None, "full reply", &done),
        Terminal::Complete {
            text: "full reply".into(),
            usage: None,
            cut: false,
        }
    );
    // Interrupted without the Interrupted event.
    assert_eq!(
        resolve_terminal(None, "par", &cut),
        Terminal::Interrupted { text: "par".into() }
    );
    // Errors and panics: fixed message, nothing from the error leaks.
    for end in [&repo, &panicked] {
        match resolve_terminal(None, "", end) {
            Terminal::Error(m) => {
                assert!(!m.is_empty() && !m.contains("secret"), "{m}");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn events_use_ctx_emit_only() {
    // `Ctx.events` is private (a compile_fail doctest on `Ctx` proves outside
    // code cannot name it); no method source touches a raw sender.
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let dispatch = std::fs::read_to_string(format!("{dir}/ws/dispatch.rs")).unwrap();
    assert!(!dispatch.contains("pub events"));
    for f in [
        "mod",
        "session",
        "prompt",
        "turn",
        "events",
        "registry",
        "limiter",
        "supervisor",
        "sinks",
        "inflight",
    ] {
        let src = std::fs::read_to_string(format!("{dir}/methods/{f}.rs")).unwrap();
        assert!(!src.contains(".events"), "methods/{f}.rs");
        assert!(!src.contains("tokio::spawn"), "methods/{f}.rs");
    }
}

// ------------------------------------------------- registry and limiter

#[test]
fn evict_idle_keeps_a_running_entry_and_drops_idle_ones() {
    let reg = SessionRegistry::new(8);
    let running = reg.ensure("s-run").unwrap();
    let idle1 = reg.ensure("s-i1").unwrap();
    let idle2 = reg.ensure("s-i2").unwrap();
    let guard = reg
        .begin_turn(&running.runtime_id, CancellationToken::new(), String::new())
        .unwrap();
    assert_eq!(reg.evict_idle(), 2);
    assert_eq!(reg.len(), 1);
    assert!(reg.get_runtime(&running.runtime_id).is_some());
    assert!(reg.get_runtime(&idle1.runtime_id).is_none());
    assert!(reg.get_runtime(&idle2.runtime_id).is_none());
    // Still running, still registered under the same stored id.
    assert_eq!(reg.ensure("s-run").unwrap().runtime_id, running.runtime_id);
    drop(guard);
    assert_eq!(reg.evict_idle(), 1, "idle once its turn ended");
    assert!(reg.is_empty());
}

#[test]
fn registry_evicts_idle_sessions_at_cap_and_never_evicts_running_ones() {
    let reg = SessionRegistry::new(3);
    let a = reg.ensure("s-a").unwrap();
    let b = reg.ensure("s-b").unwrap();
    let c = reg.ensure("s-c").unwrap();
    assert_eq!(reg.len(), 3);
    assert_eq!(
        reg.ensure("s-a").unwrap().runtime_id,
        a.runtime_id,
        "idempotent"
    );

    // a is running; b is the least recently used idle entry (a and c touched later).
    let guard = reg
        .begin_turn(&a.runtime_id, CancellationToken::new(), String::new())
        .unwrap();
    reg.get_runtime(&c.runtime_id).unwrap();
    let d = reg.ensure("s-d").unwrap();
    assert_eq!(reg.len(), 3);
    assert!(
        reg.get_runtime(&b.runtime_id).is_none(),
        "LRU idle entry evicted"
    );
    assert!(
        reg.get_runtime(&a.runtime_id).is_some(),
        "running entry kept"
    );
    assert!(reg.get_runtime(&c.runtime_id).is_some());
    assert!(reg.get_runtime(&d.runtime_id).is_some());

    // One turn per session.
    assert_eq!(
        reg.begin_turn(&a.runtime_id, CancellationToken::new(), String::new())
            .err(),
        Some(BeginError::Busy)
    );
    assert_eq!(
        reg.begin_turn("nope", CancellationToken::new(), String::new())
            .err(),
        Some(BeginError::Unknown)
    );

    // Everything running: nothing can be evicted.
    let g2 = reg
        .begin_turn(&c.runtime_id, CancellationToken::new(), String::new())
        .unwrap();
    let g3 = reg
        .begin_turn(&d.runtime_id, CancellationToken::new(), String::new())
        .unwrap();
    assert_eq!(reg.running_count(), 3);
    assert_eq!(reg.ensure("s-e").err(), Some(RegistryError::Full));
    assert_eq!(reg.len(), 3);

    // Dropping a guard makes it evictable again and clears the state.
    drop(guard);
    assert_eq!(reg.running_count(), 2);
    let e = reg.ensure("s-e").unwrap();
    assert!(reg.get_runtime(&a.runtime_id).is_none());
    assert!(reg.get_runtime(&e.runtime_id).is_some());
    drop((g2, g3));
    assert_eq!(reg.running_count(), 0);
}

#[tokio::test]
async fn interrupt_cancels_only_the_running_turn_token() {
    let reg = SessionRegistry::new(4);
    let a = reg.ensure("s-a").unwrap();
    assert!(!reg.interrupt(&a.runtime_id), "nothing running");
    let tok = CancellationToken::new();
    let _g = reg
        .begin_turn(&a.runtime_id, tok.clone(), String::new())
        .unwrap();
    assert!(reg.interrupt(&a.runtime_id));
    assert!(tok.is_cancelled());
    assert!(!reg.interrupt("unknown"));
}

#[tokio::test]
async fn turn_limiter_releases_permit_on_panic_cancel_and_error() {
    let lim = TurnLimiter::new(1);
    let reg = SessionRegistry::new(2);
    let s = reg.ensure("s").unwrap();

    // Panic while holding permit and guard.
    let (l2, r2, rt) = (lim.clone(), reg.clone(), s.runtime_id.clone());
    let h = tokio::spawn(async move {
        let _g = r2
            .begin_turn(&rt, CancellationToken::new(), String::new())
            .unwrap();
        let _p = l2.acquire(&CancellationToken::new()).await.unwrap();
        panic!("boom");
    });
    assert!(h.await.unwrap_err().is_panic());
    assert_eq!(lim.available(), 1);
    assert_eq!(reg.running_count(), 0);

    // Cancellation while waiting for a slot: no slot taken, none leaked.
    let held = lim.acquire(&CancellationToken::new()).await.unwrap();
    assert_eq!(lim.available(), 0);
    let cancel = CancellationToken::new();
    let (l3, c3) = (lim.clone(), cancel.clone());
    let waiter = tokio::spawn(async move { l3.acquire(&c3).await.is_none() });
    tokio::time::sleep(Duration::from_millis(30)).await;
    cancel.cancel();
    assert!(waiter.await.unwrap(), "waiter observed cancellation");
    drop(held);
    assert_eq!(lim.available(), 1);

    // Task abort (connection torn down) while holding permit and guard.
    let (l4, r4, rt) = (lim.clone(), reg.clone(), s.runtime_id.clone());
    let h = tokio::spawn(async move {
        let _g = r4
            .begin_turn(&rt, CancellationToken::new(), String::new())
            .unwrap();
        let _p = l4.acquire(&CancellationToken::new()).await.unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(lim.available(), 0);
    h.abort();
    let _ = h.await;
    assert_eq!(lim.available(), 1);
    assert_eq!(reg.running_count(), 0);

    // Early error return.
    async fn fails(l: &TurnLimiter) -> Result<(), &'static str> {
        let _p = l
            .acquire(&CancellationToken::new())
            .await
            .ok_or("cancelled")?;
        Err("boom")
    }
    assert!(fails(&lim).await.is_err());
    assert_eq!(lim.available(), 1);
}

// ------------------------------------------------ driver-level terminals

use futures::future::BoxFuture;
use neo_core::AgentEvent;
use neo_server::methods::{SessionLayer, TurnRunner};
use tokio::sync::mpsc;

/// A core stub: sends `events`, then returns `ret`.
struct Stub {
    events: Vec<AgentEvent>,
    ret: fn() -> Result<TurnOutcome, AgentError>,
}

impl TurnRunner for Stub {
    fn run_turn_persisted<'a>(
        &'a self,
        _session: &'a str,
        _cancel: CancellationToken,
        events: mpsc::Sender<AgentEvent>,
        _interaction: &'a dyn neo_core::TurnInteraction,
    ) -> BoxFuture<'a, Result<TurnOutcome, AgentError>> {
        Box::pin(async move {
            for e in &self.events {
                let _ = events.send(e.clone()).await;
            }
            (self.ret)()
        })
    }
}

async fn start_stub(stub: Stub) -> Srv {
    start_with(vec![], Duration::ZERO, move |s| {
        let layer = Arc::new(
            SessionLayer::with_runner(s.store.clone(), &s.config, Arc::new(stub), 256, 2)
                .with_supervisor(s.supervisor.clone()),
        );
        let mut d = neo_server::ws::default_dispatcher();
        neo_server::methods::register(&mut d, layer.clone());
        s.dispatcher = Arc::new(d);
        s.sessions = layer;
    })
    .await
}

fn terminals(frames: &[Value]) -> Vec<&Value> {
    frames
        .iter()
        .filter(|f| is_event(f, "message.complete") || is_event(f, "error"))
        .collect()
}

#[tokio::test]
async fn driver_emits_one_complete_when_core_returns_completed_without_the_event() {
    let srv = start_stub(Stub {
        events: vec![
            AgentEvent::MessageStart,
            AgentEvent::MessageDelta("hi ".into()),
            AgentEvent::MessageDelta("there".into()),
        ],
        ret: || {
            Ok(TurnOutcome::Completed {
                assistant_row_id: 0,
                row_ids: vec![0],
                usage: None,
                cut: false,
            })
        },
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    let frames = run_prompt(&mut c, 2, &rt, "hello").await;
    let t = terminals(&frames);
    assert_eq!(t.len(), 1, "exactly one terminal frame");
    let p = &t[0]["params"]["payload"];
    assert_eq!(etype(t[0]), "message.complete");
    assert_eq!(p["status"], "complete");
    assert_eq!(p["text"], "hi there");
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
    assert_eq!(srv.state.sessions.limiter.available(), 2);
}

#[tokio::test]
async fn driver_emits_fixed_storage_error_when_core_fails_without_event() {
    let srv = start_stub(Stub {
        events: vec![],
        ret: || Err(AgentError::Repo(RepoError::Other("secret /path/db".into()))),
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c, 1).await;
    let frames = run_prompt(&mut c, 2, &rt, "hello").await;
    let t = terminals(&frames);
    assert_eq!(t.len(), 1, "exactly one terminal frame");
    assert_eq!(etype(t[0]), "error");
    assert_eq!(t[0]["params"]["payload"]["message"], "storage error");
    assert!(!frames.iter().any(|f| f.to_string().contains("secret")));
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
}

/// Two turns take both slots, a third is submitted and waits for a permit;
/// it is interrupted before it starts. Returns the server, the connection,
/// the third session's runtime id, the `user_row_id` of the response to its
/// `prompt.submit` and the frames of that session up to its idle info.
async fn interrupted_while_waiting_for_a_permit() -> (Srv, Client, String, Value, Vec<Value>) {
    let chunks: Vec<&str> = vec!["slow "; 40];
    let script = vec![
        text(&chunks),
        text(&chunks),
        text(&["never"]),
        text(&["ok"]),
    ];
    let srv = start_with(script, Duration::from_millis(60), |_| {}).await;
    let mut c = connect(&srv).await;
    let mut ids = Vec::new();
    for i in 0..3 {
        ids.push(create(&mut c, i + 1).await.0);
    }
    // Two turns take both slots.
    for (i, rt) in ids[..2].iter().enumerate() {
        send(
            &mut c,
            10 + i as i64,
            "prompt.submit",
            json!({"session_id": rt, "text": "go"}),
        )
        .await;
    }
    let mut starts = 0;
    read_until(&mut c, |f| {
        if is_event(f, "message.start") {
            starts += 1;
        }
        starts == 2
    })
    .await;
    // The third is answered at once, then waits for a slot.
    let r = call(
        &mut c,
        12,
        "prompt.submit",
        json!({"session_id": ids[2], "text": "wait"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming");
    let user_row_id = r["result"]["user_row_id"].clone();
    // It is busy while it waits.
    let busy = call(
        &mut c,
        13,
        "prompt.submit",
        json!({"session_id": ids[2], "text": "again"}),
    )
    .await;
    assert_eq!(err_code(&busy), -32000);
    let r = call(
        &mut c,
        14,
        "session.interrupt",
        json!({"session_id": ids[2]}),
    )
    .await;
    assert_eq!(r["result"]["status"], "interrupted");
    let third = ids[2].clone();
    let mut frames = Vec::new();
    // Until the third session reports idle (the other two keep streaming).
    loop {
        let f = next_json(&mut c).await;
        if f["params"]["session_id"] == third {
            let done = is_session_info_idle(&f);
            frames.push(f);
            if done {
                break;
            }
        }
    }
    (srv, c, third, user_row_id, frames)
}

#[tokio::test]
async fn interrupt_while_waiting_for_a_permit_emits_one_interrupt_frame_and_frees_the_session() {
    let (_srv, mut c, third, user_row_id, frames) = interrupted_while_waiting_for_a_permit().await;
    let t = terminals(&frames);
    assert_eq!(t.len(), 1, "exactly one terminal: {frames:?}");
    assert_eq!(etype(t[0]), "message.complete");
    assert_eq!(t[0]["params"]["payload"]["status"], "interrupted");
    assert!(
        !frames.iter().any(|f| is_event(f, "message.start")),
        "the turn never started"
    );
    // No busy state left: a new submit is accepted.
    let again = call(
        &mut c,
        15,
        "prompt.submit",
        json!({"session_id": third, "text": "retry"}),
    )
    .await;
    assert_eq!(again["result"]["status"], "streaming");
    // Global ids keep increasing: the interrupted turn's user message was
    // stored, the retry gets the next one.
    assert!(again["result"]["user_row_id"].as_i64().unwrap() > user_row_id.as_i64().unwrap());
}

#[tokio::test]
async fn interrupt_while_waiting_for_a_permit_carries_a_numeric_user_row_id() {
    let (srv, _c, third, user_row_id, frames) = interrupted_while_waiting_for_a_permit().await;
    let t = terminals(&frames);
    assert_eq!(t.len(), 1);
    let p = &t[0]["params"]["payload"]["persisted_turn"];
    let id = user_row_id
        .as_i64()
        .expect("numeric user_row_id in the response");
    assert_eq!(p["user_row_id"], id, "numeric, not null: {p}");
    assert_eq!(p["user_row_ids"], json!([id]));
    assert_eq!(
        p["row_ids"],
        json!([id]),
        "no assistant row: nothing streamed"
    );
    // Consistent with what is stored: the user row exists under that id, alone.
    let stored = srv
        .state
        .sessions
        .registry
        .get_runtime(&third)
        .expect("session registered")
        .stored_id;
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].id, id);
    assert_eq!(msgs[0].role, Role::User);
}

// ------------------------------------------------ global ids

async fn add_msg(store: &Store, stored: &str, role: Role, content: String) -> i64 {
    store
        .append_message(
            &SessionId(stored.to_owned()),
            NewMessage {
                role,
                content,
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap()
        .id
}

/// Fills a session so that the ids of the next one cannot be positions.
async fn seed_other_session(srv: &Srv, c: &mut Client, n: usize) -> Vec<i64> {
    let (_, other) = create(c, 900).await;
    let mut ids = Vec::new();
    for i in 0..n {
        let role = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        ids.push(add_msg(&srv.state.store, &other, role, format!("m{i}")).await);
    }
    ids
}

fn row_ids(res: &Value) -> Vec<i64> {
    res["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["row_id"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn user_row_id_is_the_persisted_global_id() {
    let srv = start(vec![text(&["ok "])]).await;
    let mut c = connect(&srv).await;
    let other = seed_other_session(&srv, &mut c, 3).await;
    let (rt, stored) = create(&mut c, 2).await;
    let frames = run_prompt(&mut c, 3, &rt, "hello").await;
    let id = frames[0]["result"]["user_row_id"].as_i64().unwrap();
    assert!(id > other[2], "global, not a position: {id}");
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(msgs[0].id, id, "the response carries the stored row's id");
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(msgs[0].content, "hello");
}

#[tokio::test]
async fn resume_rows_use_global_ids_equal_to_rest_ids() {
    // The store ids are what the REST route serves as `id` (checked against
    // the REST route itself in rest_sessions.rs).
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let other = seed_other_session(&srv, &mut c, 3).await;
    let (_, stored) = create(&mut c, 2).await;
    let a = add_msg(&srv.state.store, &stored, Role::User, "q".into()).await;
    let b = add_msg(&srv.state.store, &stored, Role::Assistant, "a".into()).await;
    let r = call(&mut c, 3, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(row_ids(&r["result"]), [a, b]);
    assert!(a > other[2], "ids are global, not positions");
}

#[tokio::test]
async fn resume_without_omit_returns_last_500_and_reports_omitted() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c, 1).await;
    let mut all = Vec::new();
    for i in 0..600 {
        let role = if i % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        all.push(add_msg(&srv.state.store, &stored, role, format!("m{i}")).await);
    }
    let r = call(&mut c, 2, "session.resume", json!({"session_id": stored})).await;
    let res = &r["result"];
    assert_eq!(row_ids(res), &all[100..], "the LAST 500, chronological");
    assert_eq!(res["messages"][0]["text"], "m100");
    assert_eq!(res["message_count"], 600);
    assert_eq!(res["messages_omitted"], true);
    assert_eq!(res["messages"].as_array().unwrap().len(), 500);
    // omit_messages keeps returning nothing.
    let r = call(
        &mut c,
        3,
        "session.resume",
        json!({"session_id": stored, "omit_messages": true}),
    )
    .await;
    assert_eq!(r["result"]["messages"], json!([]));
    assert_eq!(r["result"]["message_count"], 600);
    assert_eq!(r["result"]["messages_omitted"], true);
}

#[tokio::test]
async fn resume_without_omit_is_also_bounded_by_the_byte_budget() {
    const MIB: usize = 1024 * 1024;
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c, 1).await;
    let mut all = Vec::new();
    for tag in "abcdefghij".chars() {
        let content = format!("{tag}{}", "x".repeat(MIB - 1));
        all.push(add_msg(&srv.state.store, &stored, Role::User, content).await);
    }
    let r = call(&mut c, 2, "session.resume", json!({"session_id": stored})).await;
    let res = &r["result"];
    // 10 MiB against the 8 MiB budget: the 8 NEWEST are kept, in order.
    assert_eq!(row_ids(res), &all[2..]);
    assert_eq!(res["message_count"], 10);
    assert_eq!(res["messages_omitted"], true);
    assert_eq!(res["messages"].as_array().unwrap().len(), 8);
    let first = res["messages"][0]["text"].as_str().unwrap();
    assert!(first.starts_with('c'), "oldest kept is the third");
}

#[tokio::test]
async fn resume_of_a_small_session_omits_nothing() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c, 1).await;
    add_msg(&srv.state.store, &stored, Role::User, "q".into()).await;
    let r = call(&mut c, 2, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["messages_omitted"], false);
}

#[tokio::test]
async fn complete_event_row_ids_match_persisted_ids() {
    let srv = start(vec![text(&["Hello ", "there. "])]).await;
    let mut c = connect(&srv).await;
    seed_other_session(&srv, &mut c, 5).await;
    let (rt, stored) = create(&mut c, 2).await;
    let frames = run_prompt(&mut c, 3, &rt, "hi").await;
    let done = frames
        .iter()
        .find(|f| is_event(f, "message.complete"))
        .unwrap();
    let p = &done["params"]["payload"]["persisted_turn"];
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    let (u, a) = (msgs[0].id, msgs[1].id);
    assert_eq!(msgs[1].role, Role::Assistant);
    assert_eq!(p["row_ids"], json!([u, a]));
    assert_eq!(p["user_row_id"], u);
    assert_eq!(p["user_row_ids"], json!([u]));
    assert_eq!(p["final_assistant_row_id"], a);
    assert_eq!(frames[0]["result"]["user_row_id"], u);
}

#[tokio::test]
async fn interrupted_partial_reply_row_ids_match_persisted_ids() {
    let chunks: Vec<&str> = vec!["slow "; 40];
    let srv = start_with(vec![text(&chunks)], Duration::from_millis(30), |_| {}).await;
    let mut c = connect(&srv).await;
    seed_other_session(&srv, &mut c, 4).await;
    let (rt, stored) = create(&mut c, 2).await;
    send(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    read_until(&mut c, |f| is_event(f, "message.delta")).await;
    send(&mut c, 4, "session.interrupt", json!({"session_id": rt})).await;
    let frames = read_until(&mut c, is_session_info_idle).await;
    let done = frames
        .iter()
        .find(|f| is_event(f, "message.complete"))
        .unwrap();
    assert_eq!(done["params"]["payload"]["status"], "interrupted");
    let p = &done["params"]["payload"]["persisted_turn"];
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(msgs.len(), 2, "user + interrupted partial");
    assert!(msgs[1].interrupted);
    assert_eq!(p["row_ids"], json!([msgs[0].id, msgs[1].id]));
    assert_eq!(p["user_row_id"], msgs[0].id);
}

#[tokio::test]
async fn persist_failure_of_the_user_row_returns_an_rpc_error_and_starts_no_turn() {
    // The failure is staged with a SQLite trigger: SQLite only.
    if neo_store::testing_on_postgres() {
        return;
    }
    let srv = start(vec![text(&["ok "])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c, 1).await;
    // Every insert into `messages` now fails (not a NotFound).
    let db = rusqlite::Connection::open(srv._dir.path().join("neo.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_insert BEFORE INSERT ON messages \
         BEGIN SELECT RAISE(ABORT, 'disk is full'); END;",
    )
    .unwrap();
    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hello"}),
    )
    .await;
    assert!(r.get("result").is_none(), "{r}");
    assert!(!r.to_string().contains("disk is full"), "no leak: {r}");
    // No turn: the guard is released, no slot taken, nothing stored, no event.
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
    assert_eq!(srv.state.sessions.limiter.available(), 2);
    let none = tokio::time::timeout(Duration::from_millis(300), c.next()).await;
    assert!(none.is_err(), "no frame after the error: {none:?}");
    assert_eq!(
        srv.state
            .store
            .message_count(&SessionId(stored.clone()))
            .await
            .unwrap(),
        0
    );
    // The session is usable again once storage works.
    db.execute_batch("DROP TRIGGER no_insert;").unwrap();
    let frames = run_prompt(&mut c, 3, &rt, "hello").await;
    assert_eq!(frames[0]["result"]["status"], "streaming");
    assert!(frames.iter().any(|f| is_event(f, "message.complete")));
}
