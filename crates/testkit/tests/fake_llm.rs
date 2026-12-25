use futures_util::StreamExt;
use neo_testkit::{FakeLlm, Scripted};
use std::time::Duration;

fn url(f: &FakeLlm) -> String {
    format!("{}/v1/chat/completions", f.base_url)
}

fn chunk(delta: &str) -> String {
    format!(
        "data: {{\"id\":\"chatcmpl-fake\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{delta}\"}},\"finish_reason\":null}}]}}\n\n"
    )
}

#[tokio::test]
async fn text_script_streams_deltas_then_done() {
    let f = FakeLlm::start(vec![Scripted::Text(vec!["he".into(), "llo".into()])]);
    let resp = reqwest::Client::new()
        .post(url(&f))
        .json(&serde_json::json!({"model": "m", "stream": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "text/event-stream");
    let body = resp.text().await.unwrap();
    let expected = format!(
        "{}{}{}{}{}",
        chunk("he"),
        chunk("llo"),
        "data: {\"id\":\"chatcmpl-fake\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"object\":\"chat.completion.chunk\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n\n",
        "data: [DONE]\n\n"
    );
    assert_eq!(body, expected);
    let reqs = f.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["model"], "m");
}

#[tokio::test]
async fn text_deltas_arrive_incrementally_with_delay() {
    let f = FakeLlm::start_with_delay(
        vec![Scripted::Text(vec!["a".into(), "b".into()])],
        Duration::from_millis(80),
    );
    let resp = reqwest::Client::new()
        .post(url(&f))
        .body("{}")
        .send()
        .await
        .unwrap();
    let mut s = resp.bytes_stream();
    let mut n = 0;
    while let Some(c) = s.next().await {
        assert!(!c.unwrap().is_empty());
        n += 1;
    }
    assert!(n >= 3, "expected several separate chunks, got {n}");
}

#[tokio::test]
async fn status_script_returns_http_status() {
    let f = FakeLlm::start(vec![Scripted::Status(429)]);
    let resp = reqwest::Client::new()
        .post(url(&f))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 429);
    let v: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(v["error"]["message"], "fake error");
    assert_eq!(v["error"]["type"], "fake");
}

#[tokio::test]
async fn error_script_returns_custom_body() {
    let body = r#"{"error":{"code":"context_length_exceeded"}}"#;
    let f = FakeLlm::start(vec![Scripted::Error {
        status: 400,
        body: body.into(),
    }]);
    let resp = reqwest::Client::new()
        .post(url(&f))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
    assert_eq!(resp.text().await.unwrap(), body);
}

#[tokio::test]
async fn cut_script_closes_without_done() {
    let f = FakeLlm::start(vec![Scripted::Cut {
        after_chunks: 2,
        chunks: vec!["a".into(), "b".into(), "c".into()],
    }]);
    let resp = reqwest::Client::new()
        .post(url(&f))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let mut s = resp.bytes_stream();
    let mut got = String::new();
    let mut errored = false;
    while let Some(c) = s.next().await {
        match c {
            Ok(b) => got.push_str(&String::from_utf8_lossy(&b)),
            Err(_) => {
                errored = true;
                break;
            }
        }
    }
    assert!(errored, "connection should be aborted, got {got:?}");
    assert!(got.contains("\"content\":\"a\"") && got.contains("\"content\":\"b\""));
    assert!(!got.contains("\"content\":\"c\""));
    assert!(!got.contains("[DONE]"));
    assert!(!got.contains("finish_reason\":\"stop"));
}

#[tokio::test]
async fn empty_script_returns_only_done() {
    let f = FakeLlm::start(vec![Scripted::Empty]);
    let resp = reqwest::Client::new()
        .post(url(&f))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "text/event-stream");
    assert_eq!(resp.text().await.unwrap(), "data: [DONE]\n\n");
}

#[tokio::test]
async fn exhausted_script_returns_500() {
    let f = FakeLlm::start(vec![Scripted::Empty]);
    let c = reqwest::Client::new();
    c.post(url(&f)).body("{}").send().await.unwrap();
    let resp = c.post(url(&f)).body("{}").send().await.unwrap();
    assert_eq!(resp.status(), 500);
    assert_eq!(
        resp.text().await.unwrap(),
        r#"{"error":{"message":"script exhausted"}}"#
    );
}

#[tokio::test]
async fn server_stops_on_drop() {
    let f = FakeLlm::start(vec![]);
    let addr = f.base_url.trim_start_matches("http://").to_string();
    drop(f);
    assert!(tokio::net::TcpStream::connect(addr).await.is_err());
}
