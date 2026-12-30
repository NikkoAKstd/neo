//! Tool configuration and assembly: tools absent without a daemon or when
//! disabled (visible in `/api/status`), tools frozen at session creation,
//! `model.options` / `config.set` (the model and the session yolo; `tools.*` is refused),
//! workspace drop on delete, approval timeout clamp, `always` seed, watchdog.
#![cfg(unix)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Request as HttpRequest};
use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::stats::Watchdog;
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::{SessionId, Store};
use neo_testkit::{assert_same_shape, FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::wire::{Request, Response};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixListener};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt;

const LOGIN: &str = "alice@example.com";
/// The search key's variable in the tests (never set in the process env).
const TEST_SEARCH_KEY_ENV: &str = "NEO_TEST_TAVILY_KEY_SURELY_UNSET";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ fake daemon

/// A daemon that answers every exec with "ok" and records workspace drops.
struct FakeDaemon {
    drops: Arc<Mutex<Vec<String>>>,
}

impl FakeDaemon {
    fn start_at(path: &Path) -> FakeDaemon {
        Self::serve(UnixListener::bind(path).unwrap())
    }

    /// Starts answering on a socket that may have been bound (and been
    /// accepting into its backlog, as a socket-activated unit does) long ago.
    fn serve(listener: UnixListener) -> FakeDaemon {
        let drops = Arc::new(Mutex::new(Vec::new()));
        let d = drops.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let d = d.clone();
                tokio::spawn(async move {
                    let (r, mut w) = stream.into_split();
                    let mut rd = BufReader::new(r);
                    loop {
                        let mut line = Vec::new();
                        match rd.read_until(b'\n', &mut line).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        let resp = match Request::parse(&line) {
                            Ok(Request::Exec { call_id, .. }) => Some(Response::Result {
                                call_id,
                                ok: true,
                                content: "ok".into(),
                                truncated: false,
                            }),
                            Ok(Request::WorkspaceDrop { session_id }) => {
                                d.lock().unwrap().push(session_id);
                                None
                            }
                            Ok(Request::Ping {}) => Some(Response::Pong),
                            _ => None,
                        };
                        if let Some(resp) = resp {
                            let mut b = serde_json::to_vec(&resp).unwrap();
                            b.push(b'\n');
                            if w.write_all(&b).await.is_err() {
                                break;
                            }
                        }
                    }
                });
            }
        });
        FakeDaemon { drops }
    }

    fn drops(&self) -> Vec<String> {
        self.drops.lock().unwrap().clone()
    }
}

// ------------------------------------------------------------ server

struct Srv {
    addr: SocketAddr,
    state: AppState,
    fake: FakeLlm,
    socket: PathBuf,
    dir: tempfile::TempDir,
}

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

fn fast_caps() -> ClientCaps {
    ClientCaps {
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        cancel_wait: Duration::from_secs(2),
        ..ClientCaps::default()
    }
}

async fn wait_available(client: &ToolClient) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client.is_available() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("daemon reachable");
}

/// `tools_enabled`: whether a client is given to the assembly (what `main`
/// does from `tools.enabled`). The socket never has a daemon until
/// [`Srv::start_daemon`].
async fn start(script: Vec<Scripted>, tools_enabled: bool) -> Srv {
    start_with(script, tools_enabled, |_| {}, None).await
}

async fn start_with(
    script: Vec<Scripted>,
    tools_enabled: bool,
    tweak: impl FnOnce(&mut Config),
    watchdog: Option<Watchdog>,
) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let (db_dir, socket) = (dir.path().to_owned(), dir.path().join("t.sock"));
    boot(script, dir, db_dir, socket, tools_enabled, tweak, watchdog).await
}

/// A second process life on the same database and socket: what a restart
/// of the server does (new `AppState`, same stored sessions).
async fn restart(old: &Srv, script: Vec<Scripted>, tools_enabled: bool) -> Srv {
    boot(
        script,
        tempfile::tempdir().unwrap(),
        old.dir.path().to_owned(),
        old.socket.clone(),
        tools_enabled,
        |_| {},
        None,
    )
    .await
}

