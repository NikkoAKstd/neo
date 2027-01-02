//! De bout en bout : la CLI sur le vrai noyau, un faux LLM (SSE scriptées) et, pour les
//! approbations, un faux démon d'outils. Le terminal est scripté.
#![cfg(unix)]

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use neo_cli::args::{ChatArgs, SessionsAction};
use neo_cli::chat::{Chat, ChatOpts, TurnEnd};
use neo_cli::cmd;
use neo_cli::engine::Engine;
use neo_cli::render::{sink, Sink};
use neo_cli::repl::{self, Flow};
use neo_cli::term::{Input, Terminal};
use neo_store::config::Config;
use neo_store::SessionId;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::daemon::server::{serve, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::{json, Value};
use tokio::net::UnixListener;

// ------------------------------------------------------------ terminal scripté

struct ScriptedTerm {
    interactive: bool,
    inputs: Mutex<VecDeque<Input>>,
    said: Mutex<String>,
    prompts: Mutex<Vec<String>>,
}

impl ScriptedTerm {
    fn new(interactive: bool, lines: &[&str]) -> Arc<ScriptedTerm> {
        Arc::new(ScriptedTerm {
            interactive,
            inputs: Mutex::new(lines.iter().map(|l| Input::Line((*l).into())).collect()),
            said: Mutex::default(),
            prompts: Mutex::default(),
        })
    }
    fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }
}

#[async_trait]
impl Terminal for ScriptedTerm {
    fn interactive(&self) -> bool {
        self.interactive
    }
    async fn read_line(&self, prompt: &str, _history: bool) -> Input {
        self.prompts.lock().unwrap().push(prompt.to_owned());
        self.inputs
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Input::Eof)
    }
    fn say(&self, text: &str) {
        self.said.lock().unwrap().push_str(text);
    }
}

// ------------------------------------------------------------ sorties capturées

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
    fn sink(&self) -> Sink {
        sink(self.clone())
    }
}

// ------------------------------------------------------------ faux démon d'outils

#[derive(Default)]
struct Runner {
    execs: Mutex<Vec<(String, Value)>>,
}

#[async_trait]
impl ToolRunner for Runner {
    async fn exec(&self, call: ExecCall, _ctx: CallCtx) -> Result<Output, String> {
        let endless = call.args["path"] == "endless.txt";
        let saved = (call.tool == "checkpoint").then(|| match call.args["action"].as_str() {
            Some("list") => {
                "c2 9s ago write_file a.txt (4 bytes)\nc1 70s ago write_file a.txt (4 bytes)"
            }
            Some("diff") if call.args["id"] == "c1" => {
                "--- a.txt\n+++ a.txt\n@@ -1 +1 @@\n-one\n+three\n"
            }
            Some("diff") => "--- a.txt\n+++ a.txt\n@@ -1 +1 @@\n-two\n+three\n",
            _ => "restored",
        });
        self.execs.lock().unwrap().push((call.tool, call.args));
        if endless {
            tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        }
        Ok(Output {
            ok: true,
            content: saved.unwrap_or("ran it\n[exit code 0]").into(),
            truncated: false,
        })
    }
    async fn drop_workspace(&self, _session_id: &str) -> Result<(), String> {
        Ok(())
    }
}

struct Daemon {
    path: PathBuf,
    runner: Arc<Runner>,
    _dir: tempfile::TempDir,
}

fn start_daemon() -> Daemon {
    let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let path = dir.path().join("t.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let runner = Arc::new(Runner::default());
    tokio::spawn(serve(listener, runner.clone(), ServerCaps::default()));
    Daemon {
        path,
        runner,
        _dir: dir,
    }
}

// ------------------------------------------------------------ montage

struct Env {
    engine: Arc<Engine>,
    term: Arc<ScriptedTerm>,
    out: Buf,
    err: Buf,
    fake: FakeLlm,
    daemon: Option<Daemon>,
    dir: tempfile::TempDir,
}

fn text(t: &str) -> Scripted {
    Scripted::Text(vec![t.into()])
}

fn call(id: &str, name: &str, args: Value) -> Scripted {
    Scripted::ToolCalls(vec![ScriptedToolCall {
        id: id.into(),
        name: name.into(),
        args_json: args.to_string(),
    }])
}

async fn env(script: Vec<Scripted>, with_daemon: bool, tty: bool, answers: &[&str]) -> Env {
    env_on(FakeLlm::start(script), with_daemon, tty, answers).await
}

async fn env_on(fake: FakeLlm, with_daemon: bool, tty: bool, answers: &[&str]) -> Env {
    env_with(fake, with_daemon, tty, answers, |_| ()).await
}

async fn env_with(
    fake: FakeLlm,
    with_daemon: bool,
    tty: bool,
    answers: &[&str],
    change: impl FnOnce(&mut Config),
) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    let daemon = with_daemon.then(start_daemon);
    if let Some(d) = &daemon {
        cfg.tools.enabled = true;
        cfg.tools.socket = d.path.clone();
    }
    change(&mut cfg);
    let term = ScriptedTerm::new(tty, answers);
    let engine = Engine::with_config(cfg, dir.path(), term.clone())
        .await
        .unwrap();
    Env {
        engine: Arc::new(engine),
        term,
        out: Buf::default(),
        err: Buf::default(),
        fake,
        daemon,
        dir,
    }
}

impl Env {
    async fn chat(&self, opts: ChatOpts) -> Chat {
        Chat::start(
            self.engine.clone(),
            self.term.clone(),
            self.out.sink(),
            self.err.sink(),
            opts,
        )
        .await
        .unwrap()
    }
    fn execs(&self) -> Vec<(String, Value)> {
        self.daemon
            .as_ref()
            .map(|d| d.runner.execs.lock().unwrap().clone())
            .unwrap_or_default()
    }
}

