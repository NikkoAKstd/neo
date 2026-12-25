//! Several API keys of one provider: a key that hits its limit (429) or is refused (401) cools down and the request
//! goes again with the next key.

use std::sync::{Arc, Mutex};

use futures::StreamExt;
use neo_core::llm::{ChatMessage, ChatRequest, KeyPool, LlmChunk, LlmClient, LlmConfig, LlmError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Debug)]
struct Seen {
    path: String,
    authorization: Option<String>,
}

type Handler = Arc<dyn Fn(&Seen, usize) -> (u16, String) + Send + Sync>;

/// A one-shot-per-connection HTTP server: `handler(request, nth request on that path)` answers.
async fn serve(handler: Handler) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let l2 = log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let (handler, log) = (handler.clone(), l2.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let (head_end, len) = loop {
                    let n = s.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (i + 4, len);
                    }
                };
                while buf.len() < head_end + len {
                    let n = s.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let path = head
                    .lines()
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or("")
                    .to_owned();
                let authorization = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("authorization")
                        .then(|| v.trim().to_owned())
                });
                let seen = Seen {
                    path: path.clone(),
                    authorization,
                };
                let nth = {
                    let mut g = log.lock().unwrap();
                    let n = g.iter().filter(|x| x.path == path).count();
                    g.push(seen.clone());
                    n
                };
                let (code, body) = handler(&seen, nth);
                let ctype = if path.ends_with("/chat/completions") {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let resp = format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    (base, log)
}

const SSE_OK: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

fn client(base: &str, keys: Vec<&'static str>) -> LlmClient {
    LlmClient::new(LlmConfig {
        base_url: format!("{base}/v1"),
        api_key: None,
        model: "m".into(),
        request_timeout: std::time::Duration::from_secs(5),
    })
    .with_key_pool(KeyPool::new(Arc::new(move || {
        keys.iter().map(|k| (*k).to_owned()).collect()
    })))
}

fn req() -> ChatRequest {
    ChatRequest {
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
            tool_calls: None,
            tool_call_id: None,
        }],
        model: "m".into(),
        ..Default::default()
    }
}

async fn run(c: &LlmClient) -> Result<Vec<LlmChunk>, LlmError> {
    let s = c.stream(req()).await?;
    s.collect::<Vec<_>>().await.into_iter().collect()
}

fn bearer(s: &Seen) -> String {
    s.authorization.clone().unwrap_or_default()
}

#[tokio::test]
async fn a_key_at_its_limit_cools_down_and_the_request_goes_with_the_next_one() {
    let (base, log) = serve(Arc::new(|r, _| {
        if bearer(r) == "Bearer k1" {
            (429, "{}".to_owned())
        } else {
            (200, SSE_OK.to_owned())
        }
    }))
    .await;
    let c = client(&base, vec!["k1", "k2"]);
    run(&c).await.unwrap();
    // k1 rests: the next request goes straight to k2.
    run(&c).await.unwrap();
    let seen: Vec<String> = log.lock().unwrap().iter().map(bearer).collect();
    assert_eq!(seen, vec!["Bearer k1", "Bearer k2", "Bearer k2"]);
}

#[tokio::test]
async fn a_refused_key_is_skipped_and_when_every_key_fails_the_error_comes_back() {
    let (base, log) = serve(Arc::new(|r, _| {
        if bearer(r) == "Bearer bad" {
            (401, "{}".to_owned())
        } else {
            (429, "{}".to_owned())
        }
    }))
    .await;
    let c = client(&base, vec!["bad", "busy"]);
    let e = run(&c).await.unwrap_err();
    assert!(matches!(e, LlmError::Status { code: 429, .. }), "{e:?}");
    let seen: Vec<String> = log.lock().unwrap().iter().map(bearer).collect();
    assert_eq!(
        seen,
        vec!["Bearer bad", "Bearer busy"],
        "each key is tried once"
    );
}

#[tokio::test]
async fn an_error_that_is_not_about_the_key_is_not_retried() {
    let (base, log) = serve(Arc::new(|_, _| (500, "{}".to_owned()))).await;
    let c = client(&base, vec!["k1", "k2"]);
    assert!(run(&c).await.is_err());
    assert_eq!(log.lock().unwrap().len(), 1);
}
