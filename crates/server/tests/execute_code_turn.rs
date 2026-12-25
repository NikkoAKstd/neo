//! `execute_code` turns end to end over a real WebSocket: the real agent with
//! a scripted fake LLM, the real tool client, and the REAL daemon connection
//! loop (`daemon::server::serve`, callbacks included) with a fake script
//! runner, so this runs everywhere (the real `python3` runner needs a
//! delegated cgroup: see `e2e_tools.rs`, Linux only). The fake "script" is
//! a JSON list of steps `{"tool", "args"}`, each sent to the server as a
//! callback like the real `neo_tools` module does; the runner prints one
//! `ok: <content>` / `err: <error>` line per step.
//!
//! What is checked: the script's own card (exact code, key `execute_code`,
//! one-shot), the card of each sensitive nested call (`via execute_code`),
//! refusal and expiry reaching the script as errors while it goes on,
//! `session` remembered across the script's calls, and `session.interrupt`
//! during a nested card (card withdrawn, script cancelled on the daemon).
#![cfg(unix)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{assert_same_shape, FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::server::{serve as serve_daemon, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::{json, Value};
use tokio::net::{TcpStream, UnixListener};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const LOGIN: &str = "alice@example.com";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ daemon

#[derive(Default)]
struct Seen {
    /// `(tool, args)` of every exec.
    execs: Vec<(String, Value)>,
    /// `execute_code` calls that saw their cancel.
    cancelled: usize,
}

#[derive(Default)]
struct ScriptRunner {
    seen: Mutex<Seen>,
}

#[async_trait]
impl ToolRunner for ScriptRunner {
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        self.seen
            .lock()
            .unwrap()
            .execs
            .push((call.tool.clone(), call.args.clone()));
        let done = |ok: bool, content: String| {
            Ok(Output {
                ok,
                content,
                truncated: false,
            })
        };
        match call.tool.as_str() {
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
                    if ctx.cancel.is_cancelled() {
                        self.seen.lock().unwrap().cancelled += 1;
                        out.push_str("[killed: the call was cancelled]");
                        return done(false, out);
                    }
                }
                out.push_str("[exit code 0]");
                done(true, out)
            }
            "read_file" => done(true, format!("content of {}", call.args["path"])),
            "write_file" => done(true, format!("wrote {}", call.args["path"])),
            _ => Err("unknown_tool".into()),
        }
    }
    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

struct Daemon {
    path: PathBuf,
    runner: Arc<ScriptRunner>,
    _dir: tempfile::TempDir,
}

impl Daemon {
    fn start() -> Daemon {
        let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
        let path = dir.path().join("t.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let runner = Arc::new(ScriptRunner::default());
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

    fn tools_run(&self) -> Vec<String> {
        let s = self.runner.seen.lock().unwrap();
        s.execs.iter().map(|e| e.0.clone()).collect()
    }

    fn cancelled(&self) -> usize {
        self.runner.seen.lock().unwrap().cancelled
    }
}

// ------------------------------------------------------------ server

struct Srv {
    addr: SocketAddr,
    state: AppState,
    daemon: Daemon,
    _fake: FakeLlm,
    _dir: tempfile::TempDir,
}

/// One model reply running `steps` as a script, then a closing text.
async fn start(steps: Value) -> Srv {
    let fake = FakeLlm::start(vec![
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "call_fake1".into(),
            name: "execute_code".into(),
            args_json: json!({ "code": steps.to_string() }).to_string(),
        }]),
        Scripted::Text(vec!["Done.".into()]),
    ]);
    let daemon = Daemon::start();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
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
    let state = AppState::build_with_tools(store, Arc::new(cfg), dir.path(), Some(client));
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
        daemon,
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
    call(
        &mut c,
        9000,
        "client.capabilities",
        json!({"server_requests": true}),
    )
    .await;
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

async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    send(c, id, method, params).await;
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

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
    f["method"] == "event" && f["params"]["type"] == kind
}

fn is_card(f: &Value) -> bool {
    f["method"] == "approval" && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
}

fn is_idle(f: &Value) -> bool {
    is_event(f, "session.info") && f["params"]["payload"]["running"] == false
}

