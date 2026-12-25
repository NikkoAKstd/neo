//! Client robustness: stale answers, cancel while queued, bounded waits,
//! clamping, backoff. Fake daemon on a temporary unix socket.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_tools::client::{ClientCaps, ToolClient, ToolError};
use neo_tools::wire::{Limits, Request, Response};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixListener;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

struct Daemon {
    listener: UnixListener,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

fn daemon() -> Daemon {
    let dir = tempfile::Builder::new().prefix("hr").tempdir().unwrap();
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
        let mut conn = Conn {
            rd: BufReader::new(r),
            wr: w,
        };
        // Readiness handshake: the client pings first, a live daemon pongs.
        let mut ping = Vec::new();
        if conn.rd.read_until(b'\n', &mut ping).await.unwrap_or(0) > 0 {
            let _ = conn.wr.write_all(b"{\"op\":\"pong\"}\n").await;
        }
        conn
    }
}

impl Conn {
    async fn req(&mut self) -> Option<Request> {
        let mut line = Vec::new();
        if self.rd.read_until(b'\n', &mut line).await.unwrap() == 0 {
            return None;
        }
        Some(Request::parse(&line).expect("valid request"))
    }
    /// Next Exec, skipping Cancel frames; returns (wire id, tool).
    async fn exec(&mut self) -> (String, String) {
        loop {
            match self.req().await.expect("connection open") {
                Request::Exec { call_id, tool, .. } => return (call_id, tool),
                Request::Cancel { .. } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }
    async fn send(&mut self, r: &Response) {
        let mut b = serde_json::to_vec(r).unwrap();
        b.push(b'\n');
        self.wr.write_all(&b).await.unwrap();
    }
}

fn caps() -> ClientCaps {
    ClientCaps {
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        ..ClientCaps::default()
    }
}

fn limits() -> Limits {
    Limits {
        timeout_s: 30,
        max_output: 65536,
    }
}

fn result(call_id: &str, content: &str) -> Response {
    Response::Result {
        call_id: call_id.to_string(),
        ok: true,
        content: content.to_string(),
        truncated: false,
    }
}

async fn wait_available(c: &ToolClient) {
    for _ in 0..500 {
        if c.is_available() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never available");
}

fn chan() -> (mpsc::Sender<String>, mpsc::Receiver<String>) {
    mpsc::channel(16)
}

#[tokio::test]
async fn stale_result_after_a_dropped_call_never_completes_a_new_call_with_the_same_id() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(&d.path, caps()));
    let (a_seen_tx, a_seen_rx) = oneshot::channel();
    let (b_go_tx, b_go_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let (id_a, _) = conn.exec().await;
        let _ = a_seen_tx.send(());
        b_go_rx.await.unwrap();
        let (id_b, _) = conn.exec().await;
        assert_ne!(id_a, id_b, "wire ids must be unique per exec");
        conn.send(&result(&id_a, "stale")).await; // old call answers first
        conn.send(&result(&id_b, "fresh")).await;
        std::future::pending::<()>().await;
    });
    wait_available(&c).await;
    let c2 = c.clone();
    let a = tokio::spawn(async move {
        let (tx, _rx) = chan();
        let _ = c2
            .exec("s", "same", "shell_exec", json!({}), limits(), tx)
            .await;
    });
    a_seen_rx.await.unwrap();
    a.abort();
    let _ = a.await;
    b_go_tx.send(()).unwrap();
    let (tx, _rx) = chan();
    let out = c
        .exec("s", "same", "shell_exec", json!({}), limits(), tx)
        .await
        .unwrap();
    assert_eq!(out.content, "fresh");
    assert_eq!(c.stale_answers(), 1);
}

