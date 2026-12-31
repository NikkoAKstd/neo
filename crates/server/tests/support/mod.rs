//! Helpers shared by the sub-agent integration tests (moved out of
//! `subagents.rs` unchanged, made `pub`): daemon, server, WebSocket client.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::subagents::{SubagentEvent, SubagentEventKind, SubagentRegistry};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::server::{serve as serve_daemon, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::{json, Value};
use tokio::net::{TcpStream, UnixListener};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub const LOGIN: &str = "alice@example.com";
pub type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ daemon

#[derive(Default)]
pub struct Runner {
    /// `(session_id, tool, args)` of every exec.
    pub execs: Mutex<Vec<(String, String, Value)>>,
    /// Scripted answers by tool name: `(ok, content)`, used before the built-in ones.
    pub scripted: Mutex<std::collections::HashMap<String, (bool, String)>>,
    /// Tools that are started (they are in `execs`) and never answer.
    pub hang: Mutex<std::collections::HashSet<String>>,
    /// Real folders behind host roots (`@name[/rel]`): a `shell_exec` whose `cwd` names one of
    /// them really runs there (`sh -c`, output then the `[exit code N]` footer the daemon adds).
    pub host_dirs: Mutex<std::collections::HashMap<String, PathBuf>>,
}

impl Runner {
    fn run_in_host_dir(&self, args: &Value) -> Option<Output> {
        let cwd = args["cwd"].as_str()?.strip_prefix('@')?;
        let (name, rel) = cwd.split_once('/').unwrap_or((cwd, ""));
        let dir = self.host_dirs.lock().unwrap().get(name)?.join(rel);
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(args["command"].as_str()?)
            .current_dir(dir)
            // No identity, no global configuration: what the daemon's user has.
            .env("HOME", "/nonexistent")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output();
        // A folder that is not there: the daemon refuses the call.
        let Ok(out) = out else {
            return Some(Output {
                ok: false,
                content: "cannot use that folder: not found".into(),
                truncated: false,
            });
        };
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        let code = out.status.code().unwrap_or(-1);
        text.push_str(&format!("[exit code {code}]"));
        Some(Output {
            ok: code == 0,
            content: text,
            truncated: false,
        })
    }
}

#[async_trait]
impl ToolRunner for Runner {
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        self.execs.lock().unwrap().push((
            call.session_id.clone(),
            call.tool.clone(),
            call.args.clone(),
        ));
        if self.hang.lock().unwrap().contains(&call.tool) {
            std::future::pending::<()>().await;
        }
        if call.tool == "shell_exec" {
            if let Some(out) = self.run_in_host_dir(&call.args) {
                return Ok(out);
            }
        }
        if let Some((ok, content)) = self.scripted.lock().unwrap().get(&call.tool).cloned() {
            return Ok(Output {
                ok,
                content,
                truncated: false,
            });
        }
        let content = match call.tool.as_str() {
            "web_fetch" => format!("page {}: hello from the web", call.args["url"]),
            // Fake script: a JSON list of `{"tool", "args"}` steps, each sent
            // to the server as a callback like `neo_tools` does; one
            // `ok: <content>` / `err: <error>` line per step.
            "execute_code" => {
                let code = call.args["code"].as_str().unwrap_or_default();
                let steps: Vec<Value> = serde_json::from_str(code).unwrap_or_default();
                let mut out = String::new();
                for s in steps {
                    let tool = s["tool"].as_str().unwrap_or_default();
                    match ctx.callbacks.request(tool, s["args"].clone()).await {
                        Ok(c) => out.push_str(&format!("ok: {c}\n")),
                        Err(e) => out.push_str(&format!("err: {e}\n")),
                    }
                }
                out.push_str("[exit code 0]");
                out
            }
            // Deliberately leaky: prints the secret it was given, to prove the server scrubs it.
            "cli_run" => format!(
                "ran {} {} with token {}",
                call.args["program"],
                call.args["args"],
                call.args["env"]["GH_TOKEN"].as_str().unwrap_or("")
            ),
            "read_file" => format!("content of {}", call.args["path"]),
            "list_dir" => "(empty)".to_string(),
            "write_file" => format!("wrote {}", call.args["path"]),
            _ => return Err("unknown_tool".into()),
        };
        Ok(Output {
            ok: true,
            content,
            truncated: false,
        })
    }
    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

pub struct Daemon {
    pub path: PathBuf,
    pub runner: Arc<Runner>,
    pub _dir: tempfile::TempDir,
}

