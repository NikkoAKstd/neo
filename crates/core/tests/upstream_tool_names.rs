//! Les noms d'outils d'upstream (`terminal`, `patch`, `process_manage`) désignent les outils de
//! cette session (`shell_exec`, `patch_file`, `process`) : même outil, même approbation, même
//! ensemble gelé ; jamais un outil que la session n'a pas.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    Agent, ApprovalSpec, HistoryMessage, NewHistoryMessage, NoInteraction, RepoError, SessionRepo,
    SessionSnapshot, Tool, ToolCtx, ToolOutput, ToolRegistry,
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

async fn run_with(offered: Vec<&str>, script: Vec<Scripted>) -> (Arc<FakeRepo>, Arc<AtomicUsize>) {
    let fake = FakeLlm::start(script);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    for n in ["shell_exec", "patch_file", "process"] {
        reg.register(Box::new(Probe {
            name: n,
            calls: calls.clone(),
        }));
    }
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s", Some(offered));
    let agent = Agent::new(llm(&fake), repo.clone(), reg);
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn_persisted("s", CancellationToken::new(), tx, &NoInteraction);
    let drain = async { while rx.recv().await.is_some() {} };
    let (res, _) = tokio::join!(turn, drain);
    res.unwrap();
    (repo, calls)
}

#[tokio::test]
async fn upstream_names_reach_the_tools_the_session_has() {
    let (repo, calls) = run_with(
        vec!["shell_exec", "patch_file", "process"],
        vec![
            call("c1", "terminal", json!({"command": "ls"})),
            call("c2", "patch", json!({"path": "a"})),
            call("c3", "process_manage", json!({"action": "list"})),
            Scripted::Text(vec!["done".into()]),
        ],
    )
    .await;
    assert!(repo.tool_result("s", "c1").starts_with("ran shell_exec"));
    assert!(repo.tool_result("s", "c2").starts_with("ran patch_file"));
    assert!(repo.tool_result("s", "c3").starts_with("ran process"));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn an_alias_never_reaches_a_tool_the_session_was_not_given() {
    // `process` is not in the frozen set of this session: `process_manage` is unknown too.
    let (repo, calls) = run_with(
        vec!["shell_exec"],
        vec![
            call("c1", "process_manage", json!({"action": "list"})),
            call("c2", "patch", json!({})),
            call("c3", "terminal", json!({"command": "ls"})),
            Scripted::Text(vec!["done".into()]),
        ],
    )
    .await;
    assert!(repo.tool_result("s", "c1").contains("unknown tool"));
    assert!(repo.tool_result("s", "c2").contains("unknown tool"));
    assert!(repo.tool_result("s", "c3").starts_with("ran shell_exec"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn only_the_fixed_pairs_are_aliases() {
    use neo_core::upstream_alias;
    assert_eq!(upstream_alias("terminal"), Some("shell_exec"));
    assert_eq!(upstream_alias("patch"), Some("patch_file"));
    assert_eq!(upstream_alias("process_manage"), Some("process"));
    assert_eq!(upstream_alias("read_file"), None);
    assert_eq!(upstream_alias("shell_exec"), None);
    assert_eq!(upstream_alias("Terminal"), None);
}
