//! `callback` frames: the client against a fake daemon, and the real daemon
//! connection loop against a raw socket.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use neo_tools::client::{CallbackAnswer, CallbackReq, ClientCaps, ToolClient, ToolError};
use neo_tools::daemon::server::{
    serve, stale_callback_results, CallCtx, ExecCall, ServerCaps, ToolRunner,
};
use neo_tools::daemon::Output;
use neo_tools::wire::{Limits, Request, Response, MAX_FRAME};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------- fake daemon

struct Fake {
    listener: UnixListener,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

fn fake() -> Fake {
    let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let path = dir.path().join("s.sock");
    let listener = UnixListener::bind(&path).unwrap();
    Fake {
        listener,
        path,
        _dir: dir,
    }
}

struct FConn {
    rd: BufReader<OwnedReadHalf>,
    wr: OwnedWriteHalf,
}

impl Fake {
    async fn accept(&self) -> FConn {
        let (s, _) = self.listener.accept().await.unwrap();
        let (r, w) = s.into_split();
        let mut conn = FConn {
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

impl FConn {
    async fn req(&mut self) -> Option<Request> {
        let mut line = Vec::new();
        let n = tokio::time::timeout(Duration::from_secs(5), self.rd.read_until(b'\n', &mut line))
            .await
            .expect("request in time")
            .unwrap();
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

fn cb(call_id: &str, cb_id: &str, tool: &str) -> Response {
    Response::Callback {
        call_id: call_id.into(),
        cb_id: cb_id.into(),
        tool: tool.into(),
        args: json!({"n": 1}),
    }
}

fn done(call_id: String) -> Response {
    Response::Result {
        call_id,
        ok: true,
        content: "end".into(),
        truncated: false,
    }
}

async fn exec_id(conn: &mut FConn) -> String {
    match conn.req().await {
        Some(Request::Exec { call_id, .. }) => call_id,
        other => panic!("expected exec, got {other:?}"),
    }
}

type Handler =
    Box<dyn FnMut(CallbackReq) -> neo_tools::client::BoxFuture<'static, CallbackAnswer> + Send>;

fn echo_handler(calls: Arc<AtomicUsize>) -> Handler {
    Box::new(move |req: CallbackReq| {
        calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            CallbackAnswer {
                ok: true,
                content: format!("{}:{}", req.tool, req.args),
            }
        })
    })
}

#[allow(clippy::too_many_arguments)]
async fn run(
    c: &ToolClient,
    call: &str,
    cancel: &CancellationToken,
    h: Handler,
) -> Result<neo_core::ToolOutput, ToolError> {
    let (tx, _rx) = mpsc::channel(16);
    c.exec_with_callbacks(
        "s",
        call,
        "execute_code",
        json!({}),
        limits(),
        tx,
        cancel,
        h,
    )
    .await
}

#[tokio::test]
async fn callback_round_trip_in_order_and_duplicate_refused() {
    let d = fake();
    let c = ToolClient::connect(&d.path, fast());
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        // Two callbacks at once: served one at a time, in order.
        conn.send(&cb(&id, "a", "read_file")).await;
        conn.send(&cb(&id, "b", "web_fetch")).await;
        conn.send(&cb(&id, "a", "read_file")).await; // repeated cb_id
        let mut got = vec![];
        for _ in 0..3 {
            let Some(Request::CallbackResult {
                call_id,
                cb_id,
                ok,
                content,
            }) = conn.req().await
            else {
                panic!("expected callback_result")
            };
            assert_eq!(call_id, id);
            got.push((cb_id, ok, content));
        }
        conn.send(&done(id)).await;
        (conn, got)
    });
    wait_available(&c, true).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let out = run(
        &c,
        "1",
        &CancellationToken::new(),
        echo_handler(calls.clone()),
    )
    .await
    .unwrap();
    assert_eq!(out.content, "end");
    let (_conn, got) = srv.await.unwrap();
    assert_eq!(got[0], ("a".into(), true, r#"read_file:{"n":1}"#.into()));
    assert_eq!(got[1], ("b".into(), true, r#"web_fetch:{"n":1}"#.into()));
    assert_eq!(got[2].0, "a");
    assert!(!got[2].1, "repeated cb_id refused");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "handler not called twice");
}

#[tokio::test]
async fn callback_for_unknown_call_is_refused_at_once_and_counted() {
    let d = fake();
    let c = ToolClient::connect(&d.path, fast());
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        conn.send(&cb("nobody/0#9", "x", "read_file")).await;
        // Answered at once, so the daemon's request fails fast instead of
        // waiting for its callback timeout.
        match conn.req().await {
            Some(Request::CallbackResult {
                call_id,
                cb_id,
                ok,
                content,
            }) => {
                assert_eq!(
                    (call_id.as_str(), cb_id.as_str(), ok, content.as_str()),
                    ("nobody/0#9", "x", false, "unknown_call")
                );
            }
            other => panic!("expected callback_result, got {other:?}"),
        }
        conn.send(&done(id)).await;
        conn
    });
    wait_available(&c, true).await;
    let calls = Arc::new(AtomicUsize::new(0));
    run(
        &c,
        "1",
        &CancellationToken::new(),
        echo_handler(calls.clone()),
    )
    .await
    .unwrap();
    assert_eq!(c.stale_answers(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    srv.await.unwrap();
}

#[tokio::test]
async fn plain_exec_refuses_callbacks() {
    let d = fake();
    let c = ToolClient::connect(&d.path, fast());
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        conn.send(&cb(&id, "a", "read_file")).await;
        let Some(Request::CallbackResult { ok, .. }) = conn.req().await else {
            panic!("expected refusal")
        };
        assert!(!ok);
        conn.send(&done(id)).await;
        conn
    });
    wait_available(&c, true).await;
    let (tx, _rx) = mpsc::channel(4);
    c.exec("s", "1", "execute_code", json!({}), limits(), tx)
        .await
        .unwrap();
    srv.await.unwrap();
}

#[tokio::test]
async fn oversized_frames_fail_cleanly() {
    let d = fake();
    let c = ToolClient::connect(&d.path, fast());
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        // Handler answers 2 MiB: the answer is clamped to fit one frame.
        conn.send(&cb(&id, "a", "big")).await;
        let mut line = Vec::new();
        conn.rd.read_until(b'\n', &mut line).await.unwrap();
        assert!(
            line.len() <= MAX_FRAME + 1,
            "answer frame is {}",
            line.len()
        );
        let Request::CallbackResult { ok, content, .. } = Request::parse(&line).unwrap() else {
            panic!()
        };
        assert!(ok && !content.is_empty() && content.len() < 2 * 1024 * 1024);
        // A callback frame over 1 MiB drops the connection.
        let huge = Response::Callback {
            call_id: id,
            cb_id: "b".into(),
            tool: "t".into(),
            args: json!("x".repeat(MAX_FRAME + 10)),
        };
        let mut b = serde_json::to_vec(&huge).unwrap();
        b.push(b'\n');
        let _ = conn.wr.write_all(&b).await;
        conn
    });
    wait_available(&c, true).await;
    let h: Handler = Box::new(|_| {
        Box::pin(async {
            CallbackAnswer {
                ok: true,
                content: "y".repeat(2 * 1024 * 1024),
            }
        })
    });
    let e = run(&c, "1", &CancellationToken::new(), h)
        .await
        .unwrap_err();
    assert!(matches!(e, ToolError::Disconnected), "{e}");
    srv.await.unwrap();
}

#[tokio::test]
async fn handler_stops_being_polled_on_cancel_and_cap_of_four_holds() {
    let d = fake();
    let c = Arc::new(ToolClient::connect(&d.path, fast()));
    let started = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    struct OnDrop(Arc<AtomicUsize>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let mut ids = vec![];
        for _ in 0..4 {
            ids.push(exec_id(&mut conn).await);
        }
        for id in &ids {
            conn.send(&cb(id, "a", "slow")).await;
        }
        // The fifth exec must not arrive while four are in flight.
        let fifth = tokio::time::timeout(Duration::from_millis(300), conn.req()).await;
        assert!(fifth.is_err(), "5th call sent: {fifth:?}");
        conn
    });
    wait_available(&c, true).await;
    let cancel = CancellationToken::new();
    let mut tasks = vec![];
    for i in 0..5 {
        let (c, cancel) = (c.clone(), cancel.clone());
        let (started, dropped) = (started.clone(), dropped.clone());
        tasks.push(tokio::spawn(async move {
            let h: Handler = Box::new(move |_| {
                started.fetch_add(1, Ordering::SeqCst);
                let g = OnDrop(dropped.clone());
                Box::pin(async move {
                    let _g = g;
                    std::future::pending::<CallbackAnswer>().await
                })
            });
            run(&c, &i.to_string(), &cancel, h).await
        }));
    }
    let _conn = srv.await.unwrap();
    assert_eq!(started.load(Ordering::SeqCst), 4);
    cancel.cancel();
    for t in tasks {
        let _ = t.await.unwrap(); // CancelUnconfirmed / Cancelled
    }
    assert_eq!(dropped.load(Ordering::SeqCst), 4, "handler futures dropped");
}