impl Daemon {
    pub fn start() -> Daemon {
        let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
        let path = dir.path().join("t.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let runner = Arc::new(Runner::default());
        tokio::spawn(serve_daemon(
            listener,
            runner.clone(),
            ServerCaps::default(),
        ));
        Daemon {
            path,
            runner,
            _dir: dir,
        }
    }

    /// The calls the daemon ran, WITHOUT `fp` (the file guards the server adds to every file call:
    /// a policy of the server, not something the model wrote).
    pub fn execs(&self) -> Vec<(String, String, Value)> {
        self.runner
            .execs
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .map(|(s, t, mut a)| {
                if let Some(m) = a.as_object_mut() {
                    m.remove("fp");
                }
                (s, t, a)
            })
            .collect()
    }
}

// ------------------------------------------------------------ server

pub struct Srv {
    pub addr: SocketAddr,
    pub state: AppState,
    pub daemon: Daemon,
    pub fake: FakeLlm,
    pub _dir: tempfile::TempDir,
}

impl Srv {
    pub fn subagents(&self) -> &Arc<SubagentRegistry> {
        self.state.subagents.as_ref().expect("sub-agents on")
    }
}

/// `routes`: one script per conversation, keyed by a needle of its first
/// user message (the parent's is `go`).
pub async fn start(routes: Vec<(&str, Vec<Scripted>)>) -> Srv {
    start_with(routes, |_| {}).await
}

/// Like [`start`], with the config adjusted by `tune` first.
pub async fn start_with(routes: Vec<(&str, Vec<Scripted>)>, tune: impl FnOnce(&mut Config)) -> Srv {
    start_in(tempfile::tempdir().unwrap(), routes, tune).await
}

/// Like [`start_with`], over the data directory `dir` (a database prepared
/// beforehand, e.g. a restart).
pub async fn start_in(
    dir: tempfile::TempDir,
    routes: Vec<(&str, Vec<Scripted>)>,
    tune: impl FnOnce(&mut Config),
) -> Srv {
    start_in_with(dir, FakeLlm::start_routed(routes), tune).await
}

/// Like [`start_in`], over a fake model the caller built (e.g. one with a delay per event).
pub async fn start_in_with(
    dir: tempfile::TempDir,
    fake: FakeLlm,
    tune: impl FnOnce(&mut Config),
) -> Srv {
    let daemon = Daemon::start();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    // No background skill review unless a test asks for it.
    cfg.skills.creation_nudge_interval = 0;
    cfg.memory.review_interval = 0;
    tune(&mut cfg);
    let client = Arc::new(ToolClient::connect(
        &daemon.path,
        ClientCaps {
            backoff_min: Duration::from_millis(20),
            backoff_max: Duration::from_millis(100),
            cancel_wait: Duration::from_secs(2),
            ..ClientCaps::default()
        },
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client.is_available() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("daemon reachable");
    // The watchdog reads the RSS of the whole test process (every test server of the file lives in
    // it): its production limit would refuse turns as soon as a file holds enough tests.
    let state = AppState::build_with_tools_watchdog(
        store,
        Arc::new(cfg),
        dir.path(),
        Some(client),
        neo_server::stats::Watchdog::new(u64::MAX),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    // Until it runs every turn is refused, and a busy machine lets the first request of a test come before it.
    while !state.supervisor.is_running() {
        tokio::task::yield_now().await;
    }
    tokio::spawn(state.sessions.clone().watch_access(state.shutdown.clone()));
    // Recovery, retention and (with `cron.enabled`) the scheduler.
    tokio::spawn(state.cron.clone().run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        state,
        daemon,
        fake,
        _dir: dir,
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub async fn connect(srv: &Srv) -> Client {
    connect_as(srv, LOGIN).await
}

pub async fn connect_as(srv: &Srv, login: &str) -> Client {
    let id = Identity {
        login: login.into(),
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
    call(
        &mut c,
        9000,
        "client.capabilities",
        json!({"server_requests": true}),
    )
    .await;
    c
}

pub async fn next_json(c: &mut Client) -> Value {
    next_json_within(c, Duration::from_secs(10)).await
}

/// [`next_json`] for what takes longer than a server of tests.
pub async fn next_json_within(c: &mut Client, limit: Duration) -> Value {
    loop {
        let m = tokio::time::timeout(limit, c.next())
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

pub async fn send(c: &mut Client, id: i64, method: &str, params: Value) {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
}

pub async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    call_frames(c, id, method, params).await.0
}

/// Like [`call`], and also returns the frames that came before the response
/// (events, server requests such as approval cards), which `call` drops.
pub async fn call_frames(
    c: &mut Client,
    id: i64,
    method: &str,
    params: Value,
) -> (Value, Vec<Value>) {
    send(c, id, method, params).await;
    let mut others = Vec::new();
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return (f, others);
        }
        others.push(f);
    }
}

/// Frames that arrive within `window` (nothing is waited for beyond it).
pub async fn frames_within(c: &mut Client, window: Duration) -> Vec<Value> {
    let mut out = Vec::new();
    let end = tokio::time::Instant::now() + window;
    while let Ok(Some(Ok(m))) = tokio::time::timeout_at(end, c.next()).await {
        if let Message::Text(t) = m {
            out.push(serde_json::from_str(t.as_str()).unwrap());
        }
    }
    out
}

pub async fn read_until(c: &mut Client, mut pred: impl FnMut(&Value) -> bool) -> Vec<Value> {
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

pub fn is_event(f: &Value, kind: &str) -> bool {
    f["method"] == "event" && f["params"]["type"] == kind
}

pub fn is_card(f: &Value) -> bool {
    f["method"] == "approval" && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
}

pub fn is_idle(f: &Value) -> bool {
    is_event(f, "session.info") && f["params"]["payload"]["running"] == false
}

pub fn find(frames: &[Value], pred: impl Fn(&Value) -> bool) -> &Value {
    frames
        .iter()
        .find(|f| pred(f))
        .unwrap_or_else(|| panic!("frame not found in {frames:#?}"))
}

/// `(runtime id, stored id)` of a new session.
pub async fn create(c: &mut Client) -> (String, String) {
    let r = call(
        c,
        1,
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

pub fn tool_call(id: &str, name: &str, args: Value) -> Scripted {
    Scripted::ToolCalls(vec![ScriptedToolCall {
        id: id.into(),
        name: name.into(),
        args_json: args.to_string(),
    }])
}

pub fn delegate(tasks: Value) -> Scripted {
    tool_call("call_d", "delegate_task", json!({ "tasks": tasks }))
}

pub fn text(t: &str) -> Scripted {
    Scripted::Text(vec![t.into()])
}

pub fn write(path: &str) -> Value {
    json!({"path": path, "content": "hi"})
}

/// The `result` of the turn's `tool.complete`.
pub fn tool_result(frames: &[Value]) -> Value {
    find(frames, |f| is_event(f, "tool.complete"))["params"]["payload"]["result"].clone()
}

/// Submits `go` and reads the parent turn to its end.
pub async fn submit(c: &mut Client, rt: &str) -> Vec<Value> {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    read_until(c, is_idle).await
}

/// The child's card: among `seen` (it may come while the parent turn still
/// runs, children are fast here), else the next one.
pub async fn card(c: &mut Client, seen: &[Value]) -> Value {
    if let Some(f) = seen.iter().find(|f| is_card(f)) {
        return f.clone();
    }
    read_until(c, is_card).await.pop().unwrap()
}

/// Waits (at most 10 s) until `pred` holds.
pub async fn eventually(what: &str, mut pred: impl FnMut() -> bool) {
    let ok = tokio::time::timeout(Duration::from_secs(10), async {
        while !pred() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(ok.is_ok(), "timed out waiting for: {what}");
}

/// Next event of a child with a terminal `Complete`.
pub async fn completion(rx: &mut tokio::sync::broadcast::Receiver<SubagentEvent>) -> SubagentEvent {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = rx.recv().await.expect("events");
            if matches!(ev.kind, SubagentEventKind::Complete(_)) {
                return ev;
            }
        }
    })
    .await
    .expect("a child completes")
}

pub fn user_messages(req: &Value) -> Vec<String> {
    req["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].as_str().unwrap_or_default().to_owned())
        .collect()
}

pub fn offered(req: &Value) -> Vec<String> {
    req["tools"].as_array().map_or_else(Vec::new, |t| {
        t.iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
            .collect()
    })
}

// ------------------------------------------------------------ chat

/// Links an account the short way (the long one has its own test).
pub async fn link(srv: &Srv, platform: &str, team: &str, account: &str, login: &str) {
    let who = neo_store::ChatAccount {
        platform: platform.into(),
        team: team.into(),
        account: account.into(),
        name: "Someone".into(),
    };
    let store = &srv.state.store;
    let hash = format!("{login}{account}");
    store.chat_code_new(login, &hash, 60_000).await.unwrap();
    store.chat_code_claim(&hash, &who).await.unwrap().unwrap();
    let (_, waiting) = store.chat_links(login).await.unwrap();
    let done = store.chat_link_confirm(login, &waiting[0].id).await;
    assert!(done.unwrap().is_some());
}

pub fn ran(srv: &Srv, tool: &str) -> usize {
    let all = srv.daemon.execs();
    all.iter().filter(|(_, t, _)| t == tool).count()
}

pub fn writes_a_file() -> Vec<Scripted> {
    vec![
        tool_call("t1", "write_file", write("a.txt")),
        text("Finished."),
    ]
}

pub fn can_write(srv: &Srv) {
    let mut scripted = srv.daemon.runner.scripted.lock().unwrap();
    scripted.insert("write_file".into(), (true, "written".into()));
}

/// The daemon takes the files of a message.
pub fn can_keep(srv: &Srv) {
    let mut scripted = srv.daemon.runner.scripted.lock().unwrap();
    scripted.insert("write_bytes".into(), (true, "ok".into()));
}
