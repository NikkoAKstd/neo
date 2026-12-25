//! Client tests against a fake daemon on a temporary unix socket.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use neo_core::{Tool, ToolCtx};
use neo_tools::client::{ClientCaps, ToolClient, ToolError};
use neo_tools::proxy::ProxyTool;
use neo_tools::wire::{Limits, Request, Response, MAX_FRAME};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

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
        let (s, _): (UnixStream, _) = self.listener.accept().await.unwrap();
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
    /// Next request, `None` at EOF.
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
    async fn raw(&mut self, b: &[u8]) {
        let _ = self.wr.write_all(b).await;
    }
}

fn fast() -> ClientCaps {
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

async fn wait_available(c: &ToolClient, want: bool) {
    for _ in 0..500 {
        if c.is_available() == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("is_available never became {want}");
}

fn chan() -> (mpsc::Sender<String>, mpsc::Receiver<String>) {
    mpsc::channel(16)
}

fn ok(call_id: String, content: &str) -> Response {
    Response::Result {
        call_id,
        ok: true,
        content: content.into(),
        truncated: false,
    }
}

#[tokio::test]
async fn round_trip() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let Some(Request::Exec {
            call_id,
            session_id,
            tool,
            args,
            limits,
            ..
        }) = conn.req().await
        else {
            panic!("expected exec")
        };
        assert_eq!(session_id, "s1");
        assert_eq!(tool, "read_file");
        assert_eq!(args, json!({"path": "a.txt"}));
        assert_eq!(limits.timeout_s, 30);
        conn.send(&Response::Result {
            call_id,
            ok: true,
            content: "hello".into(),
            truncated: true,
        })
        .await;
        conn
    });
    wait_available(&c, true).await;
    let (tx, _rx) = chan();
    let out = c
        .exec(
            "s1",
            "c1",
            "read_file",
            json!({"path": "a.txt"}),
            limits(),
            tx,
        )
        .await
        .unwrap();
    assert_eq!(out.content, "hello");
    assert!(out.truncated);
    srv.await.unwrap();
}

#[tokio::test]
async fn daemon_error_and_failed_result_are_tool_errors() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        for _ in 0..2 {
            let Some(Request::Exec { call_id, tool, .. }) = conn.req().await else {
                return;
            };
            if tool == "a" {
                conn.send(&Response::Error {
                    call_id,
                    code: "bad_args".into(),
                })
                .await;
            } else {
                conn.send(&Response::Result {
                    call_id,
                    ok: false,
                    content: "exit 3".into(),
                    truncated: false,
                })
                .await;
            }
        }
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    let (tx, _rx) = chan();
    let e = c
        .exec("s", "1", "a", json!({}), limits(), tx.clone())
        .await
        .unwrap_err();
    assert!(e.to_string().contains("bad_args"), "{e}");
    let e = c
        .exec("s", "2", "b", json!({}), limits(), tx)
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "exit 3");
}

#[tokio::test]
async fn progress_is_forwarded_in_order() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn.req().await else {
            return;
        };
        for chunk in ["a", "b"] {
            conn.send(&Response::Progress {
                call_id: call_id.clone(),
                chunk: chunk.into(),
            })
            .await;
        }
        conn.send(&ok(call_id, "ab")).await;
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    let (tx, mut rx) = chan();
    let out = c
        .exec("s", "c", "shell_exec", json!({}), limits(), tx)
        .await
        .unwrap();
    assert_eq!(out.content, "ab");
    assert_eq!(rx.recv().await.unwrap(), "a");
    assert_eq!(rx.recv().await.unwrap(), "b");
}