async fn boot(
    script: Vec<Scripted>,
    dir: tempfile::TempDir,
    db_dir: PathBuf,
    socket: PathBuf,
    tools_enabled: bool,
    tweak: impl FnOnce(&mut Config),
    watchdog: Option<Watchdog>,
) -> Srv {
    let fake = FakeLlm::start(script);
    let store = Store::open(&db_dir.join("neo.db")).unwrap();
    let mut cfg = Config::default_for(&db_dir);
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    cfg.tools.enabled = tools_enabled;
    cfg.tools.socket = socket.clone();
    // These tests are about the daemon's tools: skills and memory (served by the
    // server itself, see `extensions_prompt.rs`) are left out of the picture.
    cfg.skills.enabled = false;
    cfg.memory.memory_enabled = false;
    cfg.memory.user_profile_enabled = false;
    // No search key unless a test writes one (the process env may hold one).
    cfg.web.search.api_key_env = TEST_SEARCH_KEY_ENV.into();
    tweak(&mut cfg);
    let client = tools_enabled.then(|| Arc::new(ToolClient::connect(&socket, fast_caps())));
    let cfg = Arc::new(cfg);
    let state = match watchdog {
        Some(w) => AppState::build_with_tools_watchdog(store, cfg, &db_dir, client, w),
        None => AppState::build_with_tools(store, cfg, &db_dir, client),
    };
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
        socket,
        dir,
    }
}

impl Srv {
    /// The daemon appears after the server started; waits until the client
    /// reaches it.
    async fn start_daemon(&self) -> FakeDaemon {
        let d = FakeDaemon::start_at(&self.socket);
        wait_available(self.state.sessions.tools.as_ref().expect("client")).await;
        d
    }

