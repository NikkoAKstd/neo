//! A reply the provider cut at its output limit (`finish_reason: "length"`): asked for the rest, marked
//! when it stays incomplete, and never acted upon as if it were whole.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{ChatMessage, LlmClient, LlmConfig, LlmError};
use neo_core::{
    Agent, AgentError, AgentEvent, ApprovalSpec, HistoryMessage, NewHistoryMessage, NoInteraction,
    RepoError, SessionRepo, SessionSnapshot, Tool, ToolCtx, ToolOutput, ToolRegistry, TurnOutcome,
    DISPLAY_CUT,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Repo(Mutex<Vec<HistoryMessage>>);

impl Repo {
    fn rows(&self) -> Vec<HistoryMessage> {
        self.0.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl SessionRepo for Repo {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        Ok(SessionSnapshot {
            id: id.into(),
            model: "m".into(),
            system_prompt: "sys".into(),
            ..Default::default()
        })
    }
    async fn history(&self, _: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        Ok(self.rows())
    }
    async fn append(&self, _: &str, m: NewHistoryMessage) -> Result<i64, RepoError> {
        let mut g = self.0.lock().unwrap();
        g.push(HistoryMessage {
            role: m.role,
            content: m.content,
            interrupted: m.interrupted,
            display_kind: m.display_kind,
            tool_calls_json: m.tool_calls_json,
            tool_call_id: m.tool_call_id,
        });
        Ok(g.len() as i64)
    }
}

/// Counts its calls; no argument is required, so an empty call would run.
struct Note(Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for Note {
    fn name(&self) -> &str {
        "note"
    }
    fn schema(&self) -> Value {
        json!({"name": "note", "description": "d", "parameters": {"type": "object", "properties": {}}})
    }
    fn approval(&self, _: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, _: ToolCtx, _: Value) -> Result<ToolOutput, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            content: "noted".into(),
            truncated: false,
        })
    }
}

struct Bench {
    fake: FakeLlm,
    agent: Agent,
    repo: Arc<Repo>,
    ran: Arc<AtomicUsize>,
}

fn bench(script: Vec<Scripted>) -> Bench {
    let fake = FakeLlm::start(script);
    let repo = Arc::new(Repo::default());
    repo.0.lock().unwrap().push(HistoryMessage {
        role: "user".into(),
        content: "go".into(),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: None,
    });
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let ran = Arc::new(AtomicUsize::new(0));
    let mut tools = ToolRegistry::new();
    tools.register(Box::new(Note(ran.clone())));
    let agent = Agent::new(llm, repo.clone(), tools);
    Bench {
        fake,
        agent,
        repo,
        ran,
    }
}

impl Bench {
    /// Runs the turn; `stop_at`: cancels it once the text streamed so far ends with it.
    async fn run(
        &self,
        stop_at: Option<&str>,
    ) -> (Result<TurnOutcome, AgentError>, Vec<AgentEvent>) {
        let (tx, mut rx) = mpsc::channel(8);
        let cancel = CancellationToken::new();
        let turn = self
            .agent
            .run_turn_persisted("s1", cancel.clone(), tx, &NoInteraction);
        let collect = async {
            let (mut all, mut said) = (Vec::new(), String::new());
            while let Some(e) = rx.recv().await {
                if let AgentEvent::MessageDelta(d) = &e {
                    said.push_str(d);
                    if stop_at.is_some_and(|s| said.ends_with(s)) {
                        cancel.cancel();
                    }
                }
                all.push(e);
            }
            all
        };
        tokio::join!(turn, collect)
    }
}

fn cut(text: &str) -> Scripted {
    Scripted::OutputLimit {
        text: text.into(),
        calls: vec![],
    }
}

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.into()])
}

fn call(id: &str, args: &str) -> ScriptedToolCall {
    ScriptedToolCall {
        id: id.into(),
        name: "note".into(),
        args_json: args.into(),
    }
}

fn completed(r: &Result<TurnOutcome, AgentError>) -> bool {
    match r {
        Ok(TurnOutcome::Completed { cut, .. }) => *cut,
        other => panic!("not completed: {other:?}"),
    }
}

#[tokio::test]
async fn a_cut_reply_is_continued_and_kept_as_one_message() {
    let b = bench(vec![cut("The answer is for"), text("ty-two.")]);
    let (res, events) = b.run(None).await;
    assert!(!completed(&res));
    // Three calls would mean a continuation nobody needed.
    let asked = b.fake.requests();
    assert_eq!(asked.len(), 2);
    let m = asked[1]["messages"].as_array().unwrap();
    assert_eq!(m[m.len() - 2]["role"], "assistant");
    assert_eq!(m[m.len() - 2]["content"], "The answer is for");
    assert!(m[m.len() - 1]["content"]
        .as_str()
        .unwrap()
        .contains("cut off"));
    // The request to go on is not part of the conversation.
    let rows = b.repo.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].content, "The answer is forty-two.");
    assert_eq!(rows[1].display_kind, None);
    assert!(events.iter().any(|e| matches!(e,
        AgentEvent::MessageComplete { text, cut: false, usage: Some((20, 2)) }
            if text == "The answer is forty-two.")));
}

