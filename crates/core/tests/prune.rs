//! Old tool results leave what the model reads in big batches (`compression.prune_tool_results`): the
//! provider's cache is broken once per batch, never at every call, and nothing the model has not read
//! yet is touched.

use std::sync::{Arc, Mutex};

use futures::stream::{self, BoxStream};
use neo_core::context::{is_pruned, CompressionSettings};
use neo_core::llm::{ChatMessage, ChatRequest, LlmChunk, LlmError, LlmProvider};
use neo_core::{
    Agent, AgentEvent, ApprovalSpec, CompactionNote, ContextConfig, ContextResolver,
    HistoryMessage, NewHistoryMessage, RepoError, SessionRepo, SessionSnapshot, Tool, ToolCtx,
    ToolOutput, ToolRegistry,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// About 6,000 tokens.
const RESULT_CHARS: usize = 24_000;

#[derive(Default)]
struct Repo(Mutex<Vec<HistoryMessage>>);

#[async_trait::async_trait]
impl SessionRepo for Repo {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        Ok(SessionSnapshot {
            id: id.into(),
            model: "anthropic/claude-opus-5.6".into(),
            system_prompt: "sys".into(),
            ..Default::default()
        })
    }
    async fn history(&self, _: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        Ok(self.0.lock().unwrap().clone())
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
    async fn prune_results(&self, _: &str, rows: &[usize]) -> Result<usize, RepoError> {
        let mut g = self.0.lock().unwrap();
        for &i in rows {
            assert_eq!(g[i].role, "tool");
            g[i].content = neo_core::context::pruned_text(&g[i].content);
        }
        Ok(rows.len())
    }
}

struct Big(&'static str);

#[async_trait::async_trait]
impl Tool for Big {
    fn name(&self) -> &str {
        self.0
    }
    fn schema(&self) -> Value {
        json!({"name": self.0, "description": "d", "parameters": {"type": "object", "properties": {}}})
    }
    fn approval(&self, _: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, ctx: ToolCtx, _: Value) -> Result<ToolOutput, String> {
        Ok(ToolOutput {
            content: format!("{} {}", ctx.call_id, "x".repeat(RESULT_CHARS)),
            truncated: false,
        })
    }
}

/// Calls `tool` for `rounds` rounds, each with a signed reasoning, then answers.
struct Llm {
    tool: &'static str,
    rounds: usize,
    seen: Arc<Mutex<Vec<ChatRequest>>>,
}

#[async_trait::async_trait]
impl LlmProvider for Llm {
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        let n = {
            let mut s = self.seen.lock().unwrap();
            s.push(req);
            s.len()
        };
        let chunks = if n > self.rounds {
            vec![Ok(LlmChunk::ContentDelta("done".into()))]
        } else {
            vec![
                Ok(LlmChunk::ReasoningDetail(
                    json!({"type": "reasoning.text", "text": "t", "signature": format!("s{n}")}),
                )),
                Ok(LlmChunk::ToolCallDelta {
                    index: 0,
                    id: Some(format!("c{n}")),
                    name: Some(self.tool.into()),
                    args_fragment: "{}".into(),
                    too_large: false,
                }),
            ]
        };
        Ok(Box::pin(stream::iter(chunks)))
    }
}

struct Fixed(ContextConfig);

#[async_trait::async_trait]
impl ContextResolver for Fixed {
    async fn resolve(&self, _: &SessionSnapshot) -> Option<ContextConfig> {
        Some(self.0.clone())
    }
}

/// The requests of one long turn, the rows left, and how many batches were removed.
async fn long_turn(
    tool: &'static str,
    rounds: usize,
    window: u64,
    on: bool,
) -> (Vec<ChatRequest>, usize) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let batches = Arc::new(Mutex::new(0usize));
    let count = batches.clone();
    let mut tools = ToolRegistry::new();
    tools.register(Box::new(Big(tool)));
    let agent = Agent::new(
        Llm {
            tool,
            rounds,
            seen: seen.clone(),
        },
        Arc::new(Repo::default()),
        tools,
    )
    .with_max_tool_rounds(rounds + 1)
    .with_context(Arc::new(Fixed(ContextConfig {
        settings: CompressionSettings {
            prune_tool_results: on,
            ..Default::default()
        },
        window,
        max_output: None,
        summary_model: "aux".into(),
    })))
    .with_compaction_observer(Arc::new(move |n| {
        if let CompactionNote::Pruned {
            before_tokens,
            after_tokens,
            ..
        } = n
        {
            assert!(after_tokens * 10 < before_tokens * 6, "{n:?}");
            *count.lock().unwrap() += 1;
        }
    }));
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(64);
    let turn = agent.run_turn("s", "go".into(), CancellationToken::new(), tx);
    let drain = async { while rx.recv().await.is_some() {} };
    let (r, ()) = tokio::join!(turn, drain);
    r.unwrap();
    let reqs = seen.lock().unwrap().clone();
    let n = *batches.lock().unwrap();
    (reqs, n)
}