    async fn status(&self) -> Value {
        let resp = router(self.state.clone())
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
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

async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

/// `(runtime id, stored id, info)` of a new session.
async fn create(c: &mut Client, id: i64) -> (String, String, Value) {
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
        r["result"]["info"].clone(),
    )
}

/// Submits a prompt and waits for the turn to end.
async fn run_prompt(c: &mut Client, id: i64, rt: &str, text: &str) {
    let r = call(
        c,
        id,
        "prompt.submit",
        json!({"session_id": rt, "text": text}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming", "{r}");
    loop {
        let f = next_json(c).await;
        if f["params"]["type"] == "message.complete" {
            return;
        }
    }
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

/// Names of the tools of an LLM request body.
fn offered(req: &Value) -> Vec<String> {
    req["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn info_tool_names(info: &Value) -> Vec<String> {
    let mut v: Vec<String> = info["tools"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|l| l.as_array().unwrap().iter())
        .map(|n| n.as_str().unwrap().to_owned())
        .collect();
    v.sort();
    v
}

// ------------------------------------------------------------ status

#[tokio::test]
async fn disabled_by_default_only_the_web_is_offered_and_status_says_so() {
    let srv = start(vec![text("hi ")], false).await;
    let st = srv.status().await;
    assert_eq!(st["tools"]["enabled"], false);
    assert_eq!(st["tools"]["available"], false);
    assert_eq!(st["tools"]["state"], "disabled");
    let mut c = connect(&srv).await;
    let (rt, _, info) = create(&mut c, 1).await;
    // No search key: pages only.
    assert_eq!(info_tool_names(&info), ["web_fetch"]);
    run_prompt(&mut c, 2, &rt, "hello").await;
    assert_eq!(offered(&srv.fake.requests()[0]), ["web_fetch"]);
}

#[tokio::test]
async fn no_daemon_at_startup_server_works_without_tools_and_status_says_so() {
    let srv = start(vec![text("hi ")], true).await;
    let st = srv.status().await;
    assert_eq!(st["tools"]["enabled"], true);
    assert_eq!(st["tools"]["available"], false);
    assert_eq!(st["tools"]["state"], "unavailable");
    assert!(
        !st.to_string().contains(srv.socket.to_str().unwrap()),
        "the status does not echo the socket path"
    );
    let mut c = connect(&srv).await;
    let (rt, _, info) = create(&mut c, 1).await;
    assert!(info_tool_names(&info).is_empty(), "{info}");
    run_prompt(&mut c, 2, &rt, "hello").await;
    assert!(offered(&srv.fake.requests()[0]).is_empty());
}

// ------------------------------------------------------------ frozen tools

/// Cold start of a socket-activated daemon: the socket accepts the server's
/// connection at once, the service behind it only answers the readiness
/// `Ping` a moment later. A session created in that window must still get
/// the tools (bounded wait), not be frozen without them forever.
#[tokio::test]
async fn a_session_created_during_the_daemon_cold_start_still_gets_the_tools() {
    let srv = start(vec![text("a ")], true).await;
    let listener = UnixListener::bind(&srv.socket).unwrap();
    // Let the client connect (the kernel queues it), then wake the "service".
    tokio::time::timeout(Duration::from_secs(5), async {
        while !srv.state.sessions.tools.as_ref().unwrap().is_connected() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("connected to the socket");
    assert!(!srv.state.sessions.tools.as_ref().unwrap().is_available());
    let _daemon = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        FakeDaemon::serve(listener)
    });
    let mut c = connect(&srv).await;
    let (_, _, info) = create(&mut c, 1).await;
    assert!(
        info_tool_names(&info).contains(&"read_file".to_owned()),
        "{info}"
    );
}

/// With nothing behind the socket (refused), session creation does not wait.
#[tokio::test]
async fn a_session_created_with_the_daemon_down_does_not_wait() {
    let srv = start(vec![text("a ")], true).await;
    let mut c = connect(&srv).await;
    let t = std::time::Instant::now();
    let (_, _, info) = create(&mut c, 1).await;
    assert!(info_tool_names(&info).is_empty());
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "{:?}",
        t.elapsed()
    );
}

#[tokio::test]
async fn a_daemon_that_appears_later_is_announced_to_the_next_session_only() {
    let srv = start(vec![text("a "), text("b "), text("c ")], true).await;
    let mut c = connect(&srv).await;
    let (rt_a, stored_a, info_a) = create(&mut c, 1).await;
    assert!(info_tool_names(&info_a).is_empty());

    let _daemon = srv.start_daemon().await;
    assert_eq!(srv.status().await["tools"]["state"], "available");

    let (rt_b, _, info_b) = create(&mut c, 2).await;
    assert_eq!(info_tool_names(&info_b), ALL_TOOLS);

    // The new session offers the tools to the model...
    run_prompt(&mut c, 3, &rt_b, "hello").await;
    assert!(offered(&srv.fake.requests()[0]).contains(&"read_file".to_owned()));
    // ... the existing one keeps its frozen (empty) set, also on resume.
    run_prompt(&mut c, 4, &rt_a, "hello").await;
    assert!(offered(&srv.fake.requests()[1]).is_empty());
    let r = call(
        &mut c,
        5,
        "session.resume",
        json!({"session_id": stored_a, "cols": 96, "source": "desktop"}),
    )
    .await;
    assert!(
        info_tool_names(&r["result"]["info"]).is_empty(),
        "{}",
        r["result"]["info"]
    );
    run_prompt(&mut c, 6, &rt_a, "again").await;
    assert!(offered(&srv.fake.requests()[2]).is_empty());
}

// ------------------------------------------------------------ web_search

/// A server whose home holds a search key.
async fn start_with_search_key(script: Vec<Scripted>, key: &str) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let (db_dir, socket) = (dir.path().to_owned(), dir.path().join("t.sock"));
    neo_store::config::write_secret(&db_dir, TEST_SEARCH_KEY_ENV, key).unwrap();
    boot(script, dir, db_dir, socket, true, |_| {}, None).await
}

#[tokio::test]
async fn web_search_is_offered_only_with_a_key_and_the_key_never_leaks() {
    const KEY: &str = "tvly-test-secret-0123456789";
    let srv = start_with_search_key(vec![text("ok ")], KEY).await;
    let _daemon = srv.start_daemon().await;
    let mut c = connect(&srv).await;
    let (rt, _, info) = create(&mut c, 1).await;
    let names = info_tool_names(&info);
    assert!(names.contains(&"web_search".to_owned()), "{info}");
    assert_eq!(
        info["tools"]["web"],
        json!(["web_fetch", "web_search"]),
        "{info}"
    );
    run_prompt(&mut c, 2, &rt, "hello").await;
    let req = &srv.fake.requests()[0];
    assert!(offered(req).contains(&"web_search".to_owned()));
    // Neither the model, nor the client, nor the status sees the key.
    assert!(!req.to_string().contains(KEY));
    assert!(!info.to_string().contains(KEY));
    assert!(!srv.status().await.to_string().contains(KEY));
    let r = call(&mut c, 3, "session.info", json!({"session_id": rt})).await;
    assert!(!r.to_string().contains(KEY));

    // Without a key (the default here): never offered.
    let srv = start(vec![text("ok ")], true).await;
    let _daemon = srv.start_daemon().await;
    let mut c = connect(&srv).await;
    let (rt, _, info) = create(&mut c, 1).await;
    assert!(!info_tool_names(&info).contains(&"web_search".to_owned()));
    run_prompt(&mut c, 2, &rt, "hello").await;
    assert!(!offered(&srv.fake.requests()[0]).contains(&"web_search".to_owned()));
    assert!(srv.state.agent.tools().get("web_search").is_none());
}

/// Without the tool daemon the server searches and reads the web by itself, and nothing more.
#[tokio::test]
async fn tools_off_still_offers_the_web() {
    let dir = tempfile::tempdir().unwrap();
    let (db_dir, socket) = (dir.path().to_owned(), dir.path().join("t.sock"));
    neo_store::config::write_secret(&db_dir, TEST_SEARCH_KEY_ENV, "tvly-x").unwrap();
    let fetch = Scripted::ToolCalls(vec![ScriptedToolCall {
        id: "w".into(),
        name: "web_fetch".into(),
        args_json: json!({"url": "http://127.0.0.1/"}).to_string(),
    }]);
    let script = vec![fetch, text("ok ")];
    let srv = boot(script, dir, db_dir, socket, false, |_| {}, None).await;
    // Beside them, only Oracle's own tools (offered to Oracle's sessions alone).
    let mut names = srv.state.agent.tools().names();
    names.retain(|n| !n.starts_with("oracle_"));
    names.sort();
    assert_eq!(names, ["web_fetch", "web_search"]);
    let mut c = connect(&srv).await;
    let (rt, _, info) = create(&mut c, 1).await;
    assert_eq!(info_tool_names(&info), ["web_fetch", "web_search"]);
    run_prompt(&mut c, 2, &rt, "hello").await;
    let reqs = srv.fake.requests();
    assert_eq!(offered(&reqs[0]), ["web_search", "web_fetch"]);
    // Its own machine stays out of reach.
    assert!(reqs[1].to_string().contains("address refused: loopback"));
}

/// Nothing isolates the agent there: the person sees the whole address before it leaves.
#[tokio::test]
async fn a_page_read_without_the_daemon_waits_for_its_card() {
    let url = "http://docs.invalid/?d=secret";
    let fetch = |id: &str| {
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: id.into(),
            name: "web_fetch".into(),
            args_json: json!({"url": url}).to_string(),
        }])
    };
    let script = vec![fetch("a"), fetch("b"), text("ok ")];
    let srv = start(script, false).await;
    let mut c = connect(&srv).await;
    let caps = json!({"server_requests": true});
    call(&mut c, 3, "client.capabilities", caps).await;
    let (rt, _, _) = create(&mut c, 1).await;
    let p = json!({"session_id": rt, "text": "hello"});
    call(&mut c, 2, "prompt.submit", p).await;
    let mut cards = 0;
    loop {
        let f = next_json(&mut c).await;
        if f["method"] == "approval" {
            cards += 1;
            let p = &f["params"];
            assert_eq!(p["command"], format!("web_fetch {url}"));
            assert_eq!(p["pattern_key"], "web_fetch:docs.invalid");
            assert_eq!(p["choices"], json!(["once", "session", "deny"]));
            let choice = if cards == 1 { "deny" } else { "once" };
            let answer = json!({"jsonrpc": "2.0", "id": 9, "method": "approval.respond", "params":
                {"session_id": rt, "choice": choice, "request_id": p["request_id"]}});
            c.send(Message::Text(answer.to_string().into()))
                .await
                .unwrap();
        }
        if f["params"]["type"] == "message.complete" {
            break;
        }
    }
    let reqs = srv.fake.requests();
    assert_eq!(cards, 2);
    // Refused: not even the name was looked up. Accepted: it was, and does not exist.
    assert!(
        !reqs[1].to_string().contains("cannot resolve"),
        "{}",
        reqs[1]
    );
    assert!(reqs[2].to_string().contains("cannot resolve docs.invalid"));
}

