//! Acceptance, end to end over real sockets: a turn survives
//! a dropped connection and the client catches up through `session.resume`
//! and REST, with no phantom "running". Everything goes through the public
//! flow (native PKCE sign-in with the Tailscale identity header from a
//! loopback peer, WebSocket ticket, JSON-RPC, Bearer REST).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const LOGIN: &str = "alice@example.com";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-and-some-more-chars";
const REDIRECT: &str = "http://127.0.0.1:53682/callback";
const PROMPT: &str = "Tell me a long story";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Srv {
    addr: SocketAddr,
    _fake: FakeLlm,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Srv {
    /// Drops the whole server: listener, connections, supervisor, store.
    async fn stop(self) {
        for t in &self.tasks {
            t.abort();
        }
        for t in self.tasks {
            let _ = t.await;
        }
    }
}

/// The scripted reply, delta by delta (slow: 80 deltas, one SSE event per 40 ms: 3.2 s, ample for the reconnect).
fn script() -> Vec<String> {
    (0..80).map(|i| format!("w{i} ")).collect()
}

async fn start(dir: &std::path::Path) -> Srv {
    let fake = FakeLlm::start_with_delay(vec![Scripted::Text(script())], Duration::from_millis(40));
    let store = Store::open(&dir.join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir);
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build(store, Arc::new(cfg), dir);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    let sup = state.take_supervisor_loop().expect("loop");
    let t1 = tokio::spawn(sup.run());
    let t2 = tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        _fake: fake,
        tasks: vec![t1, t2],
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
    tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut buf))
        .await
        .expect("http response timed out")
        .unwrap();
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

/// Native PKCE sign-in with the Tailscale identity header; the access token.
async fn sign_in(srv: &Srv) -> String {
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
    tokens["access_token"].as_str().unwrap().to_owned()
}

fn bearer(access: &str) -> [(&'static str, String); 1] {
    [("Authorization", format!("Bearer {access}"))]
}

/// A fresh one-shot WebSocket ticket for `access`.
async fn ticket(srv: &Srv, access: &str) -> String {
    let r = http(srv, "POST", "/api/auth/ws-ticket", &bearer(access), None).await;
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

/// Sends a request; the response plus every frame that arrived before it.
async fn call_with_early(
    c: &mut Client,
    id: i64,
    method: &str,
    params: Value,
) -> (Value, Vec<Value>) {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
    let mut early = Vec::new();
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return (f, early);
        }
        early.push(f);
    }
}

async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    call_with_early(c, id, method, params).await.0
}

fn delta_text(f: &Value) -> Option<&str> {
    (f["params"]["type"] == "message.delta")
        .then(|| f["params"]["payload"]["text"].as_str())
        .flatten()
}

fn is_event(f: &Value, kind: &str) -> bool {
    f["params"]["type"] == kind
}

/// Opens a WebSocket through a NEW ticket and completes the handshake.
async fn connect(srv: &Srv, access: &str) -> Client {
    let url = format!(
        "ws://{}/api/ws?ticket={}",
        srv.addr,
        ticket(srv, access).await
    );
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(next_json(&mut c).await["params"]["type"], "gateway.ready");
    let caps = call(
        &mut c,
        1,
        "client.capabilities",
        json!({"server_requests": false}),
    )
    .await;
    assert!(caps["result"]["server_requests"].is_array());
    c
}

