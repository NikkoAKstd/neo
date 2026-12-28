//! `ExecuteCodeTool`, the server side of `execute_code`: its approval card,
//! and the script's tool calls relayed through the agent (`ToolHost`), over
//! the real client and the real daemon connection loop. The script runner is
//! a fake (portable: runs on macOS too): its "script" is a JSON list of
//! steps `{"tool", "args"}`, each sent as a callback like the real
//! `neo_tools` module does; `{"tool": "sleep"}` waits for the cancel.
#![cfg(unix)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    Agent, AgentEvent, ApprovalDecision, ApprovalSpec, HistoryMessage, NewHistoryMessage, Question,
    RepoError, SessionRepo, SessionSnapshot, Tool, ToolRegistry, TurnInteraction,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::code::ExecuteCodeTool;
use neo_tools::daemon::server::{serve, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use neo_tools::proxy::ProxyTool;
use neo_tools::web_search::WebSearchTool;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

// ------------------------------------------------------------ fake runner

/// The daemon side: `execute_code` plays its steps through callbacks; the
/// file tools and `web_fetch` answer at once.
#[derive(Default)]
struct ScriptRunner {
    execs: Mutex<Vec<(String, Value)>>,
}

#[async_trait]
impl ToolRunner for ScriptRunner {
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        self.execs
            .lock()
            .unwrap()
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
                if code == "nopython" {
                    return Err("python_unavailable".into());
                }
                let Ok(steps) = serde_json::from_str::<Vec<Value>>(code) else {
                    return done(false, "SyntaxError\n[exit code 1]".into());
                };
                let mut out = String::new();
                for s in steps {
                    let tool = s["tool"].as_str().unwrap_or_default();
                    if tool == "sleep" {
                        ctx.cancel.cancelled().await;
                        out.push_str("[killed: the call was cancelled]");
                        return done(false, out);
                    }
                    match ctx.callbacks.request(tool, s["args"].clone()).await {
                        Ok(c) => out.push_str(&format!("ok: {c}\n")),
                        Err(e) => out.push_str(&format!("err: {e}\n")),
                    }
                }
                out.push_str("[exit code 0]");
                done(true, out)
            }
            "read_file" => done(true, format!("content of {}", call.args["path"])),
            "write_file" => done(true, format!("wrote {}", call.args["path"])),
            "web_fetch" => done(true, format!("page {}", call.args["url"])),
            _ => Err("unknown_tool".into()),
        }
    }
    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

struct Daemon {
    runner: Arc<ScriptRunner>,
    client: Arc<ToolClient>,
    _dir: tempfile::TempDir,
}

async fn daemon() -> Daemon {
    let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let path: PathBuf = dir.path().join("t.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let runner = Arc::new(ScriptRunner::default());
    tokio::spawn(serve(listener, runner.clone(), ServerCaps::default()));
    let client = Arc::new(ToolClient::connect(
        &path,
        ClientCaps {
            backoff_min: Duration::from_millis(20),
            backoff_max: Duration::from_millis(100),
            ..ClientCaps::default()
        },
    ));
    for _ in 0..500 {
        if client.is_available() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(client.is_available());
    Daemon {
        runner,
        client,
        _dir: dir,
    }
}

// ------------------------------------------------------------ fake Tavily

/// Answers every request with one search result; counts the requests.
async fn tavily() -> (String, Arc<Mutex<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(0));
    let s = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let s = s.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                // The whole request: head, then the body (a JSON object).
                loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        if buf[i + 4..].ends_with(b"}") {
                            break;
                        }
                    }
                }
                *s.lock().unwrap() += 1;
                let body = json!({"results": [
                    {"title": "Found", "url": "https://example.org/", "content": "an extract"}
                ]})
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), seen)
}

// ------------------------------------------------------------ agent

#[derive(Default)]
struct FakeRepo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
    next_id: AtomicI64,
}

impl FakeRepo {
    fn seed(&self, id: &str) {
        self.sessions.lock().unwrap().insert(
            id.into(),
            (
                SessionSnapshot {
                    id: id.into(),
                    model: "m".into(),
                    system_prompt: String::new(),
                    tools: None,
                    extra_tools: vec![],
                    reasoning_effort: None,
                    ..Default::default()
                },
                vec![HistoryMessage {
                    role: "user".into(),
                    content: "go".into(),
                    interrupted: false,
                    display_kind: None,
                    tool_calls_json: None,
                    tool_call_id: None,
                }],
            ),
        );
    }
    fn tool_result(&self, id: &str) -> String {
        self.sessions.lock().unwrap()[id]
            .1
            .iter()
            .find(|m| m.role == "tool")
            .map(|m| m.content.clone())
            .expect("tool message")
    }
}

