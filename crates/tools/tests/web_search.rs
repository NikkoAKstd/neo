//! `web_search` against a local HTTP server imitating Tavily.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::{Tool, ToolCtx};
use neo_tools::web_search::{WebSearchTool, MAX_EXTRACT_BYTES, MAX_SEARCH_RESULTS, SEARCH_TIMEOUT};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const KEY: &str = "tvly-SECRET-KEY-123456";

/// One captured request: head (request line and headers) and body.
#[derive(Debug, Clone, Default)]
struct Captured {
    head: String,
    body: String,
}

/// Serves every connection with `status` / `body`, after `delay`, and
/// records the requests.
async fn serve(status: u16, body: String, delay: Duration) -> (String, Arc<Mutex<Vec<Captured>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let seen = seen2.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                // Head, then `content-length` bytes of body.
                let (head, mut rest) = loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break (
                            String::from_utf8_lossy(&buf[..i]).to_string(),
                            buf[i + 4..].to_vec(),
                        );
                    }
                };
                let len = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while rest.len() < len {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    rest.extend_from_slice(&tmp[..n]);
                }
                seen.lock().unwrap().push(Captured {
                    head,
                    body: String::from_utf8_lossy(&rest).to_string(),
                });
                tokio::time::sleep(delay).await;
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), seen)
}

fn ctx() -> (ToolCtx, CancellationToken) {
    let (tx, _rx) = mpsc::channel(8);
    let cancel = CancellationToken::new();
    (
        ToolCtx {
            session_id: "s".into(),
            call_id: "c".into(),
            cancel: cancel.clone(),
            progress: tx,
            host: None,
        },
        cancel,
    )
}

fn tavily_results(n: usize, content: &str) -> String {
    let results: Vec<Value> = (0..n)
        .map(|i| {
            json!({"title": format!("t{i}"), "url": format!("https://e.example/{i}"),
                   "content": content, "score": 0.5, "raw_content": "RAW"})
        })
        .collect();
    json!({"query": "q", "answer": null, "results": results, "response_time": 0.1}).to_string()
}

#[test]
fn identity_and_policy() {
    let t = WebSearchTool::new(KEY.into());
    assert_eq!(t.name(), "web_search");
    assert_eq!(t.approval(&json!({"query": "x"})), None);
    assert_eq!(t.schema()["parameters"]["required"], json!(["query"]));
    assert_eq!(t.schema()["name"], "web_search");
    assert_eq!(MAX_SEARCH_RESULTS, 10);
    assert_eq!(SEARCH_TIMEOUT, Duration::from_secs(20));
    // The key is never printed.
    assert!(!format!("{t:?}").contains(KEY));
}

#[tokio::test]
async fn sends_key_in_authorization_and_bounds_results() {
    let long = "é".repeat(MAX_EXTRACT_BYTES);
    let (base, seen) = serve(200, tavily_results(15, &long), Duration::ZERO).await;
    let t = WebSearchTool::new(KEY.into()).with_endpoint(&base);
    let (c, _) = ctx();
    let out = t
        .call(c, json!({"query": "rust async", "max_results": 50}))
        .await
        .expect("search ok");

    let req = seen.lock().unwrap()[0].clone();
    assert!(req.head.starts_with("POST /search "), "{}", req.head);
    let auth = req
        .head
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        .expect("authorization header");
    assert_eq!(
        auth.split_once(':').unwrap().1.trim(),
        format!("Bearer {KEY}")
    );
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["query"], "rust async");
    assert_eq!(body["max_results"], 10, "clamped to 10");
    // The key is not in the body.
    assert!(!req.body.contains(KEY));

    let v: Value = serde_json::from_str(&out.content).unwrap();
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 10);
    assert_eq!(results[0]["title"], "t0");
    assert_eq!(results[0]["url"], "https://e.example/0");
    let content = results[0]["content"].as_str().unwrap();
    assert!(
        content.len() <= MAX_EXTRACT_BYTES + "…".len(),
        "{}",
        content.len()
    );
    assert!(content.ends_with('…'));
    // Fields beyond title/url/content are not passed through.
    assert!(!out.content.contains("RAW"));
    assert!(!out.content.contains(KEY));
}

