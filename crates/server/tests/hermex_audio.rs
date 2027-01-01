//! `POST /api/audio/transcribe` : la dictée de hermex, par un provider de transcription local
//! (`routing.voice`).
#![cfg(unix)]

mod a4w;
mod support;

use a4w::{http as fake_http, Reply};
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::Engine;
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{write_secret, Config, ModelEntry, ProviderEntry};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const KEY: &str = "sk-stt-SECRET-0123456789";

fn declare(c: &mut Config, base: &str) {
    c.providers.insert(
        "ears".into(),
        ProviderEntry {
            kind: "openai-compatible".into(),
            base_url: format!("{base}/v1"),
            api_key_env: "STT_KEY".into(),
            ..Default::default()
        },
    );
    c.models.insert(
        "listen".into(),
        ModelEntry {
            provider: "ears".into(),
            model: "whisper-test".into(),
            ..Default::default()
        },
    );
    c.routing.voice = Some("listen".into());
    write_secret(&c.data_dir, "STT_KEY", KEY).unwrap();
}

async fn post(srv: &Srv, body: Value) -> (StatusCode, Value) {
    post_to(srv, "/api/audio/transcribe?profile=default", body).await
}

async fn post_to(srv: &Srv, uri: &str, body: Value) -> (StatusCode, Value) {
    let t = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {t}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn audio(mime: &str, bytes: &[u8]) -> Value {
    json!({
        "data_url": format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)),
        "mime_type": mime,
    })
}

#[tokio::test]
async fn a_recording_is_sent_to_the_voice_provider_and_its_text_comes_back() {
    let stt = fake_http(|_| Reply::json(json!({"text": "  hello there  "}))).await;
    let base = stt.base.clone();
    let srv = start_with(vec![], move |c| declare(c, &base)).await;

    let (st, v) = post(&srv, audio("audio/webm;codecs=opus", b"RECORDING-BYTES")).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["transcript"], "hello there");
    assert_eq!(v["provider"], "listen");

    let seen = stt.requests();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].request_line(),
        "POST /v1/audio/transcriptions HTTP/1.1"
    );
    assert_eq!(
        seen[0].header("authorization").as_deref(),
        Some(&*format!("Bearer {KEY}"))
    );
    assert!(seen[0]
        .header("content-type")
        .unwrap()
        .starts_with("multipart/form-data; boundary="));
    assert!(seen[0].body.contains("whisper-test"));
    assert!(seen[0].body.contains("filename=\"audio.webm\""));
    assert!(seen[0].body.contains("RECORDING-BYTES"));
}

