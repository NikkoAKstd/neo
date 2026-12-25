//! Les notifications push de hermex : l'appairage (`/api/plugins/hermex-push/*`, adresse du relais
//! écrite par `PUT /api/env`) et l'envoi scellé d'une bannière à la fin d'un tour, vers un relais
//! de boucle locale.
#![cfg(unix)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

fn with_vault_key(cfg: &mut neo_store::config::Config) {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.key");
    fs::write(
        &path,
        base64::engine::general_purpose::STANDARD.encode([42u8; 32]),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    cfg.vault.key_file = path.to_string_lossy().into_owned();
    std::mem::forget(dir);
}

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

/// A relay on the loopback that keeps the request lines and bodies it receives.
async fn relay() -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let keep = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let keep = keep.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    if body.len() < len {
                        continue;
                    }
                    let line = head.lines().next().unwrap_or("").to_owned();
                    let json = serde_json::from_str(&body[..len]).unwrap_or(Value::Null);
                    keep.lock().unwrap().push((line, json));
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
                        )
                        .await;
                    return;
                }
            });
        }
    });
    (format!("http://{addr}"), seen)
}

#[tokio::test]
async fn pairing_waits_for_the_relay_then_hands_out_the_keys() {
    let srv = start_with(vec![], with_vault_key).await;
    let (st, v) = http(&srv, "GET", "/api/plugins/hermex-push/capabilities", None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(v["routes"]
        .as_array()
        .unwrap()
        .contains(&json!("GET /pairing")));
    assert!(v["plugin_version"].as_str().is_some());

    // The app reads the pairing first: 409 means « the relay is not set ».
    let (st, _) = http(&srv, "GET", "/api/plugins/hermex-push/pairing", None).await;
    assert_eq!(st, StatusCode::CONFLICT);

    // An address the relay could not be reached at safely is refused.
    let (st, _) = http(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": "HERMEX_PUSH_RELAY_URL", "value": "http://example.com"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, v) = http(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": "HERMEX_PUSH_RELAY_URL", "value": "https://relay.example.com/"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");

    let (st, p) = http(&srv, "GET", "/api/plugins/hermex-push/pairing", None).await;
    assert_eq!(st, StatusCode::OK, "{p}");
    assert_eq!(
        p["relay_url"],
        "https://relay.example.com/".trim_end_matches('/')
    );
    assert_eq!(p["platform"], "hermex");
    use base64::Engine;
    let key = base64::engine::general_purpose::STANDARD
        .decode(p["preview_key"].as_str().unwrap())
        .unwrap();
    assert_eq!(key.len(), 32);
    // The keys do not change from one read to the next.
    let (_, again) = http(&srv, "GET", "/api/plugins/hermex-push/pairing", None).await;
    assert_eq!(again["install_key"], p["install_key"]);

    // Removing the address closes the pairing again.
    let (st, _) = http(
        &srv,
        "DELETE",
        "/api/env",
        Some(json!({"key": "HERMEX_PUSH_RELAY_URL"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = http(&srv, "GET", "/api/plugins/hermex-push/pairing", None).await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_finished_turn_posts_a_sealed_banner_to_the_relay() {
    let srv = start_with(
        vec![("go", vec![Scripted::Text(vec!["all done".into()])])],
        with_vault_key,
    )
    .await;
    let (url, seen) = relay().await;
    let (st, _) = http(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": "HERMEX_PUSH_RELAY_URL", "value": url})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, p) = http(&srv, "GET", "/api/plugins/hermex-push/pairing", None).await;
    let install = p["install_key"].as_str().unwrap().to_owned();

    let mut c = connect(&srv).await;
    let (session, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": session, "text": "go"}),
    )
    .await;
    read_until(&mut c, is_idle).await;

    let mut waited = Duration::ZERO;
    while seen.lock().unwrap().is_empty() && waited < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(50)).await;
        waited += Duration::from_millis(50);
    }
    let got = seen.lock().unwrap().clone();
    assert!(!got.is_empty(), "the relay received nothing");
    for (line, _) in &got {
        assert!(
            line.starts_with(&format!("POST /installs/{install}/notify")),
            "{line}"
        );
    }
    // Nothing readable leaves the server: neither the reply nor the prompt.
    let all = serde_json::to_string(&got).unwrap();
    assert!(!all.contains("all done"), "{all}");
}

// ---- send_message: the user's own phone, and nothing else ----------------------------

fn tool_outputs(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| {
            let r = &f["params"]["payload"]["result"];
            r["output"]
                .as_str()
                .filter(|o| !o.is_empty())
                .or_else(|| r["error"].as_str())
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

#[tokio::test]
async fn send_message_reaches_only_the_paired_phone_and_refuses_everything_else() {
    let srv = start_with(
        vec![(
            "go",
            vec![
                tool_call("m0", "send_message", json!({"action": "list"})),
                tool_call(
                    "m1",
                    "send_message",
                    json!({"message": "build finished, key sk-abcdefghijklmnopqrstuvwxyz123456"}),
                ),
                tool_call(
                    "m2",
                    "send_message",
                    json!({"target": "telegram:12345", "message": "hi"}),
                ),
                tool_call("m3", "send_message", json!({"message": "x".repeat(600)})),
                tool_call("m4", "send_message", json!({})),
                Scripted::Text(vec!["[SILENT]".into()]),
            ],
        )],
        with_vault_key,
    )
    .await;
    let (url, seen) = relay().await;
    http(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": "HERMEX_PUSH_RELAY_URL", "value": url})),
    )
    .await;
    http(&srv, "GET", "/api/plugins/hermex-push/pairing", None).await;
    let mut c = connect(&srv).await;
    let (session, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": session, "text": "go"}),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let out = tool_outputs(&frames);
    assert_eq!(out.len(), 5, "{out:?}");
    assert!(
        out[0].contains("\"push\"") && out[0].contains("\"available\":true"),
        "{}",
        out[0]
    );
    assert!(out[1].contains("\"success\":true"), "{}", out[1]);
    assert!(
        out[2].contains("not reachable") && out[2].contains("messaging platforms"),
        "{}",
        out[2]
    );
    assert!(out[3].contains("too long"), "{}", out[3]);
    assert!(out[4].contains("message"), "{}", out[4]);
    // One sealed banner left (the reply banner is silenced); nothing readable in it.
    let mut waited = Duration::ZERO;
    while !seen
        .lock()
        .unwrap()
        .iter()
        .any(|(_, b)| b["kind"] == "reply")
        && waited < Duration::from_secs(10)
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
        waited += Duration::from_millis(50);
    }
    let got = seen.lock().unwrap().clone();
    // The progress updates are Live Activity events; the banner is the `reply` one (only ours).
    let banners: Vec<_> = got.iter().filter(|(_, b)| b["kind"] == "reply").collect();
    assert_eq!(banners.len(), 1, "{got:?}");
    let all = serde_json::to_string(&got).unwrap();
    assert!(
        !all.contains("build finished") && !all.contains("sk-abcdef"),
        "{all}"
    );
}

#[tokio::test]
async fn send_message_says_why_when_no_relay_is_set_and_is_bounded_per_conversation() {
    let calls: Vec<Scripted> = (0..12)
        .map(|i| {
            tool_call(
                &format!("m{i}"),
                "send_message",
                json!({"message": format!("note {i}")}),
            )
        })
        .chain(std::iter::once(Scripted::Text(vec!["done".into()])))
        .collect();
    let srv = start_with(vec![("go", calls)], with_vault_key).await;
    let mut c = connect(&srv).await;
    let (session, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": session, "text": "go"}),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let out = tool_outputs(&frames);
    assert!(out[0].contains("no push relay"), "{}", out[0]);
}

fn browser_keys() -> (String, String) {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    let rng = ring::rand::SystemRandom::new();
    let k =
        ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::ECDH_P256, &rng).unwrap();
    (
        URL_SAFE_NO_PAD.encode(k.compute_public_key().unwrap().as_ref()),
        URL_SAFE_NO_PAD.encode([7u8; 16]),
    )
}

#[tokio::test]
async fn web_push_hands_out_the_vapid_key_and_keeps_only_known_push_services() {
    let srv = start_with(vec![], with_vault_key).await;
    // Nobody is signed in: nothing is answered.
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .uri("/api/push/web")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let (st, v) = http(&srv, "GET", "/api/push/web", None).await;
    assert_eq!(st, StatusCode::OK);
    let key = v["public_key"].as_str().unwrap().to_owned();
    assert_eq!(key.len(), 87, "65 bytes, base64url without padding");
    assert_eq!(v["devices"], 0);
    // Stable across calls: a phone subscribed with it stays valid.
    let (_, again) = http(&srv, "GET", "/api/push/web", None).await;
    assert_eq!(again["public_key"], key);

    let (k, a) = browser_keys();
    let sub = |endpoint: &str| json!({"endpoint": endpoint, "keys": {"p256dh": k, "auth": a}});
    // The server never posts to a host the browser merely names.
    let (st, _) = http(
        &srv,
        "POST",
        "/api/push/web/subscribe",
        Some(sub("https://169.254.169.254/x")),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let bad =
        json!({"endpoint": "https://web.push.apple.com/x", "keys": {"p256dh": "AAAA", "auth": a}});
    let (st, _) = http(&srv, "POST", "/api/push/web/subscribe", Some(bad)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let ep = "https://web.push.apple.com/one";
    let (st, v) = http(&srv, "POST", "/api/push/web/subscribe", Some(sub(ep))).await;
    assert_eq!((st, &v["devices"]), (StatusCode::OK, &json!(1)));
    let (_, v) = http(&srv, "GET", "/api/push/web", None).await;
    assert_eq!(v["devices"], 1);
    // The subscription lives on disk, private to the server's user.
    let path = srv
        .state
        .config
        .data_dir
        .join("plugin-data/web-push/subscriptions.json");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // An unknown device cannot ask for a test.
    let other = json!({"endpoint": "https://web.push.apple.com/other"});
    let (st, _) = http(&srv, "POST", "/api/push/web/test", Some(other)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, v) = http(
        &srv,
        "POST",
        "/api/push/web/unsubscribe",
        Some(json!({"endpoint": ep})),
    )
    .await;
    assert_eq!(
        (st, &v["removed"], &v["devices"]),
        (StatusCode::OK, &json!(true), &json!(0))
    );
}

/// The buttons of a notification (`web/public/sw.js`): the card is answered with the application closed.
#[tokio::test]
async fn a_waiting_card_is_answered_from_a_notification_once() {
    let ask = tool_call("t1", "shell_exec", json!({ "command": "rm -rf build" }));
    let srv = start(vec![("go", vec![ask, text("done")])]).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let submit = json!({"session_id": rt, "text": "go"});
    send(&mut c, 2, "prompt.submit", submit).await;
    let frames = read_until(&mut c, is_card).await;
    let card = find(&frames, is_card)["params"]["request_id"].clone();
    let uri = format!("/api/sessions/{stored}/approval");
    let answer = |choice: &str| Some(json!({"request_id": card, "choice": choice}));

    // Nothing durable can be granted from a locked screen.
    for choice in ["session", "always", ""] {
        let (status, _) = http(&srv, "POST", &uri, answer(choice)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{choice}");
    }
    let other = Some(json!({"request_id": "not-this-one", "choice": "once"}));
    assert_eq!(http(&srv, "POST", &uri, other).await.1["resolved"], 0);

    let (status, said) = http(&srv, "POST", &uri, answer("deny")).await;
    assert_eq!((status, &said["resolved"]), (StatusCode::OK, &json!(1)));
    // Answered: a second tap, or a tap on another device, changes nothing.
    let (_, again) = http(&srv, "POST", &uri, answer("once")).await;
    assert_eq!(again["resolved"], 0, "{again}");
    read_until(&mut c, is_idle).await;
    let ran = |e: &(String, String, Value)| e.1 == "shell_exec" || e.0 == "shell_exec";
    assert!(!srv.daemon.execs().iter().any(ran), "denied, not run");

    let missing = "/api/sessions/nope/approval";
    let (status, _) = http(&srv, "POST", missing, answer("deny")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