#[tokio::test]
async fn timed_out_call_returns_timeout_cancels_and_its_id_can_be_reused() {
    let d = daemon();
    let c = ToolClient::connect(
        &d.path,
        ClientCaps {
            answer_grace: Duration::from_millis(50),
            ..caps()
        },
    );
    let (cancel_tx, cancel_rx) = oneshot::channel();
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let (id_a, _) = conn.exec().await;
        let Some(Request::Cancel { call_id }) = conn.req().await else {
            panic!("expected cancel after the timeout")
        };
        assert_eq!(call_id, id_a);
        let _ = cancel_tx.send(());
        let (id_b, _) = conn.exec().await;
        conn.send(&result(&id_a, "stale")).await;
        conn.send(&result(&id_b, "fresh")).await;
        std::future::pending::<()>().await;
    });
    wait_available(&c).await;
    let (tx, _rx) = chan();
    let quick = Limits {
        timeout_s: 0,
        max_output: 100,
    };
    let e = c
        .exec("s", "same", "shell_exec", json!({}), quick, tx.clone())
        .await
        .unwrap_err();
    assert!(matches!(e, ToolError::Timeout), "{e:?}");
    cancel_rx.await.unwrap();
    let out = c
        .exec("s", "same", "shell_exec", json!({}), limits(), tx)
        .await
        .unwrap();
    assert_eq!(out.content, "fresh");
}

#[tokio::test]
async fn cancel_while_queued_for_a_slot_never_runs_the_command() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(
        &d.path,
        ClientCaps {
            max_in_flight: 1,
            ..caps()
        },
    ));
    let (go_tx, go_rx) = oneshot::channel::<()>();
    let (a_seen_tx, a_seen_rx) = oneshot::channel();
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let (id_a, tool_a) = conn.exec().await;
        let _ = a_seen_tx.send(());
        go_rx.await.unwrap();
        conn.send(&result(&id_a, "a done")).await;
        let (id_c, tool_c) = conn.exec().await;
        conn.send(&result(&id_c, "c done")).await;
        (tool_a, tool_c)
    });
    wait_available(&c).await;
    // Cancelled before it even starts (free slot): nothing is sent.
    let pre = CancellationToken::new();
    pre.cancel();
    let (tx, _rx) = chan();
    let e = c
        .exec_with_cancel("s", "p", "pre", json!({}), limits(), tx.clone(), &pre)
        .await
        .unwrap_err();
    assert!(matches!(e, ToolError::Cancelled), "{e:?}");
    // A holds the only slot.
    let c2 = c.clone();
    let tx2 = tx.clone();
    let a = tokio::spawn(async move { c2.exec("s", "a", "a", json!({}), limits(), tx2).await });
    a_seen_rx.await.unwrap();
    // B waits for the slot and is cancelled meanwhile.
    let token = CancellationToken::new();
    let c3 = c.clone();
    let t3 = token.clone();
    let tx3 = tx.clone();
    let b = tokio::spawn(async move {
        c3.exec_with_cancel("s", "b", "b", json!({}), limits(), tx3, &t3)
            .await
    });
    token.cancel();
    let e = b.await.unwrap().unwrap_err();
    assert!(matches!(e, ToolError::Cancelled), "{e:?}");
    go_tx.send(()).unwrap();
    assert_eq!(a.await.unwrap().unwrap().content, "a done");
    let out = c
        .exec("s", "c", "c", json!({}), limits(), tx)
        .await
        .unwrap();
    assert_eq!(out.content, "c done");
    // The daemon only ever saw a then c.
    assert_eq!(srv.await.unwrap(), ("a".to_string(), "c".to_string()));
}

#[tokio::test]
async fn waiting_for_a_slot_is_bounded() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(
        &d.path,
        ClientCaps {
            max_in_flight: 1,
            slot_wait: Duration::from_millis(100),
            ..caps()
        },
    ));
    let (seen_tx, seen_rx) = oneshot::channel();
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        conn.exec().await;
        let _ = seen_tx.send(());
        std::future::pending::<()>().await;
    });
    wait_available(&c).await;
    let c2 = c.clone();
    let _a = tokio::spawn(async move {
        let (tx, _rx) = chan();
        let _ = c2.exec("s", "a", "a", json!({}), limits(), tx).await;
    });
    seen_rx.await.unwrap();
    let (tx, _rx) = chan();
    let e = c
        .exec("s", "b", "b", json!({}), limits(), tx)
        .await
        .unwrap_err();
    assert!(matches!(e, ToolError::Busy), "{e:?}");
}

