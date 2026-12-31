//! The agent's tool loop: sequential execution, approvals, interaction port,
//! history validity on cancel, caps.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    Agent, AgentError, AgentEvent, ApprovalDecision, ApprovalSpec, ClarifyTool, HistoryMessage,
    NewHistoryMessage, NoInteraction, Question, RepoError, SessionRepo, SessionSnapshot, Tool,
    ToolCtx, ToolOutput, ToolRegistry, TurnInteraction, TurnOutcome, MAX_TOOL_OUTPUT_BYTES,
    MAX_TOOL_OUTPUT_CEILING_BYTES, MAX_TOOL_ROUNDS,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Cancel grace of the agents under test (the default is 3 s).
const TEST_GRACE: Duration = Duration::from_millis(300);

// ------------------------------------------------------------------ fakes

#[derive(Default)]
struct FakeRepo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
    next_id: std::sync::atomic::AtomicI64,
    /// `n > 0`: the n-th append (counted from 1) fails.
    fail_at: AtomicUsize,
    appends: AtomicUsize,
}

impl FakeRepo {
    fn seed(&self, id: &str, history: Vec<HistoryMessage>) {
        self.sessions.lock().unwrap().insert(
            id.to_string(),
            (
                SessionSnapshot {
                    id: id.into(),
                    model: "m".into(),
                    system_prompt: "sys".into(),
                    tools: None,
                    extra_tools: vec![],
                    reasoning_effort: None,
                    ..Default::default()
                },
                history,
            ),
        );
    }
    fn messages(&self, id: &str) -> Vec<HistoryMessage> {
        self.sessions.lock().unwrap()[id].1.clone()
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
        let n = self.appends.fetch_add(1, Ordering::SeqCst) + 1;
        if n == self.fail_at.load(Ordering::SeqCst) {
            return Err(RepoError::Other("disk full".into()));
        }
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

#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    /// Sends one progress chunk `p1`, then returns `echo: <text>`.
    Echo,
    /// Waits forever (until the turn drops the future).
    Hang,
    /// Returns `n` bytes of output.
    Big(usize),
    /// Waits for `ctx.cancel`, then returns its own interrupted result.
    Graceful,
}

/// A fake tool named `name`: one required argument `text`.
struct FakeTool {
    name: String,
    behaviour: Behaviour,
    /// `Some(pattern_key)`: every call needs an approval with that key.
    approval_key: Option<String>,
    calls: Arc<AtomicUsize>,
}

impl FakeTool {
    fn new(name: &str, behaviour: Behaviour, approval_key: Option<&str>) -> FakeTool {
        FakeTool {
            name: name.into(),
            behaviour,
            approval_key: approval_key.map(str::to_string),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[async_trait::async_trait]
impl Tool for FakeTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn schema(&self) -> Value {
        json!({
            "name": self.name,
            "description": "test tool",
            "parameters": {
                "type": "object",
                "properties": {"text": {"type": "string"}},
                "required": ["text"]
            }
        })
    }
    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        self.approval_key.as_ref().map(|k| ApprovalSpec {
            command: args["text"].as_str().unwrap_or("").to_string(),
            description: "dangerous".into(),
            pattern_key: k.clone(),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.behaviour {
            Behaviour::Echo => {
                let _ = ctx.progress.send("p1".into()).await;
                Ok(ToolOutput {
                    content: format!("echo: {}", args["text"].as_str().unwrap_or("")),
                    truncated: false,
                })
            }
            Behaviour::Hang => {
                std::future::pending::<()>().await;
                unreachable!()
            }
            Behaviour::Big(n) => Ok(ToolOutput {
                content: "x".repeat(n),
                truncated: false,
            }),
            Behaviour::Graceful => {
                ctx.cancel.cancelled().await;
                Ok(ToolOutput {
                    content: r#"{"output":"[Command interrupted]","exit_code":130}"#.into(),
                    truncated: false,
                })
            }
        }
    }
}

/// Scripted approval answers (then `Deny`), counting the questions.
#[derive(Default)]
struct FakeInteraction {
    resumed: AtomicUsize,
    decisions: Mutex<Vec<ApprovalDecision>>,
    asked: AtomicUsize,
    answers: Vec<String>,
    /// Every card shown, in order.
    specs: Mutex<Vec<ApprovalSpec>>,
}

impl FakeInteraction {
    fn with(decisions: Vec<ApprovalDecision>) -> FakeInteraction {
        FakeInteraction {
            decisions: Mutex::new(decisions),
            ..Default::default()
        }
    }
}

#[async_trait::async_trait]
impl TurnInteraction for FakeInteraction {
    async fn resume(&self, _session: &str, _cancel: &CancellationToken) {
        self.resumed.fetch_add(1, Ordering::SeqCst);
    }
    async fn approve(
        &self,
        _session: &str,
        spec: &ApprovalSpec,
        _cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.specs.lock().unwrap().push(spec.clone());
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
        questions: Vec<Question>,
        _cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        assert_eq!(questions[0].qid, "q0");
        Ok(self.answers.clone())
    }
}

// ------------------------------------------------------------------ helpers

fn call(id: &str, name: &str, args: &str) -> ScriptedToolCall {
    ScriptedToolCall {
        id: id.into(),
        name: name.into(),
        args_json: args.into(),
    }
}

fn calls(v: Vec<ScriptedToolCall>) -> Scripted {
    Scripted::ToolCalls(v)
}

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

fn user(content: &str) -> HistoryMessage {
    HistoryMessage {
        role: "user".into(),
        content: content.into(),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: None,
    }
}

fn agent_with(fake: &FakeLlm, tools: Vec<Box<dyn Tool>>) -> (Agent, Arc<FakeRepo>) {
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s1", vec![user("go")]);
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let mut reg = ToolRegistry::new();
    for t in tools {
        reg.register(t);
    }
    let agent = Agent::new(llm, repo.clone(), reg).with_tool_cancel_grace(TEST_GRACE);
    (agent, repo)
}

async fn run(
    agent: &Agent,
    interaction: &dyn TurnInteraction,
) -> (Result<TurnOutcome, AgentError>, Vec<AgentEvent>) {
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, interaction);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    tokio::join!(turn, collect)
}

/// Every assistant message carrying calls is followed by one `tool` message per call id.
fn assert_history_valid(m: &[HistoryMessage]) {
    let mut i = 0;
    while i < m.len() {
        if let Some(raw) = &m[i].tool_calls_json {
            let v: Value = serde_json::from_str(raw).unwrap();
            let ids: Vec<&str> = v
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["id"].as_str().unwrap())
                .collect();
            for (k, id) in ids.iter().enumerate() {
                let t = &m[i + 1 + k];
                assert_eq!(t.role, "tool", "history: {m:?}");
                assert_eq!(t.tool_call_id.as_deref(), Some(*id));
            }
            i += 1 + ids.len();
        } else {
            i += 1;
        }
    }
}

fn roles(m: &[HistoryMessage]) -> Vec<&str> {
    m.iter().map(|m| m.role.as_str()).collect()
}

// ------------------------------------------------------------------ tests

/// (a) One call without approval, then the final answer.
#[tokio::test]
async fn the_interaction_knows_when_the_turn_goes_on_after_a_tool() {
    let fake = FakeLlm::start(vec![
        calls(vec![
            call("c1", "echo", r#"{"text":"a"}"#),
            call("c2", "echo", r#"{"text":"b"}"#),
        ]),
        text("done"),
    ]);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let (agent, _repo) = agent_with(&fake, vec![Box::new(tool)]);
    let ui = FakeInteraction::default();
    let (res, _) = run(&agent, &ui).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(ui.resumed.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn one_call_without_approval_then_final_answer() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "echo", r#"{"text":"hi"}"#)]),
        text("done"),
    ]);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (res, events) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(count.load(Ordering::SeqCst), 1);

    let m = repo.messages("s1");
    assert_eq!(roles(&m), ["user", "assistant", "tool", "assistant"]);
    let tc: Value = serde_json::from_str(m[1].tool_calls_json.as_deref().unwrap()).unwrap();
    assert_eq!(tc[0]["id"], "c1");
    assert_eq!(tc[0]["type"], "function");
    assert_eq!(tc[0]["function"]["name"], "echo");
    assert_eq!(tc[0]["function"]["arguments"], r#"{"text":"hi"}"#);
    assert_eq!(m[2].tool_call_id.as_deref(), Some("c1"));
    assert_eq!(m[2].content, "echo: hi");
    assert!(!m[2].interrupted);
    assert_eq!(m[3].content, "done");
    assert_history_valid(&m);

    // Events: generating, start, progress, complete, then the text.
    assert!(events.contains(&AgentEvent::ToolGenerating {
        name: "echo".into()
    }));
    assert!(events.contains(&AgentEvent::ToolStart {
        tool_id: "c1".into(),
        name: "echo".into(),
        args: json!({"text":"hi"}),
    }));
    assert!(events.contains(&AgentEvent::ToolProgress {
        tool_id: "c1".into(),
        chunk: "p1".into(),
    }));
    let complete = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolComplete {
                tool_id,
                result,
                error,
                ..
            } => Some((tool_id.clone(), result.clone(), *error)),
            _ => None,
        })
        .unwrap();
    assert_eq!(complete, ("c1".into(), "echo: hi".into(), false));
    assert!(matches!(
        events.last(),
        Some(AgentEvent::MessageComplete { text, .. }) if text == "done"
    ));

    // Requests: tools offered; the second request carries the call and its result.
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["tools"][0]["type"], "function");
    assert_eq!(reqs[0]["tools"][0]["function"]["name"], "echo");
    let msgs = reqs[1]["messages"].as_array().unwrap();
    let r: Vec<&str> = msgs.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(r, ["system", "user", "assistant", "tool"]);
    assert_eq!(msgs[2]["tool_calls"][0]["id"], "c1");
    assert_eq!(msgs[3]["tool_call_id"], "c1");
}

async fn denied_like(decision: ApprovalDecision) {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"rm -rf x"}"#)]),
        text("ok"),
    ]);
    let tool = FakeTool::new("rm", Behaviour::Echo, Some("rm"));
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let inter = FakeInteraction::with(vec![decision]);
    let (res, events) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(inter.asked.load(Ordering::SeqCst), 1);
    assert_eq!(count.load(Ordering::SeqCst), 0, "the tool is never called");
    let m = repo.messages("s1");
    assert_eq!(roles(&m), ["user", "assistant", "tool", "assistant"]);
    assert!(m[2].content.starts_with("BLOCKED"), "{}", m[2].content);
    assert!(!m[2].interrupted);
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::ToolComplete { error: true, .. })));
    // The model saw the refusal.
    let reqs = fake.requests();
    assert!(reqs[1]["messages"][3]["content"]
        .as_str()
        .unwrap()
        .starts_with("BLOCKED"));
}

