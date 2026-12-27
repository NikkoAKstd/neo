//! Formats de fil Anthropic Messages et OpenAI Responses : chemin, en-têtes d'authentification,
//! corps traduit, flux traduit en `LlmChunk`, classe d'erreur. Un faux serveur HTTP minimal rejoue
//! un flux SSE fixe et garde la requête reçue.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use neo_core::llm::{
    ApiFormat, ChatMessage, ChatRequest, ErrorClass, LlmChunk, LlmClient, LlmConfig, LlmError,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// (ligne de requête, en-têtes en minuscules, corps JSON).
type Seen = (String, String, Value);

/// Répond une fois avec `status` et `body`, et renvoie l'URL de base et la requête vue. Le catalogue des
/// modèles n'existe pas (404).
async fn serve(status: u16, body: String) -> (String, Arc<Mutex<Option<Seen>>>) {
    serve_with(None, status, body).await
}

/// Comme [`serve`], avec le catalogue que rend `GET /models`.
async fn serve_with(
    catalog: Option<Value>,
    status: u16,
    body: String,
) -> (String, Arc<Mutex<Option<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(None));
    let out = seen.clone();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let (head, len) = loop {
                let mut chunk = [0u8; 4096];
                let n = sock.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    break (head, len);
                }
            };
            let start = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            while buf.len() < start + len {
                let mut chunk = [0u8; 4096];
                let n = sock.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
            }
            let line = head.lines().next().unwrap_or_default().to_owned();
            if line.starts_with("get /v1/models?") && head.contains("x-api-key: sk-secret") {
                let (code, doc) = match &catalog {
                    Some(c) => (200, c.to_string()),
                    None => (404, String::new()),
                };
                let resp = format!(
                    "HTTP/1.1 {code} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{doc}",
                    doc.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                continue;
            }
            let json = serde_json::from_slice(&buf[start..start + len]).unwrap_or(Value::Null);
            *out.lock().unwrap() = Some((line, head, json));
            let resp = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            break;
        }
    });
    (base, seen)
}

fn client(base: &str, format: ApiFormat) -> LlmClient {
    LlmClient::new(LlmConfig {
        base_url: base.into(),
        api_key: Some("sk-secret".into()),
        model: "m".into(),
        request_timeout: Duration::from_secs(5),
    })
    .with_format(format)
}

fn request() -> ChatRequest {
    ChatRequest {
        model: "the-model".into(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: "sys".into(),
                tool_calls: None,
                tool_call_id: None,
            },
            ChatMessage {
                role: "user".into(),
                content: "hi".into(),
                tool_calls: None,
                tool_call_id: None,
            },
        ],
        tools: Some(vec![json!({"type": "function", "function": {
            "name": "ls", "description": "d", "parameters": {"type": "object"}}})]),
        ..ChatRequest::default()
    }
}

fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|e| {
            format!(
                "event: {}\ndata: {e}\n\n",
                e["type"].as_str().unwrap_or("x")
            )
        })
        .collect()
}

async fn collect(c: &LlmClient) -> Result<Vec<LlmChunk>, LlmError> {
    let mut s = c.stream(request()).await?;
    let mut out = Vec::new();
    while let Some(x) = s.next().await {
        out.push(x?);
    }
    Ok(out)
}

#[tokio::test]
async fn anthropic_messages_round_trip() {
    let body = sse(&[
        json!({"type": "message_start", "message": {"usage": {"input_tokens": 3}}}),
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "ok"}}),
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 2}}),
        json!({"type": "message_stop"}),
    ]);
    let (base, seen) = serve(200, body).await;
    let got = collect(&client(&base, ApiFormat::AnthropicMessages))
        .await
        .unwrap();
    assert_eq!(
        got,
        vec![
            LlmChunk::ContentDelta("ok".into()),
            LlmChunk::Usage {
                prompt: 3,
                completion: 2,
                cost_nusd: 0,
                cached: 0
            },
            LlmChunk::Finish("stop".into()),
        ]
    );
    let (line, head, body) = seen.lock().unwrap().take().unwrap();
    assert!(line.starts_with("post /v1/messages "), "{line}");
    assert!(head.contains("x-api-key: sk-secret"));
    assert!(head.contains("anthropic-version: 2023-06-01"));
    assert!(!head.contains("authorization"));
    assert_eq!(body["model"], "the-model");
    assert_eq!(body["system"][0]["text"], "sys");
    assert_eq!(body["tools"][0]["input_schema"], json!({"type": "object"}));
}

