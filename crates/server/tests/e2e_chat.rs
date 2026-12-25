//! Acceptance, end to end over real sockets: native PKCE sign-in (with the
//! Tailscale identity header sent from a loopback peer), WebSocket ticket,
//! JSON-RPC session and a streamed turn answered by a fake LLM. Detailed wire
//! shapes are covered by the other test files; this one checks the whole chain.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{assert_same_shape, FakeLlm, Scripted};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const LOGIN: &str = "alice@example.com";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-and-some-more-chars";
const REDIRECT: &str = "http://127.0.0.1:53682/callback";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Srv {
    addr: SocketAddr,
    _fake: FakeLlm,
    _dir: tempfile::TempDir,
}

/// The scripted reply, delta by delta.
const DELTAS: [&str; 5] = ["Hello ", "from ", "the ", "fake ", "model. "];

async fn start() -> Srv {
    let fake = FakeLlm::start(vec![Scripted::Text(
        DELTAS.iter().map(|s| s.to_string()).collect(),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build(store, Arc::new(cfg), dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        _fake: fake,
        _dir: dir,
    }
}

struct Http {
    status: u16,
    location: Option<String>,
    body: String,
}

/// Minimal HTTP/1.1 client over a raw loopback socket.
async fn http(
    srv: &Srv,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&Value>,
) -> Http {
    let mut s = TcpStream::connect(srv.addr).await.unwrap();
    let body = body.map(|b| b.to_string());
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = &body {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            b.len()
        ));
    } else if method == "POST" {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    req.push_str(body.as_deref().unwrap_or(""));
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8(buf).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let location = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("location")
            .then(|| v.trim().to_owned())
    });
    Http {
        status,
        location,
        body: body.to_owned(),
    }
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn authorize_path() -> String {
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER.as_bytes()));
    format!(
        "/auth/native/authorize?code_challenge={challenge}&code_challenge_method=S256&redirect_uri={}&state=st4te&provider=tailscale",
        enc(REDIRECT)
    )
}

fn query_param(url: &str, key: &str) -> String {
    let q = url.split_once('?').unwrap().1;
    let raw = q
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        .unwrap();
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .unwrap()
        .into_owned()
}

/// Real public flow up to a one-shot WebSocket ticket.
async fn sign_in_and_ticket(srv: &Srv) -> String {
    let r = http(
        srv,
        "GET",
        &authorize_path(),
        &[("Tailscale-User-Login", LOGIN.to_owned())],
        None,
    )
    .await;
    assert_eq!(r.status, 302);
    let loc = r.location.unwrap();
    assert_eq!(query_param(&loc, "state"), "st4te");
    let code = query_param(&loc, "code");

    let r = http(
        srv,
        "POST",
        "/auth/native/token",
        &[],
        Some(&json!({"code": code, "code_verifier": VERIFIER})),
    )
    .await;
    assert_eq!(r.status, 200);
    let tokens: Value = serde_json::from_str(&r.body).unwrap();
    let access = tokens["access_token"].as_str().unwrap();

    let r = http(
        srv,
        "POST",
        "/api/auth/ws-ticket",
        &[("Authorization", format!("Bearer {access}"))],
        None,
    )
    .await;
    assert_eq!(r.status, 200);
    let t: Value = serde_json::from_str(&r.body).unwrap();
    t["ticket"].as_str().unwrap().to_owned()
}

async fn next_json(c: &mut Client) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), c.next())
            .await
            .expect("timed out waiting for a frame")
            .expect("connection ended")
            .expect("ws error");
        match m {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message {other:?}"),
        }
    }
}

async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

