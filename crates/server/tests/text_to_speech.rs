//! `text_to_speech` de bout en bout : outil proposé seulement avec `routing.speech`, carte
//! d'approbation, provider de voix local, écriture par `write_bytes` (démon factice).
#![cfg(unix)]

mod a4w;
mod support;

use std::sync::Arc;

use a4w::*;
use neo_store::config::{write_secret, Config, ModelEntry, ProviderEntry};
use neo_store::data_levels::Level;
use serde_json::{json, Value};
use support::*;

const KEY: &str = "sk-tts-SECRET-0123456789";

fn declare(c: &mut Config, base: &str) {
    c.providers.insert(
        "mouth".into(),
        ProviderEntry {
            kind: "openai-compatible".into(),
            base_url: format!("{base}/v1"),
            api_key_env: "TTS_TOOL_KEY".into(),
            ..Default::default()
        },
    );
    c.models.insert(
        "speak".into(),
        ModelEntry {
            provider: "mouth".into(),
            model: "tts-1".into(),
            ..Default::default()
        },
    );
    c.routing.speech = Some("speak".into());
    write_secret(&c.data_dir, "TTS_TOOL_KEY", KEY).unwrap();
}

async fn run(srv: &Srv, choice: &str) -> (Option<Value>, Vec<String>) {
    let mut c = connect(srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let (mut card, mut results) = (None, vec![]);
    loop {
        let frames = read_until(&mut c, |f| is_card(f) || is_idle(f)).await;
        let last = frames.last().unwrap().clone();
        for f in frames.iter().filter(|f| is_event(f, "tool.complete")) {
            let r = &f["params"]["payload"]["result"];
            results.push(
                r["output"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or(r["error"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
            );
        }
        if is_card(&last) {
            card.get_or_insert(last.clone());
            send(
                &mut c,
                9,
                "approval.respond",
                json!({"session_id": rt, "choice": choice, "request_id": last["params"]["request_id"]}),
            )
            .await;
            continue;
        }
        break;
    }
    (card, results)
}

#[tokio::test]
async fn offered_only_with_the_speech_usage_and_every_call_asks_then_writes_the_recording() {
    let tts = http(|_| Reply::bytes("audio/mpeg", b"MP3-DATA".to_vec())).await;
    let runner = Arc::new(MediaRunner::default());
    let none = start_with_runner(vec![], |_| {}, runner.clone()).await;
    assert!(none.state.agent.tools().get("text_to_speech").is_none());

    let base = tts.base.clone();
    let srv = start_with_runner(
        vec![(
            "go",
            vec![
                tool_call(
                    "t0",
                    "text_to_speech",
                    json!({"text": "Hello there", "filename": "My Greeting"}),
                ),
                text("done"),
            ],
        )],
        move |c| declare(c, &base),
        runner.clone(),
    )
    .await;
    assert!(srv.state.agent.tools().get("text_to_speech").is_some());
    let (card, out) = run(&srv, "once").await;
    let card = card.expect("a card is asked");
    assert!(card.to_string().contains("text_to_speech"), "{card}");
    let v: Value = serde_json::from_str(&out[0]).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["path"], "@workspace/audio/My-Greeting.mp3");
    assert_eq!(v["mime"], "audio/mpeg");
    assert!(!out[0].contains(KEY));
    assert_eq!(
        runner
            .written("@workspace/audio/My-Greeting.mp3")
            .as_deref(),
        Some(&b"MP3-DATA"[..])
    );
    let req = tts.requests().remove(0);
    assert!(req.request_line().starts_with("POST /v1/audio/speech "));
    assert!(req.body.contains("Hello there") && req.body.contains("tts-1"));
}

#[tokio::test]
async fn a_refused_card_calls_nothing() {
    let tts = http(|_| Reply::bytes("audio/mpeg", b"x".to_vec())).await;
    let base = tts.base.clone();
    let srv = start_with_runner(
        vec![(
            "go",
            vec![
                tool_call("t0", "text_to_speech", json!({"text": "Hello"})),
                text("done"),
            ],
        )],
        move |c| declare(c, &base),
        Arc::new(MediaRunner::default()),
    )
    .await;
    let (card, _) = run(&srv, "deny").await;
    assert!(card.is_some());
    assert!(tts.requests().is_empty());
}

#[tokio::test]
async fn speech_is_priced_per_character_from_the_declared_input_price() {
    let tts = http(|_| Reply::bytes("audio/mpeg", b"MP3".to_vec())).await;
    let base = tts.base.clone();
    let srv = start_with_runner(
        vec![(
            "go",
            vec![
                tool_call("t0", "text_to_speech", json!({"text": "Hello there"})),
                text("done"),
            ],
        )],
        move |c| {
            declare(c, &base);
            c.models.get_mut("speak").unwrap().price_input = Some(14.0);
        },
        Arc::new(MediaRunner::default()),
    )
    .await;
    run(&srv, "once").await;
    // 11 characters at 14 $ per million characters.
    assert_eq!(ledger_of(&srv, "speak").await, Some((0, 0, 154_000)));
}

/// A cloned voice goes to OpenRouter, outside the declared models: the data levels apply to it too.
#[tokio::test]
async fn a_cloned_voice_is_refused_when_its_provider_may_not_receive_the_data() {
    let tts = http(|_| Reply::bytes("audio/mpeg", b"MP3-DATA".to_vec())).await;
    let runner = Arc::new(MediaRunner::default());
    let base = tts.base.clone();
    let srv = start_with_runner(
        vec![(
            "go",
            vec![
                tool_call(
                    "t0",
                    "text_to_speech",
                    json!({"text": "Hello there", "voice": "mine"}),
                ),
                text("done"),
            ],
        )],
        move |c| {
            declare(c, &base);
            c.providers.insert(
                "openrouter".into(),
                ProviderEntry {
                    kind: "openai-compatible".into(),
                    base_url: format!("{base}/v1"),
                    api_key_env: "TTS_TOOL_KEY".into(),
                    ..Default::default()
                },
            );
            let levels = &mut c.data_levels;
            levels
                .providers
                .insert("default".into(), Level::Confidential);
            levels.providers.insert("mouth".into(), Level::Confidential);
            levels.agents.insert("default".into(), Level::Confidential);
        },
        runner,
    )
    .await;
    let (_, out) = run(&srv, "once").await;
    assert!(out[0].contains("may not be sent"), "{out:?}");
    assert!(tts.requests().is_empty());
}