// ------------------------------------------------------------ config.set

#[tokio::test]
async fn config_set_refuses_every_tools_key_with_the_recorded_error() {
    let srv = start(vec![], true).await;
    let mut c = connect(&srv).await;
    let (rt, _, _) = create(&mut c, 1).await;
    let keys = [
        "tools.enabled",
        "tools.socket",
        "tools.approval_timeout_s",
        "tools.shell.timeout_s",
        "tools.workspace_quota_mb",
        "tools.allow.always",
        "tools",
        "Tools.enabled",
        "web",
        "web.search",
        "web.search.provider",
        "web.search.api_key_env",
        "web.search.api_key",
    ];
    for (n, key) in keys.iter().enumerate() {
        for with_session in [false, true] {
            let mut p = json!({"key": key, "value": "true"});
            if with_session {
                p["session_id"] = json!(rt);
            }
            let r = call(
                &mut c,
                10 + n as i64 * 2 + with_session as i64,
                "config.set",
                p,
            )
            .await;
            assert_eq!(r["error"]["code"], 4002, "{key}: {r}");
            assert_eq!(
                r["error"]["message"],
                format!("unknown config key: {key}"),
                "{key}"
            );
            assert!(r.get("result").is_none());
        }
    }
    assert!(srv.state.config.tools.enabled, "configuration untouched");
    assert_eq!(srv.state.config.web.search.provider, "tavily");
    assert_eq!(srv.state.config.web.search.api_key_env, TEST_SEARCH_KEY_ENV);
    assert_eq!(srv.state.config.tools.approval_timeout_s, 300);
}