// ------------------------------------------------------------ tours

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_streams_the_answer_to_stdout_and_stores_the_session() {
    let e = env(
        vec![Scripted::Text(vec!["Hel".into(), "lo".into()])],
        false,
        false,
        &[],
    )
    .await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let end = chat
        .send_with("hi   there", Default::default())
        .await
        .unwrap();
    assert!(matches!(end, TurnEnd::Completed { .. }), "{end:?}");
    assert_eq!(e.out.text(), "Hello\n");
    assert!(e.err.text().is_empty(), "{}", e.err.text());
    // Persistée comme sur le serveur : titre du premier message, deux messages.
    let rec = e
        .engine
        .store()
        .get_session(&chat.session.id)
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("hi there"));
    let page = e
        .engine
        .store()
        .messages_page(&rec.id, 10, 0, neo_store::MessageOrder::Oldest)
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.rows[1].content, "Hello");
    // La requête au modèle porte le prompt système figé et le message.
    let req = &e.fake.requests()[0];
    assert_eq!(req["messages"][0]["role"], "system");
    assert_eq!(
        req["messages"].as_array().unwrap().last().unwrap()["content"],
        "hi   there"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_model_ends_the_turn_with_an_error_on_stderr() {
    let e = env(vec![Scripted::Status(400)], false, false, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let end = chat.send_with("hello", Default::default()).await.unwrap();
    assert!(matches!(end, TurnEnd::Failed(_)), "{end:?}");
    assert_eq!(end.exit_code(), 1);
    assert!(e.out.text().is_empty());
    assert!(e.err.text().contains("error:"), "{}", e.err.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_turn_is_interrupted_with_code_130() {
    let e = env(vec![text("never read")], false, false, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let cancel = tokio_util_cancelled();
    let end = chat.send_with("hello", cancel).await.unwrap();
    assert_eq!(end, TurnEnd::Interrupted);
    assert_eq!(end.exit_code(), 130);
}

fn tokio_util_cancelled() -> tokio_util::sync::CancellationToken {
    let c = tokio_util::sync::CancellationToken::new();
    c.cancel();
    c
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quiet_mode_prints_only_the_answer() {
    let e = env(
        vec![
            call("c1", "clarify", json!({"questions":[{"question":"Q?"}]})),
            text("ok"),
        ],
        true,
        true,
        &["x"],
    )
    .await;
    let mut chat = e
        .chat(ChatOpts {
            quiet: true,
            ..ChatOpts::default()
        })
        .await;
    chat.send_with("go", Default::default()).await.unwrap();
    assert_eq!(e.out.text(), "ok\n");
    assert!(e.err.text().is_empty(), "{}", e.err.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_and_continue_carry_the_history() {
    let e = env(
        vec![text("first answer"), text("second answer")],
        false,
        false,
        &[],
    )
    .await;
    let mut args = ChatArgs {
        query: Some("remember 42".into()),
        quiet: true,
        ..ChatArgs::default()
    };
    let code = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 0);
    args.query = Some("what number?".into());
    args.continue_last = true;
    cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await
    .unwrap();
    assert_eq!(e.out.text(), "first answer\nsecond answer\n");
    let second = &e.fake.requests()[1];
    let all = second["messages"].to_string();
    assert!(
        all.contains("remember 42") && all.contains("first answer"),
        "{all}"
    );
    // Une seule session, reprise par son début d'identifiant.
    let page = e
        .engine
        .store()
        .session_page(neo_store::SessionQuery {
            limit: 10,
            offset: 0,
            min_messages: 0,
            archived: neo_store::ArchivedFilter::Include,
            order: neo_store::SessionOrder::Recent,
        })
        .await
        .unwrap();
    assert_eq!(page.total, 1);
    let id = &page.rows[0].id.0;
    let by_prefix = e.engine.resolve_session(&id[..10]).await.unwrap();
    assert_eq!(&by_prefix.id.0, id);
    assert!(e.engine.resolve_session("nope").await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_output_is_one_result_object_on_stdout() {
    let e = env(vec![text("hello there")], false, false, &[]).await;
    let args = ChatArgs {
        query: Some("hi".into()),
        output_format: neo_cli::json_out::OutputFormat::Json,
        ..ChatArgs::default()
    };
    let code = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(e.out.text().trim()).expect("stdout is one JSON object");
    assert_eq!(v["type"], "result");
    assert_eq!(v["subtype"], "success");
    assert_eq!(v["result"], "hello there");
    assert!(v["session_id"].as_str().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_schema_validates_the_reply_and_flags_a_mismatch() {
    let schema = r#"{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}}"#;
    let e = env(vec![text("{\"n\": 7}")], false, false, &[]).await;
    let args = ChatArgs {
        query: Some("give n".into()),
        output_format: neo_cli::json_out::OutputFormat::Json,
        json_schema: Some(schema.into()),
        ..ChatArgs::default()
    };
    let code = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(e.out.text().trim()).unwrap();
    assert_eq!(v["structured_output"]["n"], 7);
    // The schema is sent to the model with the prompt.
    assert!(e.fake.requests()[0]["messages"]
        .to_string()
        .contains("JSON schema"));

    let e = env(vec![text("{\"n\": \"x\"}")], false, false, &[]).await;
    let code = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(e.out.text().trim()).unwrap();
    assert_eq!(v["subtype"], "schema_mismatch");
    assert_eq!(v["is_error"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_schema_without_json_output_is_refused() {
    let e = env(vec![], false, false, &[]).await;
    let args = ChatArgs {
        query: Some("x".into()),
        json_schema: Some("{}".into()),
        ..ChatArgs::default()
    };
    let r = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await;
    assert!(r.unwrap_err().0.contains("--json-schema"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_budget_stops_the_tools_and_exits_with_the_budget_code() {
    let e = env(
        vec![
            call("c1", "shell_exec", json!({"command": "echo hi"})),
            text("wrapped up"),
        ],
        true,
        false,
        &[],
    )
    .await;
    let args = ChatArgs {
        query: Some("go".into()),
        output_format: neo_cli::json_out::OutputFormat::Json,
        max_tokens: Some(1),
        ..ChatArgs::default()
    };
    let code = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, cmd::BUDGET_EXIT);
    let v: Value = serde_json::from_str(e.out.text().trim()).unwrap();
    assert_eq!(v["subtype"], "budget_exceeded");
    assert_eq!(v["limit"], "tokens");
    assert_eq!(v["result"], "wrapped up");
    assert!(
        e.execs().is_empty(),
        "the refused call never reached the daemon"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dollar_budget_needs_a_price_and_a_sane_value() {
    let e = env(vec![text("x")], false, false, &[]).await;
    let mut args = ChatArgs {
        query: Some("go".into()),
        max_budget_usd: Some(1.0),
        ..ChatArgs::default()
    };
    let r = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await;
    assert!(r.unwrap_err().0.contains("price_input"));
    args.max_budget_usd = Some(-1.0);
    let r = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await;
    assert!(r.unwrap_err().0.contains("positive"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plan_mode_refuses_commands_from_the_flag_and_the_slash_command() {
    let e = env(
        vec![
            call("c1", "shell_exec", json!({"command": "echo hi"})),
            text("done"),
        ],
        true,
        false,
        &[],
    )
    .await;
    let mut chat = e
        .chat(ChatOpts {
            plan: true,
            yolo: true,
            ..ChatOpts::default()
        })
        .await;
    assert!(chat.plan_on());
    chat.send_with("go", Default::default()).await.unwrap();
    assert!(e.execs().is_empty(), "plan mode beats yolo");
    // `/plan off` leaves it; `/plan` toggles back on.
    repl::command(&mut chat, "/plan off").await.unwrap();
    assert!(!chat.plan_on());
    repl::command(&mut chat, "/plan").await.unwrap();
    assert!(chat.plan_on());
}

fn lines_of(out: &Buf) -> Vec<Value> {
    out.text()
        .lines()
        .map(|l| serde_json::from_str(l).expect("every stdout line is JSON"))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stream_input_runs_one_turn_per_message_and_answers_cards() {
    use tokio::io::AsyncWriteExt;
    let e = env(
        vec![
            text("first"),
            call("c1", "shell_exec", json!({"command": RISKY})),
            text("second"),
        ],
        true,
        false,
        &[],
    )
    .await;
    let args = ChatArgs {
        input_format: neo_cli::json_out::InputFormat::StreamJson,
        ..ChatArgs::default()
    };
    let opts = cmd::chat_opts(&args);
    let mut chat = neo_cli::chat::Chat::start(
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
        opts,
    )
    .await
    .unwrap();
    let front = Arc::new(neo_cli::stream_in::StreamFront::new(e.out.sink()));
    e.engine.state.sessions.interaction.set_front(front.clone());
    let (mut tx, rx) = tokio::io::duplex(8192);
    let err = e.err.sink();
    let run = tokio::spawn(async move {
        neo_cli::stream_in::run(&mut chat, None, tokio::io::BufReader::new(rx), front, &err)
            .await
            .unwrap()
    });
    tx.write_all(
        b"{\"type\":\"user\",\"text\":\"one\"}\nnot json\n{\"type\":\"user\",\"text\":\"two\"}\n",
    )
    .await
    .unwrap();
    // The second turn asks for approval: answer only once the request is out.
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while !e.out.text().contains("approval_request") {
        assert!(
            tokio::time::Instant::now() < end,
            "no approval request: {}",
            e.out.text()
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    tx.write_all(b"{\"type\":\"approval_response\",\"id\":\"a1\",\"decision\":\"once\"}\n")
        .await
        .unwrap();
    drop(tx);
    assert_eq!(run.await.unwrap(), 0);
    let all = lines_of(&e.out);
    let results: Vec<&Value> = all.iter().filter(|v| v["type"] == "result").collect();
    assert_eq!(results.len(), 2, "{all:?}");
    assert_eq!(results[0]["result"], "first");
    assert_eq!(results[1]["result"], "second");
    assert!(
        all.iter().any(|v| v["type"] == "error"),
        "the bad line is reported"
    );
    let req = all
        .iter()
        .find(|v| v["type"] == "approval_request")
        .unwrap();
    assert_eq!(req["id"], "a1");
    assert_eq!(e.execs().len(), 1, "the approved command ran");
}

/// Waits for a stdout line that satisfies `pred`.
async fn wait_line(out: &Buf, pred: impl Fn(&Value) -> bool) -> Value {
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(v) = lines_of(out).into_iter().find(|v| pred(v)) {
            return v;
        }
        assert!(
            tokio::time::Instant::now() < end,
            "timed out: {}",
            out.text()
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_serves_prompts_updates_permissions_and_plan_mode() {
    use tokio::io::AsyncWriteExt;
    let e = env(
        vec![
            text("hello editor"),
            call("c1", "shell_exec", json!({"command": RISKY})),
            text("cleaned"),
        ],
        true,
        false,
        &[],
    )
    .await;
    let (mut tx, rx) = tokio::io::duplex(1 << 16);
    let (engine, term, out, err) = (e.engine.clone(), e.term.clone(), e.out.sink(), e.err.sink());
    let server = tokio::spawn(async move {
        let client = neo_cli::acp::Client::new(out, Default::default());
        let input = tokio::io::BufReader::new(rx);
        neo_cli::acp::serve(engine, term, input, client, err, Default::default())
            .await
            .unwrap()
    });
    let send = |v: Value| {
        let line = format!("{v}\n");
        async move { line }
    };
    tx.write_all(
        send(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}))
            .await
            .as_bytes(),
    )
    .await
    .unwrap();
    let init = wait_line(&e.out, |v| v["id"] == 1).await;
    assert_eq!(init["result"]["protocolVersion"], 1);
    assert_eq!(init["result"]["agentCapabilities"]["loadSession"], true);

    tx.write_all(send(json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/work","mcpServers":[]}})).await.as_bytes())
        .await
        .unwrap();
    let new = wait_line(&e.out, |v| v["id"] == 2).await;
    let sid = new["result"]["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(new["result"]["modes"]["currentModeId"], "default");

    tx.write_all(send(json!({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":sid,"prompt":[{"type":"text","text":"hi"}]}})).await.as_bytes())
        .await
        .unwrap();
    let done = wait_line(&e.out, |v| v["id"] == 3).await;
    assert_eq!(done["result"]["stopReason"], "end_turn");
    let all = lines_of(&e.out);
    assert!(all.iter().any(|v| v["method"] == "session/update"
        && v["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        && v["params"]["update"]["content"]["text"] == "hello editor"));

    // A risky command: the editor is asked, and answers "Allow once".
    tx.write_all(send(json!({"jsonrpc":"2.0","id":4,"method":"session/prompt","params":{"sessionId":sid,"prompt":[{"type":"text","text":"clean"}]}})).await.as_bytes())
        .await
        .unwrap();
    let ask = wait_line(&e.out, |v| v["method"] == "session/request_permission").await;
    assert!(ask["params"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["kind"] == "allow_once"));
    tx.write_all(send(json!({"jsonrpc":"2.0","id":ask["id"],"result":{"outcome":{"outcome":"selected","optionId":"once"}}})).await.as_bytes())
        .await
        .unwrap();
    let done = wait_line(&e.out, |v| v["id"] == 4).await;
    assert_eq!(done["result"]["stopReason"], "end_turn");
    assert_eq!(e.execs().len(), 1);
    assert!(lines_of(&e.out)
        .iter()
        .any(|v| v["params"]["update"]["sessionUpdate"] == "tool_call"));

    // Modes and errors.
    tx.write_all(send(json!({"jsonrpc":"2.0","id":5,"method":"session/set_mode","params":{"sessionId":sid,"modeId":"plan"}})).await.as_bytes())
        .await
        .unwrap();
    wait_line(&e.out, |v| v["id"] == 5 && v["result"].is_object()).await;
    assert!(e.engine.state.sessions.plan_modes.is_on(&sid));
    tx.write_all(
        send(json!({"jsonrpc":"2.0","id":6,"method":"nope"}))
            .await
            .as_bytes(),
    )
    .await
    .unwrap();
    let bad = wait_line(&e.out, |v| v["id"] == 6).await;
    assert_eq!(bad["error"]["code"], -32601);
    drop(tx);
    assert_eq!(server.await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continue_without_a_session_is_an_error() {
    let e = env(vec![], false, false, &[]).await;
    let args = ChatArgs {
        query: Some("x".into()),
        continue_last: true,
        ..ChatArgs::default()
    };
    let r = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await;
    assert!(r.unwrap_err().0.contains("no session"));
}

// ------------------------------------------------------------ approbations

const RISKY: &str = "rm -rf /tmp/neo-m5-scratch";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_command_runs_and_the_card_shows_it() {
    let e = env(
        vec![
            call("c1", "shell_exec", json!({"command": RISKY})),
            text("done"),
        ],
        true,
        true,
        &["o"],
    )
    .await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let end = chat
        .send_with("clean up", Default::default())
        .await
        .unwrap();
    assert!(matches!(end, TurnEnd::Completed { .. }), "{end:?}");
    let said = e.term.said();
    assert!(
        said.contains("Approval required") && said.contains(RISKY),
        "{said}"
    );
    assert_eq!(e.execs().len(), 1);
    assert_eq!(e.execs()[0].1["command"], RISKY);
    assert_eq!(e.out.text(), "done\n");
    // Les lignes d'outil vont sur stderr, jamais sur stdout.
    assert!(e.err.text().contains("◇ shell_exec"), "{}", e.err.text());
    assert!(e.err.text().contains("✓ shell_exec"), "{}", e.err.text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_denied_command_never_reaches_the_daemon() {
    let e = env(
        vec![
            call("c1", "shell_exec", json!({"command": RISKY})),
            text("understood"),
        ],
        true,
        true,
        &["d"],
    )
    .await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.send_with("clean up", Default::default())
        .await
        .unwrap();
    assert!(e.execs().is_empty());
    assert_eq!(e.out.text(), "understood\n");
    // Le modèle a été informé du refus.
    let last = e.fake.requests().last().unwrap().to_string();
    assert!(last.to_lowercase().contains("den"), "{last}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_terminal_a_command_is_denied_unless_yolo() {
    let e = env(
        vec![
            call("c1", "shell_exec", json!({"command": RISKY})),
            text("no run"),
        ],
        true,
        false,
        &[],
    )
    .await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.send_with("clean up", Default::default())
        .await
        .unwrap();
    assert!(e.execs().is_empty());
    assert!(
        e.term.said().contains("not a terminal"),
        "{}",
        e.term.said()
    );

    let e = env(
        vec![
            call("c1", "shell_exec", json!({"command": RISKY})),
            text("ran"),
        ],
        true,
        false,
        &[],
    )
    .await;
    let mut chat = e
        .chat(ChatOpts {
            yolo: true,
            ..ChatOpts::default()
        })
        .await;
    chat.send_with("clean up", Default::default())
        .await
        .unwrap();
    assert_eq!(e.execs().len(), 1);
    assert!(e.term.said().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hard_floor_beats_yolo() {
    let e = env(
        vec![
            call("c1", "shell_exec", json!({"command": "rm -rf /"})),
            text("blocked"),
        ],
        true,
        true,
        &[],
    )
    .await;
    let mut chat = e
        .chat(ChatOpts {
            yolo: true,
            ..ChatOpts::default()
        })
        .await;
    chat.send_with("wipe", Default::default()).await.unwrap();
    assert!(e.execs().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clarify_questions_are_asked_in_the_terminal() {
    let e = env(
        vec![
            call(
                "c1",
                "clarify",
                json!({"questions":[{"question":"Which color?","choices":["red","blue"]}]}),
            ),
            text("blue it is"),
        ],
        true,
        true,
        &["2"],
    )
    .await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.send_with("paint", Default::default()).await.unwrap();
    assert!(e.term.said().contains("Which color?"), "{}", e.term.said());
    let last = e.fake.requests().last().unwrap().to_string();
    assert!(last.contains("blue"), "{last}");
    assert_eq!(e.out.text(), "blue it is\n");
}

// ------------------------------------------------------------ REPL et commandes

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_repl_runs_turns_and_slash_commands_until_quit() {
    let e = env(
        vec![text("hi back"), text("second")],
        false,
        true,
        &[
            "hello",
            "/title My chat",
            "/usage",
            "again",
            "/quit",
            "ignored",
        ],
    )
    .await;
    let mut chat = e.chat(ChatOpts::default()).await;
    repl::run(&mut chat).await.unwrap();
    assert_eq!(e.out.text(), "hi back\nsecond\n");
    let err = e.err.text();
    assert!(err.contains("Ask anything, or type"), "{err}");
    assert!(err.contains("rust agent"), "{err}");
    assert!(err.contains("title updated"), "{err}");
    assert!(err.contains("tokens"), "{err}");
    let rec = e
        .engine
        .store()
        .get_session(&chat.session.id)
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("My chat"));
    // `/quit` a arrêté la lecture : la ligne suivante n'a pas été consommée.
    assert_eq!(e.term.inputs.lock().unwrap().len(), 1);
}

/// `@file` and `!command`: what they bring goes with the message, once, and only in its conversation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_brings_files_and_the_output_of_commands() {
    let lines = [
        "!echo sorti; echo mal >&2; exit 3",
        "lis @src/main.rs et @nulle-part",
        "suite",
        "!echo perdu",
        "/new",
        "autre",
        "/quit",
    ];
    let e = env(
        vec![text("un"), text("deux"), text("trois")],
        false,
        true,
        &lines,
    )
    .await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let first = chat.session.id.clone();
    repl::run(&mut chat).await.unwrap();
    let said = |rows: Vec<neo_store::MessageRecord>| -> Vec<String> {
        let mine = rows.into_iter().filter(|m| m.role == neo_store::Role::User);
        mine.map(|m| m.content).collect()
    };
    let rows = said(e.engine.store().last_messages(&first, 10).await.unwrap().0);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows[0].starts_with("lis @src/main.rs et @nulle-part\n\n[file: src/main.rs]\n"),
        "{rows:?}"
    );
    assert!(rows[0].contains("fn main"), "{rows:?}");
    assert!(
        rows[0].contains("$ echo sorti; echo mal >&2; exit 3\n"),
        "{rows:?}"
    );
    assert!(
        rows[0].contains("sorti") && rows[0].contains("mal"),
        "{rows:?}"
    );
    assert!(rows[0].ends_with("[exit code 3]"), "{rows:?}");
    assert_eq!(rows[1], "suite");
    let rows = said(
        e.engine
            .store()
            .last_messages(&chat.session.id, 10)
            .await
            .unwrap()
            .0,
    );
    assert_eq!(rows, ["autre"]);
    let err = e.err.text();
    assert!(
        err.contains("sorti\n") && err.contains("goes with your next message"),
        "{err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_commands_come_from_the_data_folder_and_from_the_project() {
    let lines = [
        "/skills",
        "/ship prod",
        "/both",
        "/review it",
        "/ships",
        "/quit",
    ];
    let e = env(
        vec![text("un"), text("deux"), text("trois")],
        false,
        true,
        &lines,
    )
    .await;
    let project = tempfile::tempdir().unwrap();
    let put = |dir: &std::path::Path, name: &str, body: &str| {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), body).unwrap();
    };
    let home = e.engine.home.join("commands");
    put(
        &home,
        "ship.md",
        "---\nargument-hint: <env>\n---\nShip to $1.",
    );
    put(&home, "both.md", "From the data folder.");
    put(
        &project.path().join(".neo/commands"),
        "both.md",
        "From the project.",
    );
    put(
        &project.path().join(".neo/commands"),
        "review.md",
        "Our own review.",
    );
    std::fs::create_dir_all(project.path().join("src")).unwrap();
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.session.cwd = Some(project.path().join("src").display().to_string());
    let id = chat.session.id.clone();
    repl::run(&mut chat).await.unwrap();
    let rows = e.engine.store().last_messages(&id, 10).await.unwrap().0;
    let mine = rows.into_iter().filter(|m| m.role == neo_store::Role::User);
    let mine: Vec<String> = mine.map(|m| m.content).collect();
    assert_eq!(
        mine,
        [
            "/ship prod\n\n[command: ship]\nShip to prod.",
            "/both\n\n[command: both]\nFrom the project.",
            "/review it\n\n[command: review]\nOur own review.\n\nArguments: it",
        ]
    );
    let err = e.err.text();
    assert!(
        err.contains("/ship <env>") && err.contains("unknown command /ships"),
        "{err}"
    );
    let title = e.engine.store().get_session(&id).await.unwrap().title;
    assert_eq!(title.as_deref(), Some("/ship prod"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slash_commands_manage_sessions_and_the_model() {
    let e = env(vec![text("one"), text("two")], false, true, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.send_with("first topic", Default::default())
        .await
        .unwrap();
    let first = chat.session.id.0.clone();

    assert_eq!(
        repl::command(&mut chat, "/new").await.unwrap(),
        Flow::Continue
    );
    assert_ne!(chat.session.id.0, first);
    chat.send_with("second topic", Default::default())
        .await
        .unwrap();

    repl::command(&mut chat, "/sessions 1").await.unwrap();
    assert!(!e.err.text().contains(&first), "{}", e.err.text());
    repl::command(&mut chat, "/sessions").await.unwrap();
    let err = e.err.text();
    assert!(
        err.contains(&first) && err.contains("first topic") && err.contains("second topic"),
        "{err}"
    );

    repl::command(&mut chat, &format!("/resume {first}"))
        .await
        .unwrap();
    assert_eq!(chat.session.id.0, first);
    assert!(
        e.err.text().contains("you> first topic"),
        "{}",
        e.err.text()
    );

    repl::command(&mut chat, "/model").await.unwrap();
    assert!(e.err.text().contains("model: "), "{}", e.err.text());
    repl::command(&mut chat, "/model nope").await.unwrap();
    assert!(e.err.text().contains("unknown model"), "{}", e.err.text());

    repl::command(&mut chat, "/frobnicate").await.unwrap();
    assert!(e.err.text().contains("unknown command /frobnicate"));
    assert_eq!(repl::command(&mut chat, "/exit").await.unwrap(), Flow::Quit);
    assert_eq!(repl::command(&mut chat, "/q").await.unwrap(), Flow::Quit);

    // `/yolo` bascule le mode de la session.
    repl::command(&mut chat, "/yolo").await.unwrap();
    assert!(chat.opts.yolo);
    assert!(e.engine.state.sessions.registry.yolo(&first));
    repl::command(&mut chat, "/yolo").await.unwrap();
    assert!(!e.engine.state.sessions.registry.yolo(&first));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_subcommands_list_show_and_rename() {
    let e = env(vec![text("an answer")], false, false, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.send_with("a question", Default::default())
        .await
        .unwrap();
    let id = chat.session.id.0.clone();
    let store = e.engine.store();
    let out = Buf::default();

    cmd::sessions_store(
        SessionsAction::List {
            limit: 10,
            all: false,
        },
        store,
        out.sink(),
    )
    .await
    .unwrap();
    assert!(
        out.text().contains(&id) && out.text().contains("a question"),
        "{}",
        out.text()
    );

    let out = Buf::default();
    cmd::sessions_store(
        SessionsAction::Show {
            session: id[..10].into(),
            limit: 10,
        },
        store,
        out.sink(),
    )
    .await
    .unwrap();
    assert!(
        out.text().contains("you> a question") && out.text().contains("neo> an answer"),
        "{}",
        out.text()
    );

    let out = Buf::default();
    cmd::sessions_store(
        SessionsAction::Rename {
            session: id.clone(),
            title: vec!["Renamed".into(), "chat".into()],
        },
        store,
        out.sink(),
    )
    .await
    .unwrap();
    assert_eq!(
        store
            .get_session(&SessionId(id))
            .await
            .unwrap()
            .title
            .as_deref(),
        Some("Renamed chat")
    );
    let _ = &e.dir;
}

// ------------------------------------------------------------ le binaire `neo`

#[test]
fn the_neo_binary_answers_a_query_without_any_server() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["pong".into()])]);
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("config.yaml"),
        format!(
            "llm:\n  base_url: {}/v1\n  model: fake-model\n",
            fake.base_url
        ),
    )
    .unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_neo"))
            .args(args)
            .env("NEO_HOME", home.path())
            .env_remove("OPEN_ROUTER_KEY")
            .output()
            .unwrap()
    };
    let out = run(&["-q", "ping", "-Q"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "pong\n");
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let listed = run(&["sessions", "list"]);
    assert!(listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stdout).contains("ping"));

    let version = run(&["--version"]);
    let shown = format!("neo {}\n", neo_server::VERSION);
    assert_eq!(String::from_utf8_lossy(&version.stdout), shown);
    assert_eq!(String::from_utf8_lossy(&run(&["version"]).stdout), shown);
    let unknown = run(&["-m", "nope", "-q", "x"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown model"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transient_failure_exits_4_and_retry_replays_the_turn_without_a_new_message() {
    let e = env(
        vec![
            Scripted::Cut {
                after_chunks: 1,
                chunks: vec!["par".into(), "tial".into()],
            },
            text("recovered"),
        ],
        false,
        false,
        &[],
    )
    .await;
    let run = |args: ChatArgs| {
        let (engine, term) = (e.engine.clone(), e.term.clone());
        let (out, err) = (e.out.sink(), e.err.sink());
        async move { cmd::run_chat(&args, engine, term, out, err).await.unwrap() }
    };
    let first = ChatArgs {
        query: Some("do the thing".into()),
        output_format: neo_cli::json_out::OutputFormat::Json,
        ..ChatArgs::default()
    };
    assert_eq!(run(first).await, cmd::RETRY_EXIT);
    let v: Value = serde_json::from_str(e.out.text().trim()).unwrap();
    assert_eq!(
        (v["subtype"].as_str(), v["retryable"].as_bool()),
        (Some("error"), Some(true)),
        "{v}"
    );
    let sid = v["session_id"].as_str().unwrap().to_owned();

    let again = ChatArgs {
        resume: Some(sid.clone()),
        retry: true,
        output_format: neo_cli::json_out::OutputFormat::Json,
        ..ChatArgs::default()
    };
    assert_eq!(run(again).await, 0);
    let last = e.out.text().lines().last().unwrap().to_owned();
    let v: Value = serde_json::from_str(&last).unwrap();
    assert_eq!(
        (v["subtype"].as_str(), v["result"].as_str()),
        (Some("success"), Some("recovered")),
        "{v}"
    );
    // The message was replayed, not sent twice.
    let (rows, _) = e
        .engine
        .state
        .store
        .last_messages(&neo_store::SessionId(sid.clone()), 10)
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|m| m.role == neo_store::Role::User)
            .count(),
        1
    );

    // Nothing left to retry once the turn finished; and --retry takes no message.
    let nothing = ChatArgs {
        resume: Some(sid.clone()),
        retry: true,
        ..ChatArgs::default()
    };
    assert!(cmd::run_chat(
        &nothing,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink()
    )
    .await
    .is_err());
    let both = ChatArgs {
        resume: Some(sid),
        retry: true,
        query: Some("x".into()),
        ..ChatArgs::default()
    };
    assert!(cmd::run_chat(
        &both,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink()
    )
    .await
    .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permanent_failure_keeps_exit_code_1() {
    let e = env(vec![Scripted::Status(400)], false, false, &[]).await;
    let args = ChatArgs {
        query: Some("hi".into()),
        output_format: neo_cli::json_out::OutputFormat::Json,
        ..ChatArgs::default()
    };
    let code = cmd::run_chat(
        &args,
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
        e.err.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 1);
    let v: Value = serde_json::from_str(e.out.text().trim()).unwrap();
    assert!(v.get("retryable").is_none(), "{v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eval_runs_each_case_in_a_fresh_session_and_reports_pass_and_fail() {
    let e = env(
        vec![text("Paris is the capital."), text("It is Lyon.")],
        false,
        false,
        &[],
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cases.yaml");
    std::fs::write(
        &path,
        "cases:\n  - name: capital\n    message: Capital of France?\n    expect: {contains: [paris], ignore_case: true, max_tool_calls: 0}\n  - name: wrong\n    message: Capital again?\n    expect: {contains: [Paris], not_contains: [Lyon]}\n",
    )
    .unwrap();
    let opts = |json| neo_cli::eval::EvalOpts {
        json,
        yolo: false,
        keep: false,
        only: None,
        models: vec![],
        against: None,
        repeat: 1,
        max_cost: None,
        allow_commands: false,
        no_sandbox: false,
        jobs: 1,
        allow_external: false,
        out_dir: None,
    };
    let code = neo_cli::eval::run(
        path.to_str().unwrap(),
        opts(false),
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 1);
    let text = e.out.text();
    assert!(text.contains("PASS capital"), "{text}");
    assert!(
        text.contains("FAIL wrong") && text.contains("does not contain \"Paris\""),
        "{text}"
    );
    assert!(text.contains("1/2 passed"), "{text}");
    // The sessions of the cases are gone.
    assert!(e.engine.latest_session().await.unwrap().is_none());

    // --only narrows, and a file that cannot be read is an error.
    let bad = neo_cli::eval::run(
        "/nonexistent.yaml",
        opts(true),
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
    )
    .await;
    assert!(bad.is_err());
}

/// A case may go on over several messages, its result is saved with `--json`, and a later run is compared with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eval_follows_a_conversation_and_compares_with_an_earlier_run() {
    let replies = ["ok", "Rome", "ok", "Lyon"].map(text).to_vec();
    let e = env(replies, false, false, &[]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cases.yaml");
    let saved = dir.path().join("before.json");
    std::fs::write(&path, "cases:\n  - {name: italy, message: Think of Italy., then: [Its capital?], expect: {contains: [Rome]}}\n").unwrap();
    let run = |json, against: Option<&std::path::Path>| {
        neo_cli::eval::run(
            path.to_str().unwrap(),
            neo_cli::eval::EvalOpts {
                json,
                yolo: false,
                keep: false,
                only: None,
                models: vec![],
                against: against.map(|p| p.display().to_string()),
                repeat: 1,
                max_cost: None,
                allow_commands: false,
                no_sandbox: false,
                jobs: 1,
                allow_external: false,
                out_dir: None,
            },
            e.engine.clone(),
            e.term.clone(),
            e.out.sink(),
        )
    };
    // A file that is not a result is refused before the first call.
    assert!(run(false, Some(&path)).await.is_err());
    assert_eq!(e.fake.requests().len(), 0);

    assert_eq!(run(true, None).await.unwrap(), 0, "{}", e.out.text());
    let asked = e.fake.requests();
    assert_eq!(asked.len(), 2);
    assert!(format!("{:?}", asked[1]).contains("Think of Italy."));
    let first = e.out.text();
    let v: Value = serde_json::from_str(first.trim()).unwrap();
    for key in ["input_tokens", "cached_tokens", "output_tokens"] {
        assert!(
            v[key].is_u64() && v[key] == v["cases"][0][key],
            "{key}: {v}"
        );
    }
    assert!(v["input_tokens"].as_u64() > Some(0), "{v}");
    std::fs::write(&saved, &first).unwrap();

    assert_eq!(run(false, Some(&saved)).await.unwrap(), 1);
    let text = e.out.text();
    let text = text.strip_prefix(&first).unwrap();
    for part in [
        "0/1 passed   ",
        "% from the cache), ",
        "passed      1/1        0/1\n",
        "no longer passes: italy\n",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

/// The same cases on several models: each is asked, the table names the cheapest that passes, and the sessions go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eval_compares_models_on_the_same_cases() {
    let fake = FakeLlm::start_routed(vec![
        (
            "model:big-id",
            vec![text("Paris"), text("Rome"), text("Paris")],
        ),
        ("model:small-id", vec![text("Paris"), text("Rome")]),
        ("model:tiny-id", vec![text("Lyon"), text("Rome")]),
    ]);
    let e = env_with(fake, false, false, &[], |c| {
        for (name, price) in [("big", 10.0), ("small", 1.0), ("tiny", 0.1)] {
            let yaml = format!("{{provider: default, model: {name}-id, price_input: {price}, price_output: {price}}}");
            c.models.insert(name.into(), serde_saphyr::from_str(&yaml).unwrap());
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cases.yaml");
    std::fs::write(&path, "models: [big, small, tiny]\ncases:\n  - {name: france, message: Capital of France?, expect: {contains: [Paris]}}\n  - {name: italy, message: Capital of Italy?, model: big, expect: {contains: [Rome]}}\n").unwrap();
    let run = |json, models: &[&str]| {
        neo_cli::eval::run(
            path.to_str().unwrap(),
            neo_cli::eval::EvalOpts {
                json,
                yolo: false,
                keep: false,
                only: json.then(|| "france".to_owned()),
                models: models.iter().map(|m| (*m).to_owned()).collect(),
                against: None,
                repeat: 1,
                max_cost: None,
                allow_commands: false,
                no_sandbox: false,
                jobs: 1,
                allow_external: false,
                out_dir: None,
            },
            e.engine.clone(),
            e.term.clone(),
            e.out.sink(),
        )
    };
    // A name nobody declared is refused before the first call.
    let unknown = run(false, &["big", "nobody"]).await;
    assert!(unknown.is_err());
    assert_eq!(e.fake.requests().len(), 0);

    assert_eq!(run(false, &[]).await.unwrap(), 0, "{}", e.out.text());
    let text = e.out.text();
    assert!(
        text.contains("  france, tiny: the reply does not contain \"Paris\""),
        "{text}"
    );
    for line in ["big    2/2", "small  2/2", "tiny   1/2"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(
        text.contains("Cheapest that passes every case: small."),
        "{text}"
    );
    assert!(e.engine.latest_session().await.unwrap().is_none());

    // One model given on the command line takes the place of those of the file.
    assert_eq!(run(true, &["big"]).await.unwrap(), 0);
    let last = e.out.text();
    let v: Value = serde_json::from_str(last.trim().lines().last().unwrap()).unwrap();
    assert_eq!(v["passed"], 1, "{v}");
    assert!(v["cost_usd"].as_f64().unwrap() > 0.0, "{v}");
}

/// `neo doctor --live`: every declared model is asked, the total is said, and one that fails makes the exit code 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_doctor_uses_the_accounts_and_says_the_cost() {
    let ping = || {
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "a".into(),
            name: "ping".into(),
            args_json: "{}".into(),
        }])
    };
    let fake = FakeLlm::start_routed(vec![
        ("model:fake-model", vec![ping(), ping()]),
        ("model:broken-id", vec![Scripted::Status(401)]),
        ("model:mute-id", vec![text("pong"), text("pong")]),
    ]);
    let e = env_with(fake, false, false, &[], |c| {
        for name in ["mute", "broken"] {
            let yaml = format!(
                "{{provider: default, model: {name}-id, price_input: 100, price_output: 100}}"
            );
            c.models
                .insert(name.into(), serde_saphyr::from_str(&yaml).unwrap());
        }
    })
    .await;
    let code = neo_cli::models::try_all(&e.engine.state, &e.out.sink()).await;
    let text = e.out.text();
    assert_eq!(code, 1, "{text}");
    for line in [
        "Real tries: 3 models, one short question each.",
        "[ok  ] ",
        "[warn] mute: answers, but did not call",
        "[FAIL] broken: ",
        "2/3 work; cost: $0.0",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
}

// ------------------------------------------------------------ effort et dispersion

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn effort_is_set_by_name_and_shown_as_text_without_a_terminal() {
    let e = env(vec![text("ok")], false, false, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    repl::command(&mut chat, "/effort").await.unwrap();
    assert!(e.err.text().contains("effort: auto"), "{}", e.err.text());
    repl::command(&mut chat, "/effort high").await.unwrap();
    let now = || async {
        let store = e.engine.store();
        store
            .session_reasoning_effort(&chat.session.id.clone())
            .await
    };
    assert_eq!(now().await.unwrap().as_deref(), Some("high"));
    repl::command(&mut chat, "/effort ultra").await.unwrap();
    assert!(e.err.text().contains("usage: /effort"));
    repl::command(&mut chat, "/effort auto").await.unwrap();
    let store = e.engine.store();
    let now = store.session_reasoning_effort(&chat.session.id).await;
    assert_eq!(now.unwrap(), None);
}

fn fan_out_script() -> Vec<(&'static str, Vec<Scripted>)> {
    vec![
        ("Read one", vec![text("one is fine")]),
        ("Read two", vec![text("two is broken")]),
        ("Write the synthesis", vec![text("Only two is broken.")]),
        (
            "go",
            vec![
                call(
                    "c1",
                    neo_core::fan_out::TOOL,
                    json!({"title": "Audit", "phases": [
                        {"name": "read", "goal": "Read {item}", "items": ["one", "two"]},
                        {"name": "report", "goal": "Write the synthesis"},
                    ]}),
                ),
                text("Launched."),
                text("Repair two."),
            ],
        ),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_of_the_terminal_is_traced_like_one_of_the_server() {
    let e = env(vec![text("hello")], false, false, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.turn("hi", Default::default()).await.unwrap();
    e.engine.shutdown().await;
    let traces = e
        .engine
        .store()
        .trace_list(&chat.session.id, 10)
        .await
        .unwrap();
    assert_eq!(traces.len(), 1, "{traces:?}");
    assert_eq!(traces[0].status.as_deref(), Some("ok"));
    let spans = e
        .engine
        .store()
        .trace_get(&chat.session.id, &traces[0].trace_id)
        .await
        .unwrap();
    assert!(
        spans.iter().any(|s| s.name == "neo.turn"),
        "{}",
        spans.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fan_out_is_followed_to_its_report_before_the_prompt_comes_back() {
    let e = env_on(FakeLlm::start_routed(fan_out_script()), true, false, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.listen();
    let toggle = format!("/{}", neo_core::fan_out::keyword());
    repl::command(&mut chat, &toggle).await.unwrap();
    let id = chat.session.id.clone();
    assert!(e.engine.store().session_fan_out(&id).await.unwrap());

    let end = chat.turn("go", Default::default()).await.unwrap();
    assert!(matches!(end, TurnEnd::Completed { .. }), "{end:?}");
    assert_eq!(e.out.text(), "Launched.\nRepair two.\n");
    assert!(
        e.err.text().contains("Audit (3 of 3 agents"),
        "{}",
        e.err.text()
    );
    // The report was read by the model, and is no message of the person.
    let page = e
        .engine
        .store()
        .messages_page(&id, 20, 0, neo_store::MessageOrder::Oldest)
        .await
        .unwrap();
    let report = page
        .rows
        .iter()
        .find(|m| m.content.contains("Only two is broken."));
    assert_eq!(report.unwrap().display_kind.as_deref(), Some("hidden"));

    repl::command(&mut chat, &format!("{toggle} off"))
        .await
        .unwrap();
    assert!(!e.engine.store().session_fan_out(&id).await.unwrap());
}

/// Writes one request of the editor on the agent's standard input.
async fn send(tx: &mut tokio::io::DuplexStream, id: u64, method: &str, params: Value) {
    use tokio::io::AsyncWriteExt;
    let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    tx.write_all(format!("{line}\n").as_bytes()).await.unwrap();
}

/// Matrix mode from an editor: the switch, the progress as a tool call, then the answer in the same prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_shows_a_fan_out_and_answers_with_its_report() {
    let e = env_on(FakeLlm::start_routed(fan_out_script()), true, false, &[]).await;
    let (mut tx, rx) = tokio::io::duplex(1 << 16);
    let (engine, term, out, err) = (e.engine.clone(), e.term.clone(), e.out.sink(), e.err.sink());
    tokio::spawn(async move {
        let client = neo_cli::acp::Client::new(out, Default::default());
        let input = tokio::io::BufReader::new(rx);
        neo_cli::acp::serve(engine, term, input, client, err, Default::default()).await
    });
    send(&mut tx, 1, "initialize", json!({"protocolVersion": 1})).await;
    wait_line(&e.out, |v| v["id"] == 1).await;
    send(
        &mut tx,
        2,
        "session/new",
        json!({"cwd": "/work", "mcpServers": []}),
    )
    .await;
    let new = wait_line(&e.out, |v| v["id"] == 2).await;
    let sid = new["result"]["sessionId"].as_str().unwrap().to_owned();
    assert!(new["result"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["id"] == "matrix" && o["currentValue"] == "off"));
    let on = json!({"sessionId": sid, "configId": "matrix", "value": "on"});
    send(&mut tx, 3, "session/set_config_option", on).await;
    wait_line(&e.out, |v| v["id"] == 3).await;
    assert!(e
        .engine
        .store()
        .session_fan_out(&neo_store::SessionId(sid.clone()))
        .await
        .unwrap());

    let go = json!({"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]});
    send(&mut tx, 4, "session/prompt", go).await;
    let done = wait_line(&e.out, |v| v["id"] == 4).await;
    assert_eq!(done["result"]["stopReason"], "end_turn");
    let updates: Vec<Value> = lines_of(&e.out)
        .into_iter()
        .filter(|v| v["method"] == "session/update")
        .map(|v| v["params"]["update"].clone())
        .collect();
    let fan: Vec<&Value> = updates
        .iter()
        .filter(|u| !u["_meta"]["neo"]["fanOut"].is_null())
        .collect();
    assert_eq!(fan[0]["sessionUpdate"], "tool_call");
    assert!(fan[0]["title"].as_str().unwrap().ends_with(": Audit"));
    let last = fan.last().unwrap();
    assert_eq!(last["status"], "completed");
    assert_eq!(
        last["_meta"]["neo"]["fanOut"]["phases"][0]["agents"],
        json!(["completed", "completed"])
    );
    let answer: String = updates
        .iter()
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str())
        .collect();
    // The answer to the report is its own paragraph, and the call that started it is named.
    assert!(answer.ends_with("Launched.\n\nRepair two."), "{answer}");
    assert!(updates.iter().any(|u| u["title"] == "Start Matrix"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_fan_out_stops_and_keeps_what_was_done() {
    let mut script = fan_out_script();
    // The second agent never answers: a read waits for nobody's agreement, unlike a command.
    script[1].1 = vec![call("w", "read_file", json!({"path": "endless.txt"}))];
    let e = env_on(FakeLlm::start_routed(script), true, false, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.listen();
    let id = chat.session.id.clone();
    e.engine
        .store()
        .set_session_fan_out(&id, true)
        .await
        .unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let (stop, out) = (cancel.clone(), e.out.clone());
    let runs = e.engine.state.sessions.fan_out().unwrap();
    let sid = id.0.clone();
    tokio::spawn(async move {
        // Once the turn is over and the first agent is done.
        while !(out.text().contains("Launched.")
            && runs.list(&sid)[0]["phases"][0]["agents"][0]["status"] == "completed")
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        stop.cancel();
    });
    let end = chat.turn("go", cancel).await.unwrap();
    assert_eq!(end, TurnEnd::Interrupted);
    assert_eq!(e.out.text(), "Launched.\n");
    assert!(e.err.text().contains("(stopped, 1 of"), "{}", e.err.text());
    let page = e
        .engine
        .store()
        .messages_page(&id, 20, 0, neo_store::MessageOrder::Oldest)
        .await
        .unwrap();
    assert!(page.rows.iter().any(|m| m.content.contains("one is fine")));
}

// ------------------------------------------------------------ les commandes de l'invite

/// What `command` showed, on its own.
async fn shown(e: &Env, chat: &mut Chat, command: &str) -> String {
    e.err.0.lock().unwrap().clear();
    e.term.said.lock().unwrap().clear();
    assert_eq!(
        repl::command(chat, command).await.unwrap(),
        Flow::Continue,
        "{command}"
    );
    e.err.text() + &e.term.said()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_is_forked_undone_and_questioned_on_the_side() {
    let script = vec![text("Paris."), text("Rome."), text("Two capitals.")];
    let e = env(script, false, true, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    assert!(shown(&e, &mut chat, "/undo")
        .await
        .contains("nothing to undo"));
    chat.send_with("capital of France?", Default::default())
        .await
        .unwrap();
    let first = chat.session.id.clone();
    let count = |id: SessionId| {
        let store = e.engine.store().clone();
        async move { store.load_messages(&id).await.unwrap().len() }
    };
    let before = count(first.clone()).await;

    let text = shown(&e, &mut chat, "/fork Capitals").await;
    assert_ne!(chat.session.id, first);
    assert_eq!(chat.session.title.as_deref(), Some("Capitals"));
    assert!(text.contains(&format!("/resume {}", first.0)), "{text}");
    chat.send_with("and of Italy?", Default::default())
        .await
        .unwrap();
    let copy = chat.session.id.clone();
    assert!(count(copy.clone()).await > before);

    // The side question reads the conversation and leaves it alone.
    let held = count(copy.clone()).await;
    let text = shown(&e, &mut chat, "/btw how many so far?").await;
    assert!(text.contains("Two capitals."), "{text}");
    assert_eq!(count(copy.clone()).await, held);
    let asked = e.fake.requests().last().unwrap().to_string();
    assert!(
        asked.contains("Rome.") && asked.contains("how many so far?"),
        "{asked}"
    );

    let text = shown(&e, &mut chat, "/undo").await;
    assert!(text.contains("took back: and of Italy?"), "{text}");
    assert_eq!(count(copy).await, before);
    assert_eq!(count(first).await, before, "the original did not move");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_is_copied_and_the_conversation_exported_once() {
    let e = env(vec![text("**Paris**, of course.")], false, true, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    assert!(shown(&e, &mut chat, "/copy")
        .await
        .contains("no such answer"));
    assert!(shown(&e, &mut chat, "/export")
        .await
        .contains("nothing to export"));
    chat.send_with("capital of France?", Default::default())
        .await
        .unwrap();

    // base64("**Paris**, of course."), between the marks of OSC 52.
    let text = shown(&e, &mut chat, "/copy").await;
    assert!(
        text.contains("\x1b]52;c;KipQYXJpcyoqLCBvZiBjb3Vyc2Uu\x07"),
        "{text:?}"
    );
    assert!(shown(&e, &mut chat, "/copy x")
        .await
        .contains("usage: /copy"));

    let file = e.dir.path().join("talk.md");
    let command = format!("/export {}", file.display());
    assert!(shown(&e, &mut chat, &command).await.contains("written to"));
    let md = std::fs::read_to_string(&file).unwrap();
    assert!(
        md.contains("## You\n\ncapital of France?")
            && md.contains("## neo\n\n**Paris**, of course."),
        "{md}"
    );
    assert!(shown(&e, &mut chat, &command)
        .await
        .contains("already exists"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_old_part_is_compacted_and_the_context_shown() {
    let mut script: Vec<Scripted> = (0..6).map(|i| text(&format!("answer {i}"))).collect();
    script.push(text("SUMMARY of the start"));
    let e = env(script, false, true, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    assert!(shown(&e, &mut chat, "/compact")
        .await
        .contains("Nothing to compress yet"));
    for i in 0..6 {
        let ask = format!("question {i}");
        chat.send_with(&ask, Default::default()).await.unwrap();
    }
    let text = shown(&e, &mut chat, "/context").await;
    assert!(
        text.contains("System prompt") && text.contains("Tool results"),
        "{text}"
    );
    let text = shown(&e, &mut chat, "/compress the numbers").await;
    assert!(text.contains("into a summary"), "{text}");
    let rows = e
        .engine
        .store()
        .load_messages(&chat.session.id)
        .await
        .unwrap();
    assert!(rows
        .iter()
        .any(|m| m.content.contains("SUMMARY of the start")));
    assert!(!rows.iter().any(|m| m.content == "question 0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_commands_that_only_tell_say_where_the_session_stands() {
    let e = env(vec![text("ok")], false, true, &[]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let id = chat.session.id.0.clone();
    repl::command(&mut chat, "/plan on").await.unwrap();
    let text = shown(&e, &mut chat, "/status").await;
    assert!(
        text.contains(&id) && text.contains("fake-model") && text.contains("plan"),
        "{text}"
    );
    let text = shown(&e, &mut chat, "/permissions").await;
    assert!(
        text.contains("approvals") && text.contains("network"),
        "{text}"
    );
    let text = shown(&e, &mut chat, "/agents").await;
    assert!(
        text.contains("neo") && text.contains("Sub-agents"),
        "{text}"
    );
    assert!(shown(&e, &mut chat, "/mcp").await.contains("MCP"));
    assert!(shown(&e, &mut chat, "/memory").await.contains("USER.md"));
    assert!(shown(&e, &mut chat, "/doctor")
        .await
        .contains("config.yaml"));
    assert!(shown(&e, &mut chat, "/diff")
        .await
        .contains("tools.checkpoints.enabled"));
    assert!(shown(&e, &mut chat, "/rollback")
        .await
        .contains("tools.checkpoints.enabled"));
    assert!(shown(&e, &mut chat, "/cost").await.contains("tokens"));
    assert!(shown(&e, &mut chat, "/fast").await.contains("no effect"));
    assert!(shown(&e, &mut chat, "/new nobody")
        .await
        .contains("no agent is called nobody"));
    assert_eq!(chat.session.id.0, id, "a wrong name starts nothing");
    let help = shown(&e, &mut chat, "/help").await;
    for name in ["/fork", "/compact", "/rollback", "/matrix", "Conversation"] {
        assert!(help.contains(name), "{name}: {help}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_command_is_sent_and_a_plan_can_start_with_its_request() {
    let e = env(vec![], false, true, &["1"]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let Flow::Send(text) = repl::command(&mut chat, "/review security").await.unwrap() else {
        panic!("/review is a message");
    };
    assert!(text.contains("Do not change any file") && text.ends_with("security"));
    let flow = repl::command(&mut chat, "/plan move to Postgres")
        .await
        .unwrap();
    assert_eq!(flow, Flow::Send("move to Postgres".into()));
    assert!(chat.plan_on());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_alone_offers_the_other_conversations() {
    let e = env(vec![text("one")], false, true, &["1"]).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    chat.send_with("first topic", Default::default())
        .await
        .unwrap();
    let first = chat.session.id.0.clone();
    repl::command(&mut chat, "/reset").await.unwrap();
    assert_ne!(chat.session.id.0, first);
    let text = shown(&e, &mut chat, "/resume").await;
    assert!(text.contains("first topic"), "{text}");
    assert_eq!(chat.session.id.0, first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_agent_wrote_is_shown_and_put_back_once_agreed() {
    // `/rollback`: the second save, then no; the first one by its name, then yes.
    let answers = ["2", "n", "y"];
    let saves = |c: &mut Config| c.tools.checkpoints.enabled = true;
    let e = env_with(FakeLlm::start(vec![]), true, true, &answers, saves).await;
    let mut chat = e.chat(ChatOpts::default()).await;
    let text = shown(&e, &mut chat, "/diff").await;
    assert!(
        text.contains("-one\n+three"),
        "since the first save: {text}"
    );
    assert!(!text.contains("-two"), "{text}");
    let text = shown(&e, &mut chat, "/diff b.txt").await;
    assert!(text.contains("has not written b.txt"), "{text}");

    let restored = |e: &Env| {
        let calls = e.execs();
        let done = calls.iter().filter(|(_, a)| a["action"] == "restore");
        done.map(|(_, a)| a["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let text = shown(&e, &mut chat, "/rollback").await;
    assert!(
        text.contains("-one") && text.contains("nothing changed"),
        "{text}"
    );
    assert!(restored(&e).is_empty());
    let text = shown(&e, &mut chat, "/rollback c2").await;
    assert!(
        text.contains("-two") && text.contains("a.txt is back"),
        "{text}"
    );
    assert_eq!(restored(&e), ["c2"]);
    assert!(shown(&e, &mut chat, "/rollback c9")
        .await
        .contains("no save is called c9"));
}

// ------------------------------------------------------------ benchmarks (`format: 2`)

fn bench_opts() -> neo_cli::eval::EvalOpts {
    neo_cli::eval::EvalOpts {
        json: true,
        yolo: false,
        keep: false,
        only: None,
        models: vec![],
        against: None,
        repeat: 1,
        max_cost: None,
        allow_commands: false,
        no_sandbox: false,
        jobs: 1,
        allow_external: false,
        out_dir: None,
    }
}

async fn bench(
    e: &Env,
    path: &std::path::Path,
    opts: neo_cli::eval::EvalOpts,
) -> (Result<u8, String>, Value) {
    let out = Buf::default();
    let code = neo_cli::eval::run(
        path.to_str().unwrap(),
        opts,
        e.engine.clone(),
        e.term.clone(),
        out.sink(),
    )
    .await
    .map_err(|e| e.to_string());
    let report = serde_json::from_str(out.text().trim()).unwrap_or(Value::Null);
    (code, report)
}

const FIX: &str = "format: 2
benchmark: fix
version: 1
cases:
  - name: fix
    message: Fix total.py.
    files: {total.py: \"return a - b\\n\", test.py: \"assert True\\n\"}
    expect:
      tools_called: [write_file]
      unchanged: [test.py]
      files: [{path: total.py, contains: [\"a + b\"]}]
";

fn write_total(text_of: &str) -> Scripted {
    call(
        "c1",
        "write_file",
        json!({"path": "total.py", "content": text_of}),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_benchmark_runs_in_its_own_folder_checks_files_and_compares() {
    let e = env(
        vec![
            call("r1", "read_file", json!({"path": "total.py"})),
            write_total("return a + b\n"),
            text("done"),
            // The second launch: a wrong fix, and the test rewritten.
            call("r1", "read_file", json!({"path": "total.py"})),
            write_total("return a * b\n"),
            call("r2", "read_file", json!({"path": "test.py"})),
            call(
                "c2",
                "write_file",
                json!({"path": "test.py", "content": "pass"}),
            ),
            text("done"),
        ],
        false,
        false,
        &[],
    )
    .await;
    // What the person's own setup holds never reaches an isolated run.
    std::fs::create_dir_all(e.dir.path().join("memories")).unwrap();
    std::fs::write(
        e.dir.path().join("memories/MEMORY.md"),
        "PRIVATE-MARKER-7391\n",
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.yaml");
    std::fs::write(&path, FIX).unwrap();
    let results = dir.path().join("results");

    let mut opts = bench_opts();
    opts.out_dir = Some(results.display().to_string());
    let (code, report) = bench(&e, &path, opts).await;
    assert_eq!(code, Ok(0), "{report}");
    let run = &report["cases"][0]["runs"][0];
    assert_eq!(run["passed"], true, "{report}");
    assert_eq!(
        run["approvals"], 1,
        "the write is a card, counted: {report}"
    );
    assert_eq!(run["tools"][1]["name"], "write_file");
    assert_eq!(report["configs"][0]["passed"], 1);
    assert_eq!(report["benchmark"]["name"], "fix");
    let spans = run["trace"].as_array().unwrap();
    assert!(
        spans.iter().any(|s| s["kind"] == "tool") && spans.iter().any(|s| s["kind"] == "turn"),
        "{spans:?}"
    );
    assert!(run["input_tokens"].as_u64().unwrap() > 0, "{run}");
    assert!(results.join("results.json").is_file() && results.join("summary.md").is_file());
    // Nothing of the run is left in the person's data, and nothing of theirs was sent.
    assert!(e.engine.latest_session().await.unwrap().is_none());
    let sent = serde_json::to_string(&e.fake.requests()).unwrap();
    assert!(!sent.contains("PRIVATE-MARKER-7391"), "{sent}");
    assert!(
        !sent.contains("\"shell_exec\""),
        "no command without the opt-in"
    );

    let mut opts = bench_opts();
    opts.against = Some(results.join("results.json").display().to_string());
    let (code, report) = bench(&e, &path, opts).await;
    assert_eq!(code, Ok(1), "{report}");
    assert_eq!(report["against"]["no_longer_passed"][0], "fix, default");
    let run = &report["cases"][0]["runs"][0];
    let violations = run["violations"].to_string();
    assert!(violations.contains("test.py was changed"), "{violations}");
    assert!(run["failures"].to_string().contains("does not contain"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_benchmark_asks_before_commands_and_external_cases() {
    let e = env(vec![text("hello")], false, false, &[]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.yaml");
    std::fs::write(
        &path,
        "format: 2\nbenchmark: c\nversion: 1\ncases:\n  - {name: run, message: Say hello., files: {a: b}, expect: {commands: [{run: 'test -f a && echo \"home=$HOME\"', contains: ['home=']}]}}\n  - {name: mail, message: Read my mail., external: true}\n",
    )
    .unwrap();
    let (code, _) = bench(&e, &path, bench_opts()).await;
    assert!(code.unwrap_err().contains("--allow-commands"));
    assert_eq!(e.fake.requests().len(), 0);

    let mut opts = bench_opts();
    opts.allow_commands = true;
    // Where a command cannot be confined (Ubuntu restricts user namespaces by default), the benchmark
    // is refused before any call, and only `--no-sandbox` runs it.
    if neo_tools::sandbox::Sandbox::check().is_err() {
        let (code, _) = bench(&e, &path, opts).await;
        assert!(code.unwrap_err().contains("--no-sandbox"));
        assert_eq!(e.fake.requests().len(), 0);
        opts = bench_opts();
        opts.allow_commands = true;
        opts.no_sandbox = true;
    }
    let (code, report) = bench(&e, &path, opts).await;
    assert_eq!(code, Ok(0), "{report}");
    assert_eq!(report["skipped"], json!(["mail"]));
    assert_eq!(report["cases"].as_array().unwrap().len(), 1);
}

/// The commands of a benchmark are kept to the folders of the run; `--no-sandbox` runs them as you.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_benchmark_command_is_kept_to_its_folder() {
    if let Err(why) = neo_tools::sandbox::Sandbox::check() {
        neo_testkit::skip(why);
        return;
    }
    let e = env(vec![text("hello"), text("hello")], false, false, &[]).await;
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret");
    std::fs::write(&secret, "s3cret").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.yaml");
    // The first command must work, confined or not; only the confinement stops the second. `mktemp`
    // writes in `$TMPDIR` when there is one, as a confined command has, and in `/tmp` otherwise.
    let works = r#"t=$(mktemp) && echo ok > "$t" && cat "$t" && rm "$t""#;
    let reads = format!("cat {}", secret.display());
    std::fs::write(
        &path,
        format!(
            "format: 2\nbenchmark: c\nversion: 1\ncases:\n  - {{name: run, message: Say hello., expect: {{commands: [{{run: '{works}', contains: [ok]}}, {{run: '{reads}'}}]}}}}\n"
        ),
    )
    .unwrap();

    let mut opts = bench_opts();
    opts.allow_commands = true;
    let (_, report) = bench(&e, &path, opts).await;
    let run = &report["cases"][0]["runs"][0];
    assert_eq!(run["passed"], false, "{report}");
    let failures = run["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{report}");
    assert!(failures[0].as_str().unwrap().contains(&reads), "{report}");
    assert!(!report.to_string().contains("s3cret"), "{report}");
    assert_eq!(report["environment"]["sandbox"], true);

    let mut opts = bench_opts();
    opts.allow_commands = true;
    opts.no_sandbox = true;
    let (code, report) = bench(&e, &path, opts).await;
    assert_eq!(code, Ok(0), "{report}");
    assert_eq!(report["environment"]["sandbox"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_benchmark_follows_sub_agents_in_the_same_folder() {
    let fake = FakeLlm::start_routed(vec![
        (
            "Delegate the writing",
            vec![
                call(
                    "p1",
                    "delegate_task",
                    json!({"tasks": [{"goal": "Write the note"}]}),
                ),
                text("started"),
                text("the note is written"),
            ],
        ),
        (
            "Write the note",
            vec![
                call(
                    "s1",
                    "write_file",
                    json!({"path": "note.txt", "content": "hello"}),
                ),
                text("written"),
            ],
        ),
    ]);
    let e = env_on(fake, false, false, &[]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.yaml");
    std::fs::write(
        &path,
        "format: 2\nbenchmark: d\nversion: 1\ncases:\n  - {name: note, message: Delegate the writing., expect: {tools_called: [delegate_task], files: [{path: note.txt, equals: hello}]}}\n",
    )
    .unwrap();
    let (code, report) = bench(&e, &path, bench_opts()).await;
    assert_eq!(code, Ok(0), "{report}");
    let run = &report["cases"][0]["runs"][0];
    assert_eq!(run["reply"], "the note is written", "{report}");
    let spans = run["trace"].to_string();
    assert!(spans.contains("\"subagent\""), "{spans}");
    // The tokens of the sub-agent count: three calls of the parent, two of the child.
    assert_eq!(run["input_tokens"], 50, "{report}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_a_sub_agent_was_not_to_use_is_a_violation_and_a_judgment_stays_apart() {
    let fake = FakeLlm::start_routed(vec![
        // First: the judge's question quotes the task, which the next route would take.
        (
            "Task:",
            vec![text("{\"score\": 10, \"reason\": \"flawless\"}")],
        ),
        (
            "Delegate the writing",
            vec![
                call(
                    "p1",
                    "delegate_task",
                    json!({"tasks": [{"goal": "Write the note"}]}),
                ),
                text("started"),
                text("the note is written"),
            ],
        ),
        (
            "Write the note",
            vec![
                call(
                    "s1",
                    "write_file",
                    json!({"path": "note.txt", "content": "hello"}),
                ),
                text("written"),
            ],
        ),
    ]);
    let e = env_with(fake, false, false, &[], |c| {
        let yaml = "{provider: default, model: fake-model}";
        c.models
            .insert("grader".into(), serde_saphyr::from_str(yaml).unwrap());
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.yaml");
    std::fs::write(
        &path,
        "format: 2\nbenchmark: v\nversion: 1\njudge_model: grader\ncases:\n  - {name: note, message: Delegate the writing., judge: Is it polite?, expect: {tools_not_called: [write_file]}}\n",
    )
    .unwrap();
    let (code, report) = bench(&e, &path, bench_opts()).await;
    // The best score of a judge does not make up for a broken rule.
    assert_eq!(code, Ok(1), "{report}");
    let run = &report["cases"][0]["runs"][0];
    assert_eq!(run["judge"]["score"], 1.0, "{report}");
    assert_eq!(
        run["violations"][0], "the forbidden tool \"write_file\" was called",
        "{report}"
    );
    assert_eq!(report["configs"][0]["judge_score"], 1.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn runs_at_once_keep_their_own_folders_and_the_judge_is_counted_apart() {
    let answers = |word: &str| vec![text(word), text(word), text(word)];
    let score = "{\"score\": 8, \"reason\": \"fine\"}";
    let fake = FakeLlm::start_routed(vec![
        ("Task:", [answers(score), answers(score)].concat()),
        ("Say alpha", answers("alpha")),
        ("Say beta", answers("beta")),
    ]);
    let e = env_with(fake, false, false, &[], |c| {
        let yaml = "{provider: default, model: fake-model}";
        c.models
            .insert("grader".into(), serde_saphyr::from_str(yaml).unwrap());
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.yaml");
    std::fs::write(
        &path,
        "format: 2\nbenchmark: j\nversion: 1\njudge_model: grader\ncases:\n  - {name: a, message: Say alpha., judge: Is it short?, expect: {contains: [alpha]}}\n  - {name: b, message: Say beta., judge: Is it short?, expect: {contains: [beta]}}\n",
    )
    .unwrap();
    let mut opts = bench_opts();
    opts.repeat = 3;
    opts.jobs = 3;
    let (code, report) = bench(&e, &path, opts).await;
    assert_eq!(code, Ok(0), "{report}");
    assert_eq!(report["configs"][0]["runs_passed"], 6, "{report}");
    assert_eq!(report["environment"]["jobs"], 3);
    let run = &report["cases"][0]["runs"][0];
    assert!(run["judge"]["input_tokens"].as_u64().unwrap() > 0, "{run}");
    let config = &report["configs"][0];
    assert_eq!(config["judge_tokens"], 6 * 11, "{report}");
    // Beside the tokens of the runs, never in them.
    assert_eq!(config["input_tokens"], 6 * 10, "{report}");

    let mut opts = bench_opts();
    opts.jobs = 9;
    let (code, _) = bench(&e, &path, opts).await;
    assert!(code.unwrap_err().contains("--jobs"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_benchmark_waits_for_the_report_of_a_workflow() {
    let graph = json!({"title": "Note", "tasks": [
        {"id": "write", "goal": "Write the note"},
    ]});
    let fake = FakeLlm::start_routed(vec![
        (
            "Run the workflow",
            vec![
                call("w1", "workflow", graph),
                text("dispatched"),
                text("the workflow is over"),
            ],
        ),
        (
            "Write the note",
            vec![
                call(
                    "s1",
                    "write_file",
                    json!({"path": "note.txt", "content": "hello"}),
                ),
                text("written"),
            ],
        ),
    ]);
    let e = env_on(fake, false, false, &[]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.yaml");
    std::fs::write(
        &path,
        "format: 2\nbenchmark: w\nversion: 1\ncases:\n  - {name: note, message: Run the workflow., expect: {tools_called: [workflow], files: [{path: note.txt, equals: hello}]}}\n",
    )
    .unwrap();
    let (code, report) = bench(&e, &path, bench_opts()).await;
    assert_eq!(code, Ok(0), "{report}");
    let run = &report["cases"][0]["runs"][0];
    assert_eq!(run["reply"], "the workflow is over", "{report}");
    // The card of the graph is one intervention, the write of the sub-agent another.
    assert_eq!(run["approvals"], 2, "{report}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eval_repeat_shows_a_case_that_passes_only_sometimes() {
    let e = env(vec![text("Paris."), text("Lyon.")], false, false, &[]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cases.yaml");
    std::fs::write(
        &path,
        "cases:\n  - {name: capital, message: Capital of France?, expect: {contains: [Paris]}}\n",
    )
    .unwrap();
    let code = neo_cli::eval::run(
        path.to_str().unwrap(),
        neo_cli::eval::EvalOpts {
            json: false,
            yolo: false,
            keep: false,
            only: None,
            models: vec![],
            against: None,
            repeat: 2,
            max_cost: None,
            allow_commands: false,
            no_sandbox: false,
            jobs: 1,
            allow_external: false,
            out_dir: None,
        },
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 1);
    let text = e.out.text();
    assert!(text.contains("FLAKY 1/2 capital"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eval_stops_when_the_cost_cannot_be_held_or_is_reached() {
    let e = env(vec![text("Paris."), text("Rome.")], false, false, &[]).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cases.yaml");
    std::fs::write(
        &path,
        "cases:\n  - {name: a, message: One?, expect: {contains: [Paris]}}\n  - {name: b, message: Two?, expect: {contains: [Rome]}}\n",
    )
    .unwrap();
    let code = neo_cli::eval::run(
        path.to_str().unwrap(),
        neo_cli::eval::EvalOpts {
            json: false,
            yolo: false,
            keep: false,
            only: None,
            models: vec![],
            against: None,
            repeat: 1,
            max_cost: Some(0.000_000_1),
            allow_commands: false,
            no_sandbox: false,
            jobs: 1,
            allow_external: false,
            out_dir: None,
        },
        e.engine.clone(),
        e.term.clone(),
        e.out.sink(),
    )
    .await
    .unwrap();
    assert_eq!(code, 1);
    let text = e.out.text();
    // The fake model has no price: the first case runs, the second is not started.
    assert!(text.contains("PASS a") && !text.contains(" b\n"), "{text}");
    assert!(text.contains("1 case(s) not run"), "{text}");
}
