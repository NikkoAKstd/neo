//! The REAL `neo-server` binary as a separate process, its sign-in and its WebSocket: shared by the endurance and the
//! load tests.
#![allow(dead_code)]

use std::io::Write as _;
use std::net::{SocketAddr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use neo_store::config::{Config, CONFIG_FILE};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub const LOGIN: &str = "alice@example.com";
pub const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-and-some-more-chars";
pub const REDIRECT: &str = "http://127.0.0.1:53682/callback";
pub const MIB: u64 = 1024 * 1024;
pub type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ the process

pub struct Server {
    child: Child,
    pub addr: SocketAddr,
    _home: tempfile::TempDir,
}

impl Server {
    pub fn start(llm_base_url: &str) -> Server {
        Server::start_with(llm_base_url, |_| {})
    }

    pub fn start_with(llm_base_url: &str, tune: impl FnOnce(&mut Config)) -> Server {
        Server::start_with_env(llm_base_url, &[], tune)
    }

    /// `NEO_TEST_SERVER_LOG=1` shows the journal of the server.
    pub fn start_with_env(
        llm_base_url: &str,
        env: &[(&str, &str)],
        tune: impl FnOnce(&mut Config),
    ) -> Server {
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
        tune(&mut cfg);
        cfg.save_atomic(home.path()).unwrap();
        assert!(home.path().join(CONFIG_FILE).exists());
        let child = Command::new(env!("CARGO_BIN_EXE_neo-server"))
            .env("NEO_HOME", home.path())
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(match std::env::var_os("NEO_TEST_SERVER_LOG") {
                Some(_) => Stdio::inherit(),
                None => Stdio::null(),
            })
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

    /// With PostgreSQL, the server first answers 503 as a standby, then closes its port and opens it again.
    pub async fn wait_active(&self) {
        for _ in 0..200 {
            if let Ok(mut s) = TcpStream::connect(self.addr).await {
                let ask =
                    b"GET /api/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
                let mut answer = String::new();
                let _ = s.write_all(ask).await;
                let _ = s.read_to_string(&mut answer).await;
                if answer.starts_with("HTTP/1.1 200") {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("neo-server did not become active");
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Resident set size of the server process, in bytes.
    pub fn rss(&self) -> Option<u64> {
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
pub fn parse_vmrss(status: &str) -> Option<u64> {
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let mut parts = line.split_whitespace();
    let kb: u64 = parts.next()?.parse().ok()?;
    (parts.next() == Some("kB")).then_some(kb * 1024)
}

#[test]
pub fn vmrss_is_parsed_from_proc_status() {
    let status = "Name:\tneo-server\nVmPeak:\t  200000 kB\nVmRSS:\t   12345 kB\nThreads:\t4\n";
    assert_eq!(parse_vmrss(status), Some(12345 * 1024));
    assert_eq!(parse_vmrss("Name:\tx\n"), None);
    assert_eq!(parse_vmrss("VmRSS:\t12 MB\n"), None);
    assert_eq!(parse_vmrss("VmRSS:\tabc kB\n"), None);
}

/// RSS could not be read: a failure on Linux (the thresholds would otherwise
/// pass silently), a note elsewhere.
pub fn rss_unavailable(name: &str) {
    if cfg!(target_os = "linux") {
        panic!("{name}: cannot read VmRSS from /proc/<pid>/status");
    }
    println!("SOAK {name}: RSS unavailable on this system");
}

pub fn rss_of(pid: u32) -> Option<u64> {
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
pub fn report(name: &str, what: &str, bytes: u64) {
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
pub fn check_below(name: &str, what: &str, value: u64, limit: u64) {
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

pub async fn http(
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

pub fn query_param(url: &str, key: &str) -> String {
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
pub async fn access_token(addr: SocketAddr) -> String {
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
pub async fn connect(addr: SocketAddr) -> Client {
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
pub async fn server_stats(addr: SocketAddr) -> Value {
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

pub async fn next_json(c: &mut Client) -> Value {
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

pub async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

pub async fn create_session(c: &mut Client, id: i64) -> String {
    let r = call(
        c,
        id,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    r["result"]["session_id"].as_str().unwrap().to_owned()
}

pub async fn start_turn(c: &mut Client, id: i64, session: &str) {
    let f = json!({"jsonrpc":"2.0","id":id,"method":"prompt.submit",
                   "params":{"session_id": session, "text": "ping"}});
    c.send(Message::text(f.to_string())).await.unwrap();
}

/// Reads frames until the session is idle again (end of the turn).
pub async fn finish_turn(c: &mut Client) {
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
