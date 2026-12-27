use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::llm::{LlmClient, LlmConfig};
use neo_core::{
    Agent, AgentError, AgentEvent, HistoryMessage, NewHistoryMessage, NoInteraction, RepoError,
    SessionRepo, SessionSnapshot, ToolRegistry, TurnOutcome, TurnUsage, MAX_ASSISTANT_TEXT_BYTES,
};
use neo_testkit::{FakeLlm, Scripted};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeRepo {
    sessions: Mutex<HashMap<String, (SessionSnapshot, Vec<HistoryMessage>)>>,
    next_id: std::sync::atomic::AtomicI64,
    /// Row ids handed out for `assistant` appends, in order.
    assistant_ids: Mutex<Vec<i64>>,
}

impl FakeRepo {
    fn seed(&self, id: &str, model: &str, system: &str, history: Vec<HistoryMessage>) {
        self.sessions.lock().unwrap().insert(
            id.to_string(),
            (
                SessionSnapshot {
                    id: id.into(),
                    model: model.into(),
                    system_prompt: system.into(),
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
        let mut g = self.sessions.lock().unwrap();
        let s = g.get_mut(id).ok_or(RepoError::NotFound)?;
        let is_assistant = msg.role == "assistant";
        s.1.push(HistoryMessage {
            role: msg.role,
            content: msg.content,
            interrupted: msg.interrupted,
            display_kind: None,
            tool_calls_json: msg.tool_calls_json,
            tool_call_id: msg.tool_call_id,
        });
        drop(g);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        if is_assistant {
            self.assistant_ids.lock().unwrap().push(id);
        }
        Ok(id)
    }
}

fn hm(role: &str, content: &str) -> HistoryMessage {
    HistoryMessage {
        role: role.into(),
        content: content.into(),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: None,
    }
}

fn setup(fake: &FakeLlm, system: &str, history: Vec<HistoryMessage>) -> (Agent, Arc<FakeRepo>) {
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s1", "session-model", system, history);
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: None,
        model: "config-model".into(),
        request_timeout: Duration::from_secs(5),
    });
    let agent = Agent::new(llm, repo.clone(), ToolRegistry::new());
    (agent, repo)
}

/// Runs a full turn with a draining consumer; returns the result and all events.
async fn run(agent: &Agent) -> (Result<TurnOutcome, AgentError>, Vec<AgentEvent>) {
    let (tx, mut rx) = mpsc::channel(64);
    let turn = agent.run_turn("s1", "hello".into(), CancellationToken::new(), tx);
    let collect = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    tokio::join!(turn, collect)
}

fn text(parts: &[&str]) -> Scripted {
    Scripted::Text(parts.iter().map(|s| s.to_string()).collect())
}

#[tokio::test]
async fn turn_streams_events_and_persists_user_and_assistant_messages() {
    let fake = FakeLlm::start(vec![text(&["Hel", "lo"])]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent).await;
    assert_eq!(
        res.unwrap(),
        TurnOutcome::Completed {
            assistant_row_id: 2,
            row_ids: vec![1, 2],
            usage: Some(TurnUsage {
                prompt: 10,
                completion: 2,
                calls: 1,
                last_prompt: 10,
                cost_nusd: 0,
                cached: 0,
            }),
            cut: false,
        }
    );
    assert_eq!(
        events,
        vec![
            AgentEvent::MessageStart,
            AgentEvent::MessageDelta("Hel".into()),
            AgentEvent::MessageDelta("lo".into()),
            AgentEvent::MessageComplete {
                text: "Hello".into(),
                usage: Some((10, 2)),
                cut: false,
            },
        ]
    );
    let m = repo.messages("s1");
    assert_eq!(m.len(), 2);
    assert_eq!(
        (m[0].role.as_str(), m[0].content.as_str()),
        ("user", "hello")
    );
    assert_eq!(
        (m[1].role.as_str(), m[1].content.as_str(), m[1].interrupted),
        ("assistant", "Hello", false)
    );
}

#[tokio::test]
async fn system_prompt_is_taken_from_session_not_rebuilt() {
    let fake = FakeLlm::start(vec![text(&["ok"])]);
    let (agent, _repo) = setup(
        &fake,
        "STORED PROMPT",
        vec![hm("user", "earlier"), hm("assistant", "reply")],
    );
    let (res, _) = run(&agent).await;
    res.unwrap();
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["model"], "session-model");
    let msgs: Vec<(String, String)> = reqs[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap().to_string(),
                m["content"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        msgs,
        vec![
            s("system", "STORED PROMPT"),
            s("user", "earlier"),
            s("assistant", "reply"),
            s("user", "hello")
        ]
    );
}

#[tokio::test]
async fn empty_system_prompt_is_omitted() {
    let fake = FakeLlm::start(vec![text(&["ok"])]);
    let (agent, _repo) = setup(&fake, "", vec![]);
    run(&agent).await.0.unwrap();
    let reqs = fake.requests();
    assert_eq!(reqs[0]["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn cancel_stops_turn_and_marks_partial_message_interrupted() {
    let chunks: Vec<String> = (0..40).map(|i| format!("c{i} ")).collect();
    let fake = FakeLlm::start_with_delay(vec![Scripted::Text(chunks)], Duration::from_millis(40));
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel(64);
    let turn = agent.run_turn("s1", "hello".into(), cancel.clone(), tx);
    let consumer = async {
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            if matches!(e, AgentEvent::MessageDelta(_)) && v.len() >= 2 {
                cancel.cancel();
            }
            v.push(e);
        }
        v
    };
    let (res, events) = tokio::join!(turn, consumer);
    let stored_assistant_id = *repo.assistant_ids.lock().unwrap().last().unwrap();
    let res = res.unwrap();
    assert!(matches!(res, TurnOutcome::Interrupted { .. }));
    assert_eq!(
        res.assistant_row_id(),
        Some(stored_assistant_id),
        "the partial's row id is the stored assistant row id"
    );
    assert_eq!(res.row_ids(), [1, stored_assistant_id]);
    assert_eq!(events.last(), Some(&AgentEvent::Interrupted));
    let m = repo.messages("s1");
    assert_eq!(m.len(), 2);
    assert_eq!(m[1].role, "assistant");
    assert!(m[1].interrupted);
    assert!(m[1].content.starts_with("c0 "));
    assert!(m[1].content.len() < 40 * 3);
}

#[tokio::test]
async fn llm_error_emits_error_event_and_persists_no_partial_without_mark() {
    // No text streamed: nothing persisted for the assistant.
    let fake = FakeLlm::start(vec![Scripted::Status(500)]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent).await;
    assert!(matches!(res, Err(AgentError::Llm(_))));
    match events.last() {
        Some(AgentEvent::Error(msg)) => assert!(!msg.is_empty()),
        other => panic!("expected Error event, got {other:?}"),
    }
    let m = repo.messages("s1");
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].role, "user");