#[tokio::test]
async fn overlong_cb_id_is_ignored_and_counted() {
    let d = fake();
    let c = ToolClient::connect(&d.path, fast());
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        conn.send(&cb(&id, &"i".repeat(65), "read_file")).await;
        conn.send(&cb(&id, &"j".repeat(64), "read_file")).await; // at the limit
        let Some(Request::CallbackResult { cb_id, ok, .. }) = conn.req().await else {
            panic!("expected callback_result")
        };
        assert_eq!((cb_id.len(), ok), (64, true));
        conn.send(&done(id)).await;
        conn
    });
    wait_available(&c, true).await;
    let calls = Arc::new(AtomicUsize::new(0));
    run(
        &c,
        "1",
        &CancellationToken::new(),
        echo_handler(calls.clone()),
    )
    .await
    .unwrap();
    assert_eq!(c.stale_answers(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    srv.await.unwrap();
}

#[tokio::test]
async fn callbacks_per_call_are_capped() {
    let d = fake();
    let caps = ClientCaps {
        max_callbacks_per_call: 2,
        ..fast()
    };
    let c = ToolClient::connect(&d.path, caps);
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        let mut got = vec![];
        for n in 0..3 {
            conn.send(&cb(&id, &format!("c{n}"), "t")).await;
            let Some(Request::CallbackResult { ok, content, .. }) = conn.req().await else {
                panic!("expected callback_result")
            };
            got.push((ok, content));
        }
        conn.send(&done(id)).await;
        (conn, got)
    });
    wait_available(&c, true).await;
    let calls = Arc::new(AtomicUsize::new(0));
    run(
        &c,
        "1",
        &CancellationToken::new(),
        echo_handler(calls.clone()),
    )
    .await
    .unwrap();
    let (_conn, got) = srv.await.unwrap();
    assert!(got[0].0 && got[1].0);
    assert_eq!(got[2], (false, "callback_overflow".to_string()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// Time spent serving a callback (an approval, a nested tool) is not
/// counted against the call's `timeout_s`.
#[tokio::test]
async fn serving_a_callback_does_not_count_against_the_call_deadline() {
    let d = fake();
    let caps = ClientCaps {
        answer_grace: Duration::from_millis(200),
        ..fast()
    };
    let c = ToolClient::connect(&d.path, caps);
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        conn.send(&cb(&id, "a", "write_file")).await;
        let Some(Request::CallbackResult { ok, .. }) = conn.req().await else {
            panic!("expected callback_result")
        };
        assert!(ok);
        conn.send(&done(id)).await;
        conn
    });
    wait_available(&c, true).await;
    let h: Handler = Box::new(|_| {
        Box::pin(async {
            // Longer than timeout_s + answer_grace.
            tokio::time::sleep(Duration::from_millis(2500)).await;
            CallbackAnswer {
                ok: true,
                content: "approved".into(),
            }
        })
    });
    let (tx, _rx) = mpsc::channel(4);
    let lim = Limits {
        timeout_s: 1,
        max_output: 65536,
    };
    let out = c
        .exec_with_callbacks(
            "s",
            "1",
            "execute_code",
            json!({}),
            lim,
            tx,
            &CancellationToken::new(),
            h,
        )
        .await
        .expect("the wait for the callback was counted");
    assert_eq!(out.content, "end");
    srv.await.unwrap();
}