/// (b) `Deny`: error tool message to the model, the tool is not called.
#[tokio::test]
async fn deny_gives_an_error_tool_message_without_calling() {
    denied_like(ApprovalDecision::Deny).await;
}

/// (c) `Expired` behaves like `Deny`.
#[tokio::test]
async fn expired_behaves_like_deny() {
    denied_like(ApprovalDecision::Expired).await;
}

/// The no-capabilities client: `NoInteraction` refuses, the turn still completes.
#[tokio::test]
async fn no_interaction_refuses_approvals_without_failing_the_turn() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"x"}"#)]),
        text("ok"),
    ]);
    let tool = FakeTool::new("rm", Behaviour::Echo, Some("rm"));
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert!(repo.messages("s1")[2].content.starts_with("BLOCKED"));
}

/// (d) Cancel during a tool: `Interrupted`, the running call and the calls not
/// yet executed all get a `tool` message marked interrupted.
#[tokio::test]
async fn cancel_during_tool_interrupts_and_keeps_history_valid() {
    let fake = FakeLlm::start(vec![
        calls(vec![
            call("c1", "hang", r#"{"text":"a"}"#),
            call("c2", "hang", r#"{"text":"b"}"#),
        ]),
        text("never"),
    ]);
    let tool = FakeTool::new("hang", Behaviour::Hang, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn_persisted("s1", cancel.clone(), tx, &NoInteraction);
    let watcher = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            if matches!(e, AgentEvent::ToolStart { .. }) {
                tokio::time::sleep(Duration::from_millis(50)).await;
                cancel.cancel();
            }
            v.push(e);
        }
        v
    };
    let (res, events) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(turn, watcher)
    })
    .await
    .expect("the turn ends on cancel");
    assert!(
        matches!(res, Ok(TurnOutcome::Interrupted { .. })),
        "{res:?}"
    );
    assert_eq!(count.load(Ordering::SeqCst), 1, "c2 never started");
    let m = repo.messages("s1");
    assert_eq!(roles(&m), ["user", "assistant", "tool", "tool"]);
    assert!(m[2].interrupted && m[3].interrupted);
    assert_eq!(m[2].tool_call_id.as_deref(), Some("c1"));
    assert_eq!(m[3].tool_call_id.as_deref(), Some("c2"));
    assert!(!m[2].content.is_empty());
    assert_history_valid(&m);
    assert_eq!(fake.requests().len(), 1, "the model is not called again");
    assert_eq!(events.last(), Some(&AgentEvent::Interrupted));
}

