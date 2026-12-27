use std::time::Duration;

use futures::StreamExt;
use neo_core::llm::{
    ChatMessage, ChatRequest, ErrorClass, LlmChunk, LlmClient, LlmConfig, LlmError, SseEvent,
    SseParser,
};
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use proptest::prelude::*;

fn client_for(fake: &FakeLlm, key: Option<&str>, timeout: Duration) -> LlmClient {
    LlmClient::new(LlmConfig {
        base_url: format!("{}/v1", fake.base_url),
        api_key: key.map(str::to_string),
        model: "test-model".into(),
        request_timeout: timeout,
    })
}

fn req() -> ChatRequest {
    ChatRequest {
        reasoning_effort: None,
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
            tool_calls: None,
            tool_call_id: None,
        }],
        model: "test-model".into(),
        tools: None,
        ..Default::default()
    }
}

async fn collect(client: &LlmClient) -> Vec<Result<LlmChunk, LlmError>> {
    let s = client.stream(req()).await.expect("stream opens");
    s.collect().await
}

async fn open_err(client: &LlmClient) -> LlmError {
    match client.stream(req()).await {
        Ok(_) => panic!("expected an error"),
        Err(e) => e,
    }
}

#[tokio::test]
async fn streams_deltas_in_order_then_finish() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["Hel".into(), "lo".into()])]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let got: Vec<LlmChunk> = collect(&c).await.into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(
        got,
        vec![
            LlmChunk::ContentDelta("Hel".into()),
            LlmChunk::ContentDelta("lo".into()),
            LlmChunk::Finish("stop".into()),
            LlmChunk::Usage {
                prompt: 10,
                completion: 2,
                cost_nusd: 0,
                cached: 0
            },
        ]
    );
}

#[tokio::test]
async fn http_429_is_rate_limited() {
    let fake = FakeLlm::start(vec![Scripted::Status(429)]);
    let e = open_err(&client_for(&fake, None, Duration::from_secs(5))).await;
    assert_eq!(
        e,
        LlmError::Status {
            code: 429,
            class: ErrorClass::RateLimited,
            detail: Default::default(),
        }
    );
}

#[tokio::test]
async fn http_500_is_server() {
    let fake = FakeLlm::start(vec![Scripted::Status(500)]);
    let e = open_err(&client_for(&fake, None, Duration::from_secs(5))).await;
    assert_eq!(
        e,
        LlmError::Status {
            code: 500,
            class: ErrorClass::Server,
            detail: Default::default(),
        }
    );
}