async fn rest_get(srv: &Srv, access: &str, path: &str) -> Value {
    let r = http(srv, "GET", path, &bearer(access), None).await;
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

/// Reads frames until the terminal `message.complete`, collecting delta texts
/// and every frame.
async fn drain_to_complete(c: &mut Client) -> (Vec<String>, Vec<Value>) {
    let mut deltas = Vec::new();
    let mut frames = Vec::new();
    loop {
        let f = next_json(c).await;
        if let Some(t) = delta_text(&f) {
            deltas.push(t.to_owned());
        }
        let done = is_event(&f, "message.complete");
        frames.push(f);
        if done {
            return (deltas, frames);
        }
    }
}

/// Creates a session and submits `PROMPT`; (runtime id, stored id).
async fn create_and_submit(c: &mut Client) -> (String, String) {
    let created = call(
        c,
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
    let r = call(
        c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": PROMPT}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming");
    (rt, stored)
}

#[tokio::test]
async fn reconnect_mid_turn_continues_without_phantom_running() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(dir.path()).await;
    let access = sign_in(&srv).await;
    let full = script().concat();

    // First connection: start the turn, read a few deltas.
    let mut a = connect(&srv, &access).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    let mut seen_before_drop = String::new();
    while seen_before_drop.matches(' ').count() < 4 {
        let f = next_json(&mut a).await;
        if let Some(t) = delta_text(&f) {
            seen_before_drop.push_str(t);
        }
    }
    // Abrupt drop: no close handshake.
    drop(a);

    // New ticket (same access token), new socket, resume the SAME session.
    let mut b = connect(&srv, &access).await;
    let (r, early) = call_with_early(
        &mut b,
        10,
        "session.resume",
        json!({"session_id": stored, "omit_messages": true}),
    )
    .await;
    let res = &r["result"];
    assert_eq!(res["running"], true, "the turn survived the drop");
    assert!(res["turn_started_at"].as_f64().unwrap() > 0.0);
    assert_eq!(res["inflight"]["streaming"], true);
    assert_eq!(res["inflight"]["user"], PROMPT);
    let seeded = res["inflight"]["assistant"].as_str().unwrap().to_owned();
    assert!(
        seeded.starts_with(&seen_before_drop),
        "inflight {seeded:?} starts with what the first connection saw {seen_before_drop:?}"
    );
    assert!(
        full.starts_with(&seeded),
        "inflight is a prefix of the reply"
    );
    assert!(seeded.len() < full.len(), "resumed mid-stream");

    // Keep reading on the NEW connection up to the single terminal.
    let mut after: Vec<String> = early
        .iter()
        .filter_map(|f| delta_text(f).map(str::to_owned))
        .collect();
    let (rest, frames) = drain_to_complete(&mut b).await;
    after.extend(rest);
    let all: Vec<&Value> = early.iter().chain(frames.iter()).collect();
    let terminals: Vec<&&Value> = all
        .iter()
        .filter(|f| is_event(f, "message.complete") || is_event(f, "error"))
        .collect();
    assert_eq!(terminals.len(), 1, "exactly one terminal");
    let payload = &terminals[0]["params"]["payload"];
    assert_eq!(payload["status"], "complete");
    assert_eq!(
        format!("{seeded}{}", after.concat()),
        full,
        "inflight + later deltas = the scripted reply"
    );
    let row_ids = payload["persisted_turn"]["row_ids"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(row_ids.len(), 2);
    assert_eq!(payload["persisted_turn"]["user_row_id"], row_ids[0]);

    // Second resume: idle, no inflight, durable rows.
    let r = call(&mut b, 11, "session.resume", json!({"session_id": stored})).await;
    let res = &r["result"];
    assert_eq!(res["running"], false, "no phantom running");
    assert!(res.get("inflight").is_none(), "no inflight when idle");
    let msgs = res["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["role"], "user");
    assert_eq!(msgs[0]["text"], PROMPT);
    assert_eq!(msgs[1]["role"], "assistant");
    assert_eq!(msgs[1]["text"].as_str().unwrap().trim(), full.trim());
    assert_eq!(msgs[0]["row_id"], row_ids[0]);
    assert_eq!(msgs[1]["row_id"], row_ids[1]);

    // REST agrees with the RPC rows and the terminal frame.
    let body = rest_get(&srv, &access, &format!("/api/sessions/{stored}/messages")).await;
    let rows = body["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["role"], "user");
    assert_eq!(rows[1]["role"], "assistant");
    assert_eq!(rows[0]["id"], msgs[0]["row_id"]);
    assert_eq!(rows[1]["id"], msgs[1]["row_id"]);
    assert_eq!(rows[0]["id"], row_ids[0]);
    assert_eq!(rows[1]["id"], row_ids[1]);

    let list = rest_get(&srv, &access, "/api/profiles/sessions").await;
    let row = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == stored.as_str())
        .expect("the session is listed");
    assert_eq!(row["message_count"], 2);

    srv.stop().await;
}

#[tokio::test]
async fn server_restart_keeps_history_and_reports_idle() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(dir.path()).await;
    let access = sign_in(&srv).await;
    let mut a = connect(&srv, &access).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    let (_, frames) = drain_to_complete(&mut a).await;
    let payload = frames.last().unwrap()["params"]["payload"].clone();
    let row_ids = payload["persisted_turn"]["row_ids"]
        .as_array()
        .unwrap()
        .clone();
    drop(a);
    srv.stop().await;

    // A brand new server on the same database file.
    let srv2 = start(dir.path()).await;
    let access2 = sign_in(&srv2).await;
    let mut c = connect(&srv2, &access2).await;
    let r = call(&mut c, 10, "session.resume", json!({"session_id": stored})).await;
    let res = &r["result"];
    assert_eq!(res["running"], false);
    assert!(res.get("inflight").is_none());
    let msgs = res["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["text"], PROMPT);
    assert_eq!(msgs[0]["row_id"], row_ids[0]);
    assert_eq!(msgs[1]["row_id"], row_ids[1]);
    srv2.stop().await;
}
