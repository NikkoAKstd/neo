//! Nested tool calls: a running tool asks the agent (through `ToolCtx::host`)
//! to run another tool under the same policy as a model-issued call.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    Agent, AgentError, AgentEvent, ApprovalDecision, ApprovalSpec, HistoryMessage,
    NewHistoryMessage, NoInteraction, Question, RepoError, SessionRepo, SessionSnapshot, Tool,
    ToolCtx, ToolOutput, ToolRegistry, TurnInteraction, TurnOutcome,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

// ------------------------------------------------------------------ fakes

#[derive(Default)]
struct FakeRepo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
    next_id: std::sync::atomic::AtomicI64,
}

impl FakeRepo {
    fn seed(&self, id: &str, tools: Option<Vec<String>>) {
        self.sessions.lock().unwrap().insert(
            id.to_string(),
            (
                SessionSnapshot {
                    id: id.into(),
                    model: "m".into(),
                    system_prompt: String::new(),
                    tools,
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
    fn messages(&self, id: &str) -> Vec<HistoryMessage> {
        self.sessions.lock().unwrap()[id].1.clone()
    }
    /// Content of the `tool` message answering `call_id`.
    fn tool_result(&self, id: &str, call_id: &str) -> String {
        self.messages(id)
            .into_iter()
            .find(|m| m.role == "tool" && m.tool_call_id.as_deref() == Some(call_id))
            .map(|m| m.content)
            .expect("tool message")
    }
}

#[async_trait::async_trait]
impl SessionRepo for FakeRepo {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .map(|s| s.0.clone())
            .ok_or(RepoError::NotFound)
    }
    async fn history(&self, id: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .map(|s| s.1.clone())
            .ok_or(RepoError::NotFound)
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

/// The tool the model calls: runs `{"tool", "args"}` nested, `times` times
/// (default 1), and returns every result as `ok: <content>` / `err: <error>`
/// lines. `session` overrides the session asked for.
struct Runner;

#[async_trait::async_trait]
impl Tool for Runner {
    fn name(&self) -> &str {
        "runner"
    }
    fn schema(&self) -> Value {
        json!({"name": "runner", "description": "t",
               "parameters": {"type": "object", "properties": {}, "required": ["tool"]}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let host = ctx.host.clone().ok_or("no host")?;
        let session = args["session"]
            .as_str()
            .unwrap_or(&ctx.session_id)
            .to_string();
        let tool = args["tool"].as_str().unwrap_or_default().to_string();
        let times = args["times"].as_u64().unwrap_or(1);
        // `big: n`: nested arguments of about n bytes, built here (the
        // model's own arguments stay small).
        let nested_args = match args["big"].as_u64() {
            Some(n) => json!({"command": "x".repeat(n as usize)}),
            None => args["args"].clone(),
        };
        let mut lines = Vec::new();
        for _ in 0..times {
            let r = host
                .call_nested(&session, &tool, nested_args.clone(), &ctx.cancel)
                .await;
            lines.push(match r {
                Ok(o) => format!("ok({}): {}", o.truncated, o.content),
                Err(e) => format!("err: {e}"),
            });
        }
        Ok(ToolOutput {
            content: lines.join("\n"),
            truncated: false,
        })
    }
}

/// A fake `shell_exec`: needs an approval keyed `rm`, echoes `command`,
/// records whether its own context had a host.
struct FakeShell {
    calls: Arc<AtomicUsize>,
    saw_host: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl Tool for FakeShell {
    fn name(&self) -> &str {
        "shell_exec"
    }
    fn schema(&self) -> Value {
        json!({"name": "shell_exec", "description": "t",
               "parameters": {"type": "object", "properties": {}, "required": ["command"]}})
    }
    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        Some(ApprovalSpec {
            command: args["command"].as_str().unwrap_or("").into(),
            description: "dangerous".into(),
            pattern_key: "rm".into(),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    }
    fn max_output_bytes(&self) -> usize {
        100
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.saw_host.store(ctx.host.is_some(), Ordering::SeqCst);
        let _ = ctx.progress.send("nested progress".into()).await;
        let cmd = args["command"].as_str().unwrap_or("");
        let content = if cmd == "big" {
            "x".repeat(1000)
        } else {
            format!("ran {cmd}")
        };
        Ok(ToolOutput {
            content,
            truncated: false,
        })
    }
}

/// A tool that must never run nested (refused by name).
struct Named(&'static str, Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for Named {
    fn name(&self) -> &str {
        self.0
    }
    fn schema(&self) -> Value {
        json!({"name": self.0, "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, _ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            content: "ran".into(),
            truncated: false,
        })
    }
}

/// Starts a nested call in a detached task and returns at once, leaving
/// the nested call (and its card) pending; the detached call's result is
/// put in `late`.
struct Abandoner(Arc<Mutex<Option<Result<ToolOutput, String>>>>);

#[async_trait::async_trait]
impl Tool for Abandoner {
    fn name(&self) -> &str {
        "abandoner"
    }
    fn schema(&self) -> Value {
        json!({"name": "abandoner", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        let host = ctx.host.clone().ok_or("no host")?;
        let late = self.0.clone();
        let (sent_tx, sent_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let cancel = CancellationToken::new();
            let fut = host.call_nested(
                &ctx.session_id,
                "shell_exec",
                json!({"command": "rm y"}),
                &cancel,
            );
            tokio::pin!(fut);
            // Give the request time to reach the agent before returning.
            let r = tokio::select! {
                r = &mut fut => r,
                _ = tokio::time::sleep(Duration::from_millis(100)) => {
                    let _ = sent_tx.send(());
                    fut.await
                }
            };
            *late.lock().unwrap() = Some(r);
        });
        let _ = sent_rx.await;
        Ok(ToolOutput {
            content: "returned early".into(),
            truncated: false,
        })
    }
}

/// Waits for its cancel, then asks for a nested call (during the grace the
/// agent gives a cancelled tool) and returns what it got.
struct GraceCaller;

#[async_trait::async_trait]
impl Tool for GraceCaller {
    fn name(&self) -> &str {
        "grace_caller"
    }
    fn schema(&self) -> Value {
        json!({"name": "grace_caller", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        let host = ctx.host.clone().ok_or("no host")?;
        ctx.cancel.cancelled().await;
        let fresh = CancellationToken::new();
        let r = tokio::time::timeout(
            Duration::from_millis(150),
            host.call_nested(
                &ctx.session_id,
                "shell_exec",
                json!({"command": "ls"}),
                &fresh,
            ),
        )
        .await;
        Ok(ToolOutput {
            content: match r {
                Ok(Ok(o)) => format!("ok: {}", o.content),
                Ok(Err(e)) => format!("err: {e}"),
                Err(_) => "hung".into(),
            },
            truncated: false,
        })
    }
}

/// Scripted approval answers (then `Deny`); `hang` makes every approval wait
/// forever, with a guard recording that the pending future was dropped.
#[derive(Default)]
struct FakeInteraction {
    decisions: Mutex<Vec<ApprovalDecision>>,
    asked: AtomicUsize,
    /// Description of every card asked.
    descriptions: Mutex<Vec<String>>,
    hang: bool,
    dropped: Arc<AtomicBool>,
}

struct DropFlag(Arc<AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl TurnInteraction for FakeInteraction {
    async fn approve(
        &self,
        _session: &str,
        spec: &ApprovalSpec,
        _cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.descriptions
            .lock()
            .unwrap()
            .push(spec.description.clone());
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.hang {
            let _guard = DropFlag(self.dropped.clone());
            std::future::pending::<()>().await;
        }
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
        _questions: Vec<Question>,
        _cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
}

// ------------------------------------------------------------------ helpers

struct Setup {
    /// What the detached nested call of `abandoner` got.
    late: Arc<Mutex<Option<Result<ToolOutput, String>>>>,
    agent: Agent,
    repo: Arc<FakeRepo>,
    shell_calls: Arc<AtomicUsize>,
    saw_host: Arc<AtomicBool>,
    named_calls: Arc<AtomicUsize>,
    _fake: FakeLlm,
}

/// One model reply calling `runner` with `runner_args`, then a closing text.
fn setup(runner_args: Value, session_tools: Option<Vec<String>>) -> Setup {
    setup_tool("runner", runner_args, session_tools)
}

/// One model reply calling `tool` with `args`, then a closing text.
fn setup_tool(tool: &str, args: Value, session_tools: Option<Vec<String>>) -> Setup {
    let fake = FakeLlm::start(vec![
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "c1".into(),
            name: tool.into(),
            args_json: args.to_string(),
        }]),
        Scripted::Text(vec!["done".into()]),
    ]);
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s", session_tools);
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let shell_calls = Arc::new(AtomicUsize::new(0));
    let saw_host = Arc::new(AtomicBool::new(false));
    let named_calls = Arc::new(AtomicUsize::new(0));
    let late = Arc::new(Mutex::new(None));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Runner));
    reg.register(Box::new(FakeShell {
        calls: shell_calls.clone(),
        saw_host: saw_host.clone(),
    }));
    for n in ["delegate_task", "clarify", "execute_code"] {
        reg.register(Box::new(Named(n, named_calls.clone())));
    }
    reg.register(Box::new(Abandoner(late.clone())));
    reg.register(Box::new(GraceCaller));
    let agent =
        Agent::new(llm, repo.clone(), reg).with_tool_cancel_grace(Duration::from_millis(200));
    Setup {
        late,
        agent,
        repo,
        shell_calls,
        saw_host,
        named_calls,
        _fake: fake,
    }
}

async fn run(
    agent: &Agent,
    interaction: &dyn TurnInteraction,
    cancel: CancellationToken,
) -> (Result<TurnOutcome, AgentError>, Vec<AgentEvent>) {
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn_persisted("s", cancel, tx, interaction);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    tokio::join!(turn, collect)
}

fn shell(cmd: &str) -> Value {
    json!({"tool": "shell_exec", "args": {"command": cmd}})
}

// ------------------------------------------------------------------ tests

/// (a) The approval is asked, accepted: the nested result reaches the tool.
#[tokio::test]
async fn approved_nested_call_returns_the_result() {
    let s = setup(shell("ls"), None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let (res, events) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 1);
    assert_eq!(s.repo.tool_result("s", "c1"), "ok(false): ran ls");
    // Depth 1 only: the nested call's own context has no host.
    assert!(!s.saw_host.load(Ordering::SeqCst));
    // The nested call is not a call of the model: no events of its own.
    let starts = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::ToolStart { .. }))
        .count();
    assert_eq!(starts, 1);
}

/// (b) Refused approval: an error, the tool never runs.
#[tokio::test]
async fn denied_nested_call_is_an_error() {
    let s = setup(shell("rm -rf /"), None);
    let ui = FakeInteraction::default();
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 0);
    let out = s.repo.tool_result("s", "c1");
    assert!(out.starts_with("err: BLOCKED"), "{out}");
}

/// (c) Unknown tool, and a tool outside the session's frozen set.
#[tokio::test]
async fn unknown_or_disallowed_tool_is_an_error() {
    let s = setup(json!({"tool": "nope", "args": {}}), None);
    let (res, _) = run(&s.agent, &NoInteraction, CancellationToken::new()).await;
    assert!(res.is_ok());
    let out = s.repo.tool_result("s", "c1");
    assert!(out.starts_with("err: unknown tool `nope`"), "{out}");

    let s = setup(shell("ls"), Some(vec!["runner".into()]));
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok());
    let out = s.repo.tool_result("s", "c1");
    assert!(out.starts_with("err: unknown tool `shell_exec`"), "{out}");
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 0);
}

/// (d) `delegate_task`, `clarify`, `execute_code` are refused by name, even registered.
#[tokio::test]
async fn forbidden_tools_are_refused_by_name() {
    for name in ["delegate_task", "clarify", "execute_code"] {
        let s = setup(json!({"tool": name, "args": {}}), None);
        let (res, _) = run(&s.agent, &NoInteraction, CancellationToken::new()).await;
        assert!(res.is_ok());
        let out = s.repo.tool_result("s", "c1");
        assert!(out.starts_with("err: "), "{name}: {out}");
        assert!(out.contains(name), "{name}: {out}");
        assert_eq!(s.named_calls.load(Ordering::SeqCst), 0, "{name}");
    }
}

/// The nested call shares the session's approval memory.
#[tokio::test]
async fn session_approval_is_remembered_across_nested_calls() {
    let mut args = shell("rm a");
    args["times"] = json!(2);
    let s = setup(args, None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Session]),
        ..Default::default()
    };
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok());
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        s.repo.tool_result("s", "c1"),
        "ok(false): ran rm a\nok(false): ran rm a"
    );
}