#[tokio::test]
async fn auth_and_other_statuses_are_classified() {
    let fake = FakeLlm::start(vec![Scripted::Status(401), Scripted::Status(404)]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    assert_eq!(
        open_err(&c).await,
        LlmError::Status {
            code: 401,
            class: ErrorClass::Auth,
            detail: Default::default(),
        }
    );
    assert_eq!(
        open_err(&c).await,
        LlmError::Status {
            code: 404,
            class: ErrorClass::Other,
            detail: Default::default(),
        }
    );
}

#[tokio::test]
async fn context_exceeded_body_is_classified() {
    let by_code = r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#;
    let by_message = r#"{"error":{"message":"This model's Maximum Context is 8192 tokens"}}"#;
    let fake = FakeLlm::start(vec![
        Scripted::Error {
            status: 400,
            body: by_code.into(),
        },
        Scripted::Error {
            status: 400,
            body: by_message.into(),
        },
        Scripted::Error {
            status: 400,
            body: r#"{"error":{"message":"bad param"}}"#.into(),
        },
    ]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let ctx = LlmError::Status {
        code: 400,
        class: ErrorClass::ContextExceeded,
        detail: Default::default(),
    };
    assert_eq!(open_err(&c).await, ctx);
    assert_eq!(open_err(&c).await, ctx);
    assert_eq!(
        open_err(&c).await,
        LlmError::Status {
            code: 400,
            class: ErrorClass::Other,
            detail: Default::default(),
        }
    );
}

#[tokio::test]
async fn cut_stream_yields_truncated_error_not_panic() {
    let fake = FakeLlm::start(vec![Scripted::Cut {
        after_chunks: 1,
        chunks: vec!["a".into(), "b".into()],
    }]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let got = collect(&c).await;
    assert_eq!(got[0], Ok(LlmChunk::ContentDelta("a".into())));
    assert_eq!(got.last().unwrap(), &Err(LlmError::Truncated));
}

#[tokio::test]
async fn empty_reply_yields_no_content_and_no_panic() {
    let fake = FakeLlm::start(vec![Scripted::Empty]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    assert!(collect(&c).await.is_empty());
}

#[tokio::test]
async fn request_sends_bearer_and_stream_options() {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["x".into()])]);
    let c = client_for(&fake, Some("sk-test"), Duration::from_secs(5));
    let _ = collect(&c).await;
    let r = &fake.requests()[0];
    assert_eq!(r["stream"], true);
    assert_eq!(r["stream_options"]["include_usage"], true);
    assert_eq!(r["model"], "test-model");
    assert_eq!(r["messages"][0]["role"], "user");
    assert_eq!(r["messages"][0]["content"], "hi");
}

#[tokio::test]
async fn reasoning_effort_is_sent_in_the_wire_vocabulary_and_is_low_without_a_choice() {
    use neo_core::llm::wire_effort;
    assert_eq!(wire_effort("Low"), Some("low"));
    assert_eq!(wire_effort("ultra"), Some("high"));
    assert_eq!(wire_effort("none"), None);
    assert_eq!(wire_effort(""), None);
    assert_eq!(wire_effort("turbo"), None);

    for (effort, want) in [
        (Some("medium"), Some("medium")),
        (Some("none"), Some("low")),
        (None, Some("low")),
    ] {
        let fake = FakeLlm::start(vec![Scripted::Text(vec!["x".into()])]);
        let c = client_for(&fake, None, Duration::from_secs(5));
        let mut r = req();
        r.reasoning_effort = effort.map(str::to_owned);
        let _ = c.stream(r).await.unwrap().collect::<Vec<_>>().await;
        let sent = &fake.requests()[0];
        assert_eq!(
            sent.get("reasoning_effort").and_then(|v| v.as_str()),
            want,
            "{effort:?}"
        );
    }
}

#[tokio::test]
async fn a_model_with_levels_gets_xhigh_and_the_fast_tier_goes_on_the_wire() {
    use neo_core::llm::wire_effort_with;
    let levels = ["low".to_string(), "high".to_string(), "xhigh".to_string()];
    assert_eq!(
        wire_effort_with("xhigh", Some(&levels)).as_deref(),
        Some("xhigh")
    );
    // `medium` is not there: the nearest level, the lower of two.
    assert_eq!(
        wire_effort_with("medium", Some(&levels)).as_deref(),
        Some("low")
    );
    assert_eq!(
        wire_effort_with("max", Some(&levels)).as_deref(),
        Some("xhigh")
    );
    assert_eq!(
        wire_effort_with("minimal", Some(&levels)).as_deref(),
        Some("low")
    );
    // Without levels: the classic mapping.
    assert_eq!(wire_effort_with("xhigh", None).as_deref(), Some("high"));

    let fake = FakeLlm::start(vec![Scripted::Text(vec!["x".into()])]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let mut r = req();
    r.reasoning_effort = Some("xhigh".into());
    r.wire_levels = Some(levels.to_vec());
    r.service_tier = Some("priority".into());
    let _ = c.stream(r).await.unwrap().collect::<Vec<_>>().await;
    let sent = &fake.requests()[0];
    assert_eq!(sent["reasoning_effort"], "xhigh");
    assert_eq!(sent["service_tier"], "priority");
}

#[tokio::test]
async fn bearer_header_is_sent_only_with_a_key() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let mut heads = Vec::new();
        for _ in 0..2 {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).await.unwrap();
            heads.push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 14\r\nconnection: close\r\n\r\ndata: [DONE]\n\n")
                .await
                .unwrap();
        }
        heads
    });
    for key in [Some("sk-test"), None] {
        let c = LlmClient::new(LlmConfig {
            base_url: format!("http://127.0.0.1:{port}/v1/"),
            api_key: key.map(str::to_string),
            model: "m".into(),
            request_timeout: Duration::from_secs(5),
        });
        let _ = collect(&c).await;
    }
    let heads = server.await.unwrap();
    assert!(heads[0].starts_with("post /v1/chat/completions "));
    assert!(heads[0].contains("authorization: bearer sk-test"));
    assert!(!heads[1].contains("authorization"));
}

