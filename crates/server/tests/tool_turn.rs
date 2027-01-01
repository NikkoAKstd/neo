//! Tool turns end to end over a real WebSocket: the real agent with a scripted
//! fake LLM emitting `tool_calls`, the real tool client talking to a fake
//! daemon on a temporary unix socket. Approval cards (`srq-…` server
//! requests), `approval.respond`, `request.cancel`, `clarify`, interruption,
//! resume with a pending card, and the shapes of every `tool.*` frame against
//! the recordings of the Python server (`tests/contract/recorded/*.jsonl`).
#![cfg(unix)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Request as HttpRequest};
use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::{Role, SessionId, Store};
use neo_testkit::{assert_same_shape, FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::wire::{Request, Response};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixListener};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt;

const LOGIN: &str = "alice@example.com";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ fake daemon

/// What the fake daemon saw.
#[derive(Default)]
struct Seen {
    /// `(session_id, tool, args)` of every exec.
    execs: Vec<(String, String, Value)>,
    cancels: Vec<String>,
    drops: Vec<String>,
}

/// A fake tool daemon: answers `exec` at once (a progress chunk first for
/// `shell_exec`), except a `shell_exec` whose command starts with `sleep`,
/// which is held until its `cancel` arrives and then answered with the
/// interrupted output, like the real daemon.
struct FakeDaemon {
    path: PathBuf,
    seen: Arc<Mutex<Seen>>,
    _dir: tempfile::TempDir,
}

impl FakeDaemon {
    fn start() -> FakeDaemon {
        let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
        let path = dir.path().join("t.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let s = seen.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let s = s.clone();
                tokio::spawn(async move {
                    let (r, mut w) = stream.into_split();
                    let mut rd = BufReader::new(r);
                    let (tx, mut rx) = mpsc::unbounded_channel::<Response>();
                    let writer = tokio::spawn(async move {
                        while let Some(resp) = rx.recv().await {
                            let mut b = serde_json::to_vec(&resp).unwrap();
                            b.push(b'\n');
                            if w.write_all(&b).await.is_err() {
                                return;
                            }
                        }
                    });
                    let mut held: Vec<String> = Vec::new();
                    loop {
                        let mut line = Vec::new();
                        match rd.read_until(b'\n', &mut line).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        let Ok(req) = Request::parse(&line) else {
                            continue;
                        };
                        match req {
                            Request::Exec {
                                call_id,
                                session_id,
                                tool,
                                args,
                                limits,
                                ..
                            } => {
                                s.lock().unwrap().execs.push((
                                    session_id,
                                    tool.clone(),
                                    args.clone(),
                                ));
                                let cmd = args["command"].as_str().unwrap_or("").to_owned();
                                if tool == "shell_exec" && cmd.starts_with("sleep") {
                                    held.push(call_id);
                                    continue;
                                }
                                if tool == "shell_exec" && cmd.starts_with("false") {
                                    // A command that ran and failed: `ok:false`
                                    // with the real daemon's exit footer.
                                    let _ = tx.send(Response::Result {
                                        call_id,
                                        ok: false,
                                        content: "boom\n[exit code 1]".into(),
                                        truncated: false,
                                    });
                                    continue;
                                }
                                let content = match tool.as_str() {
                                    "shell_exec" => {
                                        let _ = tx.send(Response::Progress {
                                            call_id: call_id.clone(),
                                            chunk: "partial".into(),
                                        });
                                        format!("ran: {cmd}\n[exit code 0]")
                                    }
                                    "read_file" if args["path"] == "big.txt" => {
                                        fake_read_page(&args, limits.max_output)
                                    }
                                    "read_file" => "hello from the fake daemon".to_owned(),
                                    _ => "ok".to_owned(),
                                };
                                let _ = tx.send(Response::Result {
                                    call_id,
                                    ok: true,
                                    content,
                                    truncated: false,
                                });
                            }
                            Request::Cancel { call_id } => {
                                s.lock().unwrap().cancels.push(call_id.clone());
                                if let Some(i) = held.iter().position(|c| *c == call_id) {
                                    held.remove(i);
                                    let _ = tx.send(Response::Result {
                                        call_id,
                                        ok: false,
                                        // The real daemon's footer (shell.rs:681).
                                        content: "partial\n[killed: the call was cancelled]".into(),
                                        truncated: false,
                                    });
                                }
                            }
                            Request::WorkspaceDrop { session_id } => {
                                s.lock().unwrap().drops.push(session_id);
                            }
                            Request::Ping {} => {
                                let _ = tx.send(Response::Pong);
                            }
                            Request::CallbackResult { .. }
                            | Request::McpStart { .. }
                            | Request::McpSend { .. }
                            | Request::McpStop { .. }
                            | Request::NetProbe { .. }
                            | Request::EngineStart { .. }
                            | Request::EngineStop { .. } => {}
                        }
                    }
                    writer.abort();
                });
            }
        });
        FakeDaemon {
            path,
            seen,
            _dir: dir,
        }
    }

    fn execs(&self) -> Vec<(String, String, Value)> {
        self.seen.lock().unwrap().execs.clone()
    }

    fn drops(&self) -> Vec<String> {
        self.seen.lock().unwrap().drops.clone()
    }

    fn cancels(&self) -> Vec<String> {
        self.seen.lock().unwrap().cancels.clone()
    }
}

