//! Sub-agent building blocks of the core: the in-memory `EphemeralRepo`,
//! `Agent::fork` (shared client, tools and approval memory), the child's
//! refusal of the forbidden tools, steering between model calls and the
//! gate on simultaneous model calls.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    Agent, ApprovalDecision, ApprovalSpec, EphemeralRepo, HistoryMessage, NewHistoryMessage,
    Question, RepoError, SessionRepo, SessionSnapshot, SessionSteering, SteerError, SteerInbox,
    Tool, ToolCtx, ToolOutput, ToolRegistry, TurnInteraction, TurnOutcome, EPHEMERAL_MAX_BYTES,
    EPHEMERAL_MAX_MESSAGES, SUBAGENT_TOOLS,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

fn snap(id: &str, tools: Option<Vec<String>>) -> SessionSnapshot {
    SessionSnapshot {
        id: id.into(),
        model: "m".into(),
        system_prompt: "child".into(),
        tools,
        extra_tools: vec![],
        reasoning_effort: None,
        ..Default::default()
    }
}

fn msg(role: &str, content: &str) -> NewHistoryMessage {
    NewHistoryMessage {
        role: role.into(),
        content: content.into(),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: None,
    }
}

// ------------------------------------------------------------ EphemeralRepo

#[tokio::test]
async fn ephemeral_repo_keeps_the_history_in_order() {
    let repo = EphemeralRepo::new(snap("parent", None));
    assert_eq!(repo.session("parent").await.unwrap(), snap("parent", None));
    assert_eq!(
        repo.session("other").await.unwrap_err(),
        RepoError::NotFound
    );
    assert_eq!(
        repo.history("other").await.unwrap_err(),
        RepoError::NotFound
    );
    let a = repo.append("parent", msg("user", "one")).await.unwrap();
    let b = repo
        .append("parent", msg("assistant", "two"))
        .await
        .unwrap();
    let c = repo.append("parent", msg("user", "three")).await.unwrap();
    assert!(a < b && b < c, "row ids grow: {a} {b} {c}");
    let h: Vec<(String, String)> = repo
        .history("parent")
        .await
        .unwrap()
        .into_iter()
        .map(|m| (m.role, m.content))
        .collect();
    assert_eq!(
        h,
        [
            ("user".to_string(), "one".to_string()),
            ("assistant".into(), "two".into()),
            ("user".into(), "three".into())
        ]
    );
    assert_eq!(
        repo.append("other", msg("user", "x")).await.unwrap_err(),
        RepoError::NotFound
    );
}

#[tokio::test]
async fn ephemeral_repo_refuses_beyond_its_caps() {
    // Count cap.
    let repo = EphemeralRepo::with_limits(snap("s", None), 2, 1024);
    repo.append("s", msg("user", "a")).await.unwrap();
    repo.append("s", msg("assistant", "b")).await.unwrap();
    assert_eq!(
        repo.append("s", msg("user", "c")).await.unwrap_err(),
        RepoError::TooLarge
    );
    assert_eq!(repo.history("s").await.unwrap().len(), 2);

    // Byte cap (content, calls and call id all count).
    let repo = EphemeralRepo::with_limits(snap("s", None), 100, 10);
    repo.append("s", msg("user", "12345")).await.unwrap();
    let mut m = msg("tool", "123");
    m.tool_call_id = Some("abc".into());
    assert_eq!(repo.append("s", m).await.unwrap_err(), RepoError::TooLarge);
    repo.append("s", msg("user", "12345")).await.unwrap();
    assert_eq!(
        repo.append("s", msg("user", "x")).await.unwrap_err(),
        RepoError::TooLarge
    );

    // Defaults are bounded.
    const { assert!(EPHEMERAL_MAX_MESSAGES > 0 && EPHEMERAL_MAX_MESSAGES <= 1024) };
    const { assert!(EPHEMERAL_MAX_BYTES > 0 && EPHEMERAL_MAX_BYTES <= 16 * 1024 * 1024) };
}

#[test]
fn subagent_tools_are_the_spec_list() {
    assert_eq!(
        SUBAGENT_TOOLS,
        [
            "code_intel",
            "read_file",
            "list_dir",
            "search_files",
            "write_file",
            "patch_file",
            "shell_exec",
            "web_search",
            "web_fetch"
        ]
    );
}