#[tokio::test]
async fn proxy_cancel_sends_cancel_then_waits_for_the_final_result() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(&d.path, fast()));
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn.req().await else {
            return;
        };
        let Some(Request::Cancel { call_id: cc }) = conn.req().await else {
            panic!("expected cancel")
        };
        assert_eq!(cc, call_id);
        let _ = seen_tx.send(());
        // The daemon takes a moment to kill the process group, then answers.
        tokio::time::sleep(Duration::from_millis(100)).await;
        conn.send(&Response::Result {
            call_id,
            ok: false,
            content: "partial\n[interrupted] exit_code:130".into(),
            truncated: false,
        })
        .await;
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    let tool = ProxyTool::new(c.clone(), "shell_exec").unwrap();
    let cancel = CancellationToken::new();
    let (ptx, _prx) = chan();
    let ctx = ToolCtx {
        session_id: "s".into(),
        call_id: "c9".into(),
        cancel: cancel.clone(),
        progress: ptx,
        host: None,
    };
    let canceller = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        canceller.cancel();
    });
    let started = tokio::time::Instant::now();
    let res = tool.call(ctx, json!({"command": "sleep 100"})).await;
    // It returned the daemon's own result, and only after the daemon answered.
    assert_eq!(res.unwrap_err(), "partial\n[interrupted] exit_code:130");
    assert!(started.elapsed() >= Duration::from_millis(140));
    seen_rx.await.unwrap();
}

#[tokio::test]
async fn dropping_a_call_sends_a_best_effort_cancel() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(&d.path, fast()));
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn.req().await else {
            panic!()
        };
        let _ = seen_tx.send(());
        let Some(Request::Cancel { call_id: cc }) = conn.req().await else {
            panic!("expected cancel")
        };
        assert_eq!(cc, call_id);
    });
    wait_available(&c, true).await;
    let (tx, _rx) = chan();
    let c2 = c.clone();
    let h = tokio::spawn(async move {
        let _ = c2
            .exec("s", "x", "shell_exec", json!({}), limits(), tx)
            .await;
    });
    seen_rx.await.unwrap();
    h.abort();
    tokio::time::timeout(Duration::from_secs(3), srv)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn daemon_cut_mid_call_fails_the_call_without_blocking() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let _ = conn.req().await;
        drop(conn); // dies mid-call; nobody accepts again
        std::future::pending::<()>().await;
        drop(d);
    });
    let (tx, _rx) = chan();
    let r = tokio::time::timeout(
        Duration::from_secs(3),
        c.exec("s", "c", "shell_exec", json!({}), limits(), tx),
    )
    .await
    .expect("must not block");
    assert!(r.is_err());
}

#[tokio::test]
async fn reconnects_after_the_daemon_drops_the_connection() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        // First connection: closed at once.
        let first = d.accept().await;
        drop(first);
        // Second connection: serves one exec.
        let mut conn = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn.req().await else {
            return;
        };
        conn.send(&ok(call_id, "again")).await;
        std::future::pending::<()>().await;
    });
    let (tx, _rx) = chan();
    let mut out = None;
    for i in 0..100 {
        match c
            .exec(
                "s",
                &format!("c{i}"),
                "read_file",
                json!({}),
                limits(),
                tx.clone(),
            )
            .await
        {
            Ok(o) => {
                out = Some(o);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(30)).await,
        }
    }
    assert_eq!(out.expect("reconnected").content, "again");
}