#[tokio::test]
async fn idle_timeout_ends_stalled_stream() {
    let fake = FakeLlm::start_with_delay(
        vec![Scripted::Text(vec!["a".into(), "b".into()])],
        Duration::from_millis(600),
    );
    let c = client_for(&fake, None, Duration::from_millis(150));
    let got = collect(&c).await;
    assert_eq!(got[0], Ok(LlmChunk::ContentDelta("a".into())));
    match got.last().unwrap() {
        Err(LlmError::Network(m)) => assert!(m.contains("idle timeout"), "{m}"),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn oversized_event_is_rejected() {
    let big = "x".repeat(2 * 1024 * 1024);
    let fake = FakeLlm::start(vec![Scripted::Text(vec![big])]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let got = collect(&c).await;
    assert!(matches!(got.last().unwrap(), Err(LlmError::Decode(_))));
}

#[test]
fn oversized_event_overflows_parser() {
    let mut p = SseParser::new();
    let chunk = vec![b'a'; 64 * 1024];
    p.push(b"data: ");
    for _ in 0..20 {
        p.push(&chunk);
    }
    assert!(p.is_overflowed());
}

#[test]
fn debug_of_config_redacts_api_key() {
    let cfg = LlmConfig {
        base_url: "http://x".into(),
        api_key: Some("sk-super-secret".into()),
        model: "m".into(),
        request_timeout: Duration::from_secs(1),
    };
    let d = format!("{cfg:?}");
    assert!(!d.contains("sk-super-secret"));
    assert!(d.contains("redacted"));
}

#[tokio::test]
async fn reasoning_deltas_are_mapped() {
    // Served by a tiny raw fake: FakeLlm only emits `content`.
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf).await;
        let body = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"r1\"}}]}\n\n\
                    data: {\"choices\":[{\"delta\":{\"reasoning\":\"r2\"}}]}\n\n\
                    data: {\"choices\":[{\"delta\":{\"content\":\"c\"},\"finish_reason\":\"stop\"}]}\n\n\
                    data: [DONE]\n\n";
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).await.unwrap();
        s.write_all(body.as_bytes()).await.unwrap();
    });
    let c = LlmClient::new(LlmConfig {
        base_url: format!("http://127.0.0.1:{port}/v1/"),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    let got: Vec<LlmChunk> = collect(&c).await.into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(
        got,
        vec![
            LlmChunk::ReasoningDelta("r1".into()),
            LlmChunk::ReasoningDelta("r2".into()),
            LlmChunk::ContentDelta("c".into()),
            LlmChunk::Finish("stop".into()),
        ]
    );
    server.await.unwrap();
}

/// Serves `body` once as a 200 SSE response; resolves to the lowercased request head.
async fn raw_sse(body: Vec<u8>) -> (LlmClient, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 8192];
        let n = s.read(&mut buf).await.unwrap();
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).await.unwrap();
        s.write_all(&body).await.unwrap();
        String::from_utf8_lossy(&buf[..n]).to_lowercase()
    });
    let c = LlmClient::new(LlmConfig {
        base_url: format!("http://127.0.0.1:{port}/v1/"),
        api_key: None,
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    });
    (c, server)
}

#[tokio::test]
async fn empty_data_event_is_ignored() {
    let body = b"data:\n\ndata:   \n\ndata: {\"choices\":[{\"delta\":{\"content\":\"a\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let (c, server) = raw_sse(body.to_vec()).await;
    let got = collect(&c).await;
    assert_eq!(
        got,
        vec![
            Ok(LlmChunk::ContentDelta("a".into())),
            Ok(LlmChunk::Finish("stop".into())),
        ]
    );
    server.await.unwrap();
    // Non-empty invalid JSON stays a decode error.
    let (c, _s) = raw_sse(b"data: nope\n\n".to_vec()).await;
    assert!(matches!(collect(&c).await[0], Err(LlmError::Decode(_))));
}

