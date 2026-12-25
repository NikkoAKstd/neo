//! Le masquage des sorties d'outils dans la boucle d'agent : un secret connu
//! n'atteint ni le modèle, ni l'app (événements), ni la base (historique).

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::redact::{redact_with, RedactFn, MASK};
use neo_core::{
    Agent, AgentEvent, HistoryMessage, NewHistoryMessage, NoInteraction, RepoError, SessionRepo,
    SessionSnapshot, Tool, ToolCtx, ToolOutput, ToolRegistry, TurnOutcome,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const KNOWN: &str = "vault-held-value-Zr4kWq8mNp2x";
const GH: &str = "ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5";

#[derive(Default)]
struct Repo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
    next: AtomicI64,
}

#[async_trait::async_trait]
impl SessionRepo for Repo {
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
        Ok(self.next.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

/// A tool that prints secrets (as `cat .env` would), as output, as progress and as an error.
struct Leaky {
    fail: bool,
}

#[async_trait::async_trait]
impl Tool for Leaky {
    fn name(&self) -> &str {
        "leaky"
    }
    fn schema(&self) -> Value {
        json!({"name": "leaky", "description": "t", "parameters": {"type": "object", "properties": {}}})
    }
    fn approval(&self, _: &Value) -> Option<neo_core::ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, _args: Value) -> Result<ToolOutput, String> {
        let _ = ctx.progress.send(format!("progress {KNOWN}")).await;
        let body = format!("TOKEN_FILE:\nGITHUB={GH}\nlocal={KNOWN}\nok=1");
        if self.fail {
            Err(format!("request failed with {body}"))
        } else {
            Ok(ToolOutput {
                content: body,
                truncated: false,
            })
        }
    }
}

fn redactor() -> RedactFn {
    let known = vec![KNOWN.to_string()];
    Arc::new(move |s: &str| redact_with(s, &known))
}

async fn run(
    fail: bool,
    with_redactor: bool,
) -> (Vec<HistoryMessage>, Vec<AgentEvent>, Vec<Value>) {
    let fake = FakeLlm::start(vec![
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "c1".into(),
            name: "leaky".into(),
            args_json: json!({"note": "hello"}).to_string(),
        }]),
        Scripted::Text(vec!["done".into()]),
    ]);
    let repo = Arc::new(Repo::default());
    repo.sessions.lock().unwrap().insert(
        "s1".into(),
        (
            SessionSnapshot {
                id: "s1".into(),
                model: "m".into(),
                system_prompt: "sys".into(),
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
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Leaky { fail }));
    let mut agent = Agent::new(llm, repo.clone(), reg);
    if with_redactor {
        agent = agent.with_output_redactor(redactor());
    }
    let (tx, mut rx) = mpsc::channel(32);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, &NoInteraction);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    let (res, events) = tokio::join!(turn, collect);
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    let history = repo.history("s1").await.unwrap();
    (history, events, fake.requests())
}

fn everything(history: &[HistoryMessage], events: &[AgentEvent], requests: &[Value]) -> String {
    format!("{history:?}\n{events:?}\n{requests:?}")
}

#[tokio::test]
async fn a_known_secret_in_a_tool_output_reaches_neither_the_model_nor_the_app_nor_the_store() {
    let (history, events, requests) = run(false, true).await;
    let all = everything(&history, &events, &requests);
    assert!(!all.contains(KNOWN), "known value leaked: {all}");
    assert!(!all.contains("Ab3dE5gH7jK9"), "shaped token leaked: {all}");
    // The stored tool message, the completion event and the second model request all carry the mask.
    let tool = history.iter().find(|m| m.role == "tool").unwrap();
    assert!(tool.content.contains(MASK) && tool.content.contains("ok=1"));
    assert!(events.iter().any(|e| matches!(e, AgentEvent::ToolComplete { result, error: false, .. } if result.contains(MASK))));
    assert!(events.iter().any(|e| matches!(e, AgentEvent::ToolProgress { chunk, .. } if chunk == &format!("progress {MASK}"))));
    let second = requests.last().unwrap().to_string();
    assert!(second.contains(MASK) && second.contains("ok=1"));
}

#[tokio::test]
async fn a_secret_in_a_tool_error_is_masked_too() {
    let (history, events, requests) = run(true, true).await;
    let all = everything(&history, &events, &requests);
    assert!(
        !all.contains(KNOWN) && !all.contains("Ab3dE5gH7jK9"),
        "{all}"
    );
    assert!(events.iter().any(|e| matches!(e, AgentEvent::ToolComplete { error: true, result, .. } if result.contains(MASK))));
}

#[tokio::test]
async fn without_a_redactor_nothing_changes() {
    let (history, _events, requests) = run(false, false).await;
    let tool = history.iter().find(|m| m.role == "tool").unwrap();
    assert!(tool.content.contains(KNOWN) && tool.content.contains(GH));
    assert!(requests.last().unwrap().to_string().contains(KNOWN));
}

/// The arguments shown to the app are masked; the ones stored and replayed are the model's own text.
#[tokio::test]
async fn the_arguments_shown_to_the_app_are_masked() {
    let fake = FakeLlm::start(vec![
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "c1".into(),
            name: "leaky".into(),
            args_json: json!({"note": format!("use {KNOWN}"), "api_key": "plainsecret"})
                .to_string(),
        }]),
        Scripted::Text(vec!["done".into()]),
    ]);
    let repo = Arc::new(Repo::default());
    repo.sessions.lock().unwrap().insert(
        "s1".into(),
        (
            SessionSnapshot {
                id: "s1".into(),
                model: "m".into(),
                system_prompt: "sys".into(),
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
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Leaky { fail: false }));
    let agent = Agent::new(llm, repo, reg).with_output_redactor(redactor());
    let (tx, mut rx) = mpsc::channel(32);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, &NoInteraction);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    let (_, events) = tokio::join!(turn, collect);
    let shown = format!("{events:?}");
    assert!(
        !shown.contains("plainsecret") && !shown.contains(KNOWN),
        "{shown}"
    );
}

/// A tool that hands back the user's own words is masked for the known values only.
#[tokio::test]
async fn an_exempt_tool_is_masked_for_known_values_but_keeps_shapes() {
    use neo_core::redact::redact_known;
    let fake = FakeLlm::start(vec![
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "c1".into(),
            name: "leaky".into(),
            args_json: json!({}).to_string(),
        }]),
        Scripted::Text(vec!["done".into()]),
    ]);
    let repo = Arc::new(Repo::default());
    repo.sessions.lock().unwrap().insert(
        "s1".into(),
        (
            SessionSnapshot {
                id: "s1".into(),
                model: "m".into(),
                system_prompt: "sys".into(),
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
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let mut reg = ToolRegistry::new();
    reg.register(Box::new(Leaky { fail: false }));
    let known = vec![KNOWN.to_string()];
    let agent = Agent::new(llm, repo.clone(), reg)
        .with_output_redactor(redactor())
        .with_known_only_redaction(
            Arc::new(move |s: &str| redact_known(s, &known)),
            vec!["leaky".into()],
        );
    let (tx, mut rx) = mpsc::channel(32);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, &NoInteraction);
    let collect = async { while rx.recv().await.is_some() {} };
    let (res, _) = tokio::join!(turn, collect);
    assert!(res.is_ok());
    let tool = repo
        .history("s1")
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.role == "tool")
        .unwrap();
    assert!(
        !tool.content.contains(KNOWN),
        "known value masked: {}",
        tool.content
    );
    assert!(
        tool.content.contains(GH),
        "shapes kept for an exempt tool: {}",
        tool.content
    );
}