#[tokio::test]
async fn responses_round_trip() {
    let body = sse(&[
        json!({"type": "response.output_text.delta", "delta": "ok"}),
        json!({"type": "response.completed", "response": {"usage": {"input_tokens": 3, "input_tokens_details": {"cached_tokens": 2}, "output_tokens": 2}}}),
    ]);
    let (base, seen) = serve(200, body).await;
    let got = collect(&client(&base, ApiFormat::OpenAiResponses))
        .await
        .unwrap();
    assert_eq!(
        got,
        vec![
            LlmChunk::ContentDelta("ok".into()),
            LlmChunk::Usage {
                prompt: 3,
                completion: 2,
                cost_nusd: 0,
                cached: 2
            },
            LlmChunk::Finish("stop".into()),
        ]
    );
    let (line, head, body) = seen.lock().unwrap().take().unwrap();
    assert!(line.starts_with("post /v1/responses "), "{line}");
    assert!(head.contains("authorization: bearer sk-secret"));
    assert_eq!(body["instructions"], "sys");
    assert_eq!(body["input"][0]["content"][0]["text"], "hi");
    assert_eq!(body["tools"][0]["name"], "ls");
}

#[tokio::test]
async fn a_stream_cut_before_the_finish_is_truncated() {
    let body = sse(&[json!({"type": "response.output_text.delta", "delta": "ok"})]);
    let (base, _) = serve(200, body).await;
    let err = collect(&client(&base, ApiFormat::OpenAiResponses))
        .await
        .unwrap_err();
    assert_eq!(err, LlmError::Truncated);
}

#[tokio::test]
async fn anthropic_errors_are_classified() {
    let (base, _) = serve(
        529,
        r#"{"type":"error","error":{"type":"overloaded_error"}}"#.into(),
    )
    .await;
    let Err(e) = client(&base, ApiFormat::AnthropicMessages)
        .stream(request())
        .await
    else {
        panic!("expected an error");
    };
    assert_eq!(
        e,
        LlmError::Status {
            code: 529,
            class: ErrorClass::Server,
            detail: Default::default(),
        }
    );

    let long = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 300000 tokens > 200000 maximum"}}"#;
    let (base, _) = serve(400, long.into()).await;
    let Err(e) = client(&base, ApiFormat::AnthropicMessages)
        .stream(request())
        .await
    else {
        panic!("expected an error");
    };
    assert_eq!(
        e,
        LlmError::Status {
            code: 400,
            class: ErrorClass::ContextExceeded,
            detail: Default::default(),
        }
    );
}

#[tokio::test]
async fn chat_completions_reports_the_cost_billed_by_the_provider() {
    // OpenRouter : `usage.cost` est le prix réellement facturé (remise de cache comprise), en dollars.
    let body = sse(&[
        json!({"choices": [{"index": 0, "delta": {"content": "ok"}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
               "usage": {"prompt_tokens": 1000, "completion_tokens": 5, "cost": 0.00005415,
                         "prompt_tokens_details": {"cached_tokens": 900}}}),
    ]);
    let (base, _) = serve(200, body).await;
    let got = collect(&client(&base, ApiFormat::ChatCompletions))
        .await
        .unwrap();
    assert!(got.contains(&LlmChunk::Usage {
        prompt: 1000,
        completion: 5,
        cost_nusd: 54_150,
        cached: 900,
    }));
}

/// Cache de prompt : marqueurs posés sur un tour d'agent (avec outils) chez Claude, et nulle part
/// ailleurs (un appel isolé paierait l'écriture du cache sans jamais le relire).
#[test]
fn claude_requests_with_tools_carry_cache_markers() {
    use neo_core::llm::{with_cache_markers, ApiFormat};
    let mark = json!({"type": "ephemeral"});

    let mut body = json!({
        "model": "claude-x", "system": "sys",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "a"}]},
                     {"role": "user", "content": [{"type": "text", "text": "b"}]}],
        "tools": [{"name": "t1"}, {"name": "t2"}],
    });
    with_cache_markers(&mut body, ApiFormat::AnthropicMessages);
    assert_eq!(body["system"][0]["text"], "sys");
    assert_eq!(body["system"][0]["cache_control"], mark);
    assert_eq!(body["messages"][1]["content"][0]["cache_control"], mark);
    assert!(body["messages"][0]["content"][0]["cache_control"].is_null());
    assert_eq!(body["tools"][1]["cache_control"], mark);
    assert!(body["tools"][0]["cache_control"].is_null());

    let chat = |model: &str, tools: bool| {
        let mut b = json!({"model": model, "messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": "", "tool_calls": [{"id": "c"}]},
            {"role": "tool", "content": "out", "tool_call_id": "c"},
        ]});
        if tools {
            b["tools"] = json!([{"type": "function"}]);
        }
        with_cache_markers(&mut b, ApiFormat::ChatCompletions);
        b
    };
    let b = chat("anthropic/claude-haiku-5.5", true);
    assert_eq!(b["messages"][0]["content"][0]["text"], "sys");
    assert_eq!(b["messages"][0]["content"][0]["cache_control"], mark);
    assert_eq!(b["messages"][3]["content"][0]["text"], "out");
    assert_eq!(b["messages"][3]["content"][0]["cache_control"], mark);
    // Where the request before this one ended: found again however many blocks came since.
    assert_eq!(b["messages"][1]["content"][0]["cache_control"], mark);
    assert!(b["messages"][2]["cache_control"].is_null() && b["messages"][2]["content"] == "");
    assert_eq!(
        chat("deepseek/deepseek-v4-pro", true)["messages"][0]["content"],
        "sys"
    );
    assert_eq!(
        chat("anthropic/claude-haiku-5.5", false)["messages"][0]["content"],
        "sys"
    );
}