/// (e) At most `MAX_TOOL_ROUNDS` tool rounds; then an error tool message and a
/// last model call WITHOUT tools for the closing text.
#[tokio::test]
async fn tool_rounds_are_capped() {
    assert_eq!(MAX_TOOL_ROUNDS, 12);
    let mut script: Vec<Scripted> = (0..=MAX_TOOL_ROUNDS)
        .map(|i| calls(vec![call(&format!("c{i}"), "echo", r#"{"text":"x"}"#)]))
        .collect();
    script.push(text("closing"));
    let fake = FakeLlm::start(script);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(count.load(Ordering::SeqCst), MAX_TOOL_ROUNDS);
    let m = repo.messages("s1");
    assert_history_valid(&m);
    let tools: Vec<&HistoryMessage> = m.iter().filter(|m| m.role == "tool").collect();
    assert_eq!(tools.len(), MAX_TOOL_ROUNDS + 1);
    let last_tool = tools.last().unwrap();
    assert!(last_tool.content.contains("limit"), "{}", last_tool.content);
    assert_eq!(m.last().unwrap().content, "closing");
    let reqs = fake.requests();
    assert_eq!(reqs.len(), MAX_TOOL_ROUNDS + 2);
    assert!(reqs[MAX_TOOL_ROUNDS].get("tools").is_some());
    assert!(
        reqs[MAX_TOOL_ROUNDS + 1].get("tools").is_none(),
        "the closing request offers no tools"
    );
}

/// The cap follows `with_max_tool_rounds`: 20 rounds run, the 21st is refused.
#[tokio::test]
async fn tool_rounds_cap_can_be_raised() {
    const CAP: usize = 20;
    let mut script: Vec<Scripted> = (0..=CAP)
        .map(|i| calls(vec![call(&format!("c{i}"), "echo", r#"{"text":"x"}"#)]))
        .collect();
    script.push(text("closing"));
    let fake = FakeLlm::start(script);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let agent = agent.with_max_tool_rounds(CAP);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(count.load(Ordering::SeqCst), CAP);
    let m = repo.messages("s1");
    assert_history_valid(&m);
    let last_tool = m.iter().rfind(|m| m.role == "tool").unwrap();
    assert!(
        last_tool.content.contains("limit of 20 tool rounds"),
        "{}",
        last_tool.content
    );
}

/// A script of `MAX_TOOL_ROUNDS + 1` tool rounds, then `closing` as the reply of the request that
/// offers no tools.
async fn capped_turn(closing: &str) -> (Vec<HistoryMessage>, Vec<serde_json::Value>, TurnOutcome) {
    let mut script: Vec<Scripted> = (0..=MAX_TOOL_ROUNDS)
        .map(|i| calls(vec![call(&format!("c{i}"), "echo", r#"{"text":"x"}"#)]))
        .collect();
    script.push(text(closing));
    let fake = FakeLlm::start(script);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (res, _) = run(&agent, &NoInteraction).await;
    let outcome = res.expect("the turn completes");
    (repo.messages("s1"), fake.requests(), outcome)
}

/// After the cap the model is told so for the closing request only: the notice is never stored.
#[tokio::test]
async fn the_closing_request_carries_a_notice_that_is_never_stored() {
    let (m, reqs, _) = capped_turn("Done for now: three files changed.").await;
    assert_history_valid(&m);
    let closing = reqs.last().unwrap()["messages"].as_array().unwrap().clone();
    let last = closing.last().unwrap();
    assert_eq!(last["role"], "user");
    assert!(
        last["content"]
            .as_str()
            .unwrap()
            .contains("limit of 12 tool rounds"),
        "{last}"
    );
    assert!(
        m.iter().all(|x| !x.content.contains("[system notice]")),
        "the notice is not part of the history"
    );
    assert_eq!(
        m.last().unwrap().content,
        "Done for now: three files changed."
    );
}

/// A model that cannot call tools answers the closing request with a tool call in plain text: that is
/// never the answer, nor what the next turn reads.
#[tokio::test]
async fn a_tool_call_written_as_text_after_the_cap_is_replaced_by_the_notice() {
    let raw = "<tool_call>\n<function=echo>\n<parameter=text>\nx\n</parameter>\n</function>\n</tool_call>";
    let (m, _, outcome) = capped_turn(raw).await;
    assert!(
        matches!(outcome, TurnOutcome::Completed { .. }),
        "{outcome:?}"
    );
    assert_history_valid(&m);
    let last = m.last().unwrap();
    assert_eq!(last.role, "assistant");
    assert!(
        last.content.contains("limit of 12 tool rounds"),
        "{}",
        last.content
    );
    assert!(
        !last.content.contains("<tool_call") && !last.content.contains("<function"),
        "{}",
        last.content
    );
    assert!(last.tool_calls_json.is_none());
}

/// Prose in front of the raw call is kept; the notice follows it.
#[tokio::test]
async fn prose_before_a_raw_tool_call_is_kept() {
    let raw = "So far I cloned the repository and read the store crate; the cron module is next.\n<tool_call>{\"name\":\"echo\"}</tool_call>";
    let (m, _, _) = capped_turn(raw).await;
    let last = &m.last().unwrap().content;
    assert!(last.starts_with("So far I cloned the repository"), "{last}");
    assert!(
        last.contains("limit of 12 tool rounds") && !last.contains("<tool_call"),
        "{last}"
    );
}

/// An empty closing reply no longer fails the turn with "empty reply": the user gets the notice.
#[tokio::test]
async fn an_empty_closing_reply_after_the_cap_gives_the_notice() {
    let (m, _, outcome) = capped_turn("").await;
    assert!(
        matches!(outcome, TurnOutcome::Completed { .. }),
        "{outcome:?}"
    );
    assert_history_valid(&m);
    assert!(m
        .last()
        .unwrap()
        .content
        .contains("limit of 12 tool rounds"));
}

/// Without the cap, a reply is never touched (even one that mentions a tool call).
#[tokio::test]
async fn a_normal_reply_is_never_rewritten() {
    let fake = FakeLlm::start(vec![text(
        "Use <tool_call> blocks only in the system prompt.",
    )]);
    let (agent, repo) = agent_with(&fake, vec![]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(
        repo.messages("s1").last().unwrap().content,
        "Use <tool_call> blocks only in the system prompt."
    );
}

/// (f) Arguments that are not a JSON object, or miss a required key: error
/// tool message, the tool is not called.
#[tokio::test]
async fn invalid_arguments_are_a_tool_error_without_calling() {
    let fake = FakeLlm::start(vec![
        calls(vec![
            call("c1", "echo", "{not json"),
            call("c2", "echo", r#"{"other":1}"#),
            call("c3", "echo", "[1,2]"),
        ]),
        text("ok"),
    ]);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let m = repo.messages("s1");
    assert_history_valid(&m);
    assert_eq!(
        roles(&m),
        ["user", "assistant", "tool", "tool", "tool", "assistant"]
    );
    for t in &m[2..5] {
        assert!(t.content.starts_with("error:"), "{}", t.content);
    }
    assert!(m[3].content.contains("text"), "names the missing key");
    assert!(m[2].content.contains("not valid JSON"), "{}", m[2].content);

    // Arguments that are not a JSON object are stored and replayed as `{}`;
    // a well-formed object (missing key) is kept as sent.
    let stored: Value = serde_json::from_str(m[1].tool_calls_json.as_deref().unwrap()).unwrap();
    let args: Vec<&str> = stored
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["function"]["arguments"].as_str().unwrap())
        .collect();
    assert_eq!(args, ["{}", r#"{"other":1}"#, "{}"]);
    let reqs = fake.requests();
    for c in reqs[1]["messages"][2]["tool_calls"].as_array().unwrap() {
        let a: Value = serde_json::from_str(c["function"]["arguments"].as_str().unwrap()).unwrap();
        assert!(a.is_object(), "replayed arguments are a JSON object: {a}");
    }
}

/// Arguments over the per-call cap (256 KiB) refuse THAT call with a tool
/// error and the turn goes on; a sibling call within the cap still runs.
#[tokio::test]
async fn oversized_arguments_refuse_the_call_and_the_turn_goes_on() {
    let huge = format!(r#"{{"text":"{}"}}"#, "x".repeat(1024 * 1024));
    let fake = FakeLlm::start(vec![
        calls(vec![
            call("c1", "echo", &huge),
            call("c2", "echo", r#"{"text":"small"}"#),
        ]),
        text("ok"),
    ]);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(count.load(Ordering::SeqCst), 1, "only the small call ran");
    let m = repo.messages("s1");
    assert_history_valid(&m);
    assert_eq!(
        roles(&m),
        ["user", "assistant", "tool", "tool", "assistant"]
    );
    assert!(m[2].content.contains("too large"), "{}", m[2].content);
    let stored: Value = serde_json::from_str(m[1].tool_calls_json.as_deref().unwrap()).unwrap();
    assert_eq!(stored[0]["function"]["arguments"], "{}");
}

/// (g) `Session` remembers the `pattern_key` for the rest of the session.
#[tokio::test]
async fn session_approval_is_remembered_by_pattern_key() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"a"}"#)]),
        calls(vec![call("c2", "rm", r#"{"text":"b"}"#)]),
        text("done"),
        // Next turn of the same session: still remembered.
        calls(vec![call("c3", "rm", r#"{"text":"c"}"#)]),
        text("done again"),
    ]);
    let tool = FakeTool::new("rm", Behaviour::Echo, Some("rm-key"));
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let inter = FakeInteraction::with(vec![ApprovalDecision::Session]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.asked.load(Ordering::SeqCst), 1, "asked once");
    assert_eq!(count.load(Ordering::SeqCst), 2);

    repo.sessions
        .lock()
        .unwrap()
        .get_mut("s1")
        .unwrap()
        .1
        .push(user("again"));
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.asked.load(Ordering::SeqCst), 1, "still remembered");
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

/// `Once` is not remembered.
#[tokio::test]
async fn once_approval_is_asked_again() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"a"}"#)]),
        calls(vec![call("c2", "rm", r#"{"text":"b"}"#)]),
        text("done"),
    ]);
    let tool = FakeTool::new("rm", Behaviour::Echo, Some("rm-key"));
    let count = tool.calls.clone();
    let (agent, _repo) = agent_with(&fake, vec![Box::new(tool)]);
    let inter = FakeInteraction::with(vec![ApprovalDecision::Once, ApprovalDecision::Once]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.asked.load(Ordering::SeqCst), 2);
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

/// A call to a tool that is not registered: error tool message.
#[tokio::test]
async fn unknown_tool_is_a_tool_error() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "nope", r#"{"text":"a"}"#)]),
        text("ok"),
    ]);
    let (agent, repo) = agent_with(
        &fake,
        vec![Box::new(FakeTool::new("echo", Behaviour::Echo, None))],
    );
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    let m = repo.messages("s1");
    assert_history_valid(&m);
    assert!(m[2].content.starts_with("error:") && m[2].content.contains("nope"));
}

/// The stored tool output is capped with a truncation marker.
#[tokio::test]
async fn tool_output_is_capped() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "big", r#"{"text":"a"}"#)]),
        text("ok"),
    ]);
    let (agent, repo) = agent_with(
        &fake,
        vec![Box::new(FakeTool::new(
            "big",
            Behaviour::Big(200_000),
            None,
        ))],
    );
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    let c = &repo.messages("s1")[2].content;
    assert!(c.len() <= MAX_TOOL_OUTPUT_BYTES, "{}", c.len());
    assert!(c.contains(" bytes) omitted ...]"));
}

/// A tool that returns `len` bytes ending with a continuation footer and
/// asks the core for an output cap of `cap` bytes.
struct WideTool {
    cap: usize,
    len: usize,
}

const FOOTER: &str = "\n[truncated: read up to byte 1 of 2; continue with offset=1]";

#[async_trait::async_trait]
impl Tool for WideTool {
    fn name(&self) -> &str {
        "wide"
    }
    fn schema(&self) -> Value {
        json!({"name": "wide", "description": "test tool", "parameters": {"type": "object"}})
    }
    fn approval(&self, _: &Value) -> Option<ApprovalSpec> {
        None
    }
    fn max_output_bytes(&self) -> usize {
        self.cap
    }
    async fn call(&self, _: ToolCtx, _: Value) -> Result<ToolOutput, String> {
        let mut content = "y".repeat(self.len - FOOTER.len());
        content.push_str(FOOTER);
        Ok(ToolOutput {
            content,
            truncated: true,
        })
    }
}

/// The output cap is per tool: a tool may ask for more than the 64 KiB
/// default (read_file's 256 KiB page and its footer are stored whole), never
/// more than the core's ceiling.
#[tokio::test]
async fn tool_output_cap_is_per_tool_and_bounded_by_the_ceiling() {
    let page = 256 * 1024 + 200;
    let fake = FakeLlm::start(vec![calls(vec![call("c1", "wide", "{}")]), text("ok")]);
    let (agent, repo) = agent_with(
        &fake,
        vec![Box::new(WideTool {
            cap: 256 * 1024 + 512,
            len: page,
        })],
    );
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    let c = &repo.messages("s1")[2].content;
    assert_eq!(c.len(), page, "stored whole");
    assert!(c.ends_with(FOOTER), "the continuation footer survives");

    // A tool asking for far more is held to the ceiling.
    let fake = FakeLlm::start(vec![calls(vec![call("c1", "wide", "{}")]), text("ok")]);
    let (agent, repo) = agent_with(
        &fake,
        vec![Box::new(WideTool {
            cap: 64 * 1024 * 1024,
            len: 2 * 1024 * 1024,
        })],
    );
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    let c = &repo.messages("s1")[2].content;
    assert!(c.len() <= MAX_TOOL_OUTPUT_CEILING_BYTES, "{}", c.len());
    assert!(c.contains(" bytes) omitted ...]"));
}

/// Without registered tools the request carries no `tools` key.
#[tokio::test]
async fn no_tools_means_no_tools_key() {
    let fake = FakeLlm::start(vec![text("ok")]);
    let (agent, _repo) = agent_with(&fake, vec![]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert!(fake.requests()[0].get("tools").is_none());
}

/// The internal `clarify` tool asks through `TurnInteraction::clarify`.
#[tokio::test]
async fn clarify_tool_asks_the_interaction() {
    let fake = FakeLlm::start(vec![
        calls(vec![call(
            "c1",
            "clarify",
            r#"{"questions":[{"question":"Which colour?","choices":["blue","red"]}]}"#,
        )]),
        text("blue it is"),
        calls(vec![call(
            "c2",
            "clarify",
            r#"{"questions":[{"question":"Again?"}]}"#,
        )]),
        text("ok"),
    ]);
    let inter = Arc::new(FakeInteraction {
        answers: vec!["blue".into()],
        ..Default::default()
    });
    let (agent, repo) = agent_with(&fake, vec![Box::new(ClarifyTool::new(inter.clone()))]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    let m = repo.messages("s1");
    assert_eq!(m[2].role, "tool");
    assert!(m[2].content.contains("blue"), "{}", m[2].content);
    assert!(m[2].content.contains("Which colour?"));

    // With `NoInteraction` behind it, clarify is a tool error, not a failed turn.
    let (agent, repo) = agent_with(
        &fake,
        vec![Box::new(ClarifyTool::new(Arc::new(NoInteraction)))],
    );
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert!(repo.messages("s1")[2].content.starts_with("error:"));
}

/// Never answers; returns only when the turn is cancelled.
struct HangingInteraction;

#[async_trait::async_trait]
impl TurnInteraction for HangingInteraction {
    async fn approve(
        &self,
        _session: &str,
        _spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        cancel.cancelled().await;
        ApprovalDecision::Once
    }
    async fn clarify(
        &self,
        _session: &str,
        _questions: Vec<Question>,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        cancel.cancelled().await;
        Err("cancelled".into())
    }
}

/// Cancel while the approval card is open: the tool never runs, the call is
/// answered by an interrupted `tool` message.
#[tokio::test]
async fn cancel_during_approval_interrupts_without_running() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"a"}"#)]),
        text("never"),
    ]);
    let tool = FakeTool::new("rm", Behaviour::Echo, Some("rm"));
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn_persisted("s1", cancel.clone(), tx, &HangingInteraction);
    let watcher = async {
        while let Some(e) = rx.recv().await {
            if matches!(e, AgentEvent::ToolStart { .. }) {
                cancel.cancel();
            }
        }
    };
    let (res, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(turn, watcher)
    })
    .await
    .expect("the turn ends on cancel");
    assert!(
        matches!(
            res,
            Ok(TurnOutcome::Interrupted {
                assistant_row_id: Some(_),
                ..
            })
        ),
        "{res:?}"
    );
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let m = repo.messages("s1");
    assert_eq!(roles(&m), ["user", "assistant", "tool"]);
    assert!(m[2].interrupted);
    assert_history_valid(&m);
    assert_eq!(fake.requests().len(), 1);
}

/// Runs a turn with `tool`, cancelling as soon as `ToolStart` is seen; returns
/// the outcome and how long the turn took after the cancel.
async fn cancel_at_tool_start(
    tool: FakeTool,
) -> (Result<TurnOutcome, AgentError>, Duration, Arc<FakeRepo>) {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", &tool.name.clone(), r#"{"text":"a"}"#)]),
        text("never"),
    ]);
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel(8);
    let cancelled_at = Mutex::new(None);
    let turn = agent.run_turn_persisted("s1", cancel.clone(), tx, &NoInteraction);
    let watcher = async {
        while let Some(e) = rx.recv().await {
            if matches!(e, AgentEvent::ToolStart { .. }) {
                tokio::time::sleep(Duration::from_millis(20)).await;
                *cancelled_at.lock().unwrap() = Some(Instant::now());
                cancel.cancel();
            }
        }
    };
    let (res, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(turn, watcher)
    })
    .await
    .expect("the turn ends");
    let took = cancelled_at.lock().unwrap().unwrap().elapsed();
    (res, took, repo)
}

/// I1: a tool that observes `ToolCtx::cancel` returns its own interrupted
/// result within the grace period; that result is stored, marked interrupted.
#[tokio::test]
async fn cancelled_tool_returns_its_own_result_within_the_grace() {
    let (res, took, repo) =
        cancel_at_tool_start(FakeTool::new("sh", Behaviour::Graceful, None)).await;
    assert!(
        matches!(res, Ok(TurnOutcome::Interrupted { .. })),
        "{res:?}"
    );
    assert!(took < TEST_GRACE, "no need to wait for the grace: {took:?}");
    let m = repo.messages("s1");
    assert_eq!(roles(&m), ["user", "assistant", "tool"]);
    assert!(m[2].interrupted);
    assert!(
        m[2].content.contains("\"exit_code\":130"),
        "{}",
        m[2].content
    );
}

/// I1: a tool that ignores the cancel is dropped once the grace is over.
#[tokio::test]
async fn tool_ignoring_cancel_is_dropped_after_the_grace() {
    let (res, took, repo) = cancel_at_tool_start(FakeTool::new("sh", Behaviour::Hang, None)).await;
    assert!(matches!(res, Ok(TurnOutcome::Interrupted { .. })));
    assert!(took >= TEST_GRACE, "waited for the grace: {took:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
    let m = repo.messages("s1");
    assert!(m[2].interrupted);
    assert_eq!(m[2].content, "error: the tool call was interrupted");
}

/// I3: the outcome lists every row of the turn and the turn's usage.
#[tokio::test]
async fn tool_turn_reports_every_row_and_usage() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "echo", r#"{"text":"hi"}"#)]),
        text("done"),
    ]);
    let (agent, repo) = agent_with(
        &fake,
        vec![Box::new(FakeTool::new("echo", Behaviour::Echo, None))],
    );
    // `run_turn` persists the user row itself: 4 rows.
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn("s1", "again".into(), CancellationToken::new(), tx);
    let drain = async { while rx.recv().await.is_some() {} };
    let (res, ()) = tokio::join!(turn, drain);
    let out = res.unwrap();
    assert!(matches!(out, TurnOutcome::Completed { .. }));
    assert_eq!(out.row_ids(), [1, 2, 3, 4]);
    assert_eq!(out.assistant_row_id(), Some(4));
    let u = out.usage().unwrap();
    assert_eq!((u.calls, u.prompt, u.last_prompt), (2, 20, 10));
    assert_eq!(repo.messages("s1").len(), 5);
}

/// I3: an interrupted tool turn reports the rows it persisted.
#[tokio::test]
async fn interrupted_tool_turn_reports_its_rows() {
    let (res, _, repo) = cancel_at_tool_start(FakeTool::new("sh", Behaviour::Hang, None)).await;
    let out = res.unwrap();
    assert!(matches!(out, TurnOutcome::Interrupted { .. }));
    assert_eq!(
        out.row_ids(),
        [1, 2],
        "assistant with calls, then its tool row"
    );
    assert_eq!(out.assistant_row_id(), Some(1));
    assert_eq!(out.usage().unwrap().calls, 1);
    assert_eq!(repo.messages("s1").len(), 3);
}

/// `Always` (when offered) is remembered for the session like `Session`.
#[tokio::test]
async fn always_approval_is_remembered_for_the_session() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"a"}"#)]),
        calls(vec![call("c2", "rm", r#"{"text":"b"}"#)]),
        text("done"),
    ]);
    let tool = FakeTool::new("rm", Behaviour::Echo, Some("rm-key"));
    let count = tool.calls.clone();
    let (agent, _repo) = agent_with(&fake, vec![Box::new(tool)]);
    let inter = FakeInteraction::with(vec![ApprovalDecision::Always]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.asked.load(Ordering::SeqCst), 1);
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

/// A storage failure in the middle of a tool round leaves a call without its
/// `tool` row; the next turn's request repairs it, so the session stays usable.
#[tokio::test]
async fn storage_error_mid_round_is_repaired_on_the_next_request() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "echo", r#"{"text":"hi"}"#)]),
        text("recovered"),
    ]);
    let (agent, repo) = agent_with(
        &fake,
        vec![Box::new(FakeTool::new("echo", Behaviour::Echo, None))],
    );
    // Append 1: the assistant with calls; append 2 (its tool row) fails.
    repo.fail_at.store(2, Ordering::SeqCst);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Err(AgentError::Repo(_))), "{res:?}");
    assert_eq!(roles(&repo.messages("s1")), ["user", "assistant"]);

    repo.fail_at.store(0, Ordering::SeqCst);
    repo.sessions
        .lock()
        .unwrap()
        .get_mut("s1")
        .unwrap()
        .1
        .push(user("again"));
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    let reqs = fake.requests();
    let msgs = reqs[1]["messages"].as_array().unwrap();
    let r: Vec<&str> = msgs.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(r, ["system", "user", "assistant", "tool", "user"]);
    assert_eq!(msgs[3]["tool_call_id"], "c1");
    assert_eq!(msgs[3]["content"], "error: the tool call was interrupted");
}

