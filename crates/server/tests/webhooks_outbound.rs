//! Webhooks sortants (serveur local factice, aucun accès réseau). Cas portés de
//! `tests/agent/test_outbound_webhooks.py`.
#![cfg(unix)]

mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::Router;
use neo_server::log::Logger;
use neo_server::webhooks::{hmac_sha256_hex, Webhooks};
use neo_store::service_config::{WebhookSettings, WebhookTarget};
use neo_tools::daemon::web::fetch::Policy;
use serde_json::{json, Value};
use support::*;

#[derive(Clone, Default)]
struct Srv1 {
    seen: Arc<Mutex<Vec<(HeaderMap, String)>>>,
    /// Statuts rendus dans l'ordre (le dernier se répète).
    script: Arc<Mutex<Vec<u16>>>,
    delay: Arc<Mutex<Duration>>,
}

async fn handler(
    State(s): State<Srv1>,
    h: HeaderMap,
    body: Bytes,
) -> (StatusCode, HeaderMap, String) {
    let n = {
        let mut g = s.seen.lock().unwrap();
        g.push((h, String::from_utf8_lossy(&body).into_owned()));
        g.len()
    };
    let d = *s.delay.lock().unwrap();
    if !d.is_zero() {
        tokio::time::sleep(d).await;
    }
    let code = {
        let sc = s.script.lock().unwrap();
        *sc.get(n - 1).or(sc.last()).unwrap_or(&200)
    };
    let mut hm = HeaderMap::new();
    if code == 302 {
        hm.insert("location", "http://127.0.0.1:1/x".parse().unwrap());
    }
    (StatusCode::from_u16(code).unwrap(), hm, String::new())
}

async fn server(script: &[u16]) -> (SocketAddr, Srv1) {
    let s = Srv1 {
        script: Arc::new(Mutex::new(script.to_vec())),
        ..Srv1::default()
    };
    let app = Router::new()
        .route("/hook", post(handler))
        .with_state(s.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    (addr, s)
}

fn target(addr: SocketAddr, events: &[&str], secret_env: &str, excerpt: bool) -> WebhookTarget {
    WebhookTarget {
        id: "ops".into(),
        url: format!("http://{addr}/hook"),
        events: events.iter().map(|e| (*e).to_owned()).collect(),
        secret_env: secret_env.into(),
        include_excerpt: excerpt,
    }
}

type Lines = Arc<Mutex<Vec<String>>>;

fn hooks(cfg: WebhookSettings, addr: SocketAddr, home: &std::path::Path) -> (Webhooks, Lines) {
    let lines: Lines = Arc::default();
    let l2 = lines.clone();
    let log = Logger::with_sink(move |l| l2.lock().unwrap().push(l.to_owned()));
    let w = Webhooks::for_tests(
        &cfg,
        home,
        log,
        Policy::exempt_for_tests(vec![addr]),
        Duration::from_millis(20),
    );
    (w, lines)
}

fn cfg(t: WebhookTarget) -> WebhookSettings {
    WebhookSettings {
        targets: vec![t],
        ..WebhookSettings::default()
    }
}

// U: test_delivery_with_hmac_signature / test_delivery_id_matches_header_and_body
#[tokio::test]
async fn deliveries_are_signed_over_the_raw_body_with_a_secret_by_name() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".env"), "WH_SECRET_TEST=topsecret-value\n").unwrap();
    let (addr, s) = server(&[200]).await;
    let (w, lines) = hooks(
        cfg(target(addr, &["turn.failed"], "WH_SECRET_TEST", false)),
        addr,
        home.path(),
    );
    w.notify(
        "turn.failed",
        json!({"session_id": "s1", "class": "model"}),
        Some("conversation text"),
    );
    assert!(w.flush(Duration::from_secs(5)).await);
    let seen = s.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let (h, body) = &seen[0];
    let sig = hmac_sha256_hex(b"topsecret-value", body.as_bytes());
    assert_eq!(h["x-neo-signature-256"], format!("sha256={sig}").as_str());
    let doc: Value = serde_json::from_str(body).unwrap();
    assert_eq!(h["x-neo-delivery"], doc["delivery_id"].as_str().unwrap());
    assert_eq!(h["x-neo-event"], "turn.failed");
    assert_eq!(doc["event"], "turn.failed");
    assert_eq!(doc["data"], json!({"session_id": "s1", "class": "model"}));
    assert!(doc["timestamp"].as_u64().unwrap() > 1_600_000_000);
    // Identifiants seulement : ni extrait, ni secret.
    assert!(
        doc.get("excerpt").is_none()
            && !body.contains("conversation text")
            && !body.contains("topsecret")
    );
    // Le journal : cible, événement, hôte ; jamais l'URL, le corps ou le secret.
    let log = lines.lock().unwrap().join("\n");
    assert!(
        log.contains("target=ops") && log.contains("event=turn.failed"),
        "{log}"
    );
    assert!(
        !log.contains("/hook") && !log.contains("topsecret") && !log.contains("s1"),
        "{log}"
    );
}

