//! Endurance and resource tests (spec section 9). They run the REAL
//! `neo-server` binary as a separate process, against an in-process fake
//! LLM, and read its resident memory from `VmRSS` in `/proc/<pid>/status`
//! (Linux).
//!
//! All tests are `#[ignore]`d: run them with
//! `cargo test -p neo-server --test soak -- --ignored --nocapture`
//! (nightly CI does so under a 1 GiB / 2 CPU constraint). The thresholds are
//! asserted on Linux only; elsewhere the measured RSS is printed for
//! information. On Linux an unreadable RSS is a FAILURE, never a silent pass.
//!
//! Environment:
//! - `NEO_SOAK_TURNS` (default 8000): turns of `rss_plateaus`.
//! - `NEO_SOAK_SUMMARY`: file the measured numbers are appended to
//!   (markdown table rows; used for the CI job summary).

use std::io::Write as _;
use std::net::{SocketAddr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use neo_store::config::{Config, CONFIG_FILE};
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
const MIB: u64 = 1024 * 1024;
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ the process

struct Server {
    child: Child,
    addr: SocketAddr,
    _home: tempfile::TempDir,
}

impl Server {
    fn start(llm_base_url: &str) -> Server {
        let home = tempfile::tempdir().unwrap();
        // Free loopback port (released just before the server binds it).
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let mut cfg = Config::default_for(home.path());
        cfg.llm.base_url = llm_base_url.to_owned();
        cfg.llm.model = "fake-model".into();
        cfg.auth.allowed_logins = vec![LOGIN.into()];
        cfg.server.listen = addr;
        cfg.save_atomic(home.path()).unwrap();
        assert!(home.path().join(CONFIG_FILE).exists());
        let child = Command::new(env!("CARGO_BIN_EXE_neo-server"))
            .env("NEO_HOME", home.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn neo-server");
        let mut srv = Server {
            child,
            addr,
            _home: home,
        };
        srv.wait_listening();
        srv
    }

    /// Waits until the port accepts connections; fails fast, with the exit
    /// status, if the process died instead.
    fn wait_listening(&mut self) {
        for _ in 0..200 {
            if let Some(status) = self.child.try_wait().expect("try_wait on neo-server") {
                panic!(
                    "neo-server exited before listening on {}: {status}",
                    self.addr
                );
            }
            if std::net::TcpStream::connect(self.addr).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("neo-server did not start listening on {}", self.addr);
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Resident set size of the server process, in bytes.
    fn rss(&self) -> Option<u64> {
        rss_of(self.pid())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `VmRSS` (kB) of a `/proc/<pid>/status` text, in bytes. Independent of the
/// page size, unlike `statm`.
fn parse_vmrss(status: &str) -> Option<u64> {
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let mut parts = line.split_whitespace();
    let kb: u64 = parts.next()?.parse().ok()?;
    (parts.next() == Some("kB")).then_some(kb * 1024)
}

#[test]
fn vmrss_is_parsed_from_proc_status() {
    let status = "Name:\tneo-server\nVmPeak:\t  200000 kB\nVmRSS:\t   12345 kB\nThreads:\t4\n";
    assert_eq!(parse_vmrss(status), Some(12345 * 1024));
    assert_eq!(parse_vmrss("Name:\tx\n"), None);
    assert_eq!(parse_vmrss("VmRSS:\t12 MB\n"), None);
    assert_eq!(parse_vmrss("VmRSS:\tabc kB\n"), None);
}

/// RSS could not be read: a failure on Linux (the thresholds would otherwise
/// pass silently), a note elsewhere.
fn rss_unavailable(name: &str) {
    if cfg!(target_os = "linux") {
        panic!("{name}: cannot read VmRSS from /proc/<pid>/status");
    }
    println!("SOAK {name}: RSS unavailable on this system");
}

fn rss_of(pid: u32) -> Option<u64> {
    if cfg!(target_os = "linux") {
        parse_vmrss(&std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?)
    } else {
        // Information only (macOS): `ps` reports KiB.
        let out = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let kib: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(kib * 1024)
    }
}

/// Records a measurement: stdout, plus the optional summary file.
fn report(name: &str, what: &str, bytes: u64) {
    let mib = bytes as f64 / MIB as f64;
    println!("SOAK {name}: {what} = {mib:.1} MiB");
    if let Ok(path) = std::env::var("NEO_SOAK_SUMMARY") {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "| {name} | {what} | {mib:.1} MiB |");
        }
    }
}

/// Asserts `value < limit` on Linux; elsewhere only prints (the numbers of a
/// macOS dev machine say nothing about the VPS).
fn check_below(name: &str, what: &str, value: u64, limit: u64) {
    report(name, what, value);
    if cfg!(target_os = "linux") {
        assert!(
            value < limit,
            "{name}: {what} is {} MiB, limit {} MiB",
            value / MIB,
            limit / MIB
        );
    } else {
        println!(
            "SOAK {name}: not asserted on this OS (limit {} MiB, Linux only)",
            limit / MIB
        );
    }
}

// ------------------------------------------------------------ HTTP + auth

async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&Value>,
) -> (u16, Option<String>, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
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
    (status, location, body.to_owned())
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

/// Native PKCE sign-in through the real routes; returns an access token.
async fn access_token(addr: SocketAddr) -> String {
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER.as_bytes()));
    let redirect =
        percent_encoding::utf8_percent_encode(REDIRECT, percent_encoding::NON_ALPHANUMERIC);
    let path = format!(
        "/auth/native/authorize?code_challenge={challenge}&code_challenge_method=S256&redirect_uri={redirect}&state=s&provider=tailscale"
    );
    let (status, loc, _) = http(
        addr,
        "GET",
        &path,
        &[("Tailscale-User-Login", LOGIN.to_owned())],
        None,
    )
    .await;
    assert_eq!(status, 302);
    let code = query_param(&loc.unwrap(), "code");
    let (status, _, body) = http(
        addr,
        "POST",
        "/auth/native/token",
        &[],
        Some(&json!({"code": code, "code_verifier": VERIFIER})),
    )
    .await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    v["access_token"].as_str().unwrap().to_owned()
}

/// An authenticated WebSocket (fresh ticket), `gateway.ready` consumed.
async fn connect(addr: SocketAddr) -> Client {
    let access = access_token(addr).await;
    let (status, _, body) = http(
        addr,
        "POST",
        "/api/auth/ws-ticket",
        &[("Authorization", format!("Bearer {access}"))],
        None,
    )
    .await;
    assert_eq!(status, 200);
    let ticket = serde_json::from_str::<Value>(&body).unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws?ticket={ticket}"))
            .await
            .unwrap();
    assert_eq!(next_json(&mut c).await["params"]["type"], "gateway.ready");
    c
}

/// The server's own view (`/api/system/stats`), authenticated.
async fn server_stats(addr: SocketAddr) -> Value {
    let access = access_token(addr).await;
    let (status, _, body) = http(
        addr,
        "GET",
        "/api/system/stats",
        &[("Authorization", format!("Bearer {access}"))],
        None,
    )
    .await;
    assert_eq!(status, 200);
    serde_json::from_str(&body).unwrap()
}

// ------------------------------------------------------------ JSON-RPC

async fn next_json(c: &mut Client) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), c.next())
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