    // Partial text streamed then the connection is cut: persisted WITH the mark.
    let fake = FakeLlm::start(vec![Scripted::Cut {
        after_chunks: 2,
        chunks: vec!["par".into(), "tial".into(), "never".into()],
    }]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent).await;
    assert!(matches!(res, Err(AgentError::Llm(_))));
    assert!(matches!(events.last(), Some(AgentEvent::Error(_))));
    let m = repo.messages("s1");
    assert_eq!(m.len(), 2);
    assert_eq!(m[1].role, "assistant");
    assert_eq!(m[1].content, "partial");
    assert!(m[1].interrupted);
}

/// Polls `cond` every 10 ms until it holds; panics after 5 s naming `what`.
async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn slow_consumer_backpressure_does_not_grow_memory() {
    let chunks: Vec<String> = (0..50).map(|i| format!("d{i};")).collect();
    let fake = FakeLlm::start(vec![Scripted::Text(chunks)]);
    let (agent, _repo) = setup(&fake, "sys", vec![]);
    let (tx, mut rx) = mpsc::channel(8);
    let finished = Arc::new(AtomicBool::new(false));
    let flag = finished.clone();
    let turn = async {
        let r = agent
            .run_turn("s1", "hello".into(), CancellationToken::new(), tx)
            .await;
        flag.store(true, Ordering::SeqCst);
        r
    };
    let consumer = async {
        // Do not read: the producer must stop at the channel capacity.
        wait_until("the channel to fill up", || rx.len() == 8).await;
        // Give a producer that ignores backpressure the time to show itself.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(rx.len(), 8, "producer must fill the channel and wait");
        assert!(
            !finished.load(Ordering::SeqCst),
            "turn must not run ahead of the consumer"
        );
        let mut v = Vec::new();
        while let Some(e) = rx.recv().await {
            v.push(e);
        }
        v
    };
    let (res, events) = tokio::join!(turn, consumer);
    assert!(matches!(res.unwrap(), TurnOutcome::Completed { .. }));
    assert_eq!(events.len(), 1 + 50 + 1);
    assert_eq!(events[1], AgentEvent::MessageDelta("d0;".into()));
    assert_eq!(fake.requests().len(), 1);
}

