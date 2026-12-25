//! La consolidation périodique de la mémoire : une revue PROPOSE une version plus courte, rien n'est écrit
//! sans accord, l'application sauvegarde l'ancien texte et refuse une proposition périmée.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::Engine;
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const MEMORY: &str = "profiles/default/memories/MEMORY.md";
const SEP: &str = "\n§\n";

async fn http(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let t = srv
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
        .header(header::AUTHORIZATION, format!("Bearer {t}"));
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
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn save(srv: &Srv, text: &str) {
    let url = format!(
        "data:text/plain;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    );
    let (s, _) = http(
        srv,
        "POST",
        "/api/files/upload",
        Some(json!({"path": MEMORY, "overwrite": true, "data_url": url})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

async fn read(srv: &Srv) -> String {
    let (_, v) = http(srv, "GET", &format!("/api/files/read?path={MEMORY}"), None).await;
    let url = v["data_url"].as_str().unwrap_or_default();
    let b64 = url.split_once(',').map_or("", |(_, b)| b);
    String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap_or_default(),
    )
    .unwrap()
}

fn notes() -> String {
    [
        "The main repo is neo-demo, branch main.",
        "Main repo: neo-demo (branch main).",
        "The user prefers short answers in French.",
        "Tests run with cargo test --no-fail-fast.",
    ]
    .join(SEP)
}

async fn srv_with_reply(reply: Value) -> Srv {
    start_with(
        vec![(
            "<memory>",
            vec![text(&reply.to_string()), text(&reply.to_string())],
        )],
        |c| {
            c.memory.consolidation.enabled = true;
            c.memory.consolidation.min_entries = 3;
        },
    )
    .await
}

#[tokio::test]
async fn a_review_proposes_and_an_approval_applies_after_a_backup() {
    let srv = srv_with_reply(json!({
        "entries": ["Main repo: neo-demo (branch main).", "The user prefers short answers in French.", "Tests run with cargo test --no-fail-fast."],
        "summary": "Merged the two notes about the repository."
    }))
    .await;
    save(&srv, &notes()).await;

    let (s, r) = http(&srv, "POST", "/api/memory/consolidation/run", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["proposed"], 1, "{r}");
    // Nothing is written yet.
    assert_eq!(read(&srv).await, notes());

    let (_, l) = http(&srv, "GET", "/api/memory/consolidation", None).await;
    let p = &l["proposals"][0];
    assert_eq!(
        (
            p["profile"].as_str(),
            p["target"].as_str(),
            p["stale"].as_bool()
        ),
        (Some("default"), Some("memory"), Some(false))
    );
    assert!(p["summary"].as_str().unwrap().contains("Merged"));

    let (s, _) = http(
        &srv,
        "POST",
        "/api/memory/consolidation/default/memory/approve",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let now = read(&srv).await;
    assert_eq!(entries(&now), 3);
    assert!(!now.contains("The main repo is neo-demo"));
    // The old text was saved first.
    let backups = std::fs::read_dir(srv._dir.path().join("memory-backups/default"))
        .unwrap()
        .count();
    assert_eq!(backups, 1);
    let (_, l) = http(&srv, "GET", "/api/memory/consolidation", None).await;
    assert!(l["proposals"].as_array().unwrap().is_empty());
}

fn entries(t: &str) -> usize {
    t.split(SEP).filter(|e| !e.trim().is_empty()).count()
}

#[tokio::test]
async fn a_proposal_goes_stale_when_the_memory_changes_and_a_reject_drops_it() {
    let srv = srv_with_reply(json!({"entries": ["Main repo: neo-demo.", "Short answers.", "cargo test."], "summary": "x"})).await;
    save(&srv, &notes()).await;
    http(&srv, "POST", "/api/memory/consolidation/run", None).await;
    save(
        &srv,
        &format!("{}{SEP}A new note written by hand.", notes()),
    )
    .await;

    let (_, l) = http(&srv, "GET", "/api/memory/consolidation", None).await;
    assert_eq!(l["proposals"][0]["stale"], true);
    let (s, _) = http(
        &srv,
        "POST",
        "/api/memory/consolidation/default/memory/approve",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert!(
        read(&srv).await.contains("A new note written by hand."),
        "the file is untouched"
    );

    // The stale proposal was dropped: a new review may propose again, and a reject removes it.
    http(&srv, "POST", "/api/memory/consolidation/run", None).await;
    let (s, _) = http(
        &srv,
        "POST",
        "/api/memory/consolidation/default/memory/reject",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = http(
        &srv,
        "POST",
        "/api/memory/consolidation/default/memory/reject",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_longer_or_unsafe_answer_proposes_nothing_and_a_short_file_is_not_reviewed() {
    let srv = srv_with_reply(
        json!({"entries": [notes(), "plus something added by the model"], "summary": "bigger"}),
    )
    .await;
    save(&srv, &notes()).await;
    let (_, r) = http(&srv, "POST", "/api/memory/consolidation/run", None).await;
    assert_eq!(
        (r["reviewed"].as_u64(), r["proposed"].as_u64()),
        (Some(1), Some(0)),
        "{r}"
    );
    save(&srv, "one\n§\ntwo").await;
    let (_, r) = http(&srv, "POST", "/api/memory/consolidation/run", None).await;
    assert_eq!(r["reviewed"], 0);
}

#[tokio::test]
async fn a_disabled_review_does_nothing() {
    let srv = start(vec![]).await;
    let (s, r) = http(&srv, "POST", "/api/memory/consolidation/run", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["skipped"], "consolidation disabled");
}