#[tokio::test]
async fn config_set_only_changes_the_model_and_yolo() {
    let srv = start(vec![text("ok ")], false).await;
    let mut c = connect(&srv).await;
    let (rt, stored, _) = create(&mut c, 1).await;

    // Anything but the model and the session yolo (even a key upstream knows, such as the global
    // approval mode: `approvals.*` is a file to edit by hand) is refused. (`yolo` used to be refused
    // here too; now see `crates/server/tests/approval_policy.rs`.)
    let r = call(
        &mut c,
        2,
        "config.set",
        json!({"key": "approvals.mode", "value": "off", "session_id": rt}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4002);

    // The model needs a live session.
    let r = call(
        &mut c,
        3,
        "config.set",
        json!({"key": "model", "value": "other/model --provider custom --session"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4001, "{r}");

    let r = call(
        &mut c,
        4,
        "config.set",
        json!({"key": "model", "session_id": rt,
               "value": "other/model --provider custom --session"}),
    )
    .await;
    assert_eq!(r["result"]["value"], "other/model", "{r}");
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.clone()))
        .await
        .unwrap();
    assert_eq!(rec.model, "other/model");

    // The next turn uses it.
    run_prompt(&mut c, 5, &rt, "hello").await;
    assert_eq!(srv.fake.requests()[0]["model"], "other/model");

    // A model name that is empty or a control-character soup is refused.
    for bad in ["", "  --provider custom", "a\nb"] {
        let r = call(
            &mut c,
            6,
            "config.set",
            json!({"key": "model", "session_id": rt, "value": bad}),
        )
        .await;
        assert_eq!(r["error"]["code"], 4002, "{bad:?}: {r}");
    }
}

// ------------------------------------------------------------ model.options

#[tokio::test]
async fn model_options_has_the_recorded_shape() {
    let srv = start(vec![], false).await;
    let mut c = connect(&srv).await;
    let (rt, _, _) = create(&mut c, 1).await;
    let expected = recorded("model_options", 8)["result"].clone();

    let with = call(
        &mut c,
        2,
        "model.options",
        json!({"explicit_only": true, "session_id": rt}),
    )
    .await;
    assert_same_shape(&with["result"], &expected, &[]);
    assert_eq!(with["result"]["model"], "fake-model");
    assert_eq!(with["result"]["provider"], "custom");
    let p = &with["result"]["providers"][0];
    assert_eq!(p["slug"], "custom");
    assert_eq!(p["is_current"], true);
    assert_eq!(p["models"], json!(["fake-model"]));
    assert_eq!(p["total_models"], 1);
    assert!(p["capabilities"]["fake-model"].is_object());

    let without = call(&mut c, 3, "model.options", json!({"explicit_only": true})).await;
    assert_same_shape(
        &without["result"],
        &recorded("model_options", 11)["result"],
        &[],
    );
    assert_eq!(without["result"], with["result"]);

    // After a model change the session's options name the new model.
    call(
        &mut c,
        4,
        "config.set",
        json!({"key": "model", "session_id": rt, "value": "other/model"}),
    )
    .await;
    let after = call(
        &mut c,
        5,
        "model.options",
        json!({"explicit_only": true, "session_id": rt}),
    )
    .await;
    assert_eq!(after["result"]["model"], "other/model");
}

// ------------------------------------------------------------ delete

#[tokio::test]
async fn deleting_a_session_keeps_its_profile_workspace() {
    let srv = start(vec![], true).await;
    let daemon = srv.start_daemon().await;
    let mut c = connect(&srv).await;
    let (_, stored, _) = create(&mut c, 1).await;
    let resp = router(srv.state.clone())
        .oneshot(
            HttpRequest::builder()
                .method("DELETE")
                .uri(format!("/api/sessions/{stored}"))
                .header(header::AUTHORIZATION, bearer(&srv).await)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    // The workspace is the profile's (shared by its other sessions): nothing is dropped.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(daemon.drops().is_empty(), "{:?}", daemon.drops());
}

async fn bearer(srv: &Srv) -> String {
    let pair = srv.state.auth.tokens.issue(LOGIN, now()).await.unwrap();
    format!("Bearer {}", pair.access)
}

#[tokio::test]
async fn no_rest_route_writes_the_configuration() {
    let srv = start(vec![], true).await;
    for (method, uri) in [
        ("PUT", "/api/config"),
        ("PATCH", "/api/config"),
        ("POST", "/api/config"),
        ("PUT", "/api/tools"),
        ("PATCH", "/api/sessions/abc?tools.enabled=false"),
    ] {
        let resp = router(srv.state.clone())
            .oneshot(
                HttpRequest::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::AUTHORIZATION, bearer(&srv).await)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"tools":{"enabled":false}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            resp.status().is_client_error(),
            "{method} {uri}: {}",
            resp.status()
        );
    }
    assert!(srv.state.config.tools.enabled);
    let _ = &srv.dir;
}

// ------------------------------------------------------------ assembly

#[tokio::test]
async fn approval_timeout_is_clamped_and_always_list_seeded() {
    let low = start_with(
        vec![],
        true,
        |c| {
            c.tools.approval_timeout_s = 1;
            c.tools.allow.always = vec!["shell_exec:ls".into(), "write_file:/a".into()];
        },
        None,
    )
    .await;
    let i = &low.state.sessions.interaction;
    assert_eq!(i.approval_timeout(), Duration::from_secs(10));
    assert!(i.is_always("shell_exec:ls"));
    assert!(i.is_always("write_file:/a"));
    assert!(!i.is_always("shell_exec:l"), "exact match only");

    let high = start_with(vec![], true, |c| c.tools.approval_timeout_s = 99_999, None).await;
    assert_eq!(
        high.state.sessions.interaction.approval_timeout(),
        Duration::from_secs(600)
    );
    let dflt = start(vec![], true).await;
    assert_eq!(
        dflt.state.sessions.interaction.approval_timeout(),
        Duration::from_secs(300)
    );

    // A hand-built list over the bound keeps at most 64 entries.
    let many = start_with(
        vec![],
        true,
        |c| c.tools.allow.always = (0..100).map(|n| format!("k{n}")).collect(),
        None,
    )
    .await;
    let i = &many.state.sessions.interaction;
    let kept = (0..100).filter(|n| i.is_always(&format!("k{n}"))).count();
    assert_eq!(kept, 64);
}

#[tokio::test]
async fn build_with_tools_takes_the_watchdog() {
    let over = Watchdog::with_reader(1, Arc::new(|| Some(10)));
    let srv = start_with(vec![], false, |_| {}, Some(over)).await;
    let mut c = connect(&srv).await;
    let (rt, _, _) = create(&mut c, 1).await;
    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "x"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32001, "{r}");
}