#[tokio::test]
async fn bom_at_stream_start_is_stripped() {
    let mut body = vec![0xEF, 0xBB, 0xBF];
    body.extend_from_slice(b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
    let (c, _s) = raw_sse(body).await;
    let got = collect(&c).await;
    assert_eq!(
        got,
        vec![
            Ok(LlmChunk::ContentDelta("a".into())),
            Ok(LlmChunk::Finish("stop".into())),
        ]
    );
}

#[test]
fn bom_split_across_pushes_is_stripped_once() {
    let mut p = SseParser::new();
    assert!(p.push(&[0xEF]).is_empty());
    assert!(p.push(&[0xBB, 0xBF]).is_empty());
    let ev = p.push(b"data: a\n\n\xEF\xBB\xBFdata: b\n\n");
    // Only the very first BOM is stripped; a later one makes the line a
    // different (ignored) field.
    let d: Vec<&str> = ev.iter().map(|e| e.data.as_str()).collect();
    assert_eq!(d, vec!["a"]);
}

#[tokio::test]
async fn valid_chunks_before_a_bad_event_are_delivered_first() {
    let body = b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\ndata: not json\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"never\"}}]}\n\n";
    let (c, _s) = raw_sse(body.to_vec()).await;
    let got = collect(&c).await;
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0], Ok(LlmChunk::ContentDelta("a".into())));
    assert_eq!(got[1], Ok(LlmChunk::ContentDelta("b".into())));
    assert!(matches!(got[2], Err(LlmError::Decode(_))));
}

#[tokio::test]
async fn request_has_accept_event_stream() {
    let (c, server) = raw_sse(b"data: [DONE]\n\n".to_vec()).await;
    let _ = collect(&c).await;
    let head = server.await.unwrap();
    assert!(head.contains("accept: text/event-stream"), "{head}");
}

#[tokio::test]
async fn duplicate_reasoning_fields_emit_one_delta() {
    let body = b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"same\",\"reasoning\":\"same\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"x\",\"reasoning\":\"y\"}}]}\n\ndata: [DONE]\n\n";
    let (c, _s) = raw_sse(body.to_vec()).await;
    let got: Vec<LlmChunk> = collect(&c).await.into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(
        got,
        vec![
            LlmChunk::ReasoningDelta("same".into()),
            LlmChunk::ReasoningDelta("x".into()),
            LlmChunk::ReasoningDelta("y".into()),
        ]
    );
}

#[tokio::test]
#[ignore = "needs OPEN_ROUTER_KEY and network"]
async fn live_openrouter_streams() {
    let Ok(key) = std::env::var("OPEN_ROUTER_KEY") else {
        println!("skipped: no key");
        return;
    };
    // A FREE model by default (no spend): override with OPEN_ROUTER_MODEL.
    // It is a reasoning model, so the stream carries reasoning deltas, then content.
    let model = std::env::var("OPEN_ROUTER_MODEL")
        .unwrap_or_else(|_| "nvidia/nemotron-3.5-lightning:free".into());
    let c = LlmClient::new(LlmConfig {
        base_url: "https://openrouter.ai/api/v1".into(),
        api_key: Some(key),
        model: model.clone(),
        request_timeout: Duration::from_secs(90),
    });
    let r = ChatRequest {
        reasoning_effort: None,
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "Reply with the single word: pong".into(),
            tool_calls: None,
            tool_call_id: None,
        }],
        model,
        tools: None,
        ..Default::default()
    };
    let chunks: Vec<_> = c.stream(r).await.expect("stream opens").collect().await;
    let ok: Vec<LlmChunk> = chunks.into_iter().map(|c| c.expect("chunk")).collect();
    let content = ok
        .iter()
        .filter(|c| matches!(c, LlmChunk::ContentDelta(_)))
        .count();
    let reasoning = ok
        .iter()
        .filter(|c| matches!(c, LlmChunk::ReasoningDelta(_)))
        .count();
    println!("live: {content} content delta(s), {reasoning} reasoning delta(s)");
    // Some free reasoning models only emit reasoning for short budgets: accept either.
    assert!(content + reasoning > 0, "no text delta received");
    assert!(ok.iter().any(|c| matches!(c, LlmChunk::Finish(_))));
}

fn parse_all(chunks: &[&[u8]]) -> Vec<SseEvent> {
    let mut p = SseParser::new();
    chunks.iter().flat_map(|c| p.push(c)).collect()
}