#[tokio::test]
async fn cancel_while_consumer_is_stalled_still_stops_the_turn() {
    let chunks: Vec<String> = (0..50).map(|i| format!("d{i};")).collect();
    let fake = FakeLlm::start(vec![Scripted::Text(chunks)]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (tx, mut rx) = mpsc::channel(2);
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    let canceller = async move {
        // Observe the first delta, then stop reading: the 2-slot channel
        // fills up and the producer stalls. Only then is the turn cancelled.
        loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                Ok(Some(AgentEvent::MessageDelta(_))) => break,
                Ok(Some(_)) => {}
                other => panic!("no delta before the turn ended: {other:?}"),
            }
        }
        wait_until("the producer to stall on a full channel", || rx.len() == 2).await;
        c2.cancel();
        // Keep the receiver alive: a dropped one would end the turn by itself.
        rx
    };
    let (res, rx) = tokio::join!(agent.run_turn("s1", "hello".into(), cancel, tx), canceller);
    assert!(matches!(res.unwrap(), TurnOutcome::Interrupted { .. }));
    drop(rx);
    let m = repo.messages("s1");
    assert_eq!(m.len(), 2);
    assert!(m[1].interrupted);
}

#[tokio::test]
async fn user_message_is_persisted_before_llm_call() {
    let fake = FakeLlm::start(vec![Scripted::Status(500)]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, _) = run(&agent).await;
    assert!(res.is_err());
    let m = repo.messages("s1");
    assert_eq!(m.len(), 1);
    assert_eq!(
        (m[0].role.as_str(), m[0].content.as_str()),
        ("user", "hello")
    );
}

#[tokio::test]
async fn empty_reply_is_an_error_event() {
    let fake = FakeLlm::start(vec![Scripted::Empty]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent).await;
    assert!(matches!(res, Err(AgentError::EmptyReply)));
    assert_eq!(
        events.last(),
        Some(&AgentEvent::Error("empty reply from the model".into()))
    );
    assert_eq!(repo.messages("s1").len(), 1);
}

#[tokio::test]
async fn reasoning_deltas_are_forwarded_but_not_persisted_in_content() {
    // FakeLlm has no reasoning scripting; use a raw one-shot SSE server.
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 65536];
        let _ = sock.read(&mut buf).await;
        let body = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"think\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"answer\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(head.as_bytes()).await.unwrap();
        sock.write_all(body.as_bytes()).await.unwrap();
        sock.shutdown().await.unwrap();
    });
    let repo = Arc::new(FakeRepo::default());
    repo.seed("s1", "m", "sys", vec![]);
    let llm = LlmClient::new(LlmConfig {
        base_url: format!("http://127.0.0.1:{port}/v1"),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let agent = Agent::new(llm, repo.clone(), ToolRegistry::new());
    let (res, events) = run(&agent).await;
    assert!(matches!(res.unwrap(), TurnOutcome::Completed { .. }));
    assert!(events.contains(&AgentEvent::ReasoningDelta("think".into())));
    assert!(events.contains(&AgentEvent::MessageDelta("answer".into())));
    let m = repo.messages("s1");
    assert_eq!(m[1].content, "answer");
}

#[tokio::test]
async fn closed_event_channel_ends_the_turn() {
    let chunks: Vec<String> = (0..20).map(|i| format!("c{i} ")).collect();
    let fake = FakeLlm::start_with_delay(vec![Scripted::Text(chunks)], Duration::from_millis(30));
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (tx, mut rx) = mpsc::channel(8);
    let turn = agent.run_turn("s1", "hello".into(), CancellationToken::new(), tx);
    let consumer = async {
        loop {
            if let Some(AgentEvent::MessageDelta(_)) = rx.recv().await {
                break;
            }
        }
        drop(rx);
    };
    let (res, ()) = tokio::join!(turn, consumer);
    assert!(matches!(res.unwrap(), TurnOutcome::Interrupted { .. }));
    let m = repo.messages("s1");
    assert_eq!(m.len(), 2);
    assert!(m[1].interrupted);
    assert!(m[1].content.starts_with("c0 "));
}

#[tokio::test]
async fn oversized_reply_is_cut_and_marked_interrupted() {
    let big = "a".repeat(400_000);
    let fake = FakeLlm::start(vec![Scripted::Text(vec![big.clone(), big.clone(), big])]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent).await;
    assert!(matches!(res, Err(AgentError::ReplyTooLarge)));
    assert_eq!(
        events.last(),
        Some(&AgentEvent::Error("reply too large".into()))
    );
    let m = repo.messages("s1");
    assert_eq!(m.len(), 2);
    assert!(m[1].interrupted);
    assert_eq!(m[1].content.len(), 800_000);
    assert!(m[1].content.len() <= MAX_ASSISTANT_TEXT_BYTES);
}

#[tokio::test]
async fn run_turn_persisted_does_not_duplicate_the_user_message() {
    let fake = FakeLlm::start(vec![text(&["ok"])]);
    // The prompt is already the last stored message.
    let (agent, repo) = setup(&fake, "sys", vec![hm("user", "already stored")]);
    let (tx, mut rx) = mpsc::channel(64);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, &NoInteraction);
    let drain = async { while rx.recv().await.is_some() {} };
    let (res, ()) = tokio::join!(turn, drain);
    let res = res.unwrap();
    assert!(matches!(res, TurnOutcome::Completed { .. }));
    assert_eq!(res.assistant_row_id(), Some(1));
    assert_eq!(res.row_ids(), [1], "the prompt row is the caller's");
    let m = repo.messages("s1");
    assert_eq!(m.len(), 2, "user not appended again: {m:?}");
    assert_eq!(
        (m[0].role.as_str(), m[0].content.as_str()),
        ("user", "already stored")
    );
    assert_eq!(m[1].role, "assistant");
    // The request is the system prompt plus the stored history (user once).
    let reqs = fake.requests();
    let msgs = reqs[0]["messages"].as_array().unwrap();
    let roles: Vec<_> = msgs.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user"]);
    assert_eq!(msgs[1]["content"], "already stored");
}