#[tokio::test]
async fn the_effort_of_a_claude_model_follows_its_catalog() {
    let on = json!({"supported": true});
    let off = json!({"supported": false});
    let catalog = json!({"data": [
        {"id": "the-model", "capabilities": {"effort": {
            "supported": true, "low": on, "medium": on, "high": on, "xhigh": on, "max": on}}},
        {"id": "old", "capabilities": {"effort": {
            "supported": false, "low": off, "medium": off, "high": off, "xhigh": null, "max": off}}},
    ]});
    let done = || {
        sse(&[
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "ok"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 2}}),
            json!({"type": "message_stop"}),
        ])
    };
    let ask = |catalog: Option<Value>, model: &'static str, effort: Option<&'static str>| async move {
        let (base, seen) = serve_with(catalog, 200, done()).await;
        let mut req = request();
        req.model = model.into();
        req.reasoning_effort = effort.map(str::to_owned);
        let c = client(&base, ApiFormat::AnthropicMessages);
        let mut s = c.stream(req).await.unwrap();
        while s.next().await.is_some() {}
        let (_, _, body) = seen.lock().unwrap().take().unwrap();
        (body["output_config"].clone(), body["max_tokens"].as_u64())
    };
    let known = Some(catalog);
    // Chaque niveau du modèle part tel quel ; les deux plus hauts ont plus de place pour répondre.
    let (config, room) = ask(known.clone(), "the-model", Some("max")).await;
    assert_eq!(config, json!({"effort": "max"}));
    assert_eq!(room, Some(64_000));
    let (config, room) = ask(known.clone(), "the-model", Some("high")).await;
    assert_eq!(config, json!({"effort": "high"}));
    assert_eq!(room, Some(16_384));
    // Personne n'a choisi : le niveau médian, celui que l'écran annonce.
    let (config, _) = ask(known.clone(), "the-model", None).await;
    assert_eq!(config, json!({"effort": "medium"}));
    // Un modèle sans effort, ou un catalogue absent : rien n'est envoyé.
    assert_eq!(ask(known, "old", Some("high")).await.0, Value::Null);
    assert_eq!(ask(None, "the-model", Some("high")).await.0, Value::Null);
}

/// La limite de sortie : celle déclarée part chez tous les fournisseurs, sous le nom que le format attend ; sans
/// elle, une requête Messages demande ce que le fournisseur publie pour le modèle, au plus 64 000.
#[tokio::test]
async fn the_output_limit_is_the_declared_one_else_the_published_one() {
    let catalog = json!({"data": [
        {"id": "the-model", "max_tokens": 128_000},
        {"id": "small-20250101", "max_tokens": 8_192},
        {"id": "unknown", "max_tokens": null},
    ]});
    let ask = |format, model: &'static str, declared: Option<u64>| {
        let catalog = catalog.clone();
        async move {
            let (base, seen) = serve_with(Some(catalog), 200, String::new()).await;
            let mut req = request();
            req.model = model.into();
            req.max_output_tokens = declared;
            if let Ok(mut s) = client(&base, format).stream(req).await {
                while s.next().await.is_some() {}
            }
            let (_, _, body) = seen.lock().unwrap().take().unwrap();
            body
        }
    };
    let messages = ApiFormat::AnthropicMessages;
    assert_eq!(ask(messages, "the-model", None).await["max_tokens"], 64_000);
    assert_eq!(ask(messages, "small", None).await["max_tokens"], 8_192);
    assert_eq!(ask(messages, "unknown", None).await["max_tokens"], 16_384);
    assert_eq!(
        ask(messages, "small", Some(5_000)).await["max_tokens"],
        5_000
    );

    let chat = ask(ApiFormat::ChatCompletions, "x", Some(5_000)).await;
    assert_eq!(chat["max_tokens"], 5_000);
    let chat = ask(ApiFormat::ChatCompletions, "x", None).await;
    assert!(chat.get("max_tokens").is_none());
    let responses = ask(ApiFormat::OpenAiResponses, "x", Some(5_000)).await;
    assert_eq!(responses["max_output_tokens"], 5_000);
}