// ------------------------------------------------------------ fakes

/// A stored-session repo for the parent.
#[derive(Default)]
struct FakeRepo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
    next: AtomicI64,
}

impl FakeRepo {
    fn seed(&self, id: &str, tools: Option<Vec<String>>) {
        self.sessions.lock().unwrap().insert(
            id.into(),
            (
                snap(id, tools),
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
    async fn append(&self, id: &str, m: NewHistoryMessage) -> Result<i64, RepoError> {
        let mut g = self.sessions.lock().unwrap();
        let s = g.get_mut(id).ok_or(RepoError::NotFound)?;
        s.1.push(HistoryMessage {
            role: m.role,
            content: m.content,
            interrupted: m.interrupted,
            display_kind: m.display_kind,
            tool_calls_json: m.tool_calls_json,
            tool_call_id: m.tool_call_id,
        });
        Ok(self.next.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

/// Needs an approval keyed `write:x`; counts its runs.
struct Guarded(Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for Guarded {
    fn name(&self) -> &str {
        "write_file"
    }
    fn schema(&self) -> Value {
        json!({"name": "write_file", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        Some(ApprovalSpec {
            command: "write x".into(),
            description: "writes".into(),
            pattern_key: "write:x".into(),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    }
    async fn call(&self, _ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            content: "written".into(),
            truncated: false,
        })
    }
}

/// A tool a child must never run.
struct Forbidden(&'static str, Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for Forbidden {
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

/// Pushes a steering message into the inbox while it runs.
struct Steerer(Arc<SteerInbox>);

#[async_trait::async_trait]
impl Tool for Steerer {
    fn name(&self) -> &str {
        "read_file"
    }
    fn schema(&self) -> Value {
        json!({"name": "read_file", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, _ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        self.0.push("focus on the tests".into()).unwrap();
        Ok(ToolOutput {
            content: "file content".into(),
            truncated: false,
        })
    }
}

/// Pushes a steering message for session `p` while it runs (what `session.steer` does).
struct SessionSteerer(Arc<std::sync::OnceLock<Arc<SessionSteering>>>);

#[async_trait::async_trait]
impl Tool for SessionSteerer {
    fn name(&self) -> &str {
        "read_file"
    }
    fn schema(&self) -> Value {
        json!({"name": "read_file", "description": "t", "parameters": {"type": "object"}})
    }
    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, _ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        self.0
            .get()
            .unwrap()
            .push("p", "change of plan".into())
            .unwrap();
        Ok(ToolOutput {
            content: "file content".into(),
            truncated: false,
        })
    }
}

/// Answers every approval with `decision`; records the sessions asked for.
struct Answering {
    decision: ApprovalDecision,
    asked: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl TurnInteraction for Answering {
    async fn approve(
        &self,
        session: &str,
        _spec: &ApprovalSpec,
        _cancel: &CancellationToken,
    ) -> ApprovalDecision {
        self.asked.lock().unwrap().push(session.to_string());
        self.decision
    }
    async fn clarify(
        &self,
        _session: &str,
        _questions: Vec<Question>,
        _cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        Err("no".into())
    }
}

fn llm(fake: &FakeLlm) -> LlmClient {
    LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    })
}

fn call(id: &str, name: &str) -> Scripted {
    Scripted::ToolCalls(vec![ScriptedToolCall {
        id: id.into(),
        name: name.into(),
        args_json: "{}".into(),
    }])
}

fn text(t: &str) -> Scripted {
    Scripted::Text(vec![t.into()])
}

/// The child's repo: the parent's id, the child's allowed tools, the goal.
async fn child_repo(parent: &str, tools: Vec<&str>) -> Arc<EphemeralRepo> {
    let repo = EphemeralRepo::new(snap(
        parent,
        Some(tools.into_iter().map(String::from).collect()),
    ));
    repo.append(parent, msg("user", "the goal")).await.unwrap();
    Arc::new(repo)
}

async fn run(agent: &Agent, session: &str, i: &dyn TurnInteraction) -> TurnOutcome {
    let (tx, mut rx) = mpsc::channel(64);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let out = agent
        .run_turn_persisted(session, CancellationToken::new(), tx, i)
        .await
        .unwrap();
    drain.await.unwrap();
    out
}

// ------------------------------------------------------------ fork

/// A `session` answer given to the parent covers the child (same session
/// id, same memory): the child's call runs without asking again.
#[tokio::test]
async fn a_fork_shares_the_parents_approvals() {
    let fake = FakeLlm::start(vec![
        call("p1", "write_file"),
        text("parent done"),
        call("c1", "write_file"),
        text("child done"),
    ]);
    let runs = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Guarded(runs.clone())));
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s", None);
    let parent = Agent::new(llm(&fake), repo.clone(), reg);
    let i = Answering {
        decision: ApprovalDecision::Session,
        asked: Mutex::new(Vec::new()),
    };
    run(&parent, "s", &i).await;
    assert_eq!(i.asked.lock().unwrap().len(), 1);

    let child_store = child_repo("s", vec!["write_file"]).await;
    let child = parent.fork(child_store.clone());
    let out = run(&child, "s", &i).await;
    assert!(matches!(out, TurnOutcome::Completed { .. }), "{out:?}");
    assert_eq!(runs.load(Ordering::SeqCst), 2, "both calls ran");
    assert_eq!(
        i.asked.lock().unwrap().len(),
        1,
        "the child is not asked again"
    );
    // The child's rows went to its own repo, not to the parent's.
    let h = child_store.history("s").await.unwrap();
    assert_eq!(h.last().unwrap().content, "child done");
    let parent_rows = repo.history("s").await.unwrap();
    assert_eq!(parent_rows.last().unwrap().content, "parent done");
    // Registry shared: same tools visible.
    assert_eq!(child.tools().names(), parent.tools().names());
}

/// A child asks its approvals with the parent's session id (the same
/// workspace, the parent's cards).
#[tokio::test]
async fn a_child_asks_with_the_parents_session_id() {
    let fake = FakeLlm::start(vec![call("c1", "write_file"), text("child done")]);
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Guarded(Arc::new(AtomicUsize::new(0)))));
    let parent = Agent::new(llm(&fake), Arc::new(FakeRepo::default()), reg);
    let child = parent.fork(child_repo("parent-id", vec!["write_file"]).await);
    let i = Answering {
        decision: ApprovalDecision::Once,
        asked: Mutex::new(Vec::new()),
    };
    run(&child, "parent-id", &i).await;
    assert_eq!(*i.asked.lock().unwrap(), ["parent-id"]);
}

/// `delegate_task`, `clarify`, `execute_code` and `cronjob_manage` are
/// unavailable to a child even when the shared registry has them.
#[tokio::test]
async fn a_child_cannot_run_the_forbidden_tools() {
    let names = ["delegate_task", "clarify", "execute_code", "cronjob_manage"];
    let mut script: Vec<Scripted> = names
        .iter()
        .enumerate()
        .map(|(i, n)| call(&format!("c{i}"), n))
        .collect();
    script.push(text("child done"));
    let fake = FakeLlm::start(script);
    let ran = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in names {
        reg.register(Box::new(Forbidden(n, ran.clone())));
    }
    reg.register(Box::new(Guarded(Arc::new(AtomicUsize::new(0)))));
    let parent = Agent::new(llm(&fake), Arc::new(FakeRepo::default()), reg);
    // Even a snapshot that names them does not let them through.
    let mut offered = names.to_vec();
    offered.push("write_file");
    let store = child_repo("p", offered).await;
    let child = parent.fork(store.clone());
    let i = Answering {
        decision: ApprovalDecision::Once,
        asked: Mutex::new(Vec::new()),
    };
    run(&child, "p", &i).await;
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    let tool_rows: Vec<String> = store
        .history("p")
        .await
        .unwrap()
        .into_iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.content)
        .collect();
    assert_eq!(tool_rows.len(), 4);
    for (row, n) in tool_rows.iter().zip(names) {
        assert_eq!(
            *row,
            format!("error: tool `{n}` is unavailable to a subagent")
        );
    }
    // Nothing forbidden is even offered to the model.
    let req = &fake.requests()[0];
    assert!(req.get("tools").is_none_or(|t| t
        .as_array()
        .unwrap()
        .iter()
        .all(|t| !names.contains(&t["function"]["name"].as_str().unwrap()))));
}

// ------------------------------------------------------------ steering

/// A steering message pushed while a tool runs reaches the very next model
/// call, as a user message after the tool result.
#[tokio::test]
async fn steering_reaches_the_next_model_call() {
    let fake = FakeLlm::start(vec![call("c1", "read_file"), text("child done")]);
    let inbox = Arc::new(SteerInbox::new());
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Steerer(inbox.clone())));
    let parent = Agent::new(llm(&fake), Arc::new(FakeRepo::default()), reg);
    let store = child_repo("p", vec!["read_file"]).await;
    let child = parent.fork(store.clone()).with_steering(inbox.clone());
    let i = Answering {
        decision: ApprovalDecision::Once,
        asked: Mutex::new(Vec::new()),
    };
    run(&child, "p", &i).await;
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 2);
    let first = reqs[0]["messages"].as_array().unwrap();
    assert!(first.iter().all(|m| m["content"] != "focus on the tests"));
    let second = reqs[1]["messages"].as_array().unwrap();
    let last = second.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"], "focus on the tests");
    assert_eq!(second[second.len() - 2]["role"], "tool");
    // Persisted in the child's history too.
    assert!(store
        .history("p")
        .await
        .unwrap()
        .iter()
        .any(|m| m.role == "user" && m.content == "focus on the tests"));
}

/// The steering of a PARENT session (`session.steer`): same reading point as a child's inbox, but
/// per session and only while the server has opened it.
#[tokio::test]
async fn a_session_steered_mid_turn_reaches_the_next_model_call() {
    let fake = FakeLlm::start(vec![call("c1", "read_file"), text("done")]);
    let store = child_repo("p", vec!["read_file"]).await;
    let slot = Arc::new(std::sync::OnceLock::new());
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(SessionSteerer(slot.clone())));
    let agent = Agent::new(llm(&fake), store.clone(), reg);
    slot.set(agent.steering()).ok();
    // Not steerable until the server opens the session's inbox for the turn.
    assert_eq!(
        agent.steering().push("p", "too early".into()),
        Err(SteerError::Closed)
    );
    agent.steering().open("p");
    let i = Answering {
        decision: ApprovalDecision::Once,
        asked: Mutex::new(Vec::new()),
    };
    run(&agent, "p", &i).await;
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 2);
    let second = reqs[1]["messages"].as_array().unwrap();
    let last = second.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"], "change of plan");
    assert_eq!(second[second.len() - 2]["role"], "tool");
    assert!(
        agent.steering().close("p").is_empty(),
        "nothing left unread"
    );
}