#[async_trait]
impl SessionRepo for FakeRepo {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        let g = self.sessions.lock().unwrap();
        g.get(id).map(|s| s.0.clone()).ok_or(RepoError::NotFound)
    }
    async fn history(&self, id: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        let g = self.sessions.lock().unwrap();
        g.get(id).map(|s| s.1.clone()).ok_or(RepoError::NotFound)
    }
    async fn append(&self, id: &str, msg: NewHistoryMessage) -> Result<i64, RepoError> {
        let mut g = self.sessions.lock().unwrap();
        let s = g.get_mut(id).ok_or(RepoError::NotFound)?;
        s.1.push(HistoryMessage {
            role: msg.role,
            content: msg.content,
            interrupted: msg.interrupted,
            display_kind: msg.display_kind,
            tool_calls_json: msg.tool_calls_json,
            tool_call_id: msg.tool_call_id,
        });
        Ok(self.next_id.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

/// Scripted answers (then `Deny`), recording every card.
#[derive(Default)]
struct Ui {
    decisions: Mutex<Vec<ApprovalDecision>>,
    cards: Mutex<Vec<ApprovalSpec>>,
}

#[async_trait]
impl TurnInteraction for Ui {
    async fn approve(
        &self,
        _session: &str,
        spec: &ApprovalSpec,
        _cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.cards.lock().unwrap().push(spec.clone());
        let mut d = self.decisions.lock().unwrap();
        if d.is_empty() {
            ApprovalDecision::Deny
        } else {
            d.remove(0)
        }
    }
    async fn clarify(
        &self,
        _session: &str,
        _q: Vec<Question>,
        _cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

struct Run {
    events: Vec<AgentEvent>,
    result: String,
}

/// One model reply calling `execute_code` with `steps`, then a closing
/// text; the registry holds the script tools a server registers.
async fn run(d: &Daemon, search: &str, steps: Value, ui: &Ui) -> Run {
    run_code(d, search, steps.to_string(), ui).await
}

async fn run_code(d: &Daemon, search: &str, code: String, ui: &Ui) -> Run {
    let fake = FakeLlm::start(vec![
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "c1".into(),
            name: "execute_code".into(),
            args_json: json!({ "code": code }).to_string(),
        }]),
        Scripted::Text(vec!["done".into()]),
    ]);
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s");
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let mut reg = ToolRegistry::new();
    for n in ["read_file", "write_file", "web_fetch"] {
        reg.register(Box::new(ProxyTool::new(d.client.clone(), n).unwrap()));
    }
    reg.register(Box::new(
        WebSearchTool::new("tvly-key".into()).with_endpoint(search),
    ));
    reg.register(Box::new(ExecuteCodeTool::new(d.client.clone())));
    let agent = Agent::new(llm, repo.clone(), reg);
    let (tx, mut rx) = mpsc::channel(64);
    let turn = agent.run_turn_persisted("s", CancellationToken::new(), tx, ui);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    let (res, events) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(turn, collect)
    })
    .await
    .expect("the turn ends");
    assert!(res.is_ok(), "{res:?}");
    Run {
        events,
        result: repo.tool_result("s"),
    }
}

fn progress(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolProgress { chunk, .. } => Some(chunk.as_str()),
            _ => None,
        })
        .collect()
}

fn tools_run(d: &Daemon) -> Vec<String> {
    d.runner
        .execs
        .lock()
        .unwrap()
        .iter()
        .map(|e| e.0.clone())
        .collect()
}

// ------------------------------------------------------------ card

fn tool() -> ExecuteCodeTool {
    ExecuteCodeTool::new(Arc::new(ToolClient::connect(
        "/nonexistent/neo.sock",
        ClientCaps::default(),
    )))
}

#[tokio::test]
async fn the_card_shows_the_exact_code_and_is_one_shot() {
    let t = tool();
    assert_eq!(t.name(), "execute_code");
    assert_eq!(t.schema()["parameters"]["required"], json!(["code"]));
    let code = "import neo_tools\nprint(neo_tools.read_file('a'))\t# \\n";
    let spec = t.approval(&json!({ "code": code })).expect("a card");
    // Laid out as written (real newlines and tabs, backslashes untouched), never cut.
    assert_eq!(spec.command, code);
    assert_eq!(spec.pattern_key, "execute_code");
    assert!(!spec.allow_session && !spec.allow_permanent);
    assert!(spec.description.contains("Python"), "{}", spec.description);
    // What could hide or reorder the code is escaped.
    let spec = t
        .approval(&json!({"code": "x = 1 \u{202e}# y\u{1b}[2J"}))
        .unwrap();
    assert_eq!(spec.command, "x = 1 \\u{202e}# y\\u{1b}[2J");
    let spec = t.approval(&json!({"code": "a\rb"})).unwrap();
    assert_eq!(spec.command, "a\\rb");
}