#[tokio::test]
async fn run_turn_persisted_requires_a_user_message_last() {
    let fake = FakeLlm::start(vec![text(&["never"])]);
    for history in [vec![], vec![hm("user", "q"), hm("assistant", "a")]] {
        let (agent, repo) = setup(&fake, "sys", history.clone());
        let (tx, _rx) = mpsc::channel(8);
        let res = agent
            .run_turn_persisted("s1", CancellationToken::new(), tx, &NoInteraction)
            .await;
        assert_eq!(res, Err(AgentError::MissingUserMessage));
        assert_eq!(repo.messages("s1"), history, "nothing written");
    }
    assert!(fake.requests().is_empty(), "the model was not called");
}

fn request_pairs(fake: &FakeLlm) -> Vec<(String, String)> {
    fake.requests()[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["role"].as_str().unwrap().to_string(),
                m["content"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[tokio::test]
async fn consecutive_user_messages_are_merged_in_the_request_only() {
    let fake = FakeLlm::start(vec![text(&["ok"])]);
    let mut hidden = hm("user", "second");
    hidden.display_kind = Some("hidden".into());
    let (agent, repo) = setup(&fake, "sys", vec![hm("user", "first"), hidden]);
    let (tx, mut rx) = mpsc::channel(64);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, &NoInteraction);
    let drain = async { while rx.recv().await.is_some() {} };
    let (res, ()) = tokio::join!(turn, drain);
    res.unwrap();
    assert_eq!(
        request_pairs(&fake),
        [
            ("system".to_string(), "sys".to_string()),
            ("user".to_string(), "first\n\nsecond".to_string())
        ]
    );
    let m = repo.messages("s1");
    assert_eq!(m.len(), 3, "storage untouched, assistant appended: {m:?}");
    assert_eq!(
        (m[0].content.as_str(), m[1].content.as_str()),
        ("first", "second")
    );
    assert_eq!(m[1].display_kind.as_deref(), Some("hidden"));
}

#[tokio::test]
async fn interrupted_assistant_between_users_is_not_merged_across() {
    let fake = FakeLlm::start(vec![text(&["ok"])]);
    let mut partial = hm("assistant", "par");
    partial.interrupted = true;
    let (agent, _repo) = setup(
        &fake,
        "sys",
        vec![hm("user", "q1"), partial, hm("user", "q2")],
    );
    let (tx, mut rx) = mpsc::channel(64);
    let turn = agent.run_turn_persisted("s1", CancellationToken::new(), tx, &NoInteraction);
    let drain = async { while rx.recv().await.is_some() {} };
    let (res, ()) = tokio::join!(turn, drain);
    res.unwrap();
    let roles: Vec<_> = request_pairs(&fake).into_iter().map(|p| p.1).collect();
    assert_eq!(roles, ["sys", "q1", "par", "q2"]);
}

#[tokio::test]
async fn a_rate_limited_call_waits_then_goes_through_when_retry_is_on() {
    // First call: HTTP 429 (no Retry-After: wait 5 s); second call answers.
    let fake = FakeLlm::start(vec![Scripted::Status(429), text(&["ok"])]);
    let (agent, _repo) = setup(&fake, "sys", vec![]);
    let agent = agent.with_rate_limit_retry(true);
    let (res, events) = run(&agent).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    assert!(events.contains(&AgentEvent::RateLimited {
        retry_in_s: 5,
        attempt: 1,
        max: 2,
        reason: "rate_limit".into()
    }));
}

#[tokio::test]
async fn a_rate_limited_call_fails_at_once_when_retry_is_off() {
    let fake = FakeLlm::start(vec![Scripted::Status(429), text(&["ok"])]);
    let (agent, _repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent).await;
    assert!(res.is_err());
    assert!(events.contains(&AgentEvent::Error(
        "the provider is rate limiting requests (HTTP 429)".into()
    )));
}

/// The tries said to the host, as (cause, attempt).
fn tries(events: &[AgentEvent]) -> Vec<(String, u32)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::RateLimited {
                reason, attempt, ..
            } => Some((reason.clone(), *attempt)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_failure_that_passes_is_tried_again_and_the_answer_is_whole() {
    let fake = FakeLlm::start(vec![
        Scripted::Status(503),
        // Accepted, then cut before the first word.
        Scripted::Cut {
            after_chunks: 0,
            chunks: vec!["lost".into()],
        },
        text(&["ok"]),
    ]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent.with_rate_limit_retry(true)).await;
    assert!(matches!(res, Ok(TurnOutcome::Completed { .. })), "{res:?}");
    let answers: Vec<String> = repo.messages("s1").into_iter().map(|m| m.content).collect();
    assert_eq!(answers.last().map(String::as_str), Some("ok"));
    let tries = tries(&events);
    assert_eq!(tries.len(), 2, "{tries:?}");
    assert_eq!(tries[0], ("server_error".to_string(), 1));
    // Which of the two depends on when the connection closes.
    assert!(["network", "stream_truncated"].contains(&tries[1].0.as_str()));
    assert_eq!(fake.requests().len(), 3);
}

#[tokio::test]
async fn the_tries_are_bounded_and_a_refusal_is_final() {
    let fake = FakeLlm::start(vec![Scripted::Status(500); 6]);
    let (agent, _repo) = setup(&fake, "sys", vec![]);
    let agent = agent.with_rate_limit_retry(true).with_transient_retries(1);
    let (res, events) = run(&agent).await;
    assert!(res.is_err());
    assert_eq!(tries(&events).len(), 1);
    assert_eq!(fake.requests().len(), 2);

    for code in [400, 401, 404] {
        let fake = FakeLlm::start(vec![Scripted::Status(code), text(&["never"])]);
        let (agent, _repo) = setup(&fake, "sys", vec![]);
        let (res, events) = run(&agent.with_rate_limit_retry(true)).await;
        assert!(res.is_err() && tries(&events).is_empty(), "HTTP {code}");
        assert_eq!(fake.requests().len(), 1, "HTTP {code}");
    }
}

#[tokio::test]
async fn an_answer_that_had_started_is_never_asked_again() {
    let fake = FakeLlm::start(vec![
        Scripted::Cut {
            after_chunks: 1,
            chunks: vec!["half an".into(), " answer".into()],
        },
        text(&["whole"]),
    ]);
    let (agent, repo) = setup(&fake, "sys", vec![]);
    let (res, events) = run(&agent.with_rate_limit_retry(true)).await;
    assert!(res.is_err());
    assert!(tries(&events).is_empty());
    assert_eq!(fake.requests().len(), 1);
    // What had come is kept.
    let kept = repo.messages("s1");
    assert!(kept.iter().any(|m| m.content == "half an"), "{kept:?}");
}

#[tokio::test]
async fn a_stop_during_the_wait_ends_the_turn_at_once() {
    let fake = FakeLlm::start(vec![Scripted::Status(429), text(&["never"])]);
    let (agent, _repo) = setup(&fake, "sys", vec![hm("user", "hi")]);
    let agent = agent.with_rate_limit_retry(true);
    let (tx, mut rx) = mpsc::channel(64);
    let cancel = CancellationToken::new();
    let started = std::time::Instant::now();
    let turn = agent.run_turn_persisted("s1", cancel.clone(), tx, &NoInteraction);
    let watch = async {
        while let Some(e) = rx.recv().await {
            if matches!(e, AgentEvent::RateLimited { .. }) {
                cancel.cancel();
            }
        }
    };
    let (res, ()) = tokio::join!(turn, watch);
    assert!(
        matches!(res, Ok(TurnOutcome::Interrupted { .. })),
        "{res:?}"
    );
    // The wait was 5 s.
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    assert_eq!(fake.requests().len(), 1);
}