/// A call that keeps waiting on callbacks is still bounded: by the wall
/// ceiling `max_call_wall` (plus `answer_grace`).
#[tokio::test]
async fn a_call_waiting_on_callbacks_hits_the_wall_ceiling() {
    let d = fake();
    let caps = ClientCaps {
        answer_grace: Duration::from_millis(200),
        max_call_wall: Duration::from_millis(1500),
        ..fast()
    };
    let c = ToolClient::connect(&d.path, caps);
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        conn.send(&cb(&id, "a", "write_file")).await;
        tokio::time::sleep(Duration::from_secs(10)).await;
        conn
    });
    wait_available(&c, true).await;
    let h: Handler = Box::new(|_| Box::pin(std::future::pending::<CallbackAnswer>()));
    let (tx, _rx) = mpsc::channel(4);
    let lim = Limits {
        timeout_s: 1,
        max_output: 65536,
    };
    let start = std::time::Instant::now();
    let e = tokio::time::timeout(
        Duration::from_secs(6),
        c.exec_with_callbacks(
            "s",
            "1",
            "execute_code",
            json!({}),
            lim,
            tx,
            &CancellationToken::new(),
            h,
        ),
    )
    .await
    .expect("no wall ceiling")
    .unwrap_err();
    assert!(matches!(e, ToolError::Timeout), "{e}");
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(1600), "{took:?}");
    srv.abort();
}