/// The nested tool's output cap applies; the cut is reported as truncated.
#[tokio::test]
async fn nested_output_is_capped() {
    let s = setup(shell("big"), None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok());
    let out = s.repo.tool_result("s", "c1");
    assert!(out.starts_with("ok(true): xxx"), "{out}");
    assert!(out.len() <= "ok(true): ".len() + 100, "{}", out.len());
}

/// Missing required arguments are refused like a model call.
#[tokio::test]
async fn nested_required_arguments_are_checked() {
    let s = setup(json!({"tool": "shell_exec", "args": {}}), None);
    let (res, _) = run(&s.agent, &NoInteraction, CancellationToken::new()).await;
    assert!(res.is_ok());
    let out = s.repo.tool_result("s", "c1");
    assert!(out.contains("missing required argument `command`"), "{out}");
}

/// A nested call may not act for another session.
#[tokio::test]
async fn nested_call_for_another_session_is_refused() {
    let mut args = shell("ls");
    args["session"] = json!("other");
    let s = setup(args, None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok());
    let out = s.repo.tool_result("s", "c1");
    assert!(out.starts_with("err: "), "{out}");
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 0);
}

/// Cancel while the nested approval card is pending: the turn ends, the
/// pending approval future is dropped, the history stays valid.
#[tokio::test]
async fn cancel_during_nested_approval_drops_the_card() {
    let s = setup(shell("rm x"), None);
    let ui = FakeInteraction {
        hang: true,
        ..Default::default()
    };
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let asked = &ui.asked;
    let canceller = async {
        while asked.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        c2.cancel();
    };
    let ((res, _), ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run(&s.agent, &ui, cancel), canceller)
    })
    .await
    .expect("turn ends after cancel");
    assert!(
        matches!(res, Ok(TurnOutcome::Interrupted { .. })),
        "{res:?}"
    );
    assert!(ui.dropped.load(Ordering::SeqCst), "pending card withdrawn");
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 0);
    let m = s.repo.messages("s");
    let t = m.iter().find(|m| m.role == "tool").expect("tool row");
    assert!(t.interrupted);
}