/// `big.txt` of the fake daemon: 300 000 bytes of numbered lines, more
/// than the 256 KiB a `read_file` call returns.
fn big_file() -> String {
    let mut s = String::new();
    let mut i = 0;
    while s.len() < 300_000 {
        s.push_str(&format!("line {i:06} of the big file\n"));
        i += 1;
    }
    s.truncate(300_000);
    s
}

/// One `read_file` page of `big.txt`, computed like the real daemon
/// (`daemon/files.rs`): the text budget is `max_output` less a 256-byte
/// footer reserve, at most `limit` (default 256 KiB) bytes from `offset`,
/// then the continuation footer when bytes are left.
fn fake_read_page(args: &Value, max_output: usize) -> String {
    let file = big_file();
    let offset = (args["offset"].as_u64().unwrap_or(0) as usize).min(file.len());
    let limit = args["limit"].as_u64().unwrap_or(256 * 1024) as usize;
    let budget = max_output.saturating_sub(256);
    let end = (offset + limit.min(budget)).min(file.len());
    let mut out = file[offset..end].to_owned();
    if end < file.len() {
        out.push_str(&format!(
            "\n[truncated: read up to byte {end} of {}; continue with offset={end}]",
            file.len()
        ));
    }
    out
}

// ------------------------------------------------------------ server

struct Srv {
    addr: SocketAddr,
    state: AppState,
    daemon: FakeDaemon,
    fake: FakeLlm,
    _dir: tempfile::TempDir,
}

fn text(chunks: &[&str]) -> Scripted {
    Scripted::Text(chunks.iter().map(|s| s.to_string()).collect())
}

fn hello() -> Scripted {
    text(&["Hello ", "from ", "the ", "fake ", "model. "])
}

fn calls(name: &str, args: Value) -> Scripted {
    Scripted::ToolCalls(vec![ScriptedToolCall {
        id: "call_fake1".into(),
        name: name.into(),
        args_json: args.to_string(),
    }])
}

fn shell(cmd: &str) -> Scripted {
    calls("shell_exec", json!({ "command": cmd }))
}

async fn start(script: Vec<Scripted>) -> Srv {
    start_with(script, true).await
}