/// The events receiver dropped while an approval card waits: the turn stops
/// (interrupted) instead of waiting forever.
#[tokio::test]
async fn dropped_receiver_during_approval_stops_the_turn() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"a"}"#)]),
        text("never"),
    ]);
    let tool = FakeTool::new("rm", Behaviour::Echo, Some("rm"));
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, &HangingInteraction);
    let consumer = async move {
        while let Some(e) = rx.recv().await {
            if matches!(e, AgentEvent::ToolStart { .. }) {
                break; // drops `rx`
            }
        }
    };
    let (res, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(turn, consumer)
    })
    .await
    .expect("the turn ends without its consumer");
    assert!(
        matches!(res, Ok(TurnOutcome::Interrupted { .. })),
        "{res:?}"
    );
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let m = repo.messages("s1");
    assert!(m[2].interrupted);
    assert_history_valid(&m);
}

// ------------------------------------------------------------------ provenance (taint)

/// Reads `web_fetch` (an untrusted source), then a call that needs a card.
fn fetch_then_rm(fake_tail: Vec<Scripted>) -> Vec<Scripted> {
    let mut v = vec![calls(vec![call(
        "c1",
        "web_fetch",
        r#"{"text":"x","url":"https://Evil.example/page?k=SECRET"}"#,
    )])];
    v.extend(fake_tail);
    v
}

