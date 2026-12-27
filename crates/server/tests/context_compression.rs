//! Créneaux auxiliaires, métadonnées de modèle, compression automatique, titres, usage.
mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::aux_model::{resolve_slot, slot_target, validate_slot, AuxSource, SlotInput};
use neo_server::router;
use neo_store::config::{Config, ModelEntry, ProviderEntry};
use neo_store::{NewMessage, Role, SessionId};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn cfg() -> Config {
    let mut c = Config::default();
    c.llm.model = "main-id".into();
    c.providers.insert(
        "groq".into(),
        ProviderEntry {
            base_url: "https://api.groq.com/openai/v1".into(),
            api_key_env: "G".into(),
            ..Default::default()
        },
    );
    c.models.insert(
        "fast".into(),
        ModelEntry {
            provider: "groq".into(),
            model: "llama-8b".into(),
            ..Default::default()
        },
    );
    c
}
fn slot<'a>(p: &'a str, m: &'a str, b: &'a str) -> SlotInput<'a> {
    SlotInput {
        provider: p,
        model: m,
        base_url: b,
        reasoning_effort: "",
    }
}

// ---- resolve_aux_model (auxiliary_client : « auto » suit le modèle principal)

#[test]
fn auto_slot_follows_the_main_model() {
    let c = cfg();
    for s in [
        json!(null),
        json!({}),
        json!({"provider": "auto", "model": ""}),
        json!({"provider": "", "model": ""}),
    ] {
        let r = resolve_slot(&c, &s, "main-id");
        assert_eq!(
            (r.model.as_str(), r.source),
            ("main-id", AuxSource::Main),
            "{s}"
        );
    }
}

#[test]
fn a_declared_slot_resolves_to_its_alias() {
    let c = cfg();
    for s in [
        json!({"provider": "groq", "model": "fast"}),
        json!({"provider": "groq", "model": "llama-8b"}),
        json!({"provider": "auto", "model": "fast"}),
        json!({"provider": "groq", "model": ""}),
    ] {
        let r = resolve_slot(&c, &s, "main-id");
        assert_eq!(
            (r.model.as_str(), r.source),
            ("fast", AuxSource::Slot),
            "{s}"
        );
    }
    let r = resolve_slot(
        &c,
        &json!({"provider": "groq", "model": "fast", "reasoning_effort": "low"}),
        "m",
    );
    assert_eq!(r.reasoning_effort.as_deref(), Some("low"));
}

#[test]
fn an_invalid_or_stale_slot_falls_back_to_main() {
    let c = cfg();
    for s in [
        json!({"provider": "nope", "model": "fast"}),
        json!({"provider": "groq", "model": "ghost"}),
        json!({"provider": "default", "model": "fast"}),
        json!({"provider": "groq", "model": "fast", "base_url": "https://evil.example/v1"}),
    ] {
        assert_eq!(
            resolve_slot(&c, &s, "main-id").source,
            AuxSource::Main,
            "{s}"
        );
    }
}

#[test]
fn a_slot_can_only_name_declared_models_and_endpoints() {
    let c = cfg();
    assert!(validate_slot(&c, &slot("groq", "fast", "")).is_ok());
    assert!(validate_slot(&c, &slot("groq", "fast", "https://api.groq.com/openai/v1/")).is_ok());
    assert!(validate_slot(&c, &slot("auto", "", "")).is_ok());
    assert!(validate_slot(&c, &slot("groq", "fast", "http://169.254.169.254/")).is_err());
    assert!(validate_slot(&c, &slot("custom", "x", "https://evil.example")).is_err());
    assert!(validate_slot(&c, &slot("groq", "gpt-9", "")).is_err());
    assert!(validate_slot(
        &c,
        &SlotInput {
            reasoning_effort: "turbo",
            ..slot("groq", "fast", "")
        }
    )
    .is_err());
    assert!(validate_slot(
        &c,
        &SlotInput {
            reasoning_effort: "high",
            ..slot("groq", "fast", "")
        }
    )
    .is_ok());
    assert_eq!(slot_target(&c, &slot("", "", "")).unwrap(), None);
}

// ---- REST

