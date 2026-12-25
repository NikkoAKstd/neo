//! Chargement paresseux des outils : la liste envoyée au modèle, le pont `tool_call` et les
//! refus des nouveaux outils d'agent. Cas portés d'upstream : `tests/tools/test_tool_search.py`
//! (`TestAssembly`, `TestClassification`, `TestRegression_OpenClawCron84141`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    forbidden_for_child, Agent, AgentError, AgentEvent, ApprovalSpec, HistoryMessage,
    NewHistoryMessage, NoInteraction, RepoError, SessionRepo, SessionSnapshot, Tool, ToolCtx,
    ToolOutput, ToolRegistry, TurnOutcome, LAZY_BRIDGE,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeRepo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
}

impl FakeRepo {
    fn seed(&self, id: &str, tools: Option<Vec<&str>>) {
        self.sessions.lock().unwrap().insert(
            id.into(),
            (
                SessionSnapshot {
                    id: id.into(),
                    model: "m".into(),
                    system_prompt: String::new(),
                    tools: tools.map(|t| t.into_iter().map(str::to_owned).collect()),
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
    fn tool_result(&self, id: &str, call_id: &str) -> String {
        self.sessions.lock().unwrap()[id]
            .1
            .iter()
            .find(|m| m.role == "tool" && m.tool_call_id.as_deref() == Some(call_id))
            .map(|m| m.content.clone())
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
        Ok(s.1.len() as i64)
    }
}

/// A tool that counts its calls; `needs` makes one argument required.
struct Probe {
    name: &'static str,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Tool for Probe {
    fn name(&self) -> &str {
        self.name
    }
    fn schema(&self) -> Value {
        json!({"name": self.name, "description": "probe", "parameters": {"type": "object", "properties": {"x": {"type": "string"}}, "required": []}})
    }
    fn approval(&self, _a: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, _ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            content: format!("ran {} {}", self.name, args),
            truncated: false,
        })
    }
}

/// The bridge, as the server builds it: `tool_call` runs its target nested.
struct Bridge;

#[async_trait::async_trait]
impl Tool for Bridge {
    fn name(&self) -> &str {
        "tool_call"
    }
    fn schema(&self) -> Value {
        json!({"name": "tool_call", "description": "bridge", "parameters": {"type": "object", "properties": {}, "required": ["name"]}})
    }
    fn approval(&self, _a: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let host = ctx.host.clone().ok_or("no host")?;
        let name = args["name"].as_str().unwrap_or_default().to_owned();
        host.call_nested(
            &ctx.session_id,
            &name,
            args["arguments"].clone(),
            &ctx.cancel,
        )
        .await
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

struct Rig {
    agent: Agent,
    repo: Arc<FakeRepo>,
    fake: FakeLlm,
    calls: Arc<AtomicUsize>,
}

/// Registry: `core_tool`, `lazy_tool`, `other_lazy`, `tool_search`, `tool_call`, plus the names
/// of `forbidden`; the session is offered `offered`; `lazy` is the agent's lazy list.
fn rig(script: Vec<Scripted>, offered: Option<Vec<&str>>, lazy: Vec<&str>) -> Rig {
    let fake = FakeLlm::start(script);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in [
        "core_tool",
        "lazy_tool",
        "other_lazy",
        "tool_search",
        "cronjob_manage",
        "session_search",
    ] {
        reg.register(Box::new(Probe {
            name: n,
            calls: calls.clone(),
        }));
    }
    reg.register(Box::new(Bridge));
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s", offered);
    let agent = Agent::new(llm(&fake), repo.clone(), reg)
        .with_lazy_tools(lazy.into_iter().map(str::to_owned).collect());
    Rig {
        agent,
        repo,
        fake,
        calls,
    }
}

async fn run(agent: &Agent) -> (Result<TurnOutcome, AgentError>, Vec<AgentEvent>) {
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn_persisted("s", CancellationToken::new(), tx, &NoInteraction);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    tokio::join!(turn, collect)
}

fn offered(req: &Value) -> Vec<String> {
    req["tools"].as_array().map_or_else(Vec::new, |t| {
        t.iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
            .collect()
    })
}

const FULL: [&str; 5] = [
    "core_tool",
    "lazy_tool",
    "other_lazy",
    "tool_search",
    "tool_call",
];

#[tokio::test]
async fn lazy_tools_are_left_out_when_the_session_has_the_bridge() {
    let r = rig(
        vec![Scripted::Text(vec!["hi".into()])],
        Some(FULL.to_vec()),
        vec!["lazy_tool", "other_lazy"],
    );
    let (res, _) = run(&r.agent).await;
    assert!(res.is_ok());
    assert_eq!(
        offered(&r.fake.requests()[0]),
        ["core_tool", "tool_search", "tool_call"]
    );
}

#[tokio::test]
async fn the_model_is_told_the_hidden_tools_of_this_session_only() {
    let r = rig(
        vec![Scripted::Text(vec!["hi".into()])],
        Some(FULL.iter().copied().chain(["cronjob_manage"]).collect()),
        vec!["cronjob_manage", "session_search", "other_lazy"],
    );
    run(&r.agent).await.0.unwrap();
    let sent = r.fake.requests()[0]["tools"].to_string();
    assert!(
        sent.contains("other_lazy, cronjob_manage (scheduled tasks and reminders)"),
        "{sent}"
    );
    assert!(!sent.contains("session_search"), "{sent}");
    // None of the lazy tools is offered: nothing is hidden, the bridge has no use.
    let r = rig(
        vec![Scripted::Text(vec!["hi".into()])],
        Some(FULL.to_vec()),
        vec!["cronjob_manage"],
    );
    run(&r.agent).await.0.unwrap();
    assert_eq!(offered(&r.fake.requests()[0]), FULL[..4]);
}

#[tokio::test]
async fn without_lazy_tools_nothing_changes() {
    // Upstream `TestAssembly::test_no_deferrable_returns_unchanged`.
    let r = rig(
        vec![Scripted::Text(vec!["hi".into()])],
        Some(FULL.to_vec()),
        vec![],
    );
    run(&r.agent).await.0.unwrap();
    // Nothing to reach through the bridge: `tool_call` is not sent.
    assert_eq!(offered(&r.fake.requests()[0]), FULL[..4]);
    // `None` (every registered tool) is unchanged, bridge included.
    let r = rig(vec![Scripted::Text(vec!["hi".into()])], None, vec![]);
    run(&r.agent).await.0.unwrap();
    assert_eq!(offered(&r.fake.requests()[0]).len(), 7);
}

#[tokio::test]
async fn a_session_without_the_bridge_keeps_its_full_list() {
    // A lazy tool would be unreachable: the agent only hides tools it can lead the model to.
    for session in [
        vec!["core_tool", "lazy_tool"],
        vec!["core_tool", "lazy_tool", "tool_search"],
        vec!["core_tool", "lazy_tool", "tool_call"],
    ] {
        let r = rig(
            vec![Scripted::Text(vec!["hi".into()])],
            Some(session.clone()),
            vec!["lazy_tool"],
        );
        run(&r.agent).await.0.unwrap();
        assert_eq!(offered(&r.fake.requests()[0]), session);
    }
}

#[tokio::test]
async fn the_list_never_changes_during_a_conversation() {
    // Prompt cache: every request of the turn carries the very same tool list, in the same order.
    let script = vec![
        call("c1", "tool_search", json!({})),
        call(
            "c2",
            "tool_call",
            json!({"name": "lazy_tool", "arguments": {"x": "1"}}),
        ),
        call("c3", "core_tool", json!({})),
        Scripted::Text(vec!["done".into()]),
    ];
    let r = rig(script, Some(FULL.to_vec()), vec!["lazy_tool", "other_lazy"]);
    run(&r.agent).await.0.unwrap();
    let reqs = r.fake.requests();
    assert_eq!(reqs.len(), 4);
    let first = offered(&reqs[0]);
    for q in &reqs {
        assert_eq!(offered(q), first);
    }
    assert!(!first.contains(&"lazy_tool".to_owned()));
    assert_eq!(r.repo.tool_result("s", "c2"), "ran lazy_tool {\"x\":\"1\"}");
}

#[tokio::test]
async fn a_lazy_tool_called_by_its_own_name_is_served_like_any_other() {
    // Hidden from the list, not forbidden: the frozen set decides, the same refusals apply.
    let r = rig(
        vec![
            call("c1", "lazy_tool", json!({})),
            Scripted::Text(vec!["done".into()]),
        ],
        Some(FULL.to_vec()),
        vec!["lazy_tool"],
    );
    run(&r.agent).await.0.unwrap();
    assert!(r.repo.tool_result("s", "c1").starts_with("ran lazy_tool"));
    assert_eq!(r.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_name_that_is_lazy_but_not_registered_is_harmless() {
    let r = rig(
        vec![Scripted::Text(vec!["hi".into()])],
        Some(FULL.to_vec()),
        vec!["ghost", "lazy_tool"],
    );
    run(&r.agent).await.0.unwrap();
    assert_eq!(
        offered(&r.fake.requests()[0]),
        ["core_tool", "other_lazy", "tool_search", "tool_call"]
    );
}

#[tokio::test]
async fn a_child_never_gets_the_bridge_and_keeps_its_own_list() {
    assert!(LAZY_BRIDGE.iter().all(|b| forbidden_for_child(b)));
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["hi".into()])]);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["core_tool", "lazy_tool", "tool_search"] {
        reg.register(Box::new(Probe {
            name: n,
            calls: calls.clone(),
        }));
    }
    reg.register(Box::new(Bridge));
    let repo = Arc::new(FakeRepo::default());
    repo.seed(
        "s",
        Some(vec!["core_tool", "lazy_tool", "tool_search", "tool_call"]),
    );
    let parent =
        Agent::new(llm(&fake), repo.clone(), reg).with_lazy_tools(vec!["lazy_tool".into()]);
    let child = parent.fork(repo.clone());
    run(&child).await.0.unwrap();
    // The bridge tools are forbidden to a child; the lazy tool is not hidden from it.
    assert_eq!(offered(&fake.requests()[0]), ["core_tool", "lazy_tool"]);
}

#[tokio::test]
async fn the_new_agent_tools_are_refused_to_children_and_to_scripts() {
    for name in [
        "session_search",
        "cronjob_manage",
        "tool_search",
        "tool_call",
    ] {
        assert!(forbidden_for_child(name), "{name}");
    }
    // A running tool that asks the agent for them (an `execute_code` script) is refused by name; a
    // `tool_call` is one of these unless the tool is lazy (next test).
    for name in ["cronjob_manage", "session_search", "tool_call"] {
        let r = rig(
            vec![
                call("c1", "tool_call", json!({"name": name, "arguments": {}})),
                Scripted::Text(vec!["done".into()]),
            ],
            Some(
                FULL.iter()
                    .copied()
                    .chain(["cronjob_manage", "session_search"])
                    .collect(),
            ),
            vec![],
        );
        run(&r.agent).await.0.unwrap();
        let out = r.repo.tool_result("s", "c1");
        assert!(
            out.contains("cannot be called from a tool"),
            "{name}: {out}"
        );
        assert_eq!(r.calls.load(Ordering::SeqCst), 0, "{name}");
    }
}

/// What the calls stored with the conversation name.
fn stored_calls(r: &Rig) -> String {
    r.repo.sessions.lock().unwrap()["s"]
        .1
        .iter()
        .filter_map(|m| m.tool_calls_json.clone())
        .collect()
}

#[tokio::test]
async fn a_lazy_tool_called_through_the_bridge_is_that_tool_everywhere() {
    // `cronjob_manage` is refused to scripts, not to the model: the bridge is the model's own call.
    let r = rig(
        vec![
            call(
                "c1",
                "tool_call",
                json!({"name": "cronjob_manage", "arguments": {"x": "1"}}),
            ),
            call(
                "c2",
                "tool_call",
                json!({"name": "cronjob_manage", "arguments": "{\"x\": \"2\"}"}),
            ),
            Scripted::Text(vec!["done".into()]),
        ],
        Some(FULL.iter().copied().chain(["cronjob_manage"]).collect()),
        vec!["cronjob_manage"],
    );
    let (res, events) = run(&r.agent).await;
    res.unwrap();
    assert_eq!(
        r.repo.tool_result("s", "c1"),
        "ran cronjob_manage {\"x\":\"1\"}"
    );
    assert_eq!(
        r.repo.tool_result("s", "c2"),
        "ran cronjob_manage {\"x\":\"2\"}"
    );
    let started: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolStart { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(started, ["cronjob_manage", "cronjob_manage"]);
    let stored = stored_calls(&r);
    assert!(
        stored.contains("cronjob_manage") && !stored.contains("tool_call"),
        "{stored}"
    );
}

#[tokio::test]
async fn the_bridge_does_not_widen_the_session_nor_the_plan_mode() {
    let through = |name: &str| {
        vec![
            call("c1", "tool_call", json!({"name": name, "arguments": {}})),
            Scripted::Text(vec!["done".into()]),
        ]
    };
    // Lazy, but not offered to this session.
    let r = rig(
        through("cronjob_manage"),
        Some(FULL.to_vec()),
        vec!["cronjob_manage"],
    );
    run(&r.agent).await.0.unwrap();
    assert_eq!(r.calls.load(Ordering::SeqCst), 0);
    // Plan mode judges the tool itself: a reading one passes, any other is refused by its name.
    for (name, runs) in [("session_search", 1), ("cronjob_manage", 0)] {
        let mut r = rig(
            through(name),
            Some(FULL.iter().copied().chain([name]).collect()),
            vec![name],
        );
        let plan = neo_core::plan_mode::PlanModes::default();
        plan.set("s", true);
        r.agent = r.agent.with_plan_modes(plan);
        run(&r.agent).await.0.unwrap();
        assert_eq!(r.calls.load(Ordering::SeqCst), runs, "{name}");
        let out = r.repo.tool_result("s", "c1");
        assert!(
            runs == 1 || out.contains("`cronjob_manage` is unavailable"),
            "{out}"
        );
    }
}
