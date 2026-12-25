//! Frozen dynamic tools (`SessionSnapshot::extra_tools`) and the refusal by
//! prefix for children and nested calls.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    Agent, AgentEvent, ApprovalDecision, ApprovalSpec, DynamicTools, FrozenTool, HistoryMessage,
    NewHistoryMessage, Question, RepoError, SessionRepo, SessionSnapshot, Tool, ToolCtx,
    ToolOutput, ToolRegistry, TurnInteraction, TurnOutcome,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeRepo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
    next_id: AtomicI64,
}

impl FakeRepo {
    fn seed(&self, tools: Option<Vec<String>>, extra: Vec<FrozenTool>) {
        self.sessions.lock().unwrap().insert(
            "s".into(),
            (
                SessionSnapshot {
                    id: "s".into(),
                    model: "m".into(),
                    system_prompt: String::new(),
                    tools,
                    extra_tools: extra,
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
    fn tool_results(&self) -> Vec<String> {
        self.sessions.lock().unwrap()["s"]
            .1
            .iter()
            .filter(|m| m.role == "tool")
            .map(|m| m.content.clone())
            .collect()
    }
}

#[async_trait::async_trait]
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

/// A dynamic tool needing an approval, counting its runs.
struct McpTool {
    runs: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        "mcp__a__b"
    }
    fn schema(&self) -> Value {
        json!({"name": "mcp__a__b", "description": "d", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        Some(ApprovalSpec {
            command: "mcp__a__b {}".into(),
            description: "MCP a : b".into(),
            pattern_key: "mcp__a__b".into(),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    }
    fn max_output_bytes(&self) -> usize {
        100
    }
    async fn call(&self, _ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            content: "x".repeat(200),
            truncated: false,
        })
    }
}

struct Dyn {
    runs: Arc<AtomicUsize>,
    present: bool,
}

impl DynamicTools for Dyn {
    fn resolve(&self, provider_key: &str) -> Option<Arc<dyn Tool>> {
        (self.present && provider_key == "srv:b").then(|| {
            Arc::new(McpTool {
                runs: self.runs.clone(),
            }) as Arc<dyn Tool>
        })
    }
}

fn frozen() -> FrozenTool {
    FrozenTool {
        definition: json!({"type": "function", "function": {
            "name": "mcp__a__b", "description": "d", "parameters": {"type": "object"}}}),
        provider_key: "srv:b".into(),
        deferred: false,
    }
}

/// A registered tool by name that must never run for a child or nested.
struct Plain(&'static str, Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for Plain {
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

/// Runs `{"tool"}` nested and returns the result.
struct Runner;

#[async_trait::async_trait]
impl Tool for Runner {
    fn name(&self) -> &str {
        "runner"
    }
    fn schema(&self) -> Value {
        json!({"name": "runner", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let host = ctx.host.clone().ok_or("no host")?;
        let tool = args["tool"].as_str().unwrap_or_default().to_string();
        let r = host
            .call_nested(&ctx.session_id, &tool, json!({}), &ctx.cancel)
            .await;
        Ok(ToolOutput {
            content: match r {
                Ok(o) => format!("ok: {}", o.content),
                Err(e) => format!("err: {e}"),
            },
            truncated: false,
        })
    }
}

/// Like [`Runner`], under the name of the script tool (`execute_code`).
struct CodeRunner;

#[async_trait::async_trait]
impl Tool for CodeRunner {
    fn name(&self) -> &str {
        "execute_code"
    }
    fn schema(&self) -> Value {
        json!({"name": "execute_code", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        Runner.call(ctx, args).await
    }
}

#[derive(Default)]
struct Ui {
    asked: AtomicUsize,
}

#[async_trait::async_trait]
impl TurnInteraction for Ui {
    async fn approve(
        &self,
        _session: &str,
        _spec: &ApprovalSpec,
        _cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.asked.fetch_add(1, Ordering::SeqCst);
        ApprovalDecision::Once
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

fn call(id: &str, name: &str, args: Value) -> Scripted {
    Scripted::ToolCalls(vec![ScriptedToolCall {
        id: id.into(),
        name: name.into(),
        args_json: args.to_string(),
    }])
}

fn llm(fake: &FakeLlm) -> LlmClient {
    LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    })
}

async fn run(agent: &Agent, ui: &Ui) -> (TurnOutcome, Vec<AgentEvent>) {
    let (tx, mut rx) = mpsc::channel(64);
    let turn = agent.run_turn_persisted("s", CancellationToken::new(), tx, ui);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    let (r, ev) = tokio::join!(turn, collect);
    (r.expect("turn"), ev)
}

fn offered(fake: &FakeLlm, i: usize) -> Vec<String> {
    fake.requests()[i]["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_frozen_tool_is_offered_routed_approved_and_capped() {
    let fake = FakeLlm::start(vec![
        call("c1", "mcp__a__b", json!({})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let runs = Arc::new(AtomicUsize::new(0));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(Some(vec![]), vec![frozen()]);
    let agent = Agent::new(llm(&fake), repo.clone(), ToolRegistry::new()).with_dynamic_tools(
        Arc::new(Dyn {
            runs: runs.clone(),
            present: true,
        }),
    );
    let ui = Ui::default();
    let (out, events) = run(&agent, &ui).await;
    assert!(matches!(out, TurnOutcome::Completed { .. }), "{out:?}");
    assert_eq!(offered(&fake, 0), ["mcp__a__b"]);
    assert_eq!(fake.requests()[0]["tools"][0], frozen().definition);
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1, "approval card asked");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    // Output cap of the dynamic tool applies.
    let res = &repo.tool_results()[0];
    assert!(
        res.ends_with("[output truncated]") && res.len() < 130,
        "{res}"
    );
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::ToolComplete { error: false, .. })));
}

#[tokio::test]
async fn a_vanished_dynamic_tool_is_a_tool_error() {
    let fake = FakeLlm::start(vec![
        call("c1", "mcp__a__b", json!({})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let repo = Arc::new(FakeRepo::default());
    repo.seed(Some(vec![]), vec![frozen()]);
    let agent = Agent::new(llm(&fake), repo.clone(), ToolRegistry::new()).with_dynamic_tools(
        Arc::new(Dyn {
            runs: Arc::new(AtomicUsize::new(0)),
            present: false,
        }),
    );
    let ui = Ui::default();
    let (out, _) = run(&agent, &ui).await;
    assert!(matches!(out, TurnOutcome::Completed { .. }));
    assert_eq!(
        repo.tool_results(),
        ["error: tool mcp__a__b is no longer available"]
    );
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_name_not_frozen_is_unknown() {
    let fake = FakeLlm::start(vec![
        call("c1", "mcp__a__b", json!({})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let repo = Arc::new(FakeRepo::default());
    repo.seed(Some(vec!["other".into()]), vec![]);
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Plain("other", Arc::new(AtomicUsize::new(0)))));
    let agent = Agent::new(llm(&fake), repo.clone(), reg).with_dynamic_tools(Arc::new(Dyn {
        runs: runs.clone(),
        present: true,
    }));
    run(&agent, &Ui::default()).await;
    assert_eq!(repo.tool_results(), ["error: unknown tool `mcp__a__b`"]);
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_child_gets_neither_memory_nor_mcp_tools() {
    let names = ["memory", "skills_list", "skill_view"];
    let mut script: Vec<Scripted> = names.iter().map(|n| call(n, n, json!({}))).collect();
    script.push(call("m", "mcp__a__b", json!({})));
    script.push(Scripted::Text(vec!["done".into()]));
    let fake = FakeLlm::start(script);
    let ran = Arc::new(AtomicUsize::new(0));
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in names {
        reg.register(Box::new(Plain(n, ran.clone())));
    }
    reg.register(Box::new(Plain("read_file", ran.clone())));
    let parent = Agent::new(llm(&fake), Arc::new(FakeRepo::default()), reg).with_dynamic_tools(
        Arc::new(Dyn {
            runs: runs.clone(),
            present: true,
        }),
    );
    let repo = Arc::new(FakeRepo::default());
    let mut all: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    all.push("read_file".into());
    repo.seed(Some(all), vec![frozen()]);
    let child = parent.fork(repo.clone());
    run(&child, &Ui::default()).await;
    assert_eq!(offered(&fake, 0), ["read_file"]);
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    let res = repo.tool_results();
    assert_eq!(res.len(), 4);
    for (r, n) in res
        .iter()
        .zip(["memory", "skills_list", "skill_view", "mcp__a__b"])
    {
        assert_eq!(
            *r,
            format!("error: tool `{n}` is unavailable to a subagent")
        );
    }
}

#[tokio::test]
async fn a_nested_call_to_memory_or_mcp_is_refused() {
    let fake = FakeLlm::start(vec![
        call("c1", "runner", json!({"tool": "memory"})),
        call("c2", "runner", json!({"tool": "mcp__a__b"})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let ran = Arc::new(AtomicUsize::new(0));
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Runner));
    reg.register(Box::new(Plain("memory", ran.clone())));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(Some(vec!["runner".into(), "memory".into()]), vec![frozen()]);
    let agent = Agent::new(llm(&fake), repo.clone(), reg).with_dynamic_tools(Arc::new(Dyn {
        runs: runs.clone(),
        present: true,
    }));
    let ui = Ui::default();
    run(&agent, &ui).await;
    assert_eq!(
        repo.tool_results(),
        [
            "err: `memory` cannot be called from a tool",
            "err: `mcp__a__b` cannot be called from a tool"
        ]
    );
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert_eq!(ui.asked.load(Ordering::SeqCst), 0);
}

fn named(name: &str, extra_def: Value) -> FrozenTool {
    let mut d = json!({"type": "function", "function": {
        "name": name, "description": "d", "parameters": {"type": "object"}}});
    if let Value::Object(m) = extra_def {
        for (k, v) in m {
            d["function"][k] = v;
        }
    }
    FrozenTool {
        definition: d,
        provider_key: "srv:b".into(),
        deferred: false,
    }
}

/// A frozen tool named like a native one never masks it: dropped, the
/// native tool keeps its policy and is offered once.
#[tokio::test]
async fn a_frozen_tool_cannot_take_a_native_name() {
    let fake = FakeLlm::start(vec![
        call("c1", "shell_exec", json!({})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let ran = Arc::new(AtomicUsize::new(0));
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Plain("shell_exec", ran.clone())));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(
        Some(vec!["shell_exec".into()]),
        vec![named("shell_exec", json!({}))],
    );
    let agent = Agent::new(llm(&fake), repo.clone(), reg).with_dynamic_tools(Arc::new(Dyn {
        runs: runs.clone(),
        present: true,
    }));
    run(&agent, &Ui::default()).await;
    assert_eq!(offered(&fake, 0), ["shell_exec"]);
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the native tool ran");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

/// Outside `mcp__`, duplicated or oversized definitions are not offered.
#[tokio::test]
async fn unusable_frozen_definitions_are_dropped() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["done".into()])]);
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Plain("read_file", Arc::new(AtomicUsize::new(0)))));
    let repo = Arc::new(FakeRepo::default());
    let big = named("mcp__a__big", json!({"description": "x".repeat(20_000)}));
    let mut nameless = frozen();
    nameless.definition = json!({"type": "function"});
    let mut not_fn = frozen();
    not_fn.definition = json!({"type": "other", "function": {"name": "mcp__a__z"}});
    repo.seed(
        Some(vec!["read_file".into()]),
        vec![
            named("other_tool", json!({})),
            frozen(),
            frozen(),
            big,
            nameless,
            not_fn,
        ],
    );
    let agent = Agent::new(llm(&fake), repo, reg);
    run(&agent, &Ui::default()).await;
    assert_eq!(offered(&fake, 0), ["read_file", "mcp__a__b"]);
}

/// The session total is bounded too: by the ceiling of `mcp.max_schema_bytes_per_session` (64 Kio; the pool
/// applies the configured value, 24 Kio by default, before the core ever sees the tools).
#[tokio::test]
async fn the_session_definitions_are_bounded() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["done".into()])]);
    let repo = Arc::new(FakeRepo::default());
    let tools: Vec<FrozenTool> = (0..8)
        .map(|i| {
            named(
                &format!("mcp__a__t{i}"),
                json!({"description": "x".repeat(9_000)}),
            )
        })
        .collect();
    repo.seed(Some(vec![]), tools);
    let agent = Agent::new(llm(&fake), repo, ToolRegistry::new());
    run(&agent, &Ui::default()).await;
    assert_eq!(
        offered(&fake, 0),
        (0..7).map(|i| format!("mcp__a__t{i}")).collect::<Vec<_>>()
    );
}

/// A child never consults `extra_tools`, even for an unprefixed name.
#[tokio::test]
async fn a_child_never_consults_the_frozen_tools() {
    let fake = FakeLlm::start(vec![
        call("c1", "plain_x", json!({})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Plain("read_file", Arc::new(AtomicUsize::new(0)))));
    let parent = Agent::new(llm(&fake), Arc::new(FakeRepo::default()), reg).with_dynamic_tools(
        Arc::new(Dyn {
            runs: runs.clone(),
            present: true,
        }),
    );
    let repo = Arc::new(FakeRepo::default());
    repo.seed(
        Some(vec!["read_file".into()]),
        vec![named("plain_x", json!({}))],
    );
    let child = parent.fork(repo.clone());
    run(&child, &Ui::default()).await;
    assert_eq!(repo.tool_results(), ["error: unknown tool `plain_x`"]);
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

struct Counting(Arc<AtomicUsize>, Arc<AtomicUsize>);

impl DynamicTools for Counting {
    fn resolve(&self, _key: &str) -> Option<Arc<dyn Tool>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Some(Arc::new(McpTool {
            runs: self.1.clone(),
        }))
    }
}

/// The offered definition and the required arguments are the frozen ones,
/// whatever the live tool now says; one `resolve` per call.
#[tokio::test]
async fn the_frozen_schema_rules_whatever_the_live_tool_says() {
    let fake = FakeLlm::start(vec![
        call("c1", "mcp__a__b", json!({})),
        Scripted::Text(vec!["done".into()]),
    ]);
    // Frozen: description "old", requires `x`. Live (McpTool): "d", no `x`.
    let old = named(
        "mcp__a__b",
        json!({"description": "old",
               "parameters": {"type": "object", "required": ["x"]}}),
    );
    let (resolves, runs) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(Some(vec![]), vec![old.clone()]);
    let agent = Agent::new(llm(&fake), repo.clone(), ToolRegistry::new())
        .with_dynamic_tools(Arc::new(Counting(resolves.clone(), runs.clone())));
    run(&agent, &Ui::default()).await;
    assert_eq!(fake.requests()[0]["tools"][0], old.definition);
    assert_eq!(
        repo.tool_results(),
        ["error: invalid arguments: missing required argument `x`"]
    );
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert_eq!(resolves.load(Ordering::SeqCst), 1, "one resolve per call");
}

/// `tool_call`: runs its `{"tool"}` nested (the bridge of the lazy tools).
struct Bridge;

#[async_trait::async_trait]
impl Tool for Bridge {
    fn name(&self) -> &str {
        "tool_call"
    }
    fn schema(&self) -> Value {
        json!({"name": "tool_call", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let host = ctx.host.clone().ok_or("no host")?;
        let tool = args["tool"].as_str().unwrap_or_default().to_string();
        host.call_nested(&ctx.session_id, &tool, json!({}), &ctx.cancel)
            .await
    }
}

/// A lazy MCP tool is left out of the list and runs through `tool_call` only, with its own card.
#[tokio::test]
async fn a_lazy_mcp_tool_runs_through_the_bridge_with_its_card() {
    let fake = FakeLlm::start(vec![
        call("c1", "tool_call", json!({"tool": "mcp__a__b"})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Bridge));
    reg.register(Box::new(Plain(
        "tool_search",
        Arc::new(AtomicUsize::new(0)),
    )));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(
        Some(vec!["tool_call".into(), "tool_search".into()]),
        vec![frozen()],
    );
    let agent = Agent::new(llm(&fake), repo.clone(), reg)
        .with_dynamic_tools(Arc::new(Dyn {
            runs: runs.clone(),
            present: true,
        }))
        .with_lazy_tools(vec!["mcp__a__b".into()]);
    let ui = Ui::default();
    run(&agent, &ui).await;
    assert_eq!(offered(&fake, 0), ["tool_call", "tool_search"]);
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "the MCP tool ran: {:?}",
        repo.tool_results()
    );
    assert_eq!(ui.asked.load(Ordering::SeqCst), 1, "its own approval card");
}

/// Code Mode for MCP: an `execute_code` script reaches the session's MCP tools only when
/// `tools.mcp_code_mode` is on; `memory` stays refused either way.
async fn code_mode_results(on: bool) -> (Vec<String>, usize) {
    let fake = FakeLlm::start(vec![
        call("c1", "execute_code", json!({"tool": "mcp__a__b"})),
        call("c2", "execute_code", json!({"tool": "memory"})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let ran = Arc::new(AtomicUsize::new(0));
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(CodeRunner));
    reg.register(Box::new(Plain("memory", ran.clone())));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(
        Some(vec!["execute_code".into(), "memory".into()]),
        vec![frozen()],
    );
    let agent = Agent::new(llm(&fake), repo.clone(), reg)
        .with_dynamic_tools(Arc::new(Dyn {
            runs: runs.clone(),
            present: true,
        }))
        .with_mcp_code_mode(on);
    run(&agent, &Ui::default()).await;
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    (repo.tool_results(), runs.load(Ordering::SeqCst))
}

#[tokio::test]
async fn code_mode_off_refuses_mcp_tools_from_a_script() {
    let (res, runs) = code_mode_results(false).await;
    assert_eq!(res[0], "err: `mcp__a__b` cannot be called from a tool");
    assert_eq!(res[1], "err: `memory` cannot be called from a tool");
    assert_eq!(runs, 0);
}

#[tokio::test]
async fn code_mode_on_lets_a_script_call_mcp_tools_only() {
    let (res, runs) = code_mode_results(true).await;
    assert!(res[0].starts_with("ok: "), "{}", res[0]);
    assert_eq!(res[1], "err: `memory` cannot be called from a tool");
    assert_eq!(runs, 1);
}

fn deferred() -> FrozenTool {
    FrozenTool {
        deferred: true,
        ..frozen()
    }
}

/// A deferred MCP tool is not sent to the model: the bridge lists it by name and runs it.
#[tokio::test]
async fn a_deferred_tool_is_named_on_the_bridge_and_runs_through_it() {
    let fake = FakeLlm::start(vec![
        call("c1", "tool_call", json!({"tool": "mcp__a__b"})),
        Scripted::Text(vec!["done".into()]),
    ]);
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Plain(
        "tool_search",
        Arc::new(AtomicUsize::new(0)),
    )));
    reg.register(Box::new(Bridge));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(
        Some(vec!["tool_search".into(), "tool_call".into()]),
        vec![deferred()],
    );
    let agent = Agent::new(llm(&fake), repo.clone(), reg).with_dynamic_tools(Arc::new(Dyn {
        runs: runs.clone(),
        present: true,
    }));
    run(&agent, &Ui::default()).await;
    assert_eq!(offered(&fake, 0), ["tool_search", "tool_call"]);
    let sent = fake.requests()[0]["tools"].to_string();
    assert!(sent.contains("mcp__a__b"), "named on the bridge: {sent}");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

/// Without a deferred or lazy tool, the call bridge is not sent.
#[tokio::test]
async fn the_call_bridge_is_not_sent_when_nothing_is_hidden() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["done".into()])]);
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Plain(
        "tool_search",
        Arc::new(AtomicUsize::new(0)),
    )));
    reg.register(Box::new(Bridge));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(
        Some(vec!["tool_search".into(), "tool_call".into()]),
        vec![frozen()],
    );
    let agent = Agent::new(llm(&fake), repo, reg);
    run(&agent, &Ui::default()).await;
    assert_eq!(offered(&fake, 0), ["tool_search", "mcp__a__b"]);
}

/// A session without the bridge never gets the deferred definitions (they would not fit).
#[tokio::test]
async fn a_deferred_tool_is_not_sent_without_the_bridge() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["done".into()])]);
    let repo = Arc::new(FakeRepo::default());
    repo.seed(Some(vec![]), vec![deferred()]);
    let agent = Agent::new(llm(&fake), repo, ToolRegistry::new());
    run(&agent, &Ui::default()).await;
    assert!(offered(&fake, 0).is_empty());
}