#[tokio::test]
async fn callback_cancel_drops_the_handler_and_serves_the_next() {
    let d = fake();
    let c = ToolClient::connect(&d.path, fast());
    let dropped = Arc::new(AtomicUsize::new(0));
    struct OnDrop(Arc<AtomicUsize>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let srv = tokio::spawn(async move {
        let mut conn = d.accept().await;
        let id = exec_id(&mut conn).await;
        conn.send(&cb(&id, "a", "slow")).await;
        conn.send(&cb(&id, "b", "fast")).await;
        conn.send(&cb(&id, "q", "fast")).await; // queued, then cancelled
        conn.send(&Response::CallbackCancel {
            call_id: id.clone(),
            cb_id: "q".into(),
        })
        .await;
        conn.send(&Response::CallbackCancel {
            call_id: id.clone(),
            cb_id: "a".into(),
        })
        .await;
        let Some(Request::CallbackResult { cb_id, content, .. }) = conn.req().await else {
            panic!("expected callback_result")
        };
        assert_eq!((cb_id.as_str(), content.as_str()), ("b", r#"fast:{"n":1}"#));
        conn.send(&done(id)).await;
        conn
    });
    wait_available(&c, true).await;
    let d2 = dropped.clone();
    let h: Handler = Box::new(move |req| {
        let g = OnDrop(d2.clone());
        Box::pin(async move {
            let _g = g;
            if req.tool == "slow" {
                std::future::pending::<()>().await;
            }
            CallbackAnswer {
                ok: true,
                content: format!("{}:{}", req.tool, req.args),
            }
        })
    });
    run(&c, "1", &CancellationToken::new(), h).await.unwrap();
    // "a" was dropped by the cancel, "b" finished, "q" never started.
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
    srv.await.unwrap();
}

// ---------------------------------------------------------------- real daemon

/// `ask` runs one callback and reports its outcome; `ask2` runs two at once;
/// `wait` reports `is_waiting` around a callback.
struct Runner {
    waiting_seen: AtomicUsize,
    /// What a request sent after its call ended got (tool `leak`).
    leaked_slot: Arc<std::sync::Mutex<Option<Result<String, String>>>>,
}

#[async_trait]
impl ToolRunner for Runner {
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        let fmt = |r: Result<String, String>| Output {
            ok: r.is_ok(),
            content: match r {
                Ok(s) => format!("ok:{s}"),
                Err(e) => format!("err:{e}"),
            },
            truncated: false,
        };
        match call.tool.as_str() {
            "ask" => Ok(fmt(ctx.callbacks.request("read_file", call.args).await)),
            "ask_big" => Ok(fmt(ctx
                .callbacks
                .request("t", json!("x".repeat(MAX_FRAME)))
                .await)),
            "wait" => {
                assert!(!ctx.callbacks.is_waiting());
                let port = ctx.callbacks.clone();
                let t = tokio::spawn(async move { port.request("t", json!({})).await });
                for _ in 0..200 {
                    if ctx.callbacks.is_waiting() {
                        self.waiting_seen.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let r = t.await.unwrap();
                assert!(!ctx.callbacks.is_waiting());
                Ok(fmt(r))
            }
            "ask_drop" => {
                let r = tokio::time::timeout(
                    Duration::from_millis(100),
                    ctx.callbacks.request("t", json!({})),
                )
                .await;
                Ok(fmt(Err(format!("dropped:{}", r.is_err()))))
            }
            "ask_then_spin" => {
                let r = ctx.callbacks.request("t", json!({})).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                Ok(fmt(r))
            }
            "leak" => {
                // A task that outlives the call and keeps the port.
                let port = ctx.callbacks.clone();
                let me = self.leaked_slot.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let r = port.request("t", json!({})).await;
                    *me.lock().unwrap() = Some(r);
                });
                Ok(fmt(Ok("done".into())))
            }
            _ => Err("unknown_tool".into()),
        }
    }
    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

struct Real {
    path: PathBuf,
    runner: Arc<Runner>,
    _dir: tempfile::TempDir,
}

async fn real(callback_timeout: Duration) -> Real {
    real_caps(ServerCaps {
        cancel_grace: Duration::from_millis(300),
        callback_timeout,
        ..ServerCaps::default()
    })
    .await
}

async fn real_caps(caps: ServerCaps) -> Real {
    let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let path = dir.path().join("t.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let runner = Arc::new(Runner {
        waiting_seen: AtomicUsize::new(0),
        leaked_slot: Arc::default(),
    });
    tokio::spawn(serve(listener, runner.clone(), caps));
    Real {
        path,
        runner,
        _dir: dir,
    }
}

struct RConn {
    rd: BufReader<OwnedReadHalf>,
    wr: OwnedWriteHalf,
}

impl Real {
    async fn connect(&self) -> RConn {
        let s = UnixStream::connect(&self.path).await.unwrap();
        let (r, w) = s.into_split();
        RConn {
            rd: BufReader::new(r),
            wr: w,
        }
    }
}

impl RConn {
    async fn send(&mut self, v: Value) {
        let mut b = serde_json::to_vec(&v).unwrap();
        b.push(b'\n');
        self.wr.write_all(&b).await.unwrap();
    }
    async fn next(&mut self) -> Option<Response> {
        let mut line = Vec::new();
        let n = tokio::time::timeout(Duration::from_secs(5), self.rd.read_until(b'\n', &mut line))
            .await
            .expect("daemon answered in time")
            .unwrap_or(0);
        if n == 0 {
            return None;
        }
        Some(Response::parse(&line).expect("valid response"))
    }
    async fn exec(&mut self, id: &str, tool: &str) {
        self.exec_t(id, tool, 30).await;
    }
    async fn exec_t(&mut self, id: &str, tool: &str, timeout_s: u64) {
        self.send(
            json!({"op":"exec","call_id":id,"session_id":"sess-1","tool":tool,
            "args":{"a":1},"limits":{"timeout_s":timeout_s,"max_output":65536}}),
        )
        .await;
    }
    async fn expect_callback(&mut self, id: &str) -> (String, String, Value) {
        match self.next().await {
            Some(Response::Callback {
                call_id,
                cb_id,
                tool,
                args,
            }) => {
                assert_eq!(call_id, id);
                (cb_id, tool, args)
            }
            other => panic!("expected callback, got {other:?}"),
        }
    }
    async fn answer(&mut self, id: &str, cb_id: &str, ok: bool, content: &str) {
        self.send(json!({"op":"callback_result","call_id":id,"cb_id":cb_id,
            "ok":ok,"content":content}))
            .await;
    }
    async fn expect_result(&mut self, id: &str) -> String {
        match self.next().await {
            Some(Response::Result {
                call_id, content, ..
            }) => {
                assert_eq!(call_id, id);
                content
            }
            other => panic!("expected result, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn daemon_callback_round_trip_ok_and_error() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    c.exec("c1", "ask").await;
    let (cb1, tool, args) = c.expect_callback("c1").await;
    assert_eq!((tool.as_str(), args), ("read_file", json!({"a": 1})));
    c.answer("c1", &cb1, true, "data").await;
    assert_eq!(c.expect_result("c1").await, "ok:data");
    c.exec("c2", "ask").await;
    let (cb2, ..) = c.expect_callback("c2").await;
    c.answer("c2", &cb2, false, "denied").await;
    assert_eq!(c.expect_result("c2").await, "err:denied");
}

#[tokio::test]
async fn daemon_ignores_and_counts_bad_callback_results() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    let before = stale_callback_results();
    c.answer("ghost", "cb0", true, "x").await; // unknown call_id
    c.exec("c1", "ask").await;
    let (cb, ..) = c.expect_callback("c1").await;
    c.answer("c1", "nope", true, "x").await; // unknown cb_id
    c.answer("c1", &cb, true, "first").await;
    c.answer("c1", &cb, true, "second").await; // duplicate / already answered
    assert_eq!(c.expect_result("c1").await, "ok:first");
    assert!(stale_callback_results() >= before + 3);
    // Still alive and well.
    c.send(json!({"op": "ping"})).await;
    assert_eq!(c.next().await, Some(Response::Pong));
}

#[tokio::test]
async fn daemon_callback_ids_are_unique_and_waiting_is_observable() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    c.exec("c1", "wait").await;
    let (a, ..) = c.expect_callback("c1").await;
    c.exec("c2", "ask").await;
    let (b, ..) = c.expect_callback("c2").await;
    c.exec("c3", "ask").await;
    let (e, ..) = c.expect_callback("c3").await;
    assert!(a != b && b != e && a != e, "{a} {b} {e}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    c.answer("c1", &a, true, "k").await;
    assert_eq!(c.expect_result("c1").await, "ok:k");
    assert_eq!(d.runner.waiting_seen.load(Ordering::SeqCst), 1);
    c.answer("c2", &b, true, "k").await;
    c.answer("c3", &e, true, "k").await;
}

#[tokio::test]
async fn daemon_oversized_callback_request_fails_cleanly() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    c.exec("c1", "ask_big").await;
    assert_eq!(c.expect_result("c1").await, "err:callback_too_large");
    // An over-long CallbackResult closes the connection like any frame.
    let mut line = vec![b'a'; MAX_FRAME + 10];
    line.push(b'\n');
    let _ = c.wr.write_all(&line).await;
    assert!(matches!(
        c.next().await,
        Some(Response::Error { code, .. }) if code == "frame_too_large"
    ));
}

#[tokio::test]
async fn daemon_cancel_timeout_and_drop_fail_pending_callbacks() {
    let d = real(Duration::from_millis(300)).await;
    // Cancel.
    let mut c = d.connect().await;
    c.exec("c1", "ask").await;
    c.expect_callback("c1").await;
    c.send(json!({"op": "cancel", "call_id": "c1"})).await;
    assert_eq!(c.expect_result("c1").await, "err:cancelled");
    // Callback timeout.
    c.exec("c2", "ask").await;
    let (cb2, ..) = c.expect_callback("c2").await;
    // The abandoned callback is signalled to the server before the result.
    match c.next().await {
        Some(Response::CallbackCancel { call_id, cb_id }) => {
            assert_eq!((call_id.as_str(), cb_id), ("c2", cb2.clone()));
        }
        other => panic!("expected callback_cancel, got {other:?}"),
    }
    assert_eq!(c.expect_result("c2").await, "err:callback_timeout");
    // A late answer for the cancelled callback is ignored and counted.
    let before = stale_callback_results();
    c.answer("c2", &cb2, true, "late").await;
    c.send(json!({"op": "ping"})).await;
    assert_eq!(c.next().await, Some(Response::Pong));
    assert!(stale_callback_results() > before);
    // Connection drop: the runner is released (no leaked call), a new
    // connection is served.
    c.exec("c3", "ask").await;
    c.expect_callback("c3").await;
    drop(c);
    let mut c2 = loop {
        let mut c2 = d.connect().await;
        c2.send(json!({"op": "ping"})).await;
        match c2.next().await {
            Some(Response::Pong) => break c2,
            _ => tokio::time::sleep(Duration::from_millis(50)).await, // busy_connection
        }
    };
    c2.exec("c4", "ask").await;
    c2.expect_callback("c4").await;
}

#[tokio::test]
async fn daemon_signals_a_callback_whose_request_future_is_dropped() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    c.exec("c1", "ask_drop").await;
    let (cb, ..) = c.expect_callback("c1").await;
    match c.next().await {
        Some(Response::CallbackCancel { call_id, cb_id }) => {
            assert_eq!((call_id.as_str(), cb_id), ("c1", cb));
        }
        other => panic!("expected callback_cancel, got {other:?}"),
    }
    assert_eq!(c.expect_result("c1").await, "err:dropped:true");
}

/// The daemon's deadline of a call counts compute time only: a callback
/// waiting for the server (an approval) longer than `timeout_s` is fine.
#[tokio::test]
async fn daemon_deadline_pauses_while_a_callback_waits() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    c.exec_t("c1", "ask", 1).await;
    let (cb, ..) = c.expect_callback("c1").await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    c.answer("c1", &cb, true, "approved").await;
    assert_eq!(c.expect_result("c1").await, "ok:approved");
}

/// Compute time before and after a callback still counts.
#[tokio::test]
async fn daemon_deadline_still_counts_compute_time_around_callbacks() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    c.exec_t("c1", "ask_then_spin", 1).await;
    let (cb, ..) = c.expect_callback("c1").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    c.answer("c1", &cb, true, "k").await;
    let out = c.expect_result("c1").await;
    assert!(out.contains("timed out"), "{out}");
}