fn same(a: &ChatMessage, b: &ChatMessage) -> bool {
    a.role == b.role
        && a.content == b.content
        && a.tool_calls == b.tool_calls
        && a.tool_call_id == b.tool_call_id
}

/// The requests that do not start with the whole of the one before them.
fn breaks(reqs: &[ChatRequest]) -> Vec<usize> {
    (1..reqs.len())
        .filter(|&i| {
            let (a, b) = (&reqs[i - 1].messages, &reqs[i].messages);
            !(a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| same(x, y)))
        })
        .collect()
}

fn size(r: &ChatRequest) -> usize {
    r.messages.iter().map(|m| m.content.len()).sum()
}

#[tokio::test]
async fn old_results_go_in_big_batches_and_the_cache_breaks_once_for_each() {
    let (reqs, batches) = long_turn("read_file", 24, 1_000_000, true).await;
    let broken = breaks(&reqs);
    assert_eq!(broken.len(), batches);
    assert!((2..=5).contains(&batches), "{batches} batches: {broken:?}");
    for r in &reqs {
        // The last results are whole: the model has not read the newest one yet.
        let results: Vec<_> = r.messages.iter().filter(|m| m.role == "tool").collect();
        for m in results.iter().rev().take(2) {
            assert!(!is_pruned(&m.content));
        }
        assert_eq!(r.messages[0].content, "sys");
        assert_eq!(r.messages[1].content, "go");
    }
    assert_eq!(reqs.len(), 25);
    let last = reqs.last().unwrap();
    assert!(last.messages.iter().any(|m| is_pruned(&m.content)));
    let (all, none) = long_turn("read_file", 24, 1_000_000, false).await;
    assert_eq!(none, 0);
    assert!(breaks(&all).is_empty());
    assert!(size(last) * 2 < size(all.last().unwrap()));
}

/// A recent Claude refuses a signed reasoning once a message before it changed.
#[tokio::test]
async fn a_reasoning_signed_for_the_longer_conversation_is_not_sent_again() {
    let (reqs, _) = long_turn("read_file", 24, 1_000_000, true).await;
    let broken = breaks(&reqs);
    for (i, r) in reqs.iter().enumerate() {
        // Request `i` follows the replies to requests 0..i; those since the last batch are kept.
        let since = broken.iter().rev().find(|&&b| b <= i).copied().unwrap_or(0);
        let expected: Vec<String> = (since + 1..=i).map(|n| format!("c{n}")).collect();
        let mut kept: Vec<String> = r.reasoning.keys().cloned().collect();
        kept.sort_by_key(|k| k[1..].parse::<usize>().unwrap());
        assert_eq!(kept, expected, "request {i}, batches at {broken:?}");
    }
}

/// Always reads the same thing.
struct Still;

#[async_trait::async_trait]
impl Tool for Still {
    fn name(&self) -> &str {
        "read_file"
    }
    fn schema(&self) -> Value {
        json!({"name": "read_file", "description": "d", "parameters": {"type": "object", "properties": {}}})
    }
    fn approval(&self, _: &Value) -> Option<ApprovalSpec> {
        None
    }
    async fn call(&self, _: ToolCtx, _: Value) -> Result<ToolOutput, String> {
        Ok(ToolOutput {
            content: "x".repeat(RESULT_CHARS),
            truncated: false,
        })
    }
}

#[tokio::test]
async fn the_second_same_reading_is_a_line_and_the_third_is_whole() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut tools = ToolRegistry::new();
    tools.register(Box::new(Still));
    let llm = Llm {
        tool: "read_file",
        rounds: 3,
        seen: seen.clone(),
    };
    let agent = Agent::new(llm, Arc::new(Repo::default()), tools);
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(64);
    let turn = agent.run_turn("s", "go".into(), CancellationToken::new(), tx);
    let drain = async {
        let mut whole = 0;
        while let Some(e) = rx.recv().await {
            if let AgentEvent::ToolComplete { result, .. } = e {
                whole += usize::from(result.len() == RESULT_CHARS);
            }
        }
        whole
    };
    let (r, whole) = tokio::join!(turn, drain);
    r.unwrap();
    // The person sees what the tool gave, each time.
    assert_eq!(whole, 3);
    let last = seen.lock().unwrap().last().unwrap().clone();
    let results: Vec<&str> = last
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(results[0].len(), RESULT_CHARS);
    assert_eq!(results[1], neo_core::context::ALREADY_SHOWN);
    assert!(results[2].len() > RESULT_CHARS);
}

#[tokio::test]
async fn a_small_window_leaves_it_to_the_summary() {
    let (reqs, batches) = long_turn("read_file", 12, 200_000, true).await;
    assert_eq!(batches, 0);
    assert!(breaks(&reqs).is_empty());
}

/// What a person answered, a skill, a sub-agent's report: nobody can ask for it again.
#[tokio::test]
async fn a_result_that_cannot_be_asked_again_stays() {
    let (reqs, batches) = long_turn("skill_view", 24, 1_000_000, true).await;
    assert_eq!(batches, 0);
    assert!(breaks(&reqs).is_empty());
}