fn find(frames: &[Value], pred: impl Fn(&Value) -> bool) -> &Value {
    frames
        .iter()
        .find(|f| pred(f))
        .unwrap_or_else(|| panic!("frame not found in {frames:#?}"))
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

async fn create(c: &mut Client) -> String {
    let r = call(
        c,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    r["result"]["session_id"].as_str().unwrap().to_owned()
}

/// Answers `card` with `choice` (request id 100 + n).
async fn answer(c: &mut Client, n: i64, rt: &str, card: &Value, choice: &str) {
    let r = call(
        c,
        100 + n,
        "approval.respond",
        json!({"session_id": rt, "choice": choice, "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

/// Submits the prompt and approves the script's own card; returns that card.
async fn submit_and_run_script(c: &mut Client, rt: &str) -> Value {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let frames = read_until(c, is_card).await;
    let card = frames.last().unwrap().clone();
    answer(c, 0, rt, &card, "once").await;
    card
}

/// The `output` of the turn's `tool.complete`.
fn output(frames: &[Value]) -> String {
    let complete = find(frames, |f| is_event(f, "tool.complete"));
    let r = &complete["params"]["payload"]["result"];
    r["output"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(r["error"].as_str())
        .unwrap_or_default()
        .to_owned()
}

fn write(path: &str) -> Value {
    json!({"tool": "write_file", "args": {"path": path, "content": "hi"}})
}

fn read(path: &str) -> Value {
    json!({"tool": "read_file", "args": {"path": path}})
}

// ------------------------------------------------------------ tests

/// The script reads a file (no card) then writes one (a card of its own,
/// marked `via execute_code`, accepted: the file is written).
#[tokio::test]
async fn read_needs_no_card_write_gets_a_marked_card() {
    let steps = json!([read("a.txt"), write("b.txt")]);
    let srv = start(steps.clone()).await;
    let mut c = connect(&srv).await;
    let rt = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let frames = read_until(&mut c, is_card).await;
    let card = frames.last().unwrap().clone();

    // The script's own card: recorded shape, the exact code, one-shot.
    assert_same_shape(&card, &recorded("execute_code", 17), &[]);
    let p = &card["params"];
    assert_eq!(p["command"], steps.to_string());
    assert_eq!(p["pattern_key"], "execute_code");
    assert_eq!(p["pattern_keys"], json!(["execute_code"]));
    assert_eq!(p["choices"], json!(["once", "deny"]));
    assert_eq!(p["allow_session"], false);
    assert_eq!(p["allow_permanent"], false);
    assert!(
        srv.daemon.tools_run().is_empty(),
        "nothing runs before the answer"
    );
    let start = find(&frames, |f| is_event(f, "tool.start"));
    assert_eq!(start["params"]["payload"]["name"], "execute_code");

    answer(&mut c, 0, &rt, &card, "once").await;
    // read_file ran without a card; write_file waits on its own.
    let frames = read_until(&mut c, is_card).await;
    let nested = frames.last().unwrap().clone();
    assert_same_shape(&nested, &recorded("execute_code", 46), &[]);
    let p = &nested["params"];
    assert_eq!(
        p["command"],
        "write_file b.txt (create or replace, 2 bytes)"
    );
    assert_eq!(p["pattern_key"], "write_file:b.txt");
    let desc = p["description"].as_str().unwrap();
    assert!(desc.starts_with("via execute_code: "), "{desc}");
    assert_eq!(srv.daemon.tools_run(), ["execute_code", "read_file"]);

    answer(&mut c, 1, &rt, &nested, "once").await;
    let frames = read_until(&mut c, is_idle).await;
    assert_eq!(
        srv.daemon.tools_run(),
        ["execute_code", "read_file", "write_file"]
    );
    let out = output(&frames);
    assert!(out.contains("ok: content of \"a.txt\""), "{out}");
    assert!(out.contains("ok: wrote \"b.txt\""), "{out}");
    // The nested calls are listed in the result (no tool.* of their own).
    assert!(out.contains("[tool calls made by the script: 2]"), "{out}");
    assert!(out.contains("read_file {\"path\":\"a.txt\"} → ok"), "{out}");
    let all_starts = frames.iter().filter(|f| is_event(f, "tool.start")).count();
    assert_eq!(all_starts, 0, "no tool.start for the nested calls");
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
}

/// A refused nested call reaches the script as an error with the refusal
/// text; the script goes on with its next call.
#[tokio::test]
async fn denied_nested_call_is_an_error_and_the_script_goes_on() {
    let srv = start(json!([write("b.txt"), read("a.txt")])).await;
    let mut c = connect(&srv).await;
    let rt = create(&mut c).await;
    submit_and_run_script(&mut c, &rt).await;
    let frames = read_until(&mut c, is_card).await;
    answer(&mut c, 1, &rt, frames.last().unwrap(), "deny").await;
    let frames = read_until(&mut c, is_idle).await;
    let out = output(&frames);
    assert!(
        out.contains("err: BLOCKED: the user denied this command; it was not run."),
        "{out}"
    );
    assert!(out.contains("ok: content of \"a.txt\""), "{out}");
    assert_eq!(srv.daemon.tools_run(), ["execute_code", "read_file"]);
}

/// An unanswered nested card expires at the approval timeout: refused, the
/// script goes on.
#[tokio::test]
async fn unanswered_nested_card_expires_as_a_refusal() {
    let srv = start(json!([write("b.txt"), read("a.txt")])).await;
    let mut c = connect(&srv).await;
    let rt = create(&mut c).await;
    submit_and_run_script(&mut c, &rt).await;
    srv.state
        .sessions
        .interaction
        .set_approval_timeout(Duration::from_millis(300));
    let frames = read_until(&mut c, is_card).await;
    let nested = frames.last().unwrap().clone();
    let frames = read_until(&mut c, is_idle).await;
    let cancel = find(&frames, |f| is_event(f, "request.cancel"));
    assert_eq!(
        cancel["params"]["payload"],
        json!({"id": nested["id"], "method": "approval", "reason": "timeout"})
    );
    let out = output(&frames);
    assert!(
        out.contains("err: BLOCKED: the approval request expired"),
        "{out}"
    );
    assert!(out.contains("ok: content of \"a.txt\""), "{out}");
    assert_eq!(srv.daemon.tools_run(), ["execute_code", "read_file"]);
}

/// `session.interrupt` while a nested card is pending: the card is withdrawn,
/// the script is cancelled on the daemon, nothing else runs.
#[tokio::test]
async fn interrupt_during_a_nested_card_withdraws_it_and_stops_the_script() {
    let srv = start(json!([write("b.txt"), read("a.txt")])).await;
    let mut c = connect(&srv).await;
    let rt = create(&mut c).await;
    submit_and_run_script(&mut c, &rt).await;
    let frames = read_until(&mut c, is_card).await;
    let nested = frames.last().unwrap().clone();
    send(&mut c, 3, "session.interrupt", json!({"session_id": rt})).await;
    let frames = read_until(&mut c, is_idle).await;
    let cancel = find(&frames, |f| is_event(f, "request.cancel"));
    assert_eq!(
        cancel["params"]["payload"],
        json!({"id": nested["id"], "method": "approval", "reason": "interrupted"})
    );
    assert_eq!(
        find(&frames, |f| f["id"] == 3)["result"],
        json!({"status": "interrupted"})
    );
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "interrupted"
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while srv.daemon.cancelled() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the script is cancelled on the daemon");
    assert_eq!(srv.daemon.tools_run(), ["execute_code"]);
    // A late answer resolves nothing.
    let r = call(
        &mut c,
        4,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": nested["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 0);
}

/// `session` granted on the script's first write: its second write to the
/// same path needs no card.
#[tokio::test]
async fn session_granted_once_covers_the_scripts_next_write() {
    let srv = start(json!([write("b.txt"), write("b.txt")])).await;
    let mut c = connect(&srv).await;
    let rt = create(&mut c).await;
    submit_and_run_script(&mut c, &rt).await;
    let frames = read_until(&mut c, is_card).await;
    let nested = frames.last().unwrap().clone();
    assert_eq!(
        nested["params"]["choices"],
        json!(["once", "session", "always", "deny"])
    );
    answer(&mut c, 1, &rt, &nested, "session").await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(!frames.iter().any(is_card), "no second card");
    assert_eq!(
        srv.daemon.tools_run(),
        ["execute_code", "write_file", "write_file"]
    );
    let out = output(&frames);
    assert_eq!(out.matches("ok: wrote \"b.txt\"").count(), 2, "{out}");
}

/// Sessions are offered `execute_code` with the other daemon tools.
#[tokio::test]
async fn execute_code_is_offered_with_the_daemon() {
    let srv = start(json!([])).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    assert_eq!(
        r["result"]["info"]["tools"]["code_execution"],
        json!(["execute_code"]),
        "{r}"
    );
}