#[tokio::test]
async fn unavailable_daemon_fails_fast_and_connects_later() {
    let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let path = dir.path().join("late.sock");
    let c = ToolClient::connect(&path, fast());
    assert!(!c.is_available());
    let (tx, _rx) = chan();
    let r = tokio::time::timeout(
        Duration::from_secs(1),
        c.exec("s", "c", "read_file", json!({}), limits(), tx),
    )
    .await
    .expect("fails fast");
    assert!(matches!(r, Err(ToolError::Unavailable)));
    // The daemon shows up later.
    // A live daemon answers the readiness ping, so only now is it available.
    let d = Daemon {
        listener: UnixListener::bind(&path).unwrap(),
        path: path.clone(),
        _dir: dir,
    };
    let srv = tokio::spawn(async move {
        let _conn = d.accept().await;
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    srv.abort();
}

#[tokio::test]
async fn oversized_frame_closes_the_connection_then_reconnects() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let _ = conn.req().await;
        let big = vec![b'x'; MAX_FRAME + 4096];
        conn.raw(&big).await;
        conn.raw(b"\n").await;
        let mut conn2 = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn2.req().await else {
            return;
        };
        conn2.send(&ok(call_id, "ok")).await;
        std::future::pending::<()>().await;
    });
    let (tx, _rx) = chan();
    let r = tokio::time::timeout(
        Duration::from_secs(3),
        c.exec("s", "a", "read_file", json!({}), limits(), tx.clone()),
    )
    .await
    .expect("must not block");
    assert!(r.is_err());
    let mut out = None;
    for i in 0..100 {
        if let Ok(o) = c
            .exec(
                "s",
                &format!("b{i}"),
                "read_file",
                json!({}),
                limits(),
                tx.clone(),
            )
            .await
        {
            out = Some(o);
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(out.expect("reconnected").content, "ok");
}

#[tokio::test]
async fn fifth_concurrent_call_waits_for_a_free_slot() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(&d.path, fast()));
    let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
    let (go_tx, mut go_rx) = mpsc::unbounded_channel::<()>();
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let mut ids = Vec::new();
        loop {
            tokio::select! {
                r = conn.req() => {
                    let Some(Request::Exec { call_id, .. }) = r else { return };
                    ids.push(call_id.clone());
                    let _ = seen_tx.send(call_id);
                }
                Some(()) = go_rx.recv() => {
                    let id = ids.remove(0);
                    conn.send(&ok(id, "done")).await;
                }
            }
        }
    });
    wait_available(&c, true).await;
    let mut handles = Vec::new();
    for i in 0..5 {
        let c = c.clone();
        handles.push(tokio::spawn(async move {
            let (tx, _rx) = chan();
            c.exec("s", &format!("c{i}"), "shell_exec", json!({}), limits(), tx)
                .await
        }));
    }
    let mut first = Vec::new();
    for _ in 0..4 {
        first.push(
            tokio::time::timeout(Duration::from_secs(2), seen_rx.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(300), seen_rx.recv())
            .await
            .is_err(),
        "5th exec must not reach the daemon yet"
    );
    go_tx.send(()).unwrap();
    let fifth = tokio::time::timeout(Duration::from_secs(2), seen_rx.recv())
        .await
        .expect("5th released after a slot frees")
        .unwrap();
    assert!(!first.contains(&fifth));
    first.push(fifth);
    let mut calls: Vec<String> = first
        .iter()
        .map(|id| id.split('#').next().unwrap().to_string())
        .collect();
    calls.sort();
    assert_eq!(calls, ["s/c0", "s/c1", "s/c2", "s/c3", "s/c4"]);
    for _ in 0..4 {
        go_tx.send(()).unwrap();
    }
    for h in handles {
        assert_eq!(h.await.unwrap().unwrap().content, "done");
    }
}

#[tokio::test]
async fn garbage_and_unknown_op_lines_are_ignored() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn.req().await else {
            return;
        };
        conn.raw(b"\xff\xfe not json\n").await;
        conn.raw(b"\n").await;
        conn.raw(br#"{"op":"from_the_future","call_id":"x"}"#).await;
        conn.raw(b"\n").await;
        conn.raw(br#"{"op":"result","call_id":"nobody","ok":true,"content":"","truncated":false}"#)
            .await;
        conn.raw(b"\n").await;
        conn.send(&ok(call_id, "fine")).await;
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    let (tx, _rx) = chan();
    let out = c
        .exec("s", "c", "read_file", json!({}), limits(), tx)
        .await
        .unwrap();
    assert_eq!(out.content, "fine");
}

#[tokio::test]
async fn frame_dribbled_byte_by_byte_is_reassembled() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn.req().await else {
            return;
        };
        let mut b = serde_json::to_vec(&ok(call_id, "slow")).unwrap();
        b.push(b'\n');
        for byte in b {
            conn.raw(&[byte]).await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    let (tx, _rx) = chan();
    let out = c
        .exec("s", "c", "read_file", json!({}), limits(), tx)
        .await
        .unwrap();
    assert_eq!(out.content, "slow");
}

#[tokio::test]
async fn slow_progress_consumer_does_not_stall_the_connection() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        let Some(Request::Exec { call_id, .. }) = conn.req().await else {
            return;
        };
        for i in 0..2000 {
            conn.send(&Response::Progress {
                call_id: call_id.clone(),
                chunk: format!("line {i}\n"),
            })
            .await;
        }
        conn.send(&ok(call_id, "end")).await;
        std::future::pending::<()>().await;
    });
    // Capacity 1 and nobody reads: progress is dropped, the result still lands.
    wait_available(&c, true).await;
    let (tx, rx) = mpsc::channel(1);
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        c.exec("s", "c", "shell_exec", json!({}), limits(), tx),
    )
    .await
    .expect("not stalled")
    .unwrap();
    assert_eq!(out.content, "end");
    drop(rx);
}