/// `daemon_up: false` points the tool client at a socket nobody listens on.
async fn start_with(script: Vec<Scripted>, daemon_up: bool) -> Srv {
    let fake = FakeLlm::start(script);
    let daemon = FakeDaemon::start();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let socket = if daemon_up {
        daemon.path.clone()
    } else {
        dir.path().join("nobody.sock")
    };
    let client = Arc::new(ToolClient::connect(
        &socket,
        ClientCaps {
            backoff_min: Duration::from_millis(20),
            backoff_max: Duration::from_millis(100),
            cancel_wait: Duration::from_secs(2),
            ..ClientCaps::default()
        },
    ));
    if daemon_up {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !client.is_available() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("daemon reachable");
    }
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

/// A connection; `capable` sends `client.capabilities {server_requests:true}`
/// first, like the app.
async fn connect(srv: &Srv, capable: bool) -> Client {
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
    if capable {
        let r = call(
            &mut c,
            9000,
            "client.capabilities",
            json!({"server_requests": true}),
        )
        .await;
        assert_eq!(r["result"]["declines_not_shown"], true);
    }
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

fn etype(f: &Value) -> &str {
    f["params"]["type"].as_str().unwrap_or("")
}

fn is_event(f: &Value, kind: &str) -> bool {
    f["method"] == "event" && etype(f) == kind
}

fn is_server_request(f: &Value, method: &str) -> bool {
    f["method"] == method && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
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

fn pos(frames: &[Value], pred: impl Fn(&Value) -> bool) -> usize {
    frames
        .iter()
        .position(pred)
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

async fn submit(c: &mut Client, id: i64, rt: &str, text: &str) {
    send(
        c,
        id,
        "prompt.submit",
        json!({"session_id": rt, "text": text}),
    )
    .await;
}

/// Submits and reads up to the approval card; returns the frames and the card.
async fn submit_until_card(c: &mut Client, id: i64, rt: &str) -> (Vec<Value>, Value) {
    submit(c, id, rt, "run it").await;
    let frames = read_until(c, |f| is_server_request(f, "approval")).await;
    let card = frames.last().unwrap().clone();
    (frames, card)
}

fn respond(rt: &str, choice: &str, request_id: &Value) -> Value {
    json!({"session_id": rt, "choice": choice, "request_id": request_id})
}

async fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

async fn http_delete(srv: &Srv, stored: &str) -> (u16, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let req = HttpRequest::builder()
        .method("DELETE")
        .uri(format!("/api/sessions/{stored}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

// ------------------------------------------------------------ tests

/// The recorded `terminal` result object (`{output, exit_code, error,
/// approval}`, tool_turn_error.jsonl:43); `approval` is left out for a call
/// that needed no card (one uniform object for every tool).
/// A failure that did not run carries its text in `error`, a string as in the
/// recorded failure forms (tool_turn_error.jsonl:18,
/// approval_no_capabilities.jsonl:16).
fn recorded_tool_result(with_approval: bool, failed: bool) -> Value {
    let mut r = recorded("tool_turn_error", 43)["params"]["payload"]["result"].clone();
    let m = r.as_object_mut().unwrap();
    if !with_approval {
        m.remove("approval");
    }
    if failed {
        m["error"] =
            recorded("tool_turn_error", 18)["params"]["payload"]["result"]["error"].clone();
    }
    r
}

/// The single `tool.complete` result of `frames`, checked against the
/// recorded object shape.
fn tool_result(frames: &[Value], with_approval: bool, failed: bool) -> Value {
    let complete = find(frames, |f| is_event(f, "tool.complete"));
    let r = complete["params"]["payload"]["result"].clone();
    assert_same_shape(&r, &recorded_tool_result(with_approval, failed), &[]);
    r
}

/// `tool.complete` payloads that the end-to-end tests do not produce.
#[test]
fn tool_complete_payloads_follow_the_recordings() {
    use neo_server::methods::{tool_complete_payload, tool_context};
    let payload_of = |file: &str, line: usize| recorded(file, line)["params"]["payload"].clone();
    // A denied call: the recorded blocked object and its wording
    // (approval_and_clarify.jsonl:45).
    let rec = payload_of("approval_and_clarify", 45);
    let p = tool_complete_payload(
        "c1",
        "shell_exec",
        &rec["args"],
        0.1,
        "BLOCKED: the user denied this command; it was not run. Do not retry it.",
        true,
    );
    assert_same_shape(&p, &rec, &[]);
    assert_eq!(p["result"]["user_summary"], rec["result"]["user_summary"]);
    // `context`: the command, the path or the first question, at most 80 chars.
    assert_eq!(tool_context(&json!({"path": "notes.txt"})), "notes.txt");
    assert_eq!(
        tool_context(&json!({"questions": [{"question": "Which colour?"}]})),
        "Which colour?"
    );
    assert_eq!(tool_context(&json!({"command": "a\n  b"})), "a b");
    assert_eq!(
        tool_context(&json!({"command": "x".repeat(200)}))
            .chars()
            .count(),
        80
    );
    assert_eq!(tool_context(&json!({})), "");
}

#[tokio::test]
async fn full_turn_card_once_runs_the_tool_and_answers() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    let mut c = connect(&srv, true).await;
    let (rt, stored) = create(&mut c, 1).await;
    let (frames, card) = submit_until_card(&mut c, 2, &rt).await;

    // tool.generating, then tool.start, then the card (recorded order).
    let generating = pos(&frames, |f| is_event(f, "tool.generating"));
    let started = pos(&frames, |f| is_event(f, "tool.start"));
    assert!(generating < started);
    // recorded: tool_turn.jsonl:15, :17, :18
    assert_same_shape(
        &frames[generating]["params"],
        &recorded("tool_turn", 15)["params"],
        &[],
    );
    assert_same_shape(
        &frames[started]["params"],
        &recorded("tool_turn", 17)["params"],
        &[],
    );
    let start = &frames[started]["params"]["payload"];
    assert_eq!(start["name"], "shell_exec");
    assert_eq!(start["args"], json!({"command": "echo recorded"}));
    assert_eq!(start["context"], "echo recorded");
    assert_same_shape(&card, &recorded("tool_turn", 18), &[]);
    let p = &card["params"];
    assert_eq!(p["session_id"], rt.as_str());
    assert_eq!(p["command"], "echo recorded");
    assert_eq!(p["timeout_s"], 300);
    assert_eq!(p["choices"], json!(["once", "session", "always", "deny"]));
    assert_eq!(p["pattern_keys"], json!([p["pattern_key"]]));
    let srq = card["id"].as_str().unwrap();
    assert_eq!(srq.len(), "srq-".len() + 12);
    let rid = p["request_id"].as_str().unwrap();
    assert_eq!(rid.len(), 32);
    assert!(rid.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(
        srv.daemon.execs().is_empty(),
        "nothing runs before the answer"
    );

    send(
        &mut c,
        3,
        "approval.respond",
        respond(&rt, "once", &p["request_id"]),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let answered = pos(&frames, |f| f["id"] == 3);
    // recorded: tool_turn.jsonl:20-22 (result, then request.cancel, then tool.complete)
    assert_same_shape(
        &frames[answered]["result"],
        &recorded("tool_turn", 20)["result"],
        &[],
    );
    assert_eq!(frames[answered]["result"]["resolved"], 1);
    let cancel = pos(&frames, |f| is_event(f, "request.cancel"));
    let complete = pos(&frames, |f| is_event(f, "tool.complete"));
    assert!(answered < cancel && cancel < complete);
    assert_same_shape(
        &frames[cancel]["params"],
        &recorded("tool_turn", 21)["params"],
        &[],
    );
    assert_eq!(
        frames[cancel]["params"]["payload"],
        json!({"id": srq, "method": "approval", "reason": "resolved"})
    );
    // recorded: tool_turn.jsonl:22, `result` included.
    assert_same_shape(
        &frames[complete]["params"],
        &recorded("tool_turn", 22)["params"],
        &[],
    );
    let done = &frames[complete]["params"]["payload"];
    assert_eq!(done["tool_id"], start["tool_id"]);
    assert_eq!(
        done["result"],
        json!({
            "output": "ran: echo recorded",
            "exit_code": 0,
            "error": null,
            "approval": "Command required approval (Run this shell command in the session workspace) and was approved by the user.",
        })
    );
    // Our progress frames are not sent (ruling: `tool.progress` off).
    assert!(!frames.iter().any(|f| is_event(f, "tool.progress")));

    let mc = find(&frames, |f| is_event(f, "message.complete"));
    // recorded: tool_turn.jsonl:31
    assert_same_shape(&mc["params"], &recorded("tool_turn", 31)["params"], &[]);
    let payload = &mc["params"]["payload"];
    assert_eq!(payload["status"], "complete");
    assert_eq!(payload["usage"]["calls"], 2);
    assert_eq!(payload["usage"]["prompt"], 20);
    assert_eq!(payload["usage"]["context_used"], 10);
    let rows = payload["persisted_turn"]["row_ids"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "user, assistant with calls, tool, final");
    assert_eq!(
        payload["persisted_turn"]["final_assistant_row_id"],
        rows[3].clone()
    );

    let execs = srv.daemon.execs();
    assert_eq!(execs.len(), 1);
    assert_eq!(execs[0].0, "p_default", "the workspace is the profile's");
    assert_eq!(execs[0].1, "shell_exec");

    // The model saw the tool result in its second request.
    let reqs = srv.fake.requests();
    assert_eq!(reqs.len(), 2);
    let tool_names: Vec<&str> = reqs[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(tool_names.contains(&"clarify") && tool_names.contains(&"shell_exec"));

    // Resume rows of a tool turn: the tool row in the upstream display shape
    // (`session_history.py:333-346`), the empty assistant row with the calls
    // left out, the final answer as usual.
    let r = call(&mut c, 4, "session.resume", json!({"session_id": stored})).await;
    let m = r["result"]["messages"].as_array().unwrap().clone();
    assert_eq!(r["result"]["message_count"], 4);
    let roles: Vec<&str> = m.iter().map(|x| x["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["user", "tool", "assistant"]);
    let tool = &m[1];
    assert_eq!(tool["name"], "shell_exec");
    assert_eq!(tool["context"], "echo recorded");
    assert_eq!(tool["tool_call_id"], "call_fake1");
    assert_eq!(tool["args"], json!({"command": "echo recorded"}));
    assert!(tool["timestamp"].is_f64());
    assert!(tool.get("text").is_none() && tool.get("row_id").is_none());
    assert_eq!(m[2]["text"], "Hello from the fake model. ");
}

#[tokio::test]
async fn client_without_capabilities_gets_no_card_and_the_tool_is_refused() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    let mut c = connect(&srv, false).await;
    let (rt, _) = create(&mut c, 1).await;
    submit(&mut c, 2, &rt, "run it").await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(!frames
        .iter()
        .any(|f| f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))));
    let complete = find(&frames, |f| is_event(f, "tool.complete"));
    // recorded: approval_no_capabilities.jsonl:16
    assert_same_shape(
        &complete["params"],
        &recorded("approval_no_capabilities", 16)["params"],
        &[],
    );
    let result = &complete["params"]["payload"]["result"];
    assert_eq!(result["status"], "blocked");
    assert!(result["error"].as_str().unwrap().starts_with("BLOCKED:"));
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(mc["params"]["payload"]["status"], "complete");
    assert!(srv.daemon.execs().is_empty());
}

#[tokio::test]
async fn unanswered_card_expires_as_deny() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    srv.state
        .sessions
        .interaction
        .set_approval_timeout(Duration::from_millis(300));
    let mut c = connect(&srv, true).await;
    let (rt, _) = create(&mut c, 1).await;
    let (_, card) = submit_until_card(&mut c, 2, &rt).await;
    assert_eq!(card["params"]["timeout_s"], 1, "rounded up, never 0");
    let frames = read_until(&mut c, is_idle).await;
    let cancel = find(&frames, |f| is_event(f, "request.cancel"));
    assert_eq!(
        cancel["params"]["payload"],
        json!({"id": card["id"], "method": "approval", "reason": "timeout"})
    );
    let complete = find(&frames, |f| is_event(f, "tool.complete"));
    assert_eq!(complete["params"]["payload"]["result"]["status"], "blocked");
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
    // A late answer resolves nothing and runs nothing.
    let r = call(
        &mut c,
        3,
        "approval.respond",
        respond(&rt, "once", &card["params"]["request_id"]),
    )
    .await;
    assert_eq!(r["result"], json!({"resolved": 0}));
    assert!(srv.daemon.execs().is_empty());
}

#[tokio::test]
async fn replayed_stale_or_foreign_answers_resolve_nothing() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    let mut c = connect(&srv, true).await;
    let (other, _) = create(&mut c, 1).await;
    let (rt, _) = create(&mut c, 2).await;
    let (_, card) = submit_until_card(&mut c, 3, &rt).await;
    let rid = card["params"]["request_id"].clone();

    // recorded: approval_stale.jsonl:21 / :44 / :46 / :48
    let r = call(
        &mut c,
        4,
        "approval.respond",
        respond(&rt, "once", &json!("no-such")),
    )
    .await;
    assert_same_shape(&r["result"], &recorded("approval_stale", 21)["result"], &[]);
    assert_eq!(r["result"]["resolved"], 0);
    let r = call(&mut c, 5, "approval.respond", respond(&other, "once", &rid)).await;
    assert_eq!(r["result"]["resolved"], 0, "another session's card");
    let r = call(
        &mut c,
        6,
        "approval.respond",
        respond("deadbeef", "once", &rid),
    )
    .await;
    assert_same_shape(&r["error"], &recorded("approval_stale", 44)["error"], &[]);
    assert_eq!(r["error"]["code"], 4001);
    let r = call(&mut c, 7, "approval.respond", respond(&rt, "bogus", &rid)).await;
    assert_eq!(r["result"]["resolved"], 0);
    let r = call(&mut c, 8, "approval.respond", json!({"session_id": rt})).await;
    assert_eq!(r["result"]["resolved"], 0, "no request_id: nothing guessed");
    assert!(srv.daemon.execs().is_empty(), "the card is still open");

    let r = call(&mut c, 9, "approval.respond", respond(&rt, "once", &rid)).await;
    assert_eq!(r["result"]["resolved"], 1);
    let r = call(&mut c, 10, "approval.respond", respond(&rt, "once", &rid)).await;
    assert_eq!(r["result"]["resolved"], 0, "replayed");
    read_until(&mut c, is_idle).await;
    let r = call(&mut c, 11, "approval.respond", respond(&rt, "deny", &rid)).await;
    assert_eq!(r["result"]["resolved"], 0, "turn over");
    assert_eq!(srv.daemon.execs().len(), 1, "ran exactly once");
}

#[tokio::test]
async fn second_device_gets_the_card_on_resume_and_request_cancel_on_answer() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    let mut a = connect(&srv, true).await;
    let (rt, stored) = create(&mut a, 1).await;
    let (_, card) = submit_until_card(&mut a, 2, &rt).await;

    let mut b = connect(&srv, true).await;
    let r = call(&mut b, 1, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["open_requests"][0]["id"], card["id"]);

    send(
        &mut a,
        3,
        "approval.respond",
        respond(&rt, "once", &card["params"]["request_id"]),
    )
    .await;
    let fa = read_until(&mut a, is_idle).await;
    let fb = read_until(&mut b, is_idle).await;
    let ca = find(&fa, |f| is_event(f, "request.cancel"));
    let cb = find(&fb, |f| is_event(f, "request.cancel"));
    // recorded: resume_pending_approval.jsonl:32-33 (same frame, same seq)
    assert_eq!(ca, cb);
    assert_eq!(cb["params"]["payload"]["reason"], "resolved");
    assert!(fb.iter().any(|f| is_event(f, "tool.complete")));
    assert!(fb.iter().any(|f| is_event(f, "message.complete")));
}

#[tokio::test]
async fn disconnect_during_card_then_resume_returns_it_and_the_turn_goes_on() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    let mut a = connect(&srv, true).await;
    let (rt, stored) = create(&mut a, 1).await;
    let (_, card) = submit_until_card(&mut a, 2, &rt).await;
    a.close(None).await.unwrap();
    drop(a);
    // The turn waits; nothing runs without an answer.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(srv.daemon.execs().is_empty());

    let mut b = connect(&srv, true).await;
    // The live id is not a resume key (recorded: resume_pending_approval.jsonl:29).
    let r = call(
        &mut b,
        1,
        "session.resume",
        json!({"session_id": rt, "omit_messages": true}),
    )
    .await;
    assert_same_shape(
        &r["error"],
        &recorded("resume_pending_approval", 29)["error"],
        &[],
    );
    assert_eq!(r["error"]["code"], 4007);
    let r = call(
        &mut b,
        2,
        "session.resume",
        json!({"session_id": stored, "omit_messages": false, "cols": 96, "source": "desktop"}),
    )
    .await;
    // recorded: resume_pending_approval.jsonl:23 (`info` compared elsewhere)
    assert_same_shape(
        &r["result"],
        &recorded("resume_pending_approval", 23)["result"],
        &["info"],
    );
    let res = &r["result"];
    assert_eq!(res["running"], true);
    assert_eq!(res["status"], "waiting");
    assert_eq!(res["session_id"], rt.as_str());
    assert_eq!(res["open_requests"][0]["id"], card["id"]);
    assert_eq!(res["open_requests"][0]["method"], "approval");
    assert_eq!(res["open_requests"][0]["params"], card["params"]);
    let mut pending = card["params"].clone();
    pending.as_object_mut().unwrap().remove("session_id");
    assert_eq!(res["pending_approval"], pending);
    // The page asks for more: how long the card has been open. And every client can see who waits for what.
    let r = call(
        &mut b,
        20,
        "session.resume",
        json!({"session_id": stored, "details": true}),
    )
    .await;
    assert!(
        r["result"]["open_requests"][0]["open_for_s"].is_u64(),
        "{r}"
    );
    let r = call(&mut b, 21, "session.active_list", json!({})).await;
    let row = &r["result"]["sessions"][0];
    assert_eq!(row["session_key"], stored.as_str(), "{r}");
    assert_eq!(row["status"], "waiting");
    assert_eq!(row["waiting_for"], "approval");
    assert_eq!(row["tool"], "shell_exec");

    send(
        &mut b,
        3,
        "approval.respond",
        respond(&rt, "once", &card["params"]["request_id"]),
    )
    .await;
    let frames = read_until(&mut b, is_idle).await;
    // The card is not republished as a frame.
    assert!(!frames.iter().any(|f| is_server_request(f, "approval")));
    assert_eq!(find(&frames, |f| f["id"] == 3)["result"]["resolved"], 1);
    assert!(frames.iter().any(|f| is_event(f, "tool.complete")));
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
    assert_eq!(srv.daemon.execs().len(), 1);
}

#[tokio::test]
async fn interrupt_during_the_card_withdraws_it_before_answering() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    let mut c = connect(&srv, true).await;
    let (rt, stored) = create(&mut c, 1).await;
    let (_, card) = submit_until_card(&mut c, 2, &rt).await;
    send(&mut c, 3, "session.interrupt", json!({"session_id": rt})).await;
    let frames = read_until(&mut c, is_idle).await;
    let cancel = pos(&frames, |f| is_event(f, "request.cancel"));
    let answered = pos(&frames, |f| f["id"] == 3);
    // recorded: interrupt_during_tool.jsonl:41-44
    assert!(cancel < answered, "request.cancel goes before the result");
    assert_same_shape(
        &frames[cancel]["params"],
        &recorded("interrupt_during_tool", 41)["params"],
        &[],
    );
    assert_eq!(
        frames[cancel]["params"]["payload"],
        json!({"id": card["id"], "method": "approval", "reason": "interrupted"})
    );
    assert!(frames.iter().any(|f| is_event(f, "tool.complete")));
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    assert_same_shape(
        &mc["params"],
        &recorded("interrupt_during_tool", 44)["params"],
        &[],
    );
    let rows = mc["params"]["payload"]["persisted_turn"]["row_ids"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(rows, 4, "user, assistant with calls, tool, closing row");
    // The closing row keeps the history alternating; it is hidden.
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    let last = msgs.last().unwrap();
    assert_eq!(last.role, Role::Assistant);
    assert_eq!(last.display_kind.as_deref(), Some("hidden"));
    assert!(last.interrupted);
    let r = call(
        &mut c,
        4,
        "approval.respond",
        respond(&rt, "once", &card["params"]["request_id"]),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 0);
    assert!(srv.daemon.execs().is_empty());
}

#[tokio::test]
async fn interrupt_during_the_tool_cancels_it_on_the_daemon() {
    let srv = start(vec![shell("sleep 20"), hello()]).await;
    let mut c = connect(&srv, true).await;
    let (rt, _) = create(&mut c, 1).await;
    let (_, card) = submit_until_card(&mut c, 2, &rt).await;
    call(
        &mut c,
        3,
        "approval.respond",
        respond(&rt, "once", &card["params"]["request_id"]),
    )
    .await;
    wait_for("the exec", || srv.daemon.execs().len() == 1).await;
    let r = call(&mut c, 4, "session.interrupt", json!({"session_id": rt})).await;
    assert_eq!(r["result"], json!({"status": "interrupted"}));
    let frames = read_until(&mut c, is_idle).await;
    let complete = find(&frames, |f| is_event(f, "tool.complete"));
    // recorded: interrupt_during_tool.jsonl:25 (the tool's own interrupted
    // output), `result` included. The daemon reports a kill, not an exit
    // code: -1, never a made-up 130.
    assert_same_shape(
        &complete["params"],
        &recorded("interrupt_during_tool", 25)["params"],
        &[],
    );
    assert_eq!(
        complete["params"]["payload"]["result"],
        json!({
            "output": "partial\n[killed: the call was cancelled]",
            "exit_code": -1,
            "error": null,
            "approval": "Command required approval (Run this shell command in the session workspace) and was approved by the user, then interrupted.",
        })
    );
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    // recorded: interrupt_during_tool.jsonl:26
    assert_same_shape(
        &mc["params"],
        &recorded("interrupt_during_tool", 26)["params"],
        &[],
    );
    assert_eq!(mc["params"]["payload"]["status"], "interrupted");
    assert_eq!(mc["params"]["payload"]["text"], Value::Null);
    let rows = &mc["params"]["payload"]["persisted_turn"]["row_ids"];
    assert_eq!(
        rows.as_array().unwrap().len(),
        4,
        "user, assistant with calls, tool, closing row (recorded: 4)"
    );
    assert_eq!(srv.daemon.cancels().len(), 1);
}

#[tokio::test]
async fn clarify_is_asked_and_answered() {
    let q = json!({"questions": [{"question": "Which colour?", "choices": ["blue", "red"]}]});
    let srv = start(vec![
        calls("clarify", q.clone()),
        hello(),
        calls("clarify", q),
        hello(),
    ])
    .await;
    let mut c = connect(&srv, true).await;
    let (rt, _) = create(&mut c, 1).await;
    submit(&mut c, 2, &rt, "ask me").await;
    let frames = read_until(&mut c, |f| is_server_request(f, "clarify")).await;
    let req = frames.last().unwrap().clone();
    // recorded: approval_and_clarify.jsonl:17
    assert_same_shape(&req, &recorded("approval_and_clarify", 17), &[]);
    assert_eq!(
        req["params"]["questions"],
        json!([{"qid": "q0", "question": "Which colour?", "choices": ["blue", "red"], "multi_select": false}])
    );
    let r = call(
        &mut c,
        3,
        "clarify.lock",
        json!({"request_id": req["id"], "question_id": "q0", "answer": "blue"}),
    )
    .await;
    // recorded: approval_and_clarify.jsonl:19
    assert_eq!(r["result"], recorded("approval_and_clarify", 19)["result"]);
    let frames = read_until(&mut c, is_idle).await;
    assert!(frames.iter().any(|f| is_event(f, "tool.complete")));
    let again = call(
        &mut c,
        4,
        "clarify.lock",
        json!({"request_id": req["id"], "question_id": "q0", "answer": "red"}),
    )
    .await;
    assert_eq!(again["result"]["status"], "expired", "already answered");

    // Second turn: answered with the response frame itself (the app's
    // single-question path).
    submit(&mut c, 5, &rt, "ask me again").await;
    let frames = read_until(&mut c, |f| is_server_request(f, "clarify")).await;
    let req = frames.last().unwrap().clone();
    let answer = json!({"jsonrpc": "2.0", "id": req["id"], "result": {"answer": "red"}});
    c.send(Message::text(answer.to_string())).await.unwrap();
    read_until(&mut c, is_idle).await;

    let reqs = srv.fake.requests();
    assert_eq!(reqs.len(), 4);
    let tool_msg = |r: &Value| {
        r["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(tool_msg(&reqs[1]).contains("blue"));
    assert!(tool_msg(&reqs[3]).contains("red"));
}

#[tokio::test]
async fn delete_while_a_tool_runs_is_refused_then_keeps_the_profile_workspace() {
    let srv = start(vec![shell("echo recorded"), hello()]).await;
    let mut c = connect(&srv, true).await;
    let (rt, stored) = create(&mut c, 1).await;
    let (_, card) = submit_until_card(&mut c, 2, &rt).await;
    let (status, body) = http_delete(&srv, &stored).await;
    assert_eq!(status, 409);
    assert_eq!(body, json!({"detail": "session busy"}));
    send(
        &mut c,
        3,
        "approval.respond",
        respond(&rt, "deny", &card["params"]["request_id"]),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let complete = find(&frames, |f| is_event(f, "tool.complete"));
    assert_eq!(complete["params"]["payload"]["result"]["status"], "blocked");
    assert!(srv.daemon.execs().is_empty(), "denied: never run");
    let (status, _) = http_delete(&srv, &stored).await;
    assert_eq!(status, 200);
    // The workspace is the profile's, shared by its other sessions: no drop for one session.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(srv.daemon.drops().is_empty(), "{:?}", srv.daemon.drops());
}

#[tokio::test]
async fn malformed_or_huge_arguments_are_refused_cleanly() {
    let long = "x".repeat(20 * 1024);
    let huge = "y".repeat(512 * 1024);
    let srv = start(vec![shell(&long), hello(), shell(&huge), hello(), hello()]).await;
    let mut c = connect(&srv, true).await;
    let (rt, _) = create(&mut c, 1).await;
    // A command too long to show on a card: a tool error, no card, the turn goes on.
    submit(&mut c, 2, &rt, "long").await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(!frames.iter().any(|f| is_server_request(f, "approval")));
    let r = tool_result(&frames, false, true);
    assert_eq!(
        (r["output"].clone(), r["exit_code"].clone()),
        (json!(""), json!(-1))
    );
    assert!(r["error"].as_str().unwrap().contains("too long"));
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
    // Arguments over the per-call cap (256 KiB; 512 KiB here, 2x over it):
    // that call is refused with a tool error, no card, and the turn goes on
    // to the model's answer; nothing panics.
    submit(&mut c, 3, &rt, "huge").await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(!frames.iter().any(|f| is_event(f, "error")));
    assert!(!frames.iter().any(|f| is_server_request(f, "approval")));
    let r = tool_result(&frames, false, true);
    assert!(r["error"].as_str().unwrap().contains("too large"));
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
    // The session stays usable.
    submit(&mut c, 4, &rt, "hi").await;
    let frames = read_until(&mut c, is_idle).await;
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
    assert!(srv.daemon.execs().is_empty());
}

#[tokio::test]
async fn endless_tool_calls_are_capped() {
    let mut script: Vec<Scripted> = (0..51)
        .map(|_| calls("read_file", json!({"path": "notes.txt"})))
        .collect();
    script.push(hello());
    let srv = start(script).await;
    let mut c = connect(&srv, true).await;
    let (rt, _) = create(&mut c, 1).await;
    submit(&mut c, 2, &rt, "loop").await;
    let frames = read_until(&mut c, is_idle).await;
    let completes: Vec<&Value> = frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .collect();
    assert_eq!(completes.len(), 51);
    let first = &completes[0]["params"]["payload"]["result"];
    assert_same_shape(first, &recorded_tool_result(false, false), &[]);
    assert_eq!(first["output"], "hello from the fake daemon");
    assert_eq!(first["exit_code"], 0);
    let last = &completes[50]["params"]["payload"]["result"];
    assert_same_shape(last, &recorded_tool_result(false, true), &[]);
    assert!(last["error"]
        .as_str()
        .unwrap()
        .contains("limit of 50 tool rounds"));
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
    assert_eq!(srv.daemon.execs().len(), 50);
}

/// `read_file` delivers its whole page through the server (real proxy tool, real client, real agent
/// and store): each stored tool row keeps its page and the daemon's continuation footer, and calls at
/// the offsets the footers give return every byte of the file once (no gap, no overlap).
#[tokio::test]
async fn read_file_over_64_kib_reads_back_whole_page_by_page() {
    const PAGE: usize = 64 * 1024 + 256;
    let offsets: Vec<usize> = (0..300_000).step_by(PAGE).collect();
    let mut script: Vec<Scripted> = offsets
        .iter()
        .map(|o| {
            Scripted::ToolCalls(vec![ScriptedToolCall {
                id: format!("call_{o}"),
                name: "read_file".into(),
                args_json: match o {
                    0 => json!({"path": "big.txt"}),
                    o => json!({"path": "big.txt", "offset": o}),
                }
                .to_string(),
            }])
        })
        .collect();
    script.push(hello());
    let srv = start(script).await;
    let mut c = connect(&srv, true).await;
    let (rt, stored) = create(&mut c, 1).await;
    submit(&mut c, 2, &rt, "read the big file").await;
    read_until(&mut c, is_idle).await;
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    let rows = msgs.iter().filter(|m| m.role == Role::Tool);
    let mut joined = String::new();
    for (row, from) in rows.zip(&offsets) {
        let next = from + PAGE;
        let footer =
            format!("\n[truncated: read up to byte {next} of 300000; continue with offset={next}]");
        let page = match row.content.strip_suffix(&footer) {
            Some(p) => p,
            None => {
                assert_eq!(
                    Some(from),
                    offsets.last(),
                    "only the last page has no footer"
                );
                &row.content
            }
        };
        joined.push_str(page);
    }
    assert_eq!(joined.len(), 300_000);
    assert!(joined == big_file(), "the pages are the file");
}

/// A deleted session's workspace that could not be dropped is logged (one
/// fixed line with the stored id, never content): the daemon unreachable, or
/// tools turned off since the session was created with them. A session
/// without tools has no workspace: nothing is logged.
#[tokio::test]
async fn failed_or_skipped_workspace_drop_is_logged() {
    use neo_server::methods::SessionLayer;
    let srv = start_with(vec![], false).await;
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let layer = |tools: Option<Arc<ToolClient>>| {
        let sink = lines.clone();
        SessionLayer::new(
            srv.state.store.clone(),
            &srv.state.config,
            srv.state.agent.clone(),
        )
        .with_tools(tools)
        .with_logger(neo_server::log::Logger::with_sink(move |l| {
            sink.lock().unwrap().push(l.to_owned());
        }))
    };
    let unreachable = srv.state.sessions.tools.clone();
    assert!(unreachable.as_ref().is_some_and(|c| !c.is_available()));

    layer(unreachable.clone())
        .drop_profile_workspace("aaaaaa")
        .await;
    layer(None).drop_profile_workspace("bbbbbb").await;
    // A deleted SESSION drops nothing and logs nothing: its workspace is its profile's.
    layer(unreachable)
        .drop_deleted_workspace("20261113_000000_cccccc", true)
        .await;
    let got = lines.lock().unwrap().clone();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[0].starts_with("neo-server: WARNING "), "{}", got[0]);
    assert!(got[0].contains("aaaaaa"), "{}", got[0]);
    assert!(got[0].contains("unavailable"), "{}", got[0]);
    assert!(got[1].contains("bbbbbb"), "{}", got[1]);
    assert!(got[1].contains("tools are disabled"), "{}", got[1]);
}

#[tokio::test]
async fn daemon_down_is_a_tool_error_and_the_turn_goes_on() {
    let srv = start_with(
        vec![calls("read_file", json!({"path": "notes.txt"})), hello()],
        false,
    )
    .await;
    let mut c = connect(&srv, true).await;
    // A session created while the daemon is down has no tools (frozen at
    // creation, see tools_config.rs); this one had them, the daemon then
    // went away.
    let rec = srv
        .state
        .store
        .create_session(neo_store::NewSession {
            model: "fake-model".into(),
            system_prompt: String::new(),
            tools_json: json!(["clarify", "read_file"]).to_string(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    let r = call(&mut c, 1, "session.resume", json!({"session_id": rec.id.0})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    submit(&mut c, 2, &rt, "read").await;
    let frames = read_until(&mut c, is_idle).await;
    // A failure is an ordinary tool.complete with the error in the result
    // (shape of the recorded result, `error` a string).
    let r = tool_result(&frames, false, true);
    assert_eq!(r["output"], "");
    assert_eq!(r["exit_code"], -1);
    assert!(r["error"].as_str().unwrap().contains("unavailable"));
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
}

#[tokio::test]
async fn non_zero_exit_reports_the_exit_code() {
    let srv = start(vec![shell("false && echo"), hello()]).await;
    let mut c = connect(&srv, true).await;
    let (rt, _) = create(&mut c, 1).await;
    let (_, card) = submit_until_card(&mut c, 2, &rt).await;
    send(
        &mut c,
        3,
        "approval.respond",
        respond(&rt, "once", &card["params"]["request_id"]),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let complete = find(&frames, |f| is_event(f, "tool.complete"));
    // recorded: tool_turn_error.jsonl:43 (a command that ran and failed:
    // its exit code, `error` null), `result` included.
    assert_same_shape(
        &complete["params"],
        &recorded("tool_turn_error", 43)["params"],
        &[],
    );
    let r = &complete["params"]["payload"]["result"];
    assert_eq!(r["output"], "boom");
    assert_eq!(r["exit_code"], 1);
    assert_eq!(r["error"], Value::Null);
    assert_eq!(
        find(&frames, |f| is_event(f, "message.complete"))["params"]["payload"]["status"],
        "complete"
    );
}