/// A call that keeps waiting on callbacks is bounded by the wall ceiling.
#[tokio::test]
async fn daemon_wall_ceiling_bounds_a_call_waiting_on_callbacks() {
    let d = real_caps(ServerCaps {
        cancel_grace: Duration::from_millis(300),
        max_call_wall: Duration::from_millis(1500),
        ..ServerCaps::default()
    })
    .await;
    let mut c = d.connect().await;
    let start = std::time::Instant::now();
    c.exec_t("c1", "ask", 1).await;
    c.expect_callback("c1").await;
    let out = c.expect_result("c1").await;
    assert_eq!(out, "err:cancelled");
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(1400) && took < Duration::from_secs(4),
        "{took:?}"
    );
}

/// Once its result is sent, a call's token is cancelled: a task that kept a
/// clone of its port cannot reach the server any more.
#[tokio::test]
async fn daemon_cancels_the_call_token_when_the_call_ends() {
    let d = real(Duration::from_secs(30)).await;
    let mut c = d.connect().await;
    c.exec("c1", "leak").await;
    assert_eq!(c.expect_result("c1").await, "ok:done");
    tokio::time::sleep(Duration::from_millis(500)).await;
    // No callback frame went out: the next frame is the pong.
    c.send(json!({"op": "ping"})).await;
    assert_eq!(c.next().await, Some(Response::Pong));
    assert_eq!(
        *d.runner.leaked_slot.lock().unwrap(),
        Some(Err("cancelled".to_string()))
    );
}