#[tokio::test]
async fn malformed_or_too_long_code_gets_no_card_and_does_not_run() {
    let t = tool();
    let long = "x".repeat(neo_tools::proxy::MAX_DISPLAY_BYTES + 1);
    for args in [
        json!({}),
        json!({"code": ""}),
        json!({"code": "  \n "}),
        json!({"code": 3}),
        json!({ "code": long }),
    ] {
        assert!(t.approval(&args).is_none(), "{args}");
    }
    let ok = "x".repeat(neo_tools::proxy::MAX_DISPLAY_BYTES);
    assert!(t.approval(&json!({ "code": ok })).is_some());
}

// ------------------------------------------------------------ through the agent

/// A script reading a file (no card), writing one (its own card, marked
/// `via execute_code`), fetching a page and searching the web: every call
/// reaches its implementation (the daemon for the proxied tools, the
/// server-side `web_search` for the search) under the normal policy; each
/// is shown as progress of the `execute_code` call and listed in its result.
#[tokio::test]
async fn script_calls_reach_their_tools_under_the_normal_policy() {
    let d = daemon().await;
    let (search, searched) = tavily().await;
    let ui = Ui {
        decisions: Mutex::new(vec![ApprovalDecision::Once, ApprovalDecision::Once]),
        ..Default::default()
    };
    let steps = json!([
        {"tool": "read_file", "args": {"path": "a.txt"}},
        {"tool": "write_file", "args": {"path": "b.txt", "content": "hi"}},
        {"tool": "web_fetch", "args": {"url": "https://example.org/"}},
        {"tool": "web_search", "args": {"query": "rust"}},
    ]);
    let r = run(&d, &search, steps.clone(), &ui).await;

    let cards = ui.cards.lock().unwrap().clone();
    assert_eq!(cards.len(), 2, "{cards:?}");
    assert_eq!(cards[0].pattern_key, "execute_code");
    assert_eq!(cards[0].command, steps.to_string());
    assert_eq!(cards[1].pattern_key, "write_file:b.txt");
    assert!(
        cards[1].description.starts_with("via execute_code: "),
        "{}",
        cards[1].description
    );
    assert_eq!(
        tools_run(&d),
        ["execute_code", "read_file", "write_file", "web_fetch"]
    );
    assert_eq!(*searched.lock().unwrap(), 1);

    // The script got every result.
    assert!(
        r.result.contains("ok: content of \"a.txt\""),
        "{}",
        r.result
    );
    assert!(r.result.contains("ok: wrote \"b.txt\""), "{}", r.result);
    assert!(r.result.contains("ok: page \"https://example.org/\""));
    assert!(r.result.contains("an extract"), "{}", r.result);
    // Visible: one progress line per nested call, and the list in the result.
    let p = progress(&r.events);
    for name in ["read_file", "write_file", "web_fetch", "web_search"] {
        assert!(p.contains(&format!("] {name} ")), "{name}: {p}");
    }
    assert!(r.result.contains("[tool calls made by the script: 4]"));
    assert!(r
        .result
        .contains("write_file {\"content\":\"hi\",\"path\":\"b.txt\"} → ok"));
    // Only the outer call is a call of the model.
    let starts = r
        .events
        .iter()
        .filter(|e| matches!(e, AgentEvent::ToolStart { .. }))
        .count();
    assert_eq!(starts, 1);
}

/// A refused nested call reaches the script as an error (a `ToolError` in
/// Python) with the refusal text, and the script goes on.
#[tokio::test]
async fn a_denied_nested_call_is_an_error_and_the_script_continues() {
    let d = daemon().await;
    let (search, _) = tavily().await;
    let ui = Ui {
        decisions: Mutex::new(vec![ApprovalDecision::Once, ApprovalDecision::Deny]),
        ..Default::default()
    };
    let steps = json!([
        {"tool": "write_file", "args": {"path": "b.txt", "content": "hi"}},
        {"tool": "read_file", "args": {"path": "a.txt"}},
    ]);
    let r = run(&d, &search, steps, &ui).await;
    assert!(
        r.result
            .contains("err: BLOCKED: the user denied this command; it was not run."),
        "{}",
        r.result
    );
    assert!(
        r.result.contains("ok: content of \"a.txt\""),
        "{}",
        r.result
    );
    assert!(r.result.contains("[exit code 0]"));
    assert_eq!(tools_run(&d), ["execute_code", "read_file"]);
    assert!(r.result.contains("write_file {"), "{}", r.result);
    assert!(r.result.contains("→ error: BLOCKED"), "{}", r.result);
}

/// Denying the script's own card runs nothing.
#[tokio::test]
async fn a_denied_script_runs_nothing() {
    let d = daemon().await;
    let (search, _) = tavily().await;
    let ui = Ui::default();
    let r = run(
        &d,
        &search,
        json!([{"tool": "read_file", "args": {"path": "a"}}]),
        &ui,
    )
    .await;
    assert!(r.result.starts_with("BLOCKED"), "{}", r.result);
    assert!(tools_run(&d).is_empty());
}