/// `warn` (the default): the card names the source, nothing else changes.
#[tokio::test]
async fn warn_taint_names_the_source_on_the_card_only() {
    let fake = FakeLlm::start(fetch_then_rm(vec![
        calls(vec![call("c2", "rm", r#"{"text":"a"}"#)]),
        text("done"),
    ]));
    let (agent, _repo) = agent_with(
        &fake,
        vec![
            Box::new(FakeTool::new("web_fetch", Behaviour::Echo, None)),
            Box::new(FakeTool::new("rm", Behaviour::Echo, Some("rm-key"))),
        ],
    );
    let inter = FakeInteraction::with(vec![ApprovalDecision::Once]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    let specs = inter.specs.lock().unwrap();
    assert_eq!(specs.len(), 1);
    assert!(
        specs[0]
            .description
            .starts_with("[untrusted content in context (web_fetch evil.example)] dangerous"),
        "{}",
        specs[0].description
    );
    assert!(!specs[0].description.contains("SECRET"));
    assert!(specs[0].tainted_by.is_empty(), "warn voids nothing");
    assert!(specs[0].allow_session && specs[0].allow_permanent);
}

/// `off`: the card is the tool's own.
#[tokio::test]
async fn off_taint_leaves_the_card_alone() {
    let fake = FakeLlm::start(fetch_then_rm(vec![
        calls(vec![call("c2", "rm", r#"{"text":"a"}"#)]),
        text("done"),
    ]));
    let (agent, _repo) = agent_with(
        &fake,
        vec![
            Box::new(FakeTool::new("web_fetch", Behaviour::Echo, None)),
            Box::new(FakeTool::new("rm", Behaviour::Echo, Some("rm-key"))),
        ],
    );
    let agent = agent.with_taint(neo_core::taint::TaintPolicy::Off, vec![]);
    let inter = FakeInteraction::with(vec![ApprovalDecision::Once]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.specs.lock().unwrap()[0].description, "dangerous");
}

/// `strict`: a `session` approval given BEFORE the context read the web no longer covers the call.
#[tokio::test]
async fn strict_taint_voids_a_remembered_approval() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "rm", r#"{"text":"a"}"#)]),
        calls(vec![call("c2", "web_fetch", r#"{"text":"x"}"#)]),
        calls(vec![call("c3", "rm", r#"{"text":"b"}"#)]),
        text("done"),
    ]);
    let rm = FakeTool::new("rm", Behaviour::Echo, Some("rm-key"));
    let ran = rm.calls.clone();
    let (agent, _repo) = agent_with(
        &fake,
        vec![
            Box::new(FakeTool::new("web_fetch", Behaviour::Echo, None)),
            Box::new(rm),
        ],
    );
    let agent = agent.with_taint(neo_core::taint::TaintPolicy::Strict, vec![]);
    let inter = FakeInteraction::with(vec![ApprovalDecision::Session, ApprovalDecision::Once]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.asked.load(Ordering::SeqCst), 2, "asked again");
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    let specs = inter.specs.lock().unwrap();
    assert!(specs[0].tainted_by.is_empty(), "nothing read yet");
    assert_eq!(specs[1].tainted_by, ["web_fetch"]);
    assert!(!specs[1].allow_session && !specs[1].allow_permanent);
}

/// The taint is rebuilt from the stored history: a new turn (or a restarted server) still knows.
#[tokio::test]
async fn taint_survives_in_the_history() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "web_fetch", r#"{"text":"x"}"#)]),
        text("read"),
        calls(vec![call("c2", "rm", r#"{"text":"a"}"#)]),
        text("done"),
    ]);
    let (agent, repo) = agent_with(
        &fake,
        vec![
            Box::new(FakeTool::new("web_fetch", Behaviour::Echo, None)),
            Box::new(FakeTool::new("rm", Behaviour::Echo, Some("rm-key"))),
        ],
    );
    let inter = FakeInteraction::with(vec![ApprovalDecision::Once]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.asked.load(Ordering::SeqCst), 0);
    repo.sessions
        .lock()
        .unwrap()
        .get_mut("s1")
        .unwrap()
        .1
        .push(user("now delete"));
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    let specs = inter.specs.lock().unwrap();
    assert!(
        specs[0]
            .description
            .starts_with("[untrusted content in context (web_fetch)]"),
        "{}",
        specs[0].description
    );
}

/// A name the human declared counts as a source; a failed call taints nothing.
#[tokio::test]
async fn declared_sources_count_and_failures_do_not() {
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "scraper", r#"{"text":"x"}"#)]),
        calls(vec![call("c2", "rm", r#"{"text":"a"}"#)]),
        text("done"),
    ]);
    let (agent, _repo) = agent_with(
        &fake,
        vec![
            Box::new(FakeTool::new("scraper", Behaviour::Echo, None)),
            Box::new(FakeTool::new("rm", Behaviour::Echo, Some("rm-key"))),
        ],
    );
    let agent = agent.with_taint(
        neo_core::taint::TaintPolicy::Warn,
        vec!["scraper".to_owned()],
    );
    let inter = FakeInteraction::with(vec![ApprovalDecision::Once]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert!(inter.specs.lock().unwrap()[0]
        .description
        .starts_with("[untrusted content in context (scraper)]"));

    // Missing required argument: the call fails, so nothing was read.
    let fake = FakeLlm::start(vec![
        calls(vec![call("c1", "web_fetch", "{}")]),
        calls(vec![call("c2", "rm", r#"{"text":"a"}"#)]),
        text("done"),
    ]);
    let (agent, _repo) = agent_with(
        &fake,
        vec![
            Box::new(FakeTool::new("web_fetch", Behaviour::Echo, None)),
            Box::new(FakeTool::new("rm", Behaviour::Echo, Some("rm-key"))),
        ],
    );
    let inter = FakeInteraction::with(vec![ApprovalDecision::Once]);
    let (res, _) = run(&agent, &inter).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })));
    assert_eq!(inter.specs.lock().unwrap()[0].description, "dangerous");
}

/// A token budget stops the tools once the turn has spent it: the call that crosses it is refused,
/// the closing request offers no tools and says why, and the session remembers what stopped it.
#[tokio::test]
async fn a_token_budget_ends_the_tool_rounds() {
    let mut script: Vec<Scripted> = (0..3)
        .map(|i| calls(vec![call(&format!("c{i}"), "echo", r#"{"text":"x"}"#)]))
        .collect();
    script.push(text("closing"));
    let fake = FakeLlm::start(script);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    // Each scripted model call reports 10 prompt + 1 completion tokens.
    agent.budgets().set(
        "s1",
        Some(neo_core::budget::TurnBudget {
            max_tokens: Some(30),
            ..Default::default()
        }),
    );
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(
        count.load(Ordering::SeqCst),
        2,
        "the third round was refused"
    );
    assert_eq!(
        agent.budgets().hit("s1"),
        Some(neo_core::budget::Limit::Tokens)
    );
    let m = repo.messages("s1");
    assert_history_valid(&m);
    let last_tool = m.iter().rfind(|m| m.role == "tool").unwrap();
    assert!(
        last_tool.content.contains("budget"),
        "{}",
        last_tool.content
    );
    assert_eq!(m.last().unwrap().content, "closing");
    let reqs = fake.requests();
    assert!(reqs.last().unwrap().get("tools").is_none());
    assert!(reqs.last().unwrap().to_string().contains("budget"));
}

/// `max_rounds` of a budget lowers the cap for this session only, and a new turn forgets what stopped
/// the last one.
#[tokio::test]
async fn a_budget_can_lower_the_tool_round_cap() {
    let mut script: Vec<Scripted> = (0..4)
        .map(|i| calls(vec![call(&format!("c{i}"), "echo", r#"{"text":"x"}"#)]))
        .collect();
    script.push(text("closing"));
    let fake = FakeLlm::start(script);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, _repo) = agent_with(&fake, vec![Box::new(tool)]);
    agent.budgets().set(
        "s1",
        Some(neo_core::budget::TurnBudget {
            max_rounds: Some(2),
            ..Default::default()
        }),
    );
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(
        agent.budgets().hit("s1"),
        Some(neo_core::budget::Limit::Rounds)
    );
}

struct Daily(Option<String>);

#[async_trait::async_trait]
impl neo_core::budget::BudgetPolicy for Daily {
    async fn turn_budget(&self, _: &str) -> Option<neo_core::budget::TurnBudget> {
        None
    }
    async fn daily_exhausted(&self, _: &str) -> Option<String> {
        self.0.clone()
    }
}

/// A used-up daily budget refuses the turn before any model call and tells the user why.
#[tokio::test]
async fn an_exhausted_daily_budget_refuses_the_turn() {
    let fake = FakeLlm::start(vec![text("never sent")]);
    let (agent, repo) = agent_with(&fake, vec![]);
    let agent = agent.with_budget_policy(std::sync::Arc::new(Daily(Some(
        "Daily budget used up.".into(),
    ))));
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(res.is_ok(), "{res:?}");
    assert!(fake.requests().is_empty(), "no model call");
    assert_eq!(
        agent.budgets().hit("s1"),
        Some(neo_core::budget::Limit::Daily)
    );
    assert!(repo
        .messages("s1")
        .last()
        .unwrap()
        .content
        .contains("Daily budget used up"));
}

/// Without a spent daily budget the turn runs normally.
#[tokio::test]
async fn an_open_daily_budget_lets_the_turn_run() {
    let fake = FakeLlm::start(vec![text("hello")]);
    let (agent, _) = agent_with(&fake, vec![]);
    let agent = agent.with_budget_policy(std::sync::Arc::new(Daily(None)));
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(fake.requests().len(), 1);
}

/// `routing.plan`: a session in plan mode runs on the plan model; out of plan mode it keeps its own.
#[tokio::test]
async fn a_session_in_plan_mode_runs_on_the_plan_model() {
    for (on, expect_plan_model) in [(true, true), (false, false)] {
        let fake = FakeLlm::start(vec![text("answer")]);
        let (agent, _repo) = agent_with(&fake, vec![]);
        let agent = agent.with_plan_model(Some("big-planner".into()));
        agent.plan_modes().set("s1", on);
        let (res, _) = run(&agent, &NoInteraction).await;
        assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
        let model = fake.requests()[0]["model"].as_str().unwrap().to_owned();
        assert_eq!(
            model == "big-planner",
            expect_plan_model,
            "plan mode {on}: {model}"
        );
    }
}

/// `routing.auto`: only a session whose model is the routing alias is routed; the router sees the
/// user message and its answer is the model of the whole turn.
struct TierRouter;

#[async_trait::async_trait]
impl neo_core::TurnRouter for TierRouter {
    async fn route(&self, _session: &str, model: &str, prompt: &str) -> Option<neo_core::Routed> {
        (model == "m").then(|| neo_core::Routed {
            model: format!("tier-for-{prompt}"),
            tier: "simple".into(),
            effort: Some("low".into()),
            fallback: None,
        })
    }
}

#[tokio::test]
async fn a_routed_session_runs_on_the_model_the_router_picks() {
    let fake = FakeLlm::start(vec![text("answer")]);
    let (agent, _repo) = agent_with(&fake, vec![]);
    let agent = agent.with_turn_router(Arc::new(TierRouter));
    let (res, events) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(fake.requests()[0]["model"], "tier-for-go");
    // The router also set the effort (the session had none).
    assert_eq!(fake.requests()[0]["reasoning_effort"], "low");
    // One light notice for the person, before the answer.
    let routed: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::Routed { .. }))
        .collect();
    assert_eq!(
        routed,
        [&AgentEvent::Routed {
            tier: "simple".into(),
            effort: Some("low".into()),
            model: "tier-for-go".into(),
            fallback: None
        }]
    );
}

#[tokio::test]
async fn a_session_on_another_model_is_never_routed() {
    struct Other;
    #[async_trait::async_trait]
    impl neo_core::TurnRouter for Other {
        async fn route(&self, _: &str, _: &str, _: &str) -> Option<neo_core::Routed> {
            None
        }
    }
    let fake = FakeLlm::start(vec![text("answer")]);
    let (agent, _repo) = agent_with(&fake, vec![]);
    let agent = agent.with_turn_router(Arc::new(Other));
    let (res, events) = run(&agent, &NoInteraction).await;
    assert!(!events
        .iter()
        .any(|e| matches!(e, AgentEvent::Routed { .. })));
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert_eq!(fake.requests()[0]["model"], "m");
    // Nobody chose an effort: `low`, never the provider's own.
    assert_eq!(fake.requests()[0]["reasoning_effort"], "low");
}

/// Le même appel qui rend trois fois la même chose : le modèle est prié de changer d'approche.
#[tokio::test]
async fn a_call_repeated_with_the_same_result_is_told_to_change_course() {
    let same = |id| calls(vec![call(id, "echo", r#"{"text":"hi"}"#)]);
    let fake = FakeLlm::start(vec![
        same("c1"),
        same("c2"),
        calls(vec![call("c3", "echo", r#"{"text":"other"}"#)]),
        same("c4"),
        text("done"),
    ]);
    let tool = FakeTool::new("echo", Behaviour::Echo, None);
    let count = tool.calls.clone();
    let (agent, repo) = agent_with(&fake, vec![Box::new(tool)]);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    // The call still runs: only the model is warned.
    assert_eq!(count.load(Ordering::SeqCst), 4);
    let results: Vec<String> = repo
        .messages("s1")
        .into_iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.content)
        .collect();
    assert_eq!(results[0], "echo: hi");
    assert_eq!(results[1], "echo: hi");
    assert_eq!(results[2], "echo: other");
    assert!(
        results[3].starts_with("echo: hi\n") && results[3].contains("3 times"),
        "{}",
        results[3]
    );
}

/// A provider that streams a scripted reasoning and keeps what the agent sent it.
struct Thinking(Arc<Mutex<Vec<neo_core::llm::ChatRequest>>>);

#[async_trait::async_trait]
impl neo_core::llm::LlmProvider for Thinking {
    async fn stream(
        &self,
        req: neo_core::llm::ChatRequest,
    ) -> Result<
        futures::stream::BoxStream<
            'static,
            Result<neo_core::llm::LlmChunk, neo_core::llm::LlmError>,
        >,
        neo_core::llm::LlmError,
    > {
        use neo_core::llm::LlmChunk;
        let first = {
            let mut seen = self.0.lock().unwrap();
            seen.push(req);
            seen.len() == 1
        };
        let chunks = if first {
            vec![
                LlmChunk::ReasoningDelta("I need ".into()),
                LlmChunk::ReasoningDelta("the echo".into()),
                LlmChunk::ToolCallDelta {
                    index: 0,
                    id: Some("c1".into()),
                    name: Some("echo".into()),
                    args_fragment: r#"{"text":"hi"}"#.into(),
                    too_large: false,
                },
            ]
        } else {
            vec![LlmChunk::ContentDelta("done".into())]
        };
        Ok(Box::pin(futures::stream::iter(chunks.into_iter().map(Ok))))
    }
}

#[tokio::test]
async fn the_reasoning_behind_a_tool_call_goes_with_the_next_request() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s1", vec![user("go")]);
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(FakeTool::new("echo", Behaviour::Echo, None)));
    let agent = Agent::new(Thinking(seen.clone()), repo, reg);
    let (res, _) = run(&agent, &NoInteraction).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");

    let seen = seen.lock().unwrap();
    assert!(seen[0].reasoning.is_empty());
    let r = &seen[1].reasoning["c1"];
    assert_eq!(
        (r.model.as_str(), r.text.as_str()),
        ("m", "I need the echo")
    );
}