#[tokio::test]
async fn native_auth_then_chat_roundtrip() {
    let srv = start().await;
    let ticket = sign_in_and_ticket(&srv).await;

    let url = format!("ws://{}/api/ws?ticket={ticket}", srv.addr);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ready = next_json(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready");
    // Shape of the recorded `gateway.ready` (ws_ready.jsonl, line 3); only the
    // per-run `replay_epoch` value is volatile.
    let recording = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/contract/recorded/ws_ready.jsonl"
    ))
    .unwrap();
    let recorded_ready: Value =
        serde_json::from_str::<Value>(recording.lines().nth(2).unwrap()).unwrap()["frame"].clone();
    assert_same_shape(&ready, &recorded_ready, &["replay_epoch"]);

    let caps = call(
        &mut c,
        1,
        "client.capabilities",
        json!({"server_requests": false}),
    )
    .await;
    assert!(caps["result"]["server_requests"].is_array());

    let created = call(
        &mut c,
        2,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = created["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = created["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    c.send(Message::text(
        json!({"jsonrpc":"2.0","id":3,"method":"prompt.submit",
               "params":{"session_id": rt, "text": "Say hello"}})
        .to_string(),
    ))
    .await
    .unwrap();
    let mut kinds = Vec::new();
    let mut deltas = String::new();
    let mut complete = Value::Null;
    loop {
        let f = next_json(&mut c).await;
        if f["id"] == json!(3) {
            assert_eq!(f["result"]["status"], "streaming");
            continue;
        }
        let kind = f["params"]["type"].as_str().unwrap_or("").to_owned();
        if kind == "message.complete" {
            complete = f["params"]["payload"].clone();
        }
        if kind == "message.delta" {
            deltas.push_str(f["params"]["payload"]["text"].as_str().unwrap());
        }
        let idle = kind == "session.info" && f["params"]["payload"]["running"] == false;
        kinds.push(kind);
        if idle {
            break;
        }
    }
    let core: Vec<&str> = kinds
        .iter()
        .map(String::as_str)
        .filter(|k| k.starts_with("message."))
        .collect();
    assert_eq!(core.first(), Some(&"message.start"));
    assert_eq!(core.last(), Some(&"message.complete"));
    assert!(core.iter().filter(|k| **k == "message.delta").count() >= 1);
    // The streamed deltas are exactly the scripted text.
    assert_eq!(deltas, DELTAS.concat());
    assert_eq!(complete["text"], "Hello from the fake model."); // trimmed, as recorded
    assert_eq!(complete["status"], "complete");

    let list = call(
        &mut c,
        4,
        "session.list",
        json!({"include_hidden": true, "limit": 200}),
    )
    .await;
    let sessions = list["result"]["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["id"], stored.as_str());

    let resumed = call(&mut c, 5, "session.resume", json!({"session_id": stored})).await;
    let m = resumed["result"]["messages"].as_array().unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m[0]["role"], "user");
    assert_eq!(m[0]["text"], "Say hello");
    assert_eq!(m[1]["role"], "assistant");
    assert_eq!(m[1]["text"], "Hello from the fake model. ");
}

#[tokio::test]
async fn chain_without_tailscale_header_fails_at_authorize() {
    let srv = start().await;
    let r = http(&srv, "GET", &authorize_path(), &[], None).await;
    assert_eq!(r.status, 403);
    assert!(r.location.is_none());
}

#[tokio::test]
async fn ws_ticket_cannot_be_reused() {
    let srv = start().await;
    let ticket = sign_in_and_ticket(&srv).await;
    let url = format!("ws://{}/api/ws?ticket={ticket}", srv.addr);
    let (mut c, _) = tokio_tungstenite::connect_async(url.clone()).await.unwrap();
    assert_eq!(next_json(&mut c).await["params"]["type"], "gateway.ready");
    // The refusal is an HTTP 401 on the upgrade request.
    match tokio_tungstenite::connect_async(url).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status().as_u16(), 401);
        }
        other => panic!("expected an HTTP 401 refusal, got {:?}", other.map(|_| ())),
    }
}

#[tokio::test]
async fn login_outside_the_allowlist_is_refused_at_authorize() {
    let srv = start().await;
    let r = http(
        &srv,
        "GET",
        &authorize_path(),
        &[("Tailscale-User-Login", "mallory@example.com".to_owned())],
        None,
    )
    .await;
    // access_denied redirect to the validated loopback, never a code.
    assert_eq!(r.status, 302);
    let loc = r.location.expect("access_denied redirect");
    assert!(loc.contains("error=access_denied"), "{loc}");
    assert!(!loc.contains("code="), "{loc}");
}

#[tokio::test]
async fn ws_ticket_requires_a_bearer_token() {
    let srv = start().await;
    let r = http(&srv, "POST", "/api/auth/ws-ticket", &[], None).await;
    assert_eq!(r.status, 401);
    assert!(!r.body.contains("ticket\":"), "{}", r.body);
}