async fn create_session(c: &mut Client, id: i64) -> String {
    let r = call(
        c,
        id,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    r["result"]["session_id"].as_str().unwrap().to_owned()
}

async fn start_turn(c: &mut Client, id: i64, session: &str) {
    let f = json!({"jsonrpc":"2.0","id":id,"method":"prompt.submit",
                   "params":{"session_id": session, "text": "ping"}});
    c.send(Message::text(f.to_string())).await.unwrap();
}

/// Reads frames until the session is idle again (end of the turn).
async fn finish_turn(c: &mut Client) {
    let mut complete = false;
    loop {
        let f = next_json(c).await;
        if f["params"]["type"] == "error" {
            panic!("the turn failed: {}", f["params"]["payload"]);
        }
        if f["params"]["type"] == "message.complete" {
            complete = true;
        }
        if f["params"]["type"] == "session.info" && f["params"]["payload"]["running"] == false {
            assert!(complete, "turn ended without message.complete");
            return;
        }
    }
}

fn short_replies(n: usize) -> Vec<Scripted> {
    (0..n)
        .map(|_| Scripted::Text(vec!["pong ".into(), "pong".into()]))
        .collect()
}

fn soak_turns() -> usize {
    std::env::var("NEO_SOAK_TURNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8000)
}

// ------------------------------------------------------------ the tests

#[tokio::test]
#[ignore = "endurance test, run by the nightly CI (Linux)"]
async fn rss_plateaus() {
    let turns = soak_turns();
    assert!(turns >= 80, "NEO_SOAK_TURNS must be at least 80");
    // More replies than turns: the server also asks the model for the title of each conversation.
    let fake = FakeLlm::start(short_replies(turns * 2));
    let srv = Server::start(&format!("{}/v1", fake.base_url));

    // A handful of sessions (3 per connection) over three connections.
    let mut conns = Vec::new();
    let mut next_id = 1;
    for _ in 0..3 {
        let mut c = connect(srv.addr).await;
        let mut sessions = Vec::new();
        for _ in 0..3 {
            sessions.push(create_session(&mut c, next_id).await);
            next_id += 1;
        }
        conns.push((c, sessions));
    }

    // `(turn, RSS)`, eighty times over the run.
    let mut samples = Vec::new();
    for turn in 1..=turns {
        let n = conns.len();
        let (c, sessions) = &mut conns[turn % n];
        let session = sessions[(turn / n) % sessions.len()].clone();
        next_id += 1;
        start_turn(c, next_id, &session).await;
        finish_turn(c).await;
        if turn % (turns / 80).max(1) == 0 {
            samples.extend(srv.rss().map(|r| (turn, r)));
            fake.forget_requests();
        }
    }
    let stats = server_stats(srv.addr).await;
    println!("SOAK server stats after {turns} turns: {stats}");
    if samples.is_empty() {
        return rss_unavailable("rss_plateaus");
    }
    // The memory grows until the caches are full and the conversations reach the size at which they are summed up,
    // then stays: what is judged is the second part of the run, on medians, since one reading moves by several MiB.
    let median = |from: usize, to: usize| {
        let window = samples.iter().filter(|(t, _)| (from..=to).contains(t));
        let mut v: Vec<u64> = window.map(|(_, r)| *r).collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    let eighth = turns / 8;
    let (early, settled) = (median(1, eighth), median(5 * eighth, 6 * eighth));
    let last = median(7 * eighth, turns);
    report("rss_plateaus", "RSS at the start", early);
    let what = format!("RSS around turn {}", 11 * turns / 16);
    report("rss_plateaus", &what, settled);
    report("rss_plateaus", "RSS at the end", last);
    check_below(
        "rss_plateaus",
        &format!("growth over the last turns of {turns}"),
        last.saturating_sub(settled),
        15 * MIB,
    );
}

#[tokio::test]
#[ignore = "resource test, run by the nightly CI (Linux)"]
async fn idle_rss_under_100mb() {
    let fake = FakeLlm::start(vec![]);
    let srv = Server::start(&format!("{}/v1", fake.base_url));
    tokio::time::sleep(Duration::from_secs(5)).await;
    let rss = srv.rss().expect("RSS of the server process");
    check_below("idle_rss", "RSS after 5 s idle", rss, 100 * MIB);
}

#[tokio::test]
#[ignore = "resource test, run by the nightly CI (Linux)"]
async fn ten_connections_two_turns_under_150mb() {
    // Slow SSE events keep the two turns genuinely running together.
    let fake = FakeLlm::start_with_delay(short_replies(20), Duration::from_millis(100));
    let srv = Server::start(&format!("{}/v1", fake.base_url));

    let mut conns = Vec::new();
    for i in 0..10 {
        let mut c = connect(srv.addr).await;
        let session = create_session(&mut c, 1).await;
        conns.push((c, session, 100 * (i + 1)));
    }
    let stats = server_stats(srv.addr).await;
    println!("SOAK server stats with 10 connections: {stats}");

    let peak = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler = {
        let (peak, stop, pid) = (peak.clone(), stop.clone(), srv.pid());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(r) = rss_of(pid) {
                    peak.fetch_max(r, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    };

    // Five rounds of two simultaneous turns, the other 8 connections idle.
    for round in 0..5 {
        let mut it = conns.iter_mut();
        let (c1, s1, id1) = it.next().unwrap();
        let (c2, s2, id2) = it.next().unwrap();
        *id1 += 1;
        *id2 += 1;
        start_turn(c1, *id1, s1).await;
        start_turn(c2, *id2, s2).await;
        finish_turn(c1).await;
        finish_turn(c2).await;
        println!("SOAK ten_connections: round {round} done");
    }
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();

    let peak = peak.load(Ordering::Relaxed);
    if peak == 0 {
        rss_unavailable("ten_connections");
        return;
    }
    check_below(
        "ten_connections",
        "peak RSS (10 connections, 2 turns at once)",
        peak,
        150 * MIB,
    );
}