#[tokio::test]
async fn a_reply_still_cut_after_two_continuations_is_marked_incomplete() {
    let b = bench(vec![cut("a"), cut("b"), cut("c"), text("never asked")]);
    let (res, events) = b.run(None).await;
    assert!(completed(&res));
    assert_eq!(b.fake.requests().len(), 3);
    let last = b.repo.rows().pop().unwrap();
    assert_eq!(last.content, "abc");
    assert_eq!(last.display_kind.as_deref(), Some(DISPLAY_CUT));
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::MessageComplete { cut: true, .. })));
}

#[tokio::test]
async fn a_cut_call_never_runs_and_the_model_is_told_why() {
    // Unfinished JSON; no argument received at all (`{}` would run); a call that looks whole.
    for args in ["{\"text\": \"half a fi", "", "{}"] {
        let b = bench(vec![
            Scripted::OutputLimit {
                text: "Writing.".into(),
                calls: vec![call("c1", "{}"), call("c2", args)],
            },
            text("done"),
        ]);
        let (res, _) = b.run(None).await;
        assert!(!completed(&res));
        // The first one was complete: it ran.
        assert_eq!(b.ran.load(Ordering::SeqCst), 1, "args {args:?}");
        let rows = b.repo.rows();
        assert_eq!(rows[2].content, "noted");
        assert!(rows[3].content.contains("cut off"), "{}", rows[3].content);
        assert!(rows[3].content.contains("smaller steps"));
        // The calls sent back are valid JSON.
        let calls: Value =
            serde_json::from_str(rows[1].tool_calls_json.as_deref().unwrap()).unwrap();
        assert_eq!(calls[1]["function"]["arguments"], "{}");
    }
}

#[tokio::test]
async fn a_call_written_after_a_continuation_keeps_the_text_before_it() {
    let b = bench(vec![
        cut("Let me "),
        Scripted::ToolCalls(vec![call("c1", "{}")]),
        text("done"),
    ]);
    let (res, _) = b.run(None).await;
    assert!(!completed(&res));
    assert_eq!(b.ran.load(Ordering::SeqCst), 1);
    let rows = b.repo.rows();
    assert_eq!(rows[1].content, "Let me ");
    assert_eq!(rows.last().unwrap().content, "done");
}

#[tokio::test]
async fn a_model_that_only_thought_is_not_called_an_empty_reply() {
    let b = bench(vec![cut(""), text("never asked")]);
    let (res, events) = b.run(None).await;
    assert!(matches!(res, Err(AgentError::OutputLimit)), "{res:?}");
    // Asking again would spend as much for nothing.
    assert_eq!(b.fake.requests().len(), 1);
    assert!(events.iter().any(
        |e| matches!(e, AgentEvent::Error(m) if m.contains("output limit") && m.contains("max_output_tokens"))
    ));
}

#[tokio::test]
async fn stopping_or_failing_during_a_continuation_keeps_what_was_written() {
    let b = bench(vec![cut("first "), Scripted::Hang("second".into())]);
    let (res, _) = b.run(Some("second")).await;
    assert!(matches!(res, Ok(TurnOutcome::Interrupted { .. })));
    let last = b.repo.rows().pop().unwrap();
    assert_eq!(last.content, "first second");
    assert!(last.interrupted);

    let b = bench(vec![cut("first "), Scripted::Status(400)]);
    let (res, _) = b.run(None).await;
    assert!(matches!(res, Err(AgentError::Llm(_))));
    let last = b.repo.rows().pop().unwrap();
    assert_eq!((last.content.as_str(), last.interrupted), ("first ", true));
}

#[tokio::test]
async fn a_side_call_is_continued_and_never_returned_by_half() {
    let ask = || {
        vec![ChatMessage {
            role: "user".into(),
            content: "summarize".into(),
            tool_calls: None,
            tool_call_id: None,
        }]
    };
    let b = bench(vec![cut("{\"a\":"), text("1}")]);
    let (out, used) = b.agent.complete_text_counted("m", ask()).await.unwrap();
    assert_eq!(out, "{\"a\":1}");
    assert_eq!(used.calls, 2);

    let b = bench(vec![cut("a"), cut("b"), cut("c"), text("never asked")]);
    let r = b.agent.complete_text("m", ask()).await;
    assert_eq!(r, Err(LlmError::OutputLimit));
    assert_eq!(b.fake.requests().len(), 3);
    assert!(!LlmError::OutputLimit.is_retryable());
}

#[tokio::test]
async fn an_answer_compared_side_by_side_says_it_is_incomplete() {
    let b = bench(vec![cut("half")]);
    let (tx, mut rx) = mpsc::channel(8);
    let r = b
        .agent
        .stream_text("s", "m", vec![], None, tx)
        .await
        .unwrap();
    assert_eq!(rx.recv().await.as_deref(), Some("half"));
    assert!(r.cut);
}