// U: test_unsigned_delivery_has_no_signature_header / test_unset_secret_env_means_unsigned (durci)
#[tokio::test]
async fn no_secret_means_unsigned_but_a_declared_missing_secret_means_no_delivery() {
    let home = tempfile::tempdir().unwrap();
    let (addr, s) = server(&[200]).await;
    let (w, _) = hooks(
        cfg(target(addr, &["turn.failed"], "", false)),
        addr,
        home.path(),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    assert!(s.seen.lock().unwrap()[0]
        .0
        .get("x-neo-signature-256")
        .is_none());
    let (addr2, s2) = server(&[200]).await;
    let (w, lines) = hooks(
        cfg(target(addr2, &["turn.failed"], "WH_NEVER_SET_ZZZ", false)),
        addr2,
        home.path(),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    assert!(
        s2.seen.lock().unwrap().is_empty(),
        "never sent unsigned by accident"
    );
    assert_eq!(
        w.stats()
            .abandoned
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert!(lines.lock().unwrap().join("\n").contains("secret_missing"));
}

// U: test_matcher_filters / events filtrés
#[tokio::test]
async fn only_subscribed_events_are_sent() {
    let home = tempfile::tempdir().unwrap();
    let (addr, s) = server(&[200]).await;
    let (w, _) = hooks(
        cfg(target(addr, &["turn.failed"], "", false)),
        addr,
        home.path(),
    );
    w.notify("cron.run_finished", json!({}), None);
    w.notify("kanban.task_done", json!({}), None);
    assert!(w.flush(Duration::from_secs(2)).await);
    assert!(s.seen.lock().unwrap().is_empty());
}

// U: test_4xx_not_retried / test_5xx_retried_once (ici : jusqu'à max_attempts)
#[tokio::test]
async fn a_4xx_is_not_retried_and_a_5xx_is_retried_with_backoff_then_dropped() {
    let home = tempfile::tempdir().unwrap();
    let (addr, s) = server(&[400]).await;
    let (w, _) = hooks(
        cfg(target(addr, &["turn.failed"], "", false)),
        addr,
        home.path(),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    assert_eq!(s.seen.lock().unwrap().len(), 1);
    let (addr, s) = server(&[503]).await;
    let (w, _) = hooks(
        cfg(target(addr, &["turn.failed"], "", false)),
        addr,
        home.path(),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    assert_eq!(s.seen.lock().unwrap().len(), 3, "max_attempts = 3");
    assert_eq!(
        w.stats()
            .abandoned
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    // 503 puis 200 : livré à la deuxième tentative, même identifiant de livraison.
    let (addr, s) = server(&[503, 200]).await;
    let (w, _) = hooks(
        cfg(target(addr, &["turn.failed"], "", false)),
        addr,
        home.path(),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    let seen = s.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0["x-neo-delivery"], seen[1].0["x-neo-delivery"]);
    assert_eq!(
        w.stats()
            .delivered
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
}

// U: test_redirect_not_followed
#[tokio::test]
async fn a_redirect_is_not_followed() {
    let home = tempfile::tempdir().unwrap();
    let (addr, s) = server(&[302]).await;
    let (w, _) = hooks(
        cfg(target(addr, &["turn.failed"], "", false)),
        addr,
        home.path(),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    assert_eq!(
        s.seen.lock().unwrap().len(),
        1,
        "no second request, the signed body goes nowhere else"
    );
}

// U: test_connection_error_does_not_raise
#[tokio::test]
async fn a_dead_target_is_retried_then_abandoned_without_panic() {
    let home = tempfile::tempdir().unwrap();
    // A target that hangs up on every connection. Its port stays held: once released, a test running
    // beside this one could get it for its own server, and receive these deliveries.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || l.incoming().for_each(drop));
    let (w, lines) = hooks(
        cfg(target(addr, &["turn.failed"], "", false)),
        addr,
        home.path(),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(10)).await);
    assert_eq!(
        w.stats()
            .abandoned
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert_eq!(
        w.stats().retried.load(std::sync::atomic::Ordering::Relaxed),
        2
    );
    assert!(
        !lines
            .lock()
            .unwrap()
            .join("\n")
            .contains(&addr.port().to_string()),
        "no URL in the journal"
    );
}

#[tokio::test]
async fn the_excerpt_is_opt_in_redacted_and_clipped_and_the_body_is_bounded() {
    let home = tempfile::tempdir().unwrap();
    let (addr, s) = server(&[200]).await;
    let long = format!("password: hunter2hunter2hunter2 {}", "word ".repeat(100));
    let (w, _) = hooks(
        cfg(target(addr, &["kanban.task_done"], "", true)),
        addr,
        home.path(),
    );
    w.notify("kanban.task_done", json!({"task_id": "t1"}), Some(&long));
    assert!(w.flush(Duration::from_secs(5)).await);
    let doc: Value = serde_json::from_str(&s.seen.lock().unwrap()[0].1).unwrap();
    let ex = doc["excerpt"].as_str().unwrap();
    assert!(ex.chars().count() <= 200 && !ex.contains("hunter2"), "{ex}");
    // Un corps trop grand : l'enveloppe seule, marquée tronquée.
    let (addr, s) = server(&[200]).await;
    let mut c = cfg(target(addr, &["turn.failed"], "", false));
    c.max_body_bytes = 512;
    let (w, _) = hooks(c, addr, home.path());
    w.notify("turn.failed", json!({"big": "x".repeat(2000)}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    let doc: Value = serde_json::from_str(&s.seen.lock().unwrap()[0].1).unwrap();
    assert_eq!(doc["truncated"], true);
    assert!(doc.get("data").is_none());
}

#[tokio::test]
async fn the_queue_is_bounded_and_never_blocks_the_caller() {
    let home = tempfile::tempdir().unwrap();
    let (addr, s) = server(&[200]).await;
    *s.delay.lock().unwrap() = Duration::from_millis(300);
    let mut c = cfg(target(addr, &["turn.failed"], "", false));
    c.queue_size = 16;
    let (w, _) = hooks(c, addr, home.path());
    let t = std::time::Instant::now();
    for _ in 0..200 {
        w.notify("turn.failed", json!({}), None);
    }
    // Waiting for the queue would take 55 s (300 ms for each of the 184 that find it full).
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(
        w.stats()
            .queue_dropped
            .load(std::sync::atomic::Ordering::Relaxed)
            > 100
    );
    assert!(w.flush(Duration::from_secs(20)).await);
}

#[tokio::test]
async fn production_policy_refuses_private_addresses_and_plain_http() {
    let home = tempfile::tempdir().unwrap();
    let (addr, s) = server(&[200]).await;
    // La politique de production (hôte déclaré seul, adresses publiques) : jamais la boucle locale.
    let c = cfg(target(addr, &["turn.failed"], "", false));
    let lines: Lines = Arc::default();
    let l2 = lines.clone();
    let w = Webhooks::for_tests(
        &c,
        home.path(),
        Logger::with_sink(move |l| l2.lock().unwrap().push(l.to_owned())),
        Policy::strict_for_hosts(vec!["127.0.0.1".into()]),
        Duration::from_millis(5),
    );
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    assert!(s.seen.lock().unwrap().is_empty());
    assert!(
        lines.lock().unwrap().join("\n").contains("reason=blocked"),
        "{:?}",
        lines.lock().unwrap()
    );
    // from_config : http refusé même si la config avait été éditée à la main sans validation.
    let w = Webhooks::from_config(&c, home.path(), Logger::with_sink(|_| {})).unwrap();
    w.notify("turn.failed", json!({}), None);
    assert!(w.flush(Duration::from_secs(5)).await);
    assert!(s.seen.lock().unwrap().is_empty());
    // Aucune cible : aucun service (rien ne sort).
    assert!(
        Webhooks::from_config(&WebhookSettings::default(), home.path(), Logger::stderr()).is_none()
    );
}

// ------------------------------------------------------------------ événements du serveur

#[tokio::test]
async fn a_failed_turn_and_a_pending_approval_are_notified_with_identifiers_only() {
    let (addr, s) = server(&[200]).await;
    let srv = start(vec![
        ("boom", vec![neo_testkit::Scripted::Status(400)]),
        (
            "go",
            vec![tool_call("w1", "write_file", write("a.txt")), text("done")],
        ),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    let (w, _) = hooks(
        cfg(target(addr, &["turn.failed", "approval.pending"], "", true)),
        addr,
        home.path(),
    );
    let w = Arc::new(w);
    srv.state.sessions.webhooks.set(w.clone()).ok();
    srv.state.sessions.interaction.set_webhooks(Some(w.clone()));
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "boom secret words"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    assert!(w.flush(Duration::from_secs(5)).await);
    {
        let seen = s.seen.lock().unwrap();
        let doc: Value = serde_json::from_str(&seen[0].1).unwrap();
        assert_eq!(doc["event"], "turn.failed");
        assert_eq!(doc["data"]["session_id"], stored.as_str());
        assert!(
            !seen[0].1.contains("secret words"),
            "no conversation content"
        );
        assert!(
            doc.get("excerpt").is_none(),
            "no excerpt for a turn failure"
        );
    }
    let (rt2, stored2) = create(&mut c).await;
    send(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt2, "text": "go"}),
    )
    .await;
    read_until(&mut c, is_card).await;
    assert!(w.flush(Duration::from_secs(5)).await);
    let seen = s.seen.lock().unwrap();
    let last: Value = serde_json::from_str(&seen.last().unwrap().1).unwrap();
    assert_eq!(last["event"], "approval.pending");
    assert_eq!(last["data"]["session_id"], stored2.as_str());
    assert!(last["data"]["card_id"]
        .as_str()
        .unwrap()
        .starts_with("srq-"));
    assert!(
        !seen.last().unwrap().1.contains("a.txt"),
        "never the command or the arguments"
    );
}

#[tokio::test]
async fn a_finished_subagent_is_notified_with_ids_and_status() {
    let (addr, s) = server(&[200]).await;
    let srv = start(vec![
        ("child W", vec![text("child output text")]),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child W"}])),
                text("Dispatched."),
                text("All done."),
            ],
        ),
    ])
    .await;
    let home = tempfile::tempdir().unwrap();
    let (w, _) = hooks(
        cfg(target(addr, &["subagent.finished"], "", false)),
        addr,
        home.path(),
    );
    let w = Arc::new(w);
    srv.state.sessions.webhooks.set(w.clone()).ok();
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit(&mut c, &rt).await;
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    assert!(w.flush(Duration::from_secs(5)).await);
    let seen = s.seen.lock().unwrap();
    let doc: Value = serde_json::from_str(&seen[0].1).unwrap();
    assert_eq!(doc["event"], "subagent.finished");
    assert_eq!(doc["data"]["status"], "completed");
    assert_eq!(doc["data"]["session_id"], stored.as_str());
    assert!(!seen[0].1.contains("child output text") && !seen[0].1.contains("child W"));
}
