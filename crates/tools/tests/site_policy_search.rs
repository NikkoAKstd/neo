//! `web.policy` dans `web_search` : les résultats d'un site refusé sont retirés.

use std::sync::Arc;

use neo_core::site_policy::SitePolicy;
use neo_core::{Tool, ToolCtx};
use neo_tools::web_search::WebSearchTool;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

async fn serve(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut n = 0;
                while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf[n..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(k) => n += k,
                    }
                }
                // Drain a small body, if any.
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
                let _ = s.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

fn ctx() -> ToolCtx {
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: CancellationToken::new(),
        progress: tx,
        host: None,
    }
}

fn answer() -> String {
    json!({"results": [
        {"title": "good", "url": "https://docs.good.example/a", "content": "g"},
        {"title": "bad", "url": "https://evil.example/b", "content": "b"},
        {"title": "sub of bad", "url": "https://x.evil.example/c", "content": "c"},
        {"title": "ip", "url": "http://203.0.113.9/d", "content": "i"},
        {"title": "other", "url": "https://other.example/e", "content": "o"}
    ]})
    .to_string()
}

async fn urls(deny: &[&str], allow: &[&str]) -> Vec<String> {
    let endpoint = serve(answer()).await;
    let d: Vec<String> = deny.iter().map(|s| s.to_string()).collect();
    let a: Vec<String> = allow.iter().map(|s| s.to_string()).collect();
    let tool = WebSearchTool::new("tvly-SECRET-KEY-123456".into())
        .with_endpoint(&endpoint)
        .with_site(Some(Arc::new(SitePolicy::new(&d, &a).unwrap())));
    let out = tool.call(ctx(), json!({"query": "q"})).await.unwrap();
    let v: Value = serde_json::from_str(&out.content).unwrap();
    v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["url"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn denied_sites_and_their_subdomains_are_removed_from_the_results() {
    let got = urls(&["evil.example"], &[]).await;
    assert_eq!(
        got,
        [
            "https://docs.good.example/a",
            "http://203.0.113.9/d",
            "https://other.example/e"
        ]
    );
}

#[tokio::test]
async fn an_allow_list_keeps_only_its_domains() {
    assert_eq!(
        urls(&[], &["good.example"]).await,
        ["https://docs.good.example/a"]
    );
}

#[tokio::test]
async fn no_policy_keeps_every_result() {
    assert_eq!(urls(&[], &[]).await.len(), 5);
}
