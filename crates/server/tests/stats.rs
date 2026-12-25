//! `/api/system/stats`, the RSS watchdog, graceful shutdown and the
//! connection gauge, over real sockets on loopback.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::stats::Watchdog;
use neo_server::{bind_listener, router, run_token_purge, serve_until, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const LOGIN: &str = "alice@example.com";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Srv {
    addr: SocketAddr,
    state: AppState,
    db: std::path::PathBuf,
    serve: tokio::task::JoinHandle<std::io::Result<()>>,
    _fake: FakeLlm,
    _dir: tempfile::TempDir,
}

async fn start(watchdog: Watchdog) -> Srv {
    let fake = FakeLlm::start(vec![Scripted::Text(vec!["ok".into()])]);
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("neo.db");
    let store = Store::open(&db).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build_with_watchdog(store, Arc::new(cfg), dir.path(), watchdog);
    let listener = bind_listener("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    let shutdown = state.shutdown.clone();
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    let serve = tokio::spawn(serve_until(listener, app, shutdown, Duration::from_secs(5)));
    Srv {
        addr,
        state,
        db,
        serve,
        _fake: fake,
        _dir: dir,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn access_token(srv: &Srv) -> String {
    srv.state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access
}

/// Minimal HTTP/1.1 GET over a raw socket: returns (status, body).
async fn get_stats(srv: &Srv, bearer: Option<&str>) -> (u16, String) {
    let mut s = TcpStream::connect(srv.addr).await.unwrap();
    let auth = bearer
        .map(|b| format!("Authorization: Bearer {b}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "GET /api/system/stats HTTP/1.1\r\nHost: localhost\r\n{auth}Connection: close\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8(buf).unwrap();
    let status: u16 = text.split(' ').nth(1).unwrap().parse().unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
    (status, body)
}

async fn connect(srv: &Srv) -> Client {
    let id = Identity {
        login: LOGIN.into(),
    };
    let t = srv
        .state
        .auth
        .tokens
        .mint_ticket(&id, now())
        .unwrap()
        .as_str()
        .to_owned();
    let url = format!("ws://{}/api/ws?ticket={t}", srv.addr);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ready = next_json(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready");
    c
}

async fn next_json(c: &mut Client) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), c.next())
            .await
            .expect("timed out")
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

/// RSS reader backed by an atomic; 0 means "unavailable".
fn reader_of(v: Arc<AtomicU64>) -> Arc<dyn Fn() -> Option<u64> + Send + Sync> {
    Arc::new(move || match v.load(Ordering::SeqCst) {
        0 => None,
        n => Some(n),
    })
}

#[tokio::test]
async fn stats_requires_auth() {
    let srv = start(Watchdog::new(u64::MAX)).await;
    let (s, body) = get_stats(&srv, None).await;
    assert_eq!(s, 401, "{body}");
    let (s, _) = get_stats(&srv, Some("not-a-token")).await;
    assert_eq!(s, 401);
    let tok = access_token(&srv).await;
    let (s, _) = get_stats(&srv, Some(&tok)).await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn stats_reports_db_size() {
    let srv = start(Watchdog::new(u64::MAX)).await;
    // Real writes through the store.
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    assert!(r["result"]["session_id"].is_string(), "{r}");
    let tok = access_token(&srv).await;
    let (s, body) = get_stats(&srv, Some(&tok)).await;
    assert_eq!(s, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    let db_bytes = v["db_bytes"].as_u64().unwrap();
    assert!(db_bytes > 0);
    if neo_store::testing_on_postgres() {
        // The size of the PostgreSQL database, not of a local file.
        assert!(db_bytes > 0);
        return;
    }
    let size = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let wal = std::path::PathBuf::from(format!("{}-wal", srv.db.display()));
    let on_disk = size(&srv.db) + size(&wal);
    let diff = db_bytes.abs_diff(on_disk);
    assert!(diff <= 64 * 1024, "stats {db_bytes} vs disk {on_disk}");
    assert_eq!(v["sessions_in_registry"], 1);
    assert_eq!(v["connections"], 1);
    assert_eq!(v["running_turns"], 0);
}

#[tokio::test]
async fn stats_do_not_contain_secrets() {
    let srv = start(Watchdog::new(u64::MAX)).await;
    let tok = access_token(&srv).await;
    let (_, body) = get_stats(&srv, Some(&tok)).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "connections",
            "db_bytes",
            "mcp_in_flight",
            "mcp_live",
            "open_fds",
            "rss_bytes",
            "running_turns",
            "sessions_in_registry"
        ]
    );
    assert!(!body.contains(&tok));
}

#[tokio::test]
async fn watchdog_rejects_new_turns_over_limit() {
    let rss = Arc::new(AtomicU64::new(500));
    let wd = Watchdog::with_reader_ttl(100, reader_of(rss.clone()), Duration::ZERO);
    let srv = start(wd).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let sid = r["result"]["session_id"].as_str().unwrap().to_owned();
    assert_eq!(srv.state.sessions.registry.len(), 1);

    // Over the limit: refused with OVERLOADED and idle caches are evicted.
    let p = json!({"session_id": sid, "text": "hi"});
    let r = call(&mut c, 2, "prompt.submit", p).await;
    assert_eq!(r["error"]["code"], -32001, "{r}");
    assert_eq!(r["error"]["message"], "server overloaded");
    assert_eq!(srv.state.sessions.registry.len(), 0);

    // Below the limit: accepted.
    rss.store(50, Ordering::SeqCst);
    let r = call(&mut c, 3, "session.create", json!({"cols": 96})).await;
    let sid = r["result"]["session_id"].as_str().unwrap().to_owned();
    let p = json!({"session_id": sid, "text": "hi"});
    let r = call(&mut c, 4, "prompt.submit", p).await;
    assert_eq!(r["result"]["status"], "streaming", "{r}");

    // Reader unavailable: never refuses (the first turn may still run, so
    // use another session).
    rss.store(0, Ordering::SeqCst);
    let r = call(&mut c, 5, "session.create", json!({"cols": 96})).await;
    let sid = r["result"]["session_id"].as_str().unwrap().to_owned();
    let p = json!({"session_id": sid, "text": "hi"});
    let r = call(&mut c, 6, "prompt.submit", p).await;
    assert_eq!(r["result"]["status"], "streaming", "{r}");
}

#[tokio::test]
async fn connection_gauge_returns_to_zero_after_disconnect() {
    let srv = start(Watchdog::new(u64::MAX)).await;
    assert_eq!(srv.state.connections.count(), 0);
    let c = connect(&srv).await;
    assert_eq!(srv.state.connections.count(), 1);
    drop(c);
    for _ in 0..100 {
        if srv.state.connections.count() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("gauge did not return to zero");
}

#[tokio::test]
async fn shutdown_token_ends_open_websocket_connections_and_serve_returns() {
    let srv = start(Watchdog::new(u64::MAX)).await;
    let mut c = connect(&srv).await;
    srv.state.shutdown.cancel();
    // The client sees the connection end (Close 1001 or EOF) ...
    let end = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            match c.next().await {
                None | Some(Err(_)) => return None,
                Some(Ok(Message::Close(f))) => return f.map(|f| u16::from(f.code)),
                Some(Ok(_)) => continue,
            }
        }
    })
    .await
    .expect("connection still open after shutdown");
    if let Some(code) = end {
        assert_eq!(code, 1001);
    }
    // ... and serve returns well before its own 5 s deadline.
    let r = tokio::time::timeout(Duration::from_secs(4), srv.serve)
        .await
        .expect("serve did not return");
    assert!(r.unwrap().is_ok());
}

#[tokio::test]
async fn purge_loop_ends_on_shutdown() {
    let srv = start(Watchdog::new(u64::MAX)).await;
    let auth = srv.state.auth.clone();
    let token = srv.state.shutdown.clone();
    let h = tokio::spawn(run_token_purge(auth, token, Duration::from_millis(20)));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!h.is_finished());
    srv.state.shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(2), h)
        .await
        .expect("purge loop did not stop")
        .unwrap();
}

#[tokio::test]
async fn ipv4_mapped_ipv6_loopback_is_rejected() {
    // Pins the CURRENT behaviour: `[::ffff:127.0.0.1]` is not "loopback" for
    // std (`Ipv6Addr::is_loopback` is true for `::1` only), so it is refused,
    // consistently with the config validator. Revisit both together.
    let e = bind_listener("[::ffff:127.0.0.1]:0".parse().unwrap())
        .await
        .unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
}

#[tokio::test]
async fn bind_error_names_the_address_attempted() {
    let first = bind_listener("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let addr = first.local_addr().unwrap();
    let e = bind_listener(addr).await.unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AddrInUse);
    assert!(e.to_string().contains(&addr.to_string()), "{e}");
}

#[tokio::test]
async fn server_binds_loopback_only() {
    for bad in ["0.0.0.0:0", "[::]:0", "8.8.8.8:0", "192.168.1.10:0"] {
        let e = bind_listener(bad.parse().unwrap()).await.unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{bad}");
    }
    for ok in ["127.0.0.1:0", "[::1]:0"] {
        match bind_listener(ok.parse().unwrap()).await {
            Ok(l) => assert!(l.local_addr().unwrap().ip().is_loopback()),
            // IPv6 may be unavailable in a sandbox; the refusal must not be
            // the loopback policy.
            Err(e) => {
                assert_ne!(e.kind(), std::io::ErrorKind::PermissionDenied, "{ok}");
                assert!(ok.starts_with('['));
            }
        }
    }
}