#[tokio::test]
async fn default_count_and_small_results() {
    let (base, seen) = serve(200, tavily_results(2, "short"), Duration::ZERO).await;
    let t = WebSearchTool::new(KEY.into()).with_endpoint(&base);
    let (c, _) = ctx();
    let out = t.call(c, json!({"query": "x"})).await.unwrap();
    let body: Value = serde_json::from_str(&seen.lock().unwrap()[0].body).unwrap();
    assert_eq!(body["max_results"], 5);
    let v: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(v["results"][1]["content"], "short");
    assert_eq!(v["query"], "x");
}

#[tokio::test]
async fn unauthorized_is_readable_and_never_echoes_the_key() {
    // A provider that echoes the key in its error body.
    let body = json!({"detail": {"error": format!("Unauthorized: invalid key {KEY}")}}).to_string();
    let (base, _) = serve(401, body, Duration::ZERO).await;
    let t = WebSearchTool::new(KEY.into()).with_endpoint(&base);
    let (c, _) = ctx();
    let err = t.call(c, json!({"query": "x"})).await.unwrap_err();
    assert!(!err.contains(KEY), "{err}");
    assert!(!err.contains("123456"), "{err}");
    assert!(err.contains("API key"), "{err}");
}

#[tokio::test]
async fn other_errors_are_readable() {
    let (base, _) = serve(500, "{}".into(), Duration::ZERO).await;
    let t = WebSearchTool::new(KEY.into()).with_endpoint(&base);
    let (c, _) = ctx();
    let err = t.call(c, json!({"query": "x"})).await.unwrap_err();
    assert!(err.contains("500"), "{err}");

    let (base, _) = serve(200, "not json".into(), Duration::ZERO).await;
    let t = WebSearchTool::new(KEY.into()).with_endpoint(&base);
    let (c, _) = ctx();
    assert!(t.call(c, json!({"query": "x"})).await.is_err());

    // Nothing listens there.
    let t = WebSearchTool::new(KEY.into()).with_endpoint("http://127.0.0.1:9");
    let (c, _) = ctx();
    let err = t.call(c, json!({"query": "x"})).await.unwrap_err();
    assert!(!err.contains(KEY), "{err}");
}

#[tokio::test]
async fn invalid_query_is_refused_without_a_request() {
    let (base, seen) = serve(200, tavily_results(1, "c"), Duration::ZERO).await;
    let t = WebSearchTool::new(KEY.into()).with_endpoint(&base);
    for args in [
        json!({"query": ""}),
        json!({"query": 3}),
        json!({"query": "x".repeat(2000)}),
    ] {
        let (c, _) = ctx();
        assert!(t.call(c, args).await.is_err());
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn slow_provider_times_out() {
    let (base, _) = serve(200, tavily_results(1, "c"), Duration::from_secs(30)).await;
    let t = WebSearchTool::new(KEY.into())
        .with_endpoint(&base)
        .with_timeout(Duration::from_millis(300));
    let (c, _) = ctx();
    let started = Instant::now();
    let err = t.call(c, json!({"query": "x"})).await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(err.contains("timed out"), "{err}");
}

#[tokio::test]
async fn cancel_stops_the_search() {
    let (base, _) = serve(200, tavily_results(1, "c"), Duration::from_secs(30)).await;
    let t = WebSearchTool::new(KEY.into()).with_endpoint(&base);
    let (c, cancel) = ctx();
    let started = Instant::now();
    let canceller = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel.cancel();
    };
    let (r, ()) = tokio::join!(t.call(c, json!({"query": "x"})), canceller);
    assert!(r.unwrap_err().contains("interrupted"));
    assert!(started.elapsed() < Duration::from_secs(5));
}