#[test]
fn sse_parser_handles_documented_forms() {
    let ev = parse_all(&[
        b": comment\r\nevent: x\r\nid: 1\r\nretry: 5\r\ndata: a\r\ndata: b\r\n\r\ndata:c\n\ndata\n\n",
    ]);
    let d: Vec<&str> = ev.iter().map(|e| e.data.as_str()).collect();
    assert_eq!(d, vec!["a\nb", "c", ""]);
}

fn input_strategy() -> impl Strategy<Value = Vec<u8>> {
    let frag = prop_oneof![
        Just("data: ".to_string()),
        Just("data:".to_string()),
        Just("event: e\n".to_string()),
        Just(": c\n".to_string()),
        Just("id: 1\r\n".to_string()),
        Just("retry: 1\n".to_string()),
        Just("\n".to_string()),
        Just("\r".to_string()),
        Just("\r\n".to_string()),
        Just("\n\n".to_string()),
        Just("\r\n\r\n".to_string()),
        "[a-z é€😀]{0,6}",
    ];
    proptest::collection::vec(frag, 0..30).prop_map(|v| v.concat().into_bytes())
}

proptest! {
    #[test]
    fn sse_parser_is_chunking_invariant(
        input in input_strategy(),
        cuts in proptest::collection::vec(any::<usize>(), 0..8),
    ) {
        let whole = parse_all(&[&input]);
        let mut points: Vec<usize> = cuts.iter().map(|c| c % (input.len() + 1)).collect();
        points.sort_unstable();
        let mut pieces: Vec<&[u8]> = Vec::new();
        let mut last = 0;
        for p in points {
            pieces.push(&input[last..p]);
            last = p;
        }
        pieces.push(&input[last..]);
        prop_assert_eq!(&whole, &parse_all(&pieces));
        let bytes: Vec<&[u8]> = input.chunks(1).collect();
        prop_assert_eq!(&whole, &parse_all(&bytes));
    }
}

