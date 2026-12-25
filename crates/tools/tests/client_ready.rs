//! Readiness of the tool daemon is a real round trip (`Ping` answered by
//! `Pong`), not just an accepted connection: a socket-activated socket stays
//! connectable while the service behind it is dead.
#![cfg(unix)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use neo_tools::client::{ClientCaps, ToolClient, ToolError};
use neo_tools::wire::{Limits, Request, Response};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

struct Daemon {
    listener: UnixListener,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

fn daemon() -> Daemon {
    let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let listener = UnixListener::bind(&path).unwrap();
    Daemon {
        listener,
        path,
        _dir: dir,
    }
}

struct Conn {
    rd: BufReader<OwnedReadHalf>,
    wr: OwnedWriteHalf,
}

impl Daemon {
    async fn accept(&self) -> Conn {
        let (s, _) = self.listener.accept().await.unwrap();
        let (r, w) = s.into_split();
        Conn {
            rd: BufReader::new(r),
            wr: w,
        }
    }
}

impl Conn {
    async fn req(&mut self) -> Option<Request> {
        let mut line = Vec::new();
        let n = self.rd.read_until(b'\n', &mut line).await.unwrap();
        if n == 0 {
            return None;
        }
        Some(Request::parse(&line).expect("valid request"))
    }
    async fn send(&mut self, r: &Response) {
        let mut b = serde_json::to_vec(r).unwrap();
        b.push(b'\n');
        self.wr.write_all(&b).await.unwrap();
    }
    /// Reads the readiness ping and answers it.
    async fn pong(&mut self) {
        assert!(matches!(self.req().await, Some(Request::Ping {})));
        self.send(&Response::Pong).await;
    }
}

fn caps() -> ClientCaps {
    ClientCaps {
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        ready_timeout: Duration::from_millis(300),
        answer_grace: Duration::from_millis(200),
        ..ClientCaps::default()
    }
}

fn limits(timeout_s: u64) -> Limits {
    Limits {
        timeout_s,
        max_output: 65536,
    }
}

async fn wait_available(c: &ToolClient, want: bool) {
    for _ in 0..500 {
        if c.is_available() == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("is_available never became {want}");
}

#[tokio::test]
async fn silent_daemon_is_never_ready_and_calls_fail_fast_with_a_clear_text() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, caps());
    // Accepts every connection, reads the ping, never answers.
    let silent = tokio::spawn(async move {
        let d = d;
        let mut held = Vec::new();
        loop {
            let mut conn = d.accept().await;
            let _ = conn.req().await;
            held.push(conn);
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!c.is_available(), "a silent daemon must not be ready");
    let (tx, _rx) = mpsc::channel(4);
    let t = Instant::now();
    let r = c
        .exec("s", "c", "read_file", json!({}), limits(30), tx)
        .await;
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let e = r.unwrap_err();
    assert!(matches!(e, ToolError::NotReady), "{e:?}");
    let text = e.to_string();
    assert!(text.contains("neo-tools.service"), "{text}");
    assert!(text.contains("journalctl -u neo-tools"), "{text}");
    silent.abort();
}

#[tokio::test]
async fn daemon_answering_pong_is_ready_and_calls_work() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, caps());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        conn.pong().await;
        while let Some(r) = conn.req().await {
            if let Request::Exec { call_id, .. } = r {
                conn.send(&Response::Result {
                    call_id,
                    ok: true,
                    content: "hi".into(),
                    truncated: false,
                })
                .await;
            }
        }
    });
    wait_available(&c, true).await;
    let (tx, _rx) = mpsc::channel(4);
    let o = c
        .exec("s", "c", "read_file", json!({}), limits(30), tx)
        .await
        .unwrap();
    assert_eq!(o.content, "hi");
}

#[tokio::test]
async fn daemon_that_stops_answering_after_ready_times_out_with_a_clear_text() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, caps());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        conn.pong().await;
        // Reads the call, never answers, keeps the connection open.
        let _ = conn.req().await;
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    let (tx, _rx) = mpsc::channel(4);
    let t = Instant::now();
    let r = c
        .exec("s", "c", "shell_exec", json!({}), limits(1), tx)
        .await;
    let e = r.unwrap_err();
    assert!(matches!(e, ToolError::Timeout), "{e:?}");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    let text = e.to_string();
    assert!(text.contains("did not answer in time"), "{text}");
    assert!(text.contains("systemctl status neo-tools"), "{text}");
}

#[tokio::test]
async fn the_watch_publishes_ready_then_not_ready_when_the_connection_drops() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, caps());
    let mut ready = c.subscribe_ready();
    assert!(!*ready.borrow());
    let (drop_tx, drop_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        // First connection: silent (no change on the watch). Then the
        // "service" comes up, answers, and later dies.
        let mut first = d.accept().await;
        let _ = first.req().await;
        let mut second = d.accept().await;
        second.pong().await;
        let _ = drop_rx.await;
        drop(second);
        drop(first);
        std::future::pending::<()>().await;
    });
    tokio::time::timeout(Duration::from_secs(5), ready.changed())
        .await
        .expect("change in time")
        .unwrap();
    assert!(
        *ready.borrow_and_update(),
        "first published change is ready"
    );
    assert!(c.is_available());
    drop_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), ready.changed())
        .await
        .expect("change in time")
        .unwrap();
    assert!(!*ready.borrow_and_update(), "then not ready");
    assert!(!c.is_available());
}

#[tokio::test]
async fn ready_is_lost_with_the_connection_and_comes_back() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, caps());
    let mut conn = d.accept().await;
    conn.pong().await;
    wait_available(&c, true).await;
    drop(conn);
    wait_available(&c, false).await;
    let mut conn = d.accept().await;
    conn.pong().await;
    wait_available(&c, true).await;
}

#[tokio::test]
async fn retries_of_a_never_ready_daemon_do_not_flap_the_watch() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, caps());
    let mut ready = c.subscribe_ready();
    let silent = tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let mut conn = d.accept().await;
            let _ = conn.req().await;
            held.push(conn);
        }
    });
    // Several ready_timeout + backoff cycles: nothing to announce.
    let r = tokio::time::timeout(Duration::from_millis(1200), ready.changed()).await;
    assert!(r.is_err(), "a never-ready daemon must not publish changes");
    silent.abort();
}