#[tokio::test]
async fn silent_daemon_after_cancel_is_bounded() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(
        &d.path,
        ClientCaps {
            cancel_wait: Duration::from_millis(100),
            ..caps()
        },
    ));
    let (seen_tx, seen_rx) = oneshot::channel();
    let (cancel_seen_tx, cancel_seen_rx) = oneshot::channel();
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let (id, _) = conn.exec().await;
        let _ = seen_tx.send(());
        let Some(Request::Cancel { call_id }) = conn.req().await else {
            panic!("expected cancel")
        };
        assert_eq!(call_id, id);
        let _ = cancel_seen_tx.send(());
        std::future::pending::<()>().await; // never answers
    });
    wait_available(&c).await;
    let token = CancellationToken::new();
    let t2 = token.clone();
    let c2 = c.clone();
    let call = tokio::spawn(async move {
        let (tx, _rx) = chan();
        c2.exec_with_cancel("s", "x", "shell_exec", json!({}), limits(), tx, &t2)
            .await
    });
    seen_rx.await.unwrap();
    token.cancel();
    let e = tokio::time::timeout(Duration::from_secs(3), call)
        .await
        .expect("bounded")
        .unwrap()
        .unwrap_err();
    assert!(matches!(e, ToolError::CancelUnconfirmed), "{e:?}");
    cancel_seen_rx.await.unwrap();
}

#[tokio::test]
async fn permits_are_released_when_calls_are_dropped() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(
        &d.path,
        ClientCaps {
            max_in_flight: 1,
            ..caps()
        },
    ));
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        loop {
            let (id, tool) = conn.exec().await;
            let _ = seen_tx.send(());
            if tool == "ok" {
                conn.send(&result(&id, "fine")).await;
            }
        }
    });
    wait_available(&c).await;
    for i in 0..6 {
        let c2 = c.clone();
        let h = tokio::spawn(async move {
            let (tx, _rx) = chan();
            let _ = c2
                .exec("s", &format!("d{i}"), "hang", json!({}), limits(), tx)
                .await;
        });
        seen_rx.recv().await.unwrap();
        h.abort();
    }
    let (tx, _rx) = chan();
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        c.exec("s", "last", "ok", json!({}), limits(), tx),
    )
    .await
    .expect("slot available again")
    .unwrap();
    assert_eq!(out.content, "fine");
}

#[tokio::test]
async fn untrusted_output_is_clamped() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, caps());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let (id, _) = conn.exec().await;
        conn.send(&Response::Progress {
            call_id: id.clone(),
            chunk: "p".repeat(100_000),
        })
        .await;
        conn.send(&result(&id, &"é".repeat(500))).await;
        std::future::pending::<()>().await;
    });
    wait_available(&c).await;
    let (tx, mut rx) = chan();
    let small = Limits {
        timeout_s: 30,
        max_output: 11,
    };
    let out = c
        .exec("s", "c", "shell_exec", json!({}), small, tx)
        .await
        .unwrap();
    assert!(out.truncated);
    assert_eq!(out.content, "é".repeat(5)); // 11 bytes cut on a char boundary
    let chunk = rx.recv().await.unwrap();
    assert_eq!(chunk.len(), 4096);
}

#[tokio::test]
async fn backoff_does_not_reset_on_a_connection_that_closes_at_once() {
    let d = daemon();
    let _c = ToolClient::connect(
        &d.path,
        ClientCaps {
            backoff_min: Duration::from_millis(50),
            backoff_max: Duration::from_millis(400),
            ..ClientCaps::default()
        },
    );
    let mut times = Vec::new();
    for _ in 0..4 {
        let conn = d.accept().await;
        times.push(Instant::now());
        drop(conn);
    }
    let gaps: Vec<Duration> = times.windows(2).map(|w| w[1] - w[0]).collect();
    // Sleeps never run short: 50 ms, then 100, then 200 (not 50 each time).
    assert!(gaps[0] >= Duration::from_millis(50), "{gaps:?}");
    assert!(gaps[1] >= Duration::from_millis(100), "{gaps:?}");
    assert!(gaps[2] >= Duration::from_millis(200), "{gaps:?}");
}