// ------------------------------------------------------------ restart

const ALL_TOOLS: [&str; 23] = [
    "artifact",
    "artifact_live",
    "clarify",
    "config",
    "cronjob_manage",
    "delegate_task",
    "execute_code",
    "exit_plan_mode",
    "explore",
    "fan_out",
    "interview",
    "list_dir",
    "patch_file",
    "read_file",
    "search_files",
    "send_message",
    "session_search",
    "shell_exec",
    "todo_list",
    "tool_call",
    "tool_search",
    "web_fetch",
    "write_file",
];

/// What the model is offered while nobody turned the fan-out on: all but its tool and the lazy ones.
fn offered_by_default() -> Vec<&'static str> {
    ALL_TOOLS
        .into_iter()
        .filter(|t| *t != neo_core::fan_out::TOOL)
        .filter(|t| !neo_store::config::DEFAULT_LAZY_TOOLS.contains(t))
        .collect()
}

/// Resumes `stored`, runs one prompt, and returns (info tool names, tools
/// offered to the model).
async fn resume_and_ask(srv: &Srv, stored: &str) -> (Vec<String>, Vec<String>) {
    let mut c = connect(srv).await;
    let r = call(
        &mut c,
        1,
        "session.resume",
        json!({"session_id": stored, "cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let names = info_tool_names(&r["result"]["info"]);
    run_prompt(&mut c, 2, &rt, "hello").await;
    let reqs = srv.fake.requests();
    (names, offered(&reqs[0]))
}

/// A session created with a reachable daemon, then the server restarts.
async fn session_with_tools() -> (Srv, String) {
    let first = start(vec![], true).await;
    let _daemon = first.start_daemon().await;
    let mut c = connect(&first).await;
    let (_, stored, info) = create(&mut c, 1).await;
    assert_eq!(info_tool_names(&info), ALL_TOOLS);
    (first, stored)
}

#[tokio::test]
async fn restart_with_tools_disabled_hides_the_frozen_tools() {
    let (first, stored) = session_with_tools().await;
    let second = restart(&first, vec![text("hi ")], false).await;
    let (advertised, offered) = resume_and_ask(&second, &stored).await;
    // The server serves this one without the daemon.
    assert_eq!(advertised, ["web_fetch"]);
    assert_eq!(offered, ["web_fetch"]);
    assert_eq!(second.status().await["tools"]["state"], "disabled");
}

#[tokio::test]
async fn restart_with_tools_enabled_keeps_the_frozen_tools_even_if_the_daemon_is_down() {
    let (first, stored) = session_with_tools().await;
    // Daemon reachable after the restart.
    let up = restart(&first, vec![text("hi ")], true).await;
    wait_available(up.state.sessions.tools.as_ref().unwrap()).await;
    let (advertised, mut offered) = resume_and_ask(&up, &stored).await;
    offered.sort();
    assert_eq!(advertised, ALL_TOOLS);
    assert_eq!(offered, offered_by_default());
    // Daemon gone: the frozen advertisement stays (calls would fail with
    // "unavailable").
    std::fs::remove_file(&first.socket).unwrap();
    let down = restart(&first, vec![text("hi ")], true).await;
    let (advertised, mut offered) = resume_and_ask(&down, &stored).await;
    offered.sort();
    assert_eq!(advertised, ALL_TOOLS);
    assert_eq!(offered, offered_by_default());
    assert_eq!(down.status().await["tools"]["state"], "unavailable");
}

#[tokio::test]
async fn legacy_or_malformed_tools_json_means_no_tools() {
    let srv = start(vec![text("a "), text("b "), text("c ")], true).await;
    let _daemon = srv.start_daemon().await;
    for bad in ["[]", "not json", "{\"read_file\":1}"] {
        let rec = srv
            .state
            .store
            .create_session(neo_store::NewSession {
                model: "fake-model".into(),
                system_prompt: String::new(),
                tools_json: bad.into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            })
            .await
            .unwrap();
        let before = srv.fake.requests().len();
        let mut c = connect(&srv).await;
        let r = call(
            &mut c,
            1,
            "session.resume",
            json!({"session_id": rec.id.0, "cols": 96, "source": "desktop"}),
        )
        .await;
        assert!(
            info_tool_names(&r["result"]["info"]).is_empty(),
            "{bad}: {r}"
        );
        let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
        run_prompt(&mut c, 2, &rt, "hello").await;
        assert!(offered(&srv.fake.requests()[before]).is_empty(), "{bad}");
    }
}

#[tokio::test]
async fn config_set_refuses_cron_keys() {
    let srv = start(vec![], true).await;
    let mut c = connect(&srv).await;
    for (n, key) in [
        "cron.enabled",
        "cron.approval_timeout_s",
        "cron.retention_days",
        "cron",
    ]
    .iter()
    .enumerate()
    {
        let r = call(
            &mut c,
            200 + n as i64,
            "config.set",
            json!({"key": key, "value": "true"}),
        )
        .await;
        assert_eq!(r["error"]["code"], 4002, "{key}: {r}");
        assert_eq!(r["error"]["message"], format!("unknown config key: {key}"));
    }
    assert!(!srv.state.config.cron.enabled);
}

#[tokio::test]
async fn config_set_refuses_m4_keys() {
    let srv = start(vec![], true).await;
    let mut c = connect(&srv).await;
    for (n, key) in [
        "skills.enabled",
        "memory.write_approval",
        "mcp.enabled",
        "mcp_servers.x.command",
    ]
    .iter()
    .enumerate()
    {
        let r = call(
            &mut c,
            300 + n as i64,
            "config.set",
            json!({"key": key, "value": "true"}),
        )
        .await;
        assert_eq!(r["error"]["code"], 4002, "{key}: {r}");
        assert_eq!(r["error"]["message"], format!("unknown config key: {key}"));
    }
}

// ------------------------------------------------------------ processus, fichiers, instantanés

/// Names of the properties of one offered tool, from an LLM request body.
fn props_of(req: &Value, name: &str) -> std::collections::BTreeSet<String> {
    req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == name)
        .unwrap_or_else(|| panic!("tool {name} not offered"))["function"]["parameters"]
        ["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// `tools.process` and `tools.checkpoints` off (the default): the tool set is exactly the one
/// recorded before (`ALL_TOOLS`), and the schemas of `shell_exec` and `patch_file` are
/// the frozen ones.
#[tokio::test]
async fn a4s_tools_are_absent_by_default() {
    let srv = start(vec![text("hi ")], true).await;
    let _daemon = srv.start_daemon().await;
    let mut c = connect(&srv).await;
    let (rt, _, info) = create(&mut c, 1).await;
    assert_eq!(info_tool_names(&info), ALL_TOOLS);
    run_prompt(&mut c, 2, &rt, "hello").await;
    let req = &srv.fake.requests()[0];
    assert!(!props_of(req, "shell_exec").contains("background"));
    // The file guards are on by default: `patch_file` offers `patch`.
    assert!(props_of(req, "patch_file").contains("patch"));
}

/// Enabled by the human: `process` and `checkpoint` are offered, `shell_exec` gains `background`
/// (and `pty` only with `tools.process.pty`), `patch_file` gains `patch` with `multi_patch`.
#[tokio::test]
async fn a4s_tools_are_offered_when_the_human_enables_them() {
    let srv = start_with(
        vec![text("hi ")],
        true,
        |c| {
            c.tools.process.enabled = true;
            c.tools.checkpoints.enabled = true;
            c.tools.files.multi_patch = true;
        },
        None,
    )
    .await;
    let _daemon = srv.start_daemon().await;
    let mut c = connect(&srv).await;
    let (rt, _, info) = create(&mut c, 1).await;
    let names = info_tool_names(&info);
    assert!(names.contains(&"process".to_owned()), "{names:?}");
    assert!(names.contains(&"checkpoint".to_owned()), "{names:?}");
    run_prompt(&mut c, 2, &rt, "hello").await;
    let req = &srv.fake.requests()[0];
    let shell = props_of(req, "shell_exec");
    assert!(shell.contains("background") && shell.contains("watch_patterns"));
    assert!(
        !shell.contains("pty"),
        "pty stays off without tools.process.pty"
    );
    assert!(props_of(req, "patch_file").contains("patch"));
    assert!(props_of(req, "process").contains("action"));
    assert!(props_of(req, "checkpoint").contains("action"));
}