async fn rest(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let st = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn declare(c: &mut Config) {
    c.models.insert(
        "fast".into(),
        ModelEntry {
            provider: "default".into(),
            model: "fast-id".into(),
            context_window: Some(32_000),
            max_output_tokens: Some(2048),
            supports_vision: Some(true),
            ..Default::default()
        },
    );
    c.models.insert(
        "default".into(),
        ModelEntry {
            provider: "default".into(),
            model: "fake-model".into(),
            context_window: Some(8_000),
            ..Default::default()
        },
    );
}

#[tokio::test]
async fn model_info_reports_the_resolved_metadata() {
    let srv = start_with(vec![], declare).await;
    let (st, i) = rest(&srv, "GET", "/api/model/info", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        (
            i["effective_context_length"].as_u64(),
            i["config_context_length"].as_u64()
        ),
        (Some(8000), Some(8000))
    );
    assert_eq!(i["context_source"], "config");
    assert_eq!(i["capabilities"]["context_window"], 8000);
    // sans déclaration : la table puis 128 000
    let srv = start_with(vec![], |c| c.llm.model = "openai/gpt-4.1".into()).await;
    let (_, i) = rest(&srv, "GET", "/api/model/info", None).await;
    assert_eq!(
        (
            i["effective_context_length"].as_u64(),
            i["context_source"].as_str()
        ),
        (Some(1_047_576), Some("table"))
    );
    let srv = start(vec![]).await;
    let (_, i) = rest(&srv, "GET", "/api/model/info", None).await;
    assert_eq!(
        (
            i["effective_context_length"].as_u64(),
            i["context_source"].as_str()
        ),
        (Some(128_000), Some("default"))
    );
}

#[tokio::test]
async fn the_auxiliary_endpoint_refuses_undeclared_targets() {
    let srv = start_with(vec![], declare).await;
    let set = |b: Value| rest(&srv, "POST", "/api/model/set", Some(b));
    let ok =
        set(json!({"scope":"auxiliary","task":"compression","provider":"default","model":"fast"}))
            .await;
    assert_eq!(ok.0, StatusCode::OK, "{}", ok.1);
    for bad in [
        json!({"scope":"auxiliary","task":"compression","provider":"default","model":"ghost"}),
        json!({"scope":"auxiliary","task":"compression","provider":"evil","model":"fast"}),
        json!({"scope":"auxiliary","task":"compression","provider":"default","model":"fast","base_url":"https://evil.example/v1"}),
        json!({"scope":"auxiliary","task":"compression","provider":"default","model":"fast","reasoning_effort":"warp"}),
    ] {
        assert_eq!(set(bad.clone()).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    // un refus ne change rien ; « auto » remet le créneau au modèle principal
    let (_, aux) = rest(&srv, "GET", "/api/model/auxiliary", None).await;
    let row = aux["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task"] == "compression")
        .unwrap()
        .clone();
    assert_eq!(row["model"], "fast");
    assert_eq!(
        set(json!({"scope":"auxiliary","task":"compression","provider":"auto","model":""}))
            .await
            .0,
        StatusCode::OK
    );
}

// ---- compression automatique de bout en bout

async fn say(srv: &Srv, stored: &str, role: Role, text: &str) {
    srv.state
        .store
        .append_message(
            &SessionId(stored.into()),
            NewMessage {
                role,
                content: text.into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
}

async fn long_chat(srv: &Srv, c: &mut Client, turns: usize) -> (String, String) {
    let (rt, stored) = create(c).await;
    for i in 0..turns {
        say(
            srv,
            &stored,
            Role::User,
            &format!("question {i} {} TAILMARK{i}", "w".repeat(3000)),
        )
        .await;
        say(srv, &stored, Role::Assistant, &format!("answer {i}")).await;
    }
    (rt, stored)
}

async fn prompt(c: &mut Client, rt: &str, text: &str) -> Vec<Value> {
    send_prompt(c, rt, text).await;
    read_until(c, |f| {
        is_event(f, "message.complete") || is_event(f, "error")
    })
    .await
}
async fn send_prompt(c: &mut Client, rt: &str, text: &str) {
    support::send(
        c,
        50,
        "prompt.submit",
        json!({"session_id": rt, "text": text}),
    )
    .await;
}

fn status_kinds(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| is_event(f, "status.update"))
        .map(|f| f["params"]["payload"]["kind"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn an_oversized_session_is_compressed_with_the_aux_model_and_the_app_is_told() {
    let srv = start_with(
        vec![
            ("Conversation to summarize", vec![text("SUMMARY BY AUX")]),
            ("SUMMARY BY AUX", vec![text("final reply")]),
        ],
        declare,
    )
    .await;
    // le créneau `compression` désigne `fast` (fast-id) : le résumé part avec ce modèle
    assert_eq!(rest(&srv, "POST", "/api/model/set", Some(json!({"scope":"auxiliary","task":"compression","provider":"default","model":"fast"}))).await.0, StatusCode::OK);
    let mut c = connect(&srv).await;
    let (rt, stored) = long_chat(&srv, &mut c, 8).await;
    let frames = prompt(&mut c, &rt, "the real question").await;
    let kinds = status_kinds(&frames);
    assert_eq!(kinds, ["compacting", "compacted"], "{frames:#?}");
    let compacted = frames
        .iter()
        .rfind(|f| is_event(f, "status.update"))
        .unwrap();
    assert!(compacted["params"]["payload"]["text"]
        .as_str()
        .unwrap()
        .starts_with('\u{2713}'));
    let summary_req = &srv.fake.requests_for("Conversation to summarize")[0];
    assert_eq!(summary_req["model"], "fast-id");
    let rows = srv
        .state
        .store
        .load_messages(&SessionId(stored.clone()))
        .await
        .unwrap();
    assert_eq!(rows[0].display_kind.as_deref(), Some("hidden"));
    assert!(rows[0].content.contains("SUMMARY BY AUX"));
    // l'appel principal a le résumé, jamais les vieux tours
    let main = &srv.fake.requests_for("SUMMARY BY AUX")[0];
    assert!(!main["messages"].to_string().contains("question 0"));
    // usage : compteur de compressions et jauge dans session.info
    let u = srv
        .state
        .store
        .session_usage(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(u.compressions, 1);
    let info = frames
        .iter()
        .rfind(|f| is_event(f, "message.complete"))
        .unwrap();
    assert_eq!(info["params"]["payload"]["usage"]["compressions"], 1);
    assert_eq!(info["params"]["payload"]["usage"]["context_max"], 8000);
}

#[tokio::test]
async fn compression_can_be_turned_off_and_short_chats_are_left_alone() {
    let srv = start_with(vec![("question", vec![text("reply")])], |c| {
        declare(c);
        c.compression.enabled = false;
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = long_chat(&srv, &mut c, 8).await;
    let frames = prompt(&mut c, &rt, "a question").await;
    assert!(status_kinds(&frames).is_empty());
    assert!(srv
        .fake
        .requests_for("Conversation to summarize")
        .is_empty());
    let srv = start_with(vec![("hello", vec![text("reply")])], declare).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = prompt(&mut c, &rt, "hello").await;
    assert!(status_kinds(&frames).is_empty());
}

/// Half a summary would replace the messages it does not cover.
#[tokio::test]
async fn a_summary_cut_at_the_output_limit_leaves_the_conversation_whole() {
    let cut = || neo_testkit::Scripted::OutputLimit {
        text: "HALF A SUMMARY ".into(),
        calls: vec![],
    };
    let srv = start_with(
        vec![
            ("Conversation to summarize", vec![cut(), cut(), cut()]),
            ("TAILMARK0", vec![text("final reply")]),
        ],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = long_chat(&srv, &mut c, 8).await;
    let frames = prompt(&mut c, &rt, "the real question").await;
    let done = frames
        .iter()
        .rfind(|f| is_event(f, "message.complete"))
        .unwrap();
    assert_eq!(done["params"]["payload"]["text"], "final reply");
    assert_eq!(srv.fake.requests_for("Conversation to summarize").len(), 3);
    let id = SessionId(stored);
    let rows = srv.state.store.load_messages(&id).await.unwrap();
    assert!(rows[0].content.starts_with("question 0"));
    assert!(rows.iter().all(|m| !m.content.contains("HALF A SUMMARY")));
    let usage = srv.state.store.session_usage(&id).await.unwrap();
    assert_eq!(usage.compressions, 0);
}

#[tokio::test]
async fn a_failing_summary_model_lets_the_turn_finish() {
    // aucun script pour le résumé : HTTP 500
    let srv = start_with(vec![("TAILMARK0", vec![text("final reply")])], declare).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = long_chat(&srv, &mut c, 8).await;
    let frames = prompt(&mut c, &rt, "the real question").await;
    let done = frames
        .iter()
        .rfind(|f| is_event(f, "message.complete"))
        .unwrap();
    assert_eq!(done["params"]["payload"]["status"], "complete");
    assert_eq!(status_kinds(&frames), ["compacting", "compacted"]); // la fin du « compacting » de l'app
    let w = frames
        .iter()
        .rfind(|f| is_event(f, "status.update"))
        .unwrap();
    assert!(w["params"]["payload"]["text"]
        .as_str()
        .unwrap()
        .starts_with('\u{26A0}'));
    assert_eq!(
        srv.state
            .store
            .session_usage(&SessionId(stored))
            .await
            .unwrap()
            .compressions,
        0
    );
}

#[tokio::test]
async fn session_info_and_breakdown_use_the_model_window() {
    let srv = start_with(vec![("hi", vec![text("hello")])], declare).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    prompt(&mut c, &rt, "hi").await;
    let r = call(
        &mut c,
        60,
        "session.context_breakdown",
        json!({"session_id": rt}),
    )
    .await;
    let b = &r["result"];
    assert_eq!(b["context_max"], 8000);
    assert_eq!(b["context_max_source"], "config");
    assert!(b["context_used"].as_u64().unwrap() > 0);
    let r = call(&mut c, 61, "session.resume", json!({"session_id": stored})).await;
    let u = &r["result"]["info"]["usage"];
    assert!(
        u["calls"].as_u64().unwrap() >= 1 && u["input"].as_u64().unwrap() > 0,
        "{u}"
    );
    assert_eq!(u["context_max"], 8000);
}

// ---- titres

#[tokio::test]
async fn the_title_slot_names_the_session_with_the_aux_model() {
    let srv = start_with(
        vec![(
            "recycle",
            vec![
                text("{\"title\": \"Recycle glass jars\"}"),
                text("{\"title\": \"Recycle glass jars\"}"),
            ],
        )],
        declare,
    )
    .await;
    rest(&srv, "POST", "/api/model/set", Some(json!({"scope":"auxiliary","task":"title_generation","provider":"default","model":"fast"}))).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    send_prompt(&mut c, &rt, "recycle all my glass jars please").await;
    let frames = read_until(&mut c, |f| {
        is_event(f, "session.title") && f["params"]["payload"]["title"] == "Recycle glass jars"
    })
    .await;
    assert!(frames.iter().any(|f| is_event(f, "session.title")));
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("Recycle glass jars"));
    assert!(srv
        .fake
        .requests_for("recycle all")
        .iter()
        .any(|r| r["model"] == "fast-id"));
}

#[tokio::test]
async fn without_a_title_slot_the_derived_title_stays_and_no_call_is_made() {
    let srv = start_with(vec![("recycle", vec![text("ok")])], declare).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    prompt(&mut c, &rt, "recycle all my glass jars please").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(
        rec.title.as_deref(),
        Some("recycle all my glass jars please")
    );
    assert!(srv.fake.requests_for("You name chat sessions").is_empty());
}

/// What the client is told, and what a later reading of the conversation finds.
#[tokio::test]
async fn a_reply_that_stays_incomplete_is_marked_for_the_client_and_in_the_store() {
    let cut = |t: &str| neo_testkit::Scripted::OutputLimit {
        text: t.into(),
        calls: vec![],
    };
    let srv = start_with(vec![("hello", vec![cut("a"), cut("b"), cut("c")])], declare).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = prompt(&mut c, &rt, "hello").await;
    let done = &frames
        .iter()
        .rfind(|f| is_event(f, "message.complete"))
        .unwrap()["params"]["payload"];
    assert_eq!(done["text"], "abc");
    assert_eq!(done["status"], "complete");
    assert_eq!(done["finish_reason"], "length");
    let (code, v) = rest(
        &srv,
        "GET",
        &format!("/api/sessions/{stored}/messages"),
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let last = v["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last["finish_reason"], "length");
    assert_eq!(last["display_kind"], "cut");
}