#[tokio::test]
async fn oversized_request_is_refused_locally() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    tokio::spawn(async move {
        let _c = d.accept().await;
        std::future::pending::<()>().await;
    });
    wait_available(&c, true).await;
    let (tx, _rx) = chan();
    let huge = "x".repeat(MAX_FRAME);
    let r = c
        .exec(
            "s",
            "c",
            "write_file",
            json!({"content": huge}),
            limits(),
            tx,
        )
        .await;
    assert!(matches!(r, Err(ToolError::RequestTooLarge)), "{r:?}");
    assert!(c.is_available());
}

#[tokio::test]
async fn workspace_drop_is_sent() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        conn.req().await
    });
    wait_available(&c, true).await;
    c.workspace_drop("sess-1").await.unwrap();
    assert_eq!(
        srv.await.unwrap(),
        Some(Request::WorkspaceDrop {
            session_id: "sess-1".into()
        })
    );
}

#[tokio::test]
async fn dropping_the_client_closes_the_connection() {
    let d = daemon();
    let c = ToolClient::connect(&d.path, fast());
    let mut conn = d.accept().await;
    wait_available(&c, true).await;
    drop(c);
    let r = tokio::time::timeout(Duration::from_secs(2), conn.req())
        .await
        .expect("connection closed after drop");
    assert!(r.is_none());
}

/// `compact` is the server's: set on a direct call of the model when the setting is on, never on
/// one made by a script (it reads the output), in the background, or because the model wrote it.
#[tokio::test]
async fn compact_is_sent_for_the_calls_of_the_model_only() {
    let d = daemon();
    let c = Arc::new(ToolClient::connect(&d.path, fast()));
    let (args_tx, mut args_rx) = mpsc::channel(8);
    tokio::spawn(async move {
        let mut conn = d.accept().await;
        while let Some(Request::Exec { call_id, args, .. }) = conn.req().await {
            args_tx.send(args).await.unwrap();
            conn.send(&Response::Result {
                call_id,
                ok: true,
                content: "x".into(),
                truncated: false,
            })
            .await;
        }
    });
    wait_available(&c, true).await;
    for (on, call_id, args, expected) in [
        (true, "c1", json!({"command": "ls"}), true),
        (true, "", json!({"command": "ls"}), false),
        (true, "", json!({"command": "rtk recall 70225f44"}), true),
        (
            false,
            "c1",
            json!({"command": "ls", "compact": true}),
            false,
        ),
    ] {
        let tool = ProxyTool::new(c.clone(), "shell_exec")
            .unwrap()
            .with_compact_output(on);
        let (ptx, _prx) = chan();
        let ctx = ToolCtx {
            session_id: "s".into(),
            call_id: call_id.into(),
            cancel: CancellationToken::new(),
            progress: ptx,
            host: None,
        };
        let label = format!("{on} {call_id:?} {args}");
        let args = tool.prepare_args("s", args);
        tool.call(ctx, args).await.unwrap();
        let sent = args_rx.recv().await.unwrap();
        assert_eq!(
            sent.get("compact") == Some(&json!(true)),
            expected,
            "{label}"
        );
        assert_ne!(sent.get("compact"), Some(&json!(false)));
    }
}