#[test]
fn the_steering_inbox_is_bounded_and_closes() {
    let inbox = SteerInbox::new();
    assert_eq!(inbox.push(String::new()), Err(SteerError::Empty));
    assert_eq!(inbox.push("   ".into()), Err(SteerError::Empty));
    assert_eq!(
        inbox.push("x".repeat(neo_core::MAX_STEER_BYTES + 1)),
        Err(SteerError::TooLarge)
    );
    for _ in 0..neo_core::MAX_STEER_QUEUE {
        inbox.push("a".into()).unwrap();
    }
    assert_eq!(inbox.push("a".into()), Err(SteerError::Full));
    inbox.close();
    assert_eq!(inbox.push("a".into()), Err(SteerError::Closed));
}

// ------------------------------------------------------------ gate

/// A gate with no free permit holds the child's model call back until a
/// permit is released.
#[tokio::test]
async fn the_llm_gate_bounds_model_calls() {
    let fake = FakeLlm::start(vec![text("child done")]);
    let parent = Agent::new(
        llm(&fake),
        Arc::new(FakeRepo::default()),
        ToolRegistry::new(),
    );
    let gate = Arc::new(Semaphore::new(0));
    let child = Arc::new(
        parent
            .fork(child_repo("p", vec![]).await)
            .with_llm_gate(gate.clone()),
    );
    let c = child.clone();
    let task = tokio::spawn(async move {
        let i = Answering {
            decision: ApprovalDecision::Once,
            asked: Mutex::new(Vec::new()),
        };
        run(&c, "p", &i).await
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(fake.requests().is_empty(), "no call without a permit");
    gate.add_permits(1);
    let out = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(out, TurnOutcome::Completed { .. }));
    assert_eq!(fake.requests().len(), 1);
    assert_eq!(gate.available_permits(), 1, "the permit is given back");
}