/// The card of a nested call says which tool asked for it; the command and
/// the key are the nested tool's own.
#[tokio::test]
async fn nested_card_names_the_calling_tool() {
    let s = setup(shell("ls"), None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(
        *ui.descriptions.lock().unwrap(),
        vec!["via runner: dangerous".to_string()]
    );
}

/// Nested arguments are capped like the arguments of one model reply
/// (512 KiB): beyond, a tool error, no card, nothing runs.
#[tokio::test]
async fn nested_arguments_are_capped() {
    let s = setup(json!({"tool": "shell_exec", "big": 512 * 1024}), None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok(), "{res:?}");
    let out = s.repo.tool_result("s", "c1");
    assert!(
        out.starts_with("err: ") && out.contains("too large"),
        "{out}"
    );
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 0);

    // Just below the cap: asked and run.
    let s = setup(json!({"tool": "shell_exec", "big": 500 * 1024}), None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let (res, _) = run(&s.agent, &ui, CancellationToken::new()).await;
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 1);
}

/// The tool returns while its nested call waits on a card: the card is
/// withdrawn (its future dropped), the nested call fails, nothing runs.
#[tokio::test]
async fn outer_tool_returning_withdraws_the_nested_card() {
    let s = setup_tool("abandoner", json!({}), None);
    let ui = FakeInteraction {
        hang: true,
        ..Default::default()
    };
    let (res, _) = tokio::time::timeout(
        Duration::from_secs(5),
        run(&s.agent, &ui, CancellationToken::new()),
    )
    .await
    .expect("the turn ends");
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(s.repo.tool_result("s", "c1"), "returned early");
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1);
    assert!(ui.dropped.load(Ordering::SeqCst), "pending card withdrawn");
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 0);
    let late = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(r) = s.late.lock().unwrap().clone() {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the detached call ends");
    assert!(late.is_err(), "{late:?}");
}

/// A nested call asked during the cancel grace is refused at once (no card,
/// nothing runs).
#[tokio::test]
async fn nested_call_during_the_cancel_grace_is_refused() {
    let s = setup_tool("grace_caller", json!({}), None);
    let ui = FakeInteraction {
        decisions: Mutex::new(vec![ApprovalDecision::Once]),
        ..Default::default()
    };
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let canceller = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c2.cancel();
    };
    let ((res, _), ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run(&s.agent, &ui, cancel), canceller)
    })
    .await
    .expect("turn ends after cancel");
    assert!(
        matches!(res, Ok(TurnOutcome::Interrupted { .. })),
        "{res:?}"
    );
    let out = s.repo.tool_result("s", "c1");
    assert!(out.starts_with("err: "), "{out}");
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
    assert_eq!(s.shell_calls.load(Ordering::SeqCst), 0);
}