#[tokio::test]
async fn tool_calls_stream_as_fragmented_deltas_and_request_carries_tools() {
    let args = r#"{"path":"notes.txt","text":"bonjour le monde"}"#;
    let fake = FakeLlm::start(vec![Scripted::ToolCalls(vec![ScriptedToolCall {
        id: "call_1".into(),
        name: "write_file".into(),
        args_json: args.into(),
    }])]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let mut r = req();
    r.tools = Some(vec![
        serde_json::json!({"type":"function","function":{"name":"write_file"}}),
    ]);
    let got: Vec<LlmChunk> = c
        .stream(r)
        .await
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
        .await;
    let mut name = String::new();
    let mut id = None;
    let mut acc = String::new();
    let mut deltas = 0;
    for ch in &got {
        if let LlmChunk::ToolCallDelta {
            index,
            id: i,
            name: n,
            args_fragment,
            ..
        } = ch
        {
            assert_eq!(*index, 0);
            deltas += 1;
            if let Some(i) = i {
                id = Some(i.clone());
            }
            if let Some(n) = n {
                name.push_str(n);
            }
            acc.push_str(args_fragment);
        }
    }
    assert!(deltas >= 3, "arguments must be fragmented, got {deltas}");
    assert_eq!(id.as_deref(), Some("call_1"));
    assert_eq!(name, "write_file");
    assert_eq!(acc, args);
    assert!(got.contains(&LlmChunk::Finish("tool_calls".into())));
    let reqs = fake.requests();
    assert_eq!(reqs[0]["tools"][0]["function"]["name"], "write_file");
}

#[tokio::test]
async fn empty_or_absent_tools_are_omitted_from_the_body() {
    let fake = FakeLlm::start(vec![
        Scripted::Text(vec!["a".into()]),
        Scripted::Text(vec!["a".into()]),
    ]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let _ = collect(&c).await;
    let mut r = req();
    r.tools = Some(vec![]);
    let _: Vec<_> = c.stream(r).await.unwrap().collect().await;
    for body in fake.requests() {
        assert!(body.get("tools").is_none(), "{body}");
    }
}

#[test]
fn chat_message_serializes_openai_shapes_and_omits_absent_fields() {
    let plain = ChatMessage {
        role: "user".into(),
        content: "hi".into(),
        tool_calls: None,
        tool_call_id: None,
    };
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        serde_json::json!({"role":"user","content":"hi"})
    );
    let calls =
        serde_json::json!([{"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}]);
    let asst = ChatMessage {
        role: "assistant".into(),
        content: String::new(),
        tool_calls: Some(calls.clone()),
        tool_call_id: None,
    };
    assert_eq!(
        serde_json::to_value(&asst).unwrap(),
        serde_json::json!({"role":"assistant","content":"","tool_calls":calls})
    );
    let tool = ChatMessage {
        role: "tool".into(),
        content: "ok".into(),
        tool_calls: None,
        tool_call_id: Some("c1".into()),
    };
    assert_eq!(
        serde_json::to_value(&tool).unwrap(),
        serde_json::json!({"role":"tool","content":"ok","tool_call_id":"c1"})
    );
}

#[tokio::test]
async fn two_scripted_calls_interleave_by_index() {
    let (a, b) = (r#"{"a":"aaaaaaaaaaaaaaaa"}"#, r#"{"b":"bbbbbbbb"}"#);
    let fake = FakeLlm::start(vec![Scripted::ToolCalls(vec![
        ScriptedToolCall {
            id: "c0".into(),
            name: "f".into(),
            args_json: a.into(),
        },
        ScriptedToolCall {
            id: "c1".into(),
            name: "g".into(),
            args_json: b.into(),
        },
    ])]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    let got: Vec<LlmChunk> = collect(&c).await.into_iter().map(|r| r.unwrap()).collect();
    let mut acc = [String::new(), String::new()];
    let mut seq = Vec::new();
    for ch in got {
        if let LlmChunk::ToolCallDelta {
            index,
            args_fragment,
            ..
        } = ch
        {
            acc[index].push_str(&args_fragment);
            seq.push(index);
        }
    }
    assert_eq!(acc[0], a);
    assert_eq!(acc[1], b);
    // Really interleaved: index 1 appears before the last fragment of index 0.
    let last0 = seq.iter().rposition(|i| *i == 0).unwrap();
    let first1 = seq.iter().position(|i| *i == 1).unwrap();
    assert!(first1 < last0, "{seq:?}");
}

#[tokio::test]
async fn a_provider_that_refuses_the_default_effort_is_asked_again_without_it() {
    let fake = FakeLlm::start(vec![
        Scripted::Error {
            status: 400,
            body: r#"{"error":{"message":"Unrecognized request argument: reasoning_effort"}}"#
                .into(),
        },
        Scripted::Text(vec!["x".into()]),
        Scripted::Text(vec!["y".into()]),
    ]);
    let c = client_for(&fake, None, Duration::from_secs(5));
    for _ in 0..2 {
        let _ = c.stream(req()).await.unwrap().collect::<Vec<_>>().await;
    }
    let sent: Vec<bool> = fake
        .requests()
        .iter()
        .map(|r| r.get("reasoning_effort").is_some())
        .collect();
    assert_eq!(sent, [true, false, false]);
}

#[tokio::test]
async fn a_provider_that_refuses_the_declared_limit_is_asked_without_it() {
    let refusal = |m: &str| Scripted::Error {
        status: 400,
        body: serde_json::json!({"error": {"message": m}}).to_string(),
    };
    let ok = || Scripted::Text(vec!["ok".into()]);
    let fake = FakeLlm::start(vec![
        refusal("max_tokens is too large: 5000. This model supports at most 4096"),
        ok(),
        ok(),
    ]);
    let client = client_for(&fake, None, Duration::from_secs(5));
    for _ in 0..2 {
        let r = ChatRequest {
            max_output_tokens: Some(5_000),
            ..req()
        };
        let mut s = client.stream(r).await.unwrap();
        while s.next().await.is_some() {}
    }
    let sent: Vec<bool> = fake
        .requests()
        .iter()
        .map(|r| r.get("max_tokens").is_some())
        .collect();
    // Refused once, asked again without; the next request does not try it any more.
    assert_eq!(sent, [true, false, false]);

    // Another refusal is not sent twice.
    let fake = FakeLlm::start(vec![refusal("unknown model"), ok()]);
    let client = client_for(&fake, None, Duration::from_secs(5));
    let r = ChatRequest {
        max_output_tokens: Some(5_000),
        ..req()
    };
    assert!(client.stream(r).await.is_err());
    assert_eq!(fake.requests().len(), 1);
}
