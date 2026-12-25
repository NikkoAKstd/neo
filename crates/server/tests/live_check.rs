//! The real try of the accounts (`GET` and `POST /api/doctor/live`): models, calendar, mailbox and voice, against local
//! providers. The forges are in `code_gitlab.rs`.
#![cfg(unix)]

mod a4w;
mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use a4w::{http, ledger_of, Reply};
use axum::body::Body;
use axum::http::{header, Request};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{write_secret, Config, ModelEntry, ProviderEntry};
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const LIVE: &str = "/api/doctor/live";

async fn api(srv: &Srv, method: &str, uri: &str, body: Value) -> (u16, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn attempt(srv: &Srv, id: &str) -> Value {
    let (st, v) = api(srv, "POST", LIVE, json!({ "id": id })).await;
    assert_eq!(st, 200, "{id}: {v}");
    assert_eq!(v["id"], id);
    v
}

fn model(c: &mut Config, provider: &str, alias: &str) {
    c.models.insert(
        alias.into(),
        ModelEntry {
            provider: provider.into(),
            model: format!("{alias}-id"),
            price_input: Some(1.0),
            price_output: Some(1.0),
            ..Default::default()
        },
    );
}

fn refused(status: u16) -> Scripted {
    Scripted::Error {
        status,
        body: json!({"error": {"message": "tools are not supported"}}).to_string(),
    }
}

#[tokio::test]
async fn each_model_answers_a_question_and_its_cost_is_counted() {
    let routes = vec![
        ("model:good-id", vec![tool_call("a", "ping", json!({}))]),
        ("model:chatty-id", vec![text("pong")]),
        ("model:plain-id", vec![refused(400), text("pong")]),
        ("model:locked-id", vec![refused(401)]),
    ];
    let srv = start_with(routes, |c| {
        for m in ["good", "chatty", "plain", "locked", "painter"] {
            model(c, "default", m);
        }
        c.routing.image = Some("painter".into());
    })
    .await;
    let (st, plan) = api(&srv, "GET", LIVE, Value::Null).await;
    assert_eq!(st, 200, "{plan}");
    let ids: Vec<&str> = plan["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    for m in ["model:good", "model:chatty", "model:plain", "model:locked"] {
        assert!(ids.contains(&m), "{plan}");
    }
    assert!(
        !ids.contains(&"model:painter") && !ids.contains(&"voice") && !ids.contains(&"mail"),
        "{plan}"
    );
    assert_eq!(plan["skipped"][0]["kind"], "image", "{plan}");
    assert_eq!(srv.fake.requests().len(), 0, "a plan calls nobody");

    let v = attempt(&srv, "model:good").await;
    assert_eq!(v["level"], "ok", "{v}");
    assert!(v["usd"].as_f64().unwrap() > 0.0, "{v}");
    assert!(ledger_of(&srv, "good").await.is_some());
    for m in ["chatty", "plain"] {
        let v = attempt(&srv, &format!("model:{m}")).await;
        assert_eq!(v["level"], "warn", "{v}");
        assert!(v["text"].as_str().unwrap().contains("did not call"), "{v}");
    }
    let v = attempt(&srv, "model:locked").await;
    assert_eq!(v["level"], "fail", "{v}");
    assert!(v["text"].as_str().unwrap().contains("credentials"), "{v}");

    // Only what the plan lists can be tried.
    for id in ["model:painter", "model:nobody", "", "mail"] {
        let (st, _) = api(&srv, "POST", LIVE, json!({ "id": id })).await;
        assert_eq!(st, 400, "{id}");
    }
}

#[tokio::test]
async fn the_voice_speaks_then_listens_to_itself() {
    let deaf = Arc::new(AtomicBool::new(false));
    let d = deaf.clone();
    let voice = http(move |r| match r.request_line().contains("/speech") {
        true => Reply::bytes("audio/mpeg", b"MP3-BYTES".to_vec()),
        false if d.load(Ordering::SeqCst) => Reply::json(json!({"text": "music"})),
        false => Reply::json(json!({"text": "bonjour ceci est un essai de la voix"})),
    })
    .await;
    let base = voice.base.clone();
    let srv = start_with(vec![], move |c| {
        c.providers.insert(
            "studio".into(),
            ProviderEntry {
                kind: "openai-compatible".into(),
                base_url: format!("{base}/v1"),
                api_key_env: "STUDIO_KEY".into(),
                ..Default::default()
            },
        );
        model(c, "studio", "mouth");
        model(c, "studio", "ears");
        c.routing.speech = Some("mouth".into());
        c.routing.voice = Some("ears".into());
        write_secret(&c.data_dir, "STUDIO_KEY", "sk-studio-SECRET").unwrap();
    })
    .await;
    let (_, plan) = api(&srv, "GET", LIVE, Value::Null).await;
    assert!(!plan.to_string().contains("model:mouth"), "{plan}");
    let v = attempt(&srv, "voice").await;
    assert_eq!(v["level"], "ok", "{v}");
    let seen = voice.requests();
    assert_eq!(seen.len(), 2);
    assert!(seen[1].body.contains("MP3-BYTES"), "it hears what it said");

    deaf.store(true, Ordering::SeqCst);
    let v = attempt(&srv, "voice").await;
    assert_eq!(v["level"], "warn", "{v}");
    assert!(v["text"].as_str().unwrap().contains("heard \"music\""));
}

#[tokio::test]
async fn a_calendar_is_read_again_and_its_address_never_shown() {
    let gone = Arc::new(AtomicBool::new(false));
    let g = gone.clone();
    let feed = http(move |_| match g.load(Ordering::SeqCst) {
        true => Reply::status(404, "gone"),
        false => {
            let day = (chrono::Utc::now() + chrono::Duration::days(1)).format("%Y%m%dT%H%M%SZ");
            let ics = format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:1\r\nDTSTART:{day}\r\nSUMMARY:Dentiste\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
            Reply::bytes("text/calendar", ics.into_bytes())
        }
    })
    .await;
    std::env::set_var(
        "NEO_VAULT_KEY",
        "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
    );
    let srv = start(vec![]).await;
    let url = format!("{}/private-5f1c2a9e.ics", feed.base);
    let add = json!({"name": "Perso", "url": url});
    let (st, v) = api(&srv, "POST", "/api/oracle/settings/calendars", add).await;
    assert_eq!(st, 200, "{v}");
    let id = format!("calendar:{}", v["calendar"]["id"].as_str().unwrap());
    let v = attempt(&srv, &id).await;
    assert_eq!(
        v["text"], "Perso: appointments in the next 7 days: 1",
        "{v}"
    );
    gone.store(true, Ordering::SeqCst);
    let v = attempt(&srv, &id).await;
    assert_eq!(v["level"], "fail", "{v}");
    assert!(v["text"].as_str().unwrap().contains("404"), "{v}");
    assert!(!v.to_string().contains("5f1c2a9e"), "{v}");
}