#[tokio::test]
async fn bad_recordings_and_a_missing_setting_are_refused_without_calling_the_provider() {
    let stt = fake_http(|_| Reply::json(json!({"text": "x"}))).await;
    let base = stt.base.clone();
    let srv = start_with(vec![], move |c| declare(c, &base)).await;
    for body in [
        json!({}),
        json!({"data_url": "hello"}),
        json!({"data_url": "data:audio/webm,abc"}),
        audio("image/png", b"x"),
        audio("audio/webm", b""),
    ] {
        let (st, _) = post(&srv, body.clone()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
    }
    assert!(stt.requests().is_empty());

    // No voice usage declared: refused, and the answer says what to set.
    let bare = start(vec![]).await;
    let (st, v) = post(&bare, audio("audio/webm", b"x")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        v["detail"].as_str().unwrap().contains("routing.voice"),
        "{v}"
    );
}

#[tokio::test]
async fn the_providers_refusal_is_reported_without_the_key() {
    let stt = fake_http(|_| {
        Reply::status(
            400,
            &json!({"error": {"message": format!("bad audio, key {KEY}")}}).to_string(),
        )
    })
    .await;
    let base = stt.base.clone();
    let srv = start_with(vec![], move |c| declare(c, &base)).await;
    let (st, v) = post(&srv, audio("audio/webm", b"x")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let text = v.to_string();
    assert!(text.contains("HTTP 400"), "{text}");
    assert!(!text.contains(KEY), "{text}");

    let down = fake_http(|_| Reply::status(401, "{}")).await;
    let base = down.base.clone();
    let srv = start_with(vec![], move |c| declare(c, &base)).await;
    let (_, v) = post(&srv, audio("audio/webm", b"x")).await;
    assert!(v["detail"]
        .as_str()
        .unwrap()
        .contains("rejected the API key"));
}

fn declare_speech(c: &mut Config, base: &str) {
    c.providers.insert(
        "mouth".into(),
        ProviderEntry {
            kind: "openai-compatible".into(),
            base_url: format!("{base}/v1"),
            api_key_env: "TTS_KEY".into(),
            ..Default::default()
        },
    );
    c.models.insert(
        "speak".into(),
        ModelEntry {
            provider: "mouth".into(),
            model: "tts-test".into(),
            ..Default::default()
        },
    );
    c.routing.speech = Some("speak".into());
    write_secret(&c.data_dir, "TTS_KEY", KEY).unwrap();
}

#[tokio::test]
async fn a_text_is_spoken_by_the_declared_provider_and_comes_back_as_a_data_url() {
    let tts = fake_http(|_| Reply::bytes("audio/mpeg", b"MP3-BYTES".to_vec())).await;
    let base = tts.base.clone();
    let srv = start_with(vec![], move |c| declare_speech(c, &base)).await;
    let (st, v) = post_to(&srv, "/api/audio/speak", json!({"text": "  hello there "})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["mime_type"], "audio/mpeg");
    assert_eq!(v["provider"], "speak");
    let url = v["data_url"].as_str().unwrap();
    let b64 = url.strip_prefix("data:audio/mpeg;base64,").unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap(),
        b"MP3-BYTES"
    );
    let seen = tts.requests();
    assert_eq!(seen[0].request_line(), "POST /v1/audio/speech HTTP/1.1");
    assert_eq!(
        seen[0].header("authorization").as_deref(),
        Some(&*format!("Bearer {KEY}"))
    );
    assert!(seen[0].body.contains("tts-test") && seen[0].body.contains("hello there"));
}

#[tokio::test]
async fn speech_without_text_or_without_a_setting_is_refused_and_voice_config_says_relay() {
    let tts = fake_http(|_| Reply::bytes("audio/mpeg", b"x".to_vec())).await;
    let base = tts.base.clone();
    let srv = start_with(vec![], move |c| declare_speech(c, &base)).await;
    for body in [
        json!({}),
        json!({"text": "   "}),
        json!({"text": "x".repeat(4001)}),
    ] {
        let (st, _) = post_to(&srv, "/api/audio/speak", body).await;
        assert!(st == StatusCode::BAD_REQUEST || st == StatusCode::PAYLOAD_TOO_LARGE);
    }
    assert!(tts.requests().is_empty());
    let bare = start(vec![]).await;
    let (st, v) = post_to(&bare, "/api/audio/speak", json!({"text": "hi"})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        v["detail"].as_str().unwrap().contains("routing.speech"),
        "{v}"
    );
}

#[tokio::test]
async fn confidential_speech_does_not_leave_for_a_provider_that_may_not_receive_it() {
    let stt = fake_http(|_| Reply::json(json!({"text": "x"}))).await;
    let base = stt.base.clone();
    let srv = start_with(vec![], move |c| {
        declare(c, &base);
        let level = neo_store::data_levels::Level::Confidential;
        c.data_levels.providers.insert("default".into(), level);
        c.data_levels.agents.insert("default".into(), level);
    })
    .await;

    for uri in [
        "/api/audio/transcribe",
        "/api/audio/transcribe?profile=default",
        "/api/audio/transcribe?profile=nobody",
    ] {
        let (st, v) = post_to(&srv, uri, audio("audio/webm", b"SECRET")).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{uri}: {v}");
    }
    assert!(stt.requests().is_empty());
}
