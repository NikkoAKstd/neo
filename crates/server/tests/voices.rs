//! Voix clonées : `/api/voices` (propriétaire, consentement, format) et `text_to_speech` avec `voice`, contre
//! un faux `/audio/speech`. Aucun appel réel.
#![cfg(unix)]

mod a4w;
mod support;

use std::sync::Arc;

use a4w::*;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::Engine as _;
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{write_secret, Config, ProviderEntry};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const KEY: &str = "sk-or-SECRET-0123456789";
const BOB: &str = "bob@example.com";

fn declare(c: &mut Config, base: &str) {
    c.auth.allowed_logins.push(BOB.into());
    c.providers.insert(
        "openrouter".into(),
        ProviderEntry {
            kind: "openai-compatible".into(),
            base_url: format!("{base}/v1"),
            api_key_env: "OR_VOICE_KEY".into(),
            ..Default::default()
        },
    );
    write_secret(&c.data_dir, "OR_VOICE_KEY", KEY).unwrap();
}

fn wav_url() -> String {
    let mut b = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
    b.extend_from_slice(&[0; 32]);
    format!(
        "data:audio/wav;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(b)
    )
}

async fn call(srv: &Srv, login: &str, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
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

fn new_voice(name: &str) -> Value {
    json!({"name": name, "model": "fish-audio/s2.1-pro", "consent": true, "audio": wav_url()})
}

#[tokio::test]
async fn a_voice_is_recorded_with_consent_tested_and_removed_by_its_owner_only() {
    let tts = http(|_| Reply::bytes("audio/mpeg", b"MP3".to_vec())).await;
    let base = tts.base.clone();
    let srv = start_with_runner(
        vec![],
        move |c| declare(c, &base),
        Arc::new(MediaRunner::default()),
    )
    .await;

    for bad in [
        json!({"name": "moi", "model": "fish-audio/s2.1-pro", "audio": wav_url()}),
        json!({"name": "moi", "model": "evil/model", "consent": true, "audio": wav_url()}),
        json!({"name": "moi", "model": "fish-audio/s2.1-pro", "consent": true, "audio": "data:audio/wav;base64,aGVsbG8="}),
        new_voice("  "),
        new_voice("mine"),
    ] {
        let (s, v) = call(&srv, LOGIN, "POST", "/api/voices", bad).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    }

    let (s, v) = call(&srv, LOGIN, "POST", "/api/voices", new_voice("moi")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let id = v["voice"]["id"].as_str().unwrap().to_owned();
    let (s, _) = call(&srv, LOGIN, "POST", "/api/voices", new_voice("Moi")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "a name is unique per owner");

    let (s, v) = call(&srv, LOGIN, "GET", "/api/voices", Value::Null).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["available"], true);
    assert_eq!(v["voices"][0]["name"], "moi");

    let (_, v) = call(&srv, BOB, "GET", "/api/voices", Value::Null).await;
    assert_eq!(v["voices"], json!([]));
    for (method, uri) in [
        ("DELETE", format!("/api/voices/{id}")),
        ("POST", format!("/api/voices/{id}/test")),
    ] {
        let (s, _) = call(&srv, BOB, method, &uri, Value::Null).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{method}");
    }
    assert!(tts.requests().is_empty());

    let (s, v) = call(
        &srv,
        LOGIN,
        "POST",
        &format!("/api/voices/{id}/test"),
        Value::Null,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["data_url"]
        .as_str()
        .unwrap()
        .starts_with("data:audio/mpeg;base64,"));
    assert!(!v.to_string().contains(KEY));
    let body: Value = serde_json::from_str(&tts.requests()[0].body).unwrap();
    assert_eq!(body["model"], "fish-audio/s2.1-pro");
    assert!(body["voice"].is_null(), "{body}");
    assert_eq!(body["input_references"][0]["type"], "input_audio");
    assert_eq!(
        body["input_references"][0]["input_audio"]["data"],
        wav_url()
    );

    let (s, _) = call(
        &srv,
        LOGIN,
        "DELETE",
        &format!("/api/voices/{id}"),
        Value::Null,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = call(&srv, LOGIN, "GET", "/api/voices", Value::Null).await;
    assert_eq!(v["voices"], json!([]));
    assert_eq!(
        std::fs::read_dir(srv.state.config.data_dir.join("voices"))
            .unwrap()
            .count(),
        0,
        "the sample is erased"
    );
}

#[tokio::test]
async fn the_tool_speaks_with_my_voice_after_a_card_that_names_it() {
    let tts = http(|_| Reply::bytes("audio/mpeg", b"MP3-ME".to_vec())).await;
    let base = tts.base.clone();
    let runner = Arc::new(MediaRunner::default());
    let srv = start_with_runner(
        vec![(
            "go",
            vec![
                tool_call(
                    "t0",
                    "text_to_speech",
                    json!({"text": "Bonjour", "voice": "mine", "filename": "moi"}),
                ),
                text("done"),
            ],
        )],
        move |c| declare(c, &base),
        runner.clone(),
    )
    .await;
    let (s, v) = call(&srv, LOGIN, "POST", "/api/voices", new_voice("moi")).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut card = String::new();
    loop {
        let frames = read_until(&mut c, |f| is_card(f) || is_idle(f)).await;
        let last = frames.last().unwrap().clone();
        if !is_card(&last) {
            break;
        }
        card = last.to_string();
        send(
            &mut c,
            9,
            "approval.respond",
            json!({"session_id": rt, "choice": "once", "request_id": last["params"]["request_id"]}),
        )
        .await;
    }
    assert!(card.contains("voice mine"), "{card}");
    assert_eq!(
        runner.written("@workspace/audio/moi.mp3").as_deref(),
        Some(&b"MP3-ME"[..])
    );
    assert!(tts.requests()[0].body.contains("input_references"));
}