/// A daemon without `python3`: a clear tool error.
#[tokio::test]
async fn python_unavailable_is_a_clear_error() {
    let d = daemon().await;
    let (search, _) = tavily().await;
    let ui = Ui {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let r = run_code(&d, &search, "nopython".into(), &ui).await;
    assert!(
        r.result.starts_with("error: execute_code is unavailable"),
        "{}",
        r.result
    );
    assert!(r.result.contains("python3"), "{}", r.result);
}

/// A failed script (`ok:false`) is a tool error carrying its output.
#[tokio::test]
async fn a_failed_script_is_an_error_with_its_output() {
    let d = daemon().await;
    let (search, _) = tavily().await;
    let ui = Ui {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let r = run_code(&d, &search, "not json".into(), &ui).await;
    assert_eq!(r.result, "error: SyntaxError\n[exit code 1]");
}

// ------------------------------------------------------------ state and environment

struct NoHost;

#[async_trait]
impl neo_core::ToolHost for NoHost {
    async fn call_nested(
        &self,
        _s: &str,
        _t: &str,
        _a: Value,
        _c: &CancellationToken,
    ) -> Result<neo_core::ToolOutput, String> {
        Err("no nested calls here".into())
    }
}

struct Scope;

#[async_trait]
impl neo_tools::proxy::EnvScope for Scope {
    async fn key(&self, _session: &str) -> Option<String> {
        Some("proj-abc".into())
    }
}

/// What the daemon receives for the arguments the model wrote: the server's decisions (state kept,
/// the environment of the profile's project) are there, the model's own attempts are not.
#[tokio::test]
async fn the_daemon_gets_the_servers_state_and_environment_and_nothing_the_model_forged() {
    for (state, forged, want_state) in [
        (
            true,
            json!({"state": false, "reset": true, "envk": "proj-evil"}),
            true,
        ),
        (false, json!({"state": true, "envk": "x"}), false),
    ] {
        let d = daemon().await;
        let t = ExecuteCodeTool::new(d.client.clone())
            .with_state(state)
            .with_env_scope(Arc::new(Scope));
        let mut args = json!({"code": "[]"});
        args.as_object_mut()
            .unwrap()
            .extend(forged.as_object().unwrap().clone());
        let args = t.prepare_args("s", args);
        let (tx, _rx) = mpsc::channel(8);
        let ctx = neo_core::ToolCtx {
            session_id: "s".into(),
            call_id: "c".into(),
            cancel: CancellationToken::new(),
            progress: tx,
            host: Some(Arc::new(NoHost)),
        };
        let _ = t.call(ctx, args).await;
        let execs = d.runner.execs.lock().unwrap().clone();
        let sent = &execs
            .iter()
            .find(|e| e.0 == "execute_code")
            .expect("sent")
            .1;
        assert_eq!(sent["envk"], "proj-abc", "{sent}");
        assert_eq!(
            sent.get("state").and_then(Value::as_bool),
            want_state.then_some(true),
            "{sent}"
        );
        assert_eq!(
            sent.get("reset").and_then(Value::as_bool),
            want_state
                .then_some(true)
                .filter(|_| forged.get("reset").is_some()),
            "{sent}"
        );
    }
}

/// The search by meaning speaks to the daemon with arguments of its own: the model's are dropped.
#[tokio::test]
async fn a_model_cannot_ask_for_the_index_of_the_documents() {
    let d = daemon().await;
    let t = ProxyTool::new(d.client.clone(), "search_files").unwrap();
    let args = json!({
        "target": "documents", "pattern": "a", "index": "texts", "document": "b", "near": ["00"],
    });
    let args = t.prepare_args("s", args);
    assert_eq!(args, json!({"target": "documents", "pattern": "a"}));
}

/// `shell_exec` gets the project environment from the server too, and cannot name one itself.
#[tokio::test]
async fn shell_commands_get_the_servers_environment_key_only() {
    let d = daemon().await;
    let t = ProxyTool::new(d.client.clone(), "shell_exec")
        .unwrap()
        .with_env_scope(Arc::new(Scope));
    let args = t.prepare_args("s", json!({"command": "pip list", "envk": "proj-evil"}));
    assert!(args.get("envk").is_none(), "{args}");
    let (tx, _rx) = mpsc::channel(8);
    let ctx = neo_core::ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: CancellationToken::new(),
        progress: tx,
        host: None,
    };
    let _ = t.call(ctx, args).await;
    let execs = d.runner.execs.lock().unwrap().clone();
    let sent = &execs.iter().find(|e| e.0 == "shell_exec").expect("sent").1;
    assert_eq!(sent["envk"], "proj-abc", "{sent}");
}
