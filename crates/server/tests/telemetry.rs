//! OTLP export: a finished turn reaches the collector as one POST /v1/traces, with the configured header
//! (its `${VAR}` expanded from the secrets) and no content.

use neo_core::trace::{Span, SpanKind, SpanStatus};
use neo_server::telemetry::{now_ns, Telemetry};
use neo_store::config::Config;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn a_turn_is_posted_to_the_collector_with_its_header() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut chunk = vec![0u8; 8192];
        loop {
            let n = s.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).into_owned();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let want = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= want {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        let _ = s
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}")
            .await;
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "OTEL_TOKEN=secret-token\n").unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.telemetry.otlp_endpoint = Some(base);
    cfg.telemetry
        .headers
        .insert("authorization".into(), "Bearer ${OTEL_TOKEN}".into());
    let t = Telemetry::start(&cfg, dir.path().to_path_buf()).unwrap();
    let span = |id: &str, parent: Option<&str>, kind, name: &str| {
        (
            "s1".to_owned(),
            Span {
                trace_id: "0".repeat(32),
                span_id: id.into(),
                parent_id: parent.map(str::to_owned),
                kind,
                name: name.into(),
                start_ns: now_ns(),
                end_ns: now_ns(),
                status: SpanStatus::Ok,
                attrs: Vec::new(),
            },
        )
    };
    t.spans(vec![
        span("1111111111111111", None, SpanKind::Turn, "neo.turn"),
        span(
            "2222222222222222",
            Some("1111111111111111"),
            SpanKind::Tool,
            "tool bash",
        ),
    ]);
    let got = tokio::time::timeout(std::time::Duration::from_secs(5), rx)
        .await
        .unwrap()
        .unwrap();
    assert!(got.starts_with("POST /v1/traces "), "{got}");
    assert!(
        got.to_ascii_lowercase()
            .contains("authorization: bearer secret-token"),
        "{got}"
    );
    assert!(
        got.contains("neo.turn") && got.contains("tool bash"),
        "{got}"
    );
}

#[test]
fn the_endpoint_must_be_https_or_loopback_and_is_on_the_floor() {
    let dir = tempfile::tempdir().unwrap();
    let load = |y: &str| {
        std::fs::write(dir.path().join("config.yaml"), y).unwrap();
        Config::load(dir.path())
    };
    assert!(load("telemetry:\n  otlp_endpoint: https://otel.example.com:4318\n").is_ok());
    assert!(load("telemetry:\n  otlp_endpoint: http://127.0.0.1:4318\n").is_ok());
    assert!(load("telemetry:\n  otlp_endpoint: http://otel.example.com\n").is_err());
    assert!(
        neo_store::config_edit::floor_reason(&["telemetry".into(), "otlp_endpoint".into()])
            .is_some()
    );
}
