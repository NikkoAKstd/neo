//! Daemon connection loop, with a fake tool runner (portable: runs on macOS
//! too). The file tools themselves are tested in `files_confinement.rs`.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use neo_tools::daemon::server::{
    serve, CallCtx, ExecCall, ServerCaps, ToolRunner, MAX_CONNECTIONS,
};
use neo_tools::daemon::Output;
use neo_tools::wire::{Response, MAX_FRAME};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};

/// `echo` answers at once; `block` waits for the cancel; `stubborn` ignores the
/// cancel; `big` returns 10 KiB; `chatty` sends progress then answers.
#[derive(Default)]
struct Fake {
    dropped: Mutex<Vec<String>>,
    cancelled: Mutex<Vec<String>>,
}

#[async_trait]
impl ToolRunner for Fake {
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        let done = |content: String| {
            Ok(Output {
                ok: true,
                content,
                truncated: false,
            })
        };
        match call.tool.as_str() {
            "echo" => done(format!("{}:{}", call.session_id, call.args)),
            "block" => {
                ctx.cancel.cancelled().await;
                self.cancelled.lock().unwrap().push(call.call_id.clone());
                Ok(Output {
                    ok: false,
                    content: "stopped".into(),
                    truncated: false,
                })
            }
            "stubborn" => {
                tokio::time::sleep(Duration::from_secs(3600)).await;
                done("never".into())
            }
            "big" => done("é".repeat(5 * 1024)),
            "chatty" => {
                ctx.progress.send("x".repeat(10_000)).await.unwrap();
                done("end".into())
            }
            _ => Err("unknown_tool".into()),
        }
    }

    async fn drop_workspace(&self, session_id: &str) -> Result<(), String> {
        self.dropped.lock().unwrap().push(session_id.to_string());
        Ok(())
    }
}

struct Daemon {
    path: PathBuf,
    fake: Arc<Fake>,
    _dir: tempfile::TempDir,
}

fn caps() -> ServerCaps {
    ServerCaps {
        cancel_grace: Duration::from_millis(300),
        ..ServerCaps::default()
    }
}

async fn start() -> Daemon {
    start_with(caps()).await
}

async fn start_with(caps: ServerCaps) -> Daemon {
    let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let path = dir.path().join("t.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let fake = Arc::new(Fake::default());
    tokio::spawn(serve(listener, fake.clone(), caps));
    Daemon {
        path,
        fake,
        _dir: dir,
    }
}

struct Conn {
    rd: BufReader<OwnedReadHalf>,
    wr: OwnedWriteHalf,
}

impl Daemon {
    async fn connect(&self) -> Conn {
        let s = UnixStream::connect(&self.path).await.unwrap();
        let (r, w) = s.into_split();
        Conn {
            rd: BufReader::new(r),
            wr: w,
        }
    }
}

impl Conn {
    async fn send(&mut self, v: Value) {
        let mut b = serde_json::to_vec(&v).unwrap();
        b.push(b'\n');
        self.wr.write_all(&b).await.unwrap();
    }
    async fn raw(&mut self, b: &[u8]) {
        let _ = self.wr.write_all(b).await;
    }
    /// Next response, `None` at EOF; fails after 5 s.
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
    async fn ping(&mut self) {
        self.send(json!({"op": "ping"})).await;
        assert_eq!(self.next().await, Some(Response::Pong));
    }
}

fn exec(call_id: &str, tool: &str) -> Value {
    exec_in(call_id, "sess-1", tool, 30)
}

fn exec_in(call_id: &str, session: &str, tool: &str, timeout_s: u64) -> Value {
    json!({
        "op": "exec",
        "call_id": call_id,
        "session_id": session,
        "tool": tool,
        "args": {"a": 1},
        "limits": {"timeout_s": timeout_s, "max_output": 64 * 1024}
    })
}

fn err(call_id: &str, code: &str) -> Option<Response> {
    Some(Response::Error {
        call_id: call_id.into(),
        code: code.into(),
    })
}

#[tokio::test]
async fn ping_and_exec() {
    let d = start().await;
    let mut c = d.connect().await;
    c.ping().await;
    c.send(exec("s/c#1", "echo")).await;
    match c.next().await {
        Some(Response::Result {
            call_id,
            ok,
            content,
            truncated,
        }) => {
            assert_eq!(call_id, "s/c#1");
            assert!(ok);
            assert!(!truncated);
            assert_eq!(content, r#"sess-1:{"a":1}"#);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn garbage_unknown_ops_and_unknown_fields_are_errors_not_fatal() {
    let d = start().await;
    let mut c = d.connect().await;
    c.raw(b"garbage\n").await;
    assert_eq!(c.next().await, err("", "bad_frame"));
    c.send(json!({"op": "launch_missiles"})).await;
    assert_eq!(c.next().await, err("", "bad_frame"));
    c.send(json!({"op": "ping", "x": 1})).await;
    assert_eq!(c.next().await, err("", "bad_frame"));
    // An exec frame with an unknown field: the error names the call so the
    // client does not wait for it.
    let mut e = exec("s/c#2", "echo");
    e["extra"] = json!(true);
    c.send(e).await;
    assert_eq!(c.next().await, err("s/c#2", "bad_frame"));
    let mut e = exec("s/c#3", "echo");
    e["limits"]["x"] = json!(1);
    c.send(e).await;
    assert_eq!(c.next().await, err("s/c#3", "bad_frame"));
    c.send(exec("s/c#4", "nope")).await;
    assert_eq!(c.next().await, err("s/c#4", "unknown_tool"));
    c.ping().await;
}

#[tokio::test]
async fn oversized_frame_closes_the_connection() {
    let d = start().await;
    let mut c = d.connect().await;
    c.raw(&vec![b'x'; MAX_FRAME + 10]).await;
    assert_eq!(c.next().await, err("", "frame_too_large"));
    assert_eq!(c.next().await, None);
    // The daemon accepts a new connection afterwards.
    let mut c = d.connect().await;
    c.ping().await;
}

#[tokio::test]
async fn a_few_clients_share_the_daemon_and_the_next_one_is_refused() {
    let d = start().await;
    let mut first = d.connect().await;
    first.ping().await;
    let mut others = Vec::new();
    for _ in 1..MAX_CONNECTIONS {
        let mut c = d.connect().await;
        c.ping().await;
        others.push(c);
    }
    let mut late = d.connect().await;
    assert_eq!(late.next().await, err("", "busy_connection"));
    assert_eq!(late.next().await, None);
    // The same call id from two clients: two calls, each one gets its own answer.
    first.send(exec("s/c#1", "block")).await;
    others[0].send(exec("s/c#1", "nope")).await;
    assert_eq!(others[0].next().await, err("s/c#1", "unknown_tool"));
    others[1].ping().await;
    first.ping().await;
    drop(first);
    // Once the first one is gone, a new one is served.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut c = d.connect().await;
        c.send(json!({"op": "ping"})).await;
        match c.next().await {
            Some(Response::Pong) => break,
            _ if Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(20)).await,
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn the_places_are_shared_by_all_the_clients() {
    let d = start().await;
    let (mut a, mut b) = (d.connect().await, d.connect().await);
    for i in 1..=4 {
        a.send(exec(&format!("s/a#{i}"), "block")).await;
    }
    a.ping().await;
    // No place: the call waits, and runs as soon as one is free.
    b.send(exec("s/b#1", "nope")).await;
    b.ping().await;
    a.send(json!({"op": "cancel", "call_id": "s/a#1"})).await;
    assert_eq!(b.next().await, err("s/b#1", "unknown_tool"));
}

#[tokio::test]
async fn at_most_four_calls_in_flight_and_cancel_is_honoured() {
    let d = start().await;
    let mut c = d.connect().await;
    for i in 1..=4 {
        c.send(exec(&format!("s/c#{i}"), "block")).await;
    }
    c.ping().await; // the four are registered
    c.send(exec("s/c#5", "block")).await;
    assert_eq!(c.next().await, err("s/c#5", "busy"));
    // The same id twice is refused.
    c.send(exec("s/c#1", "echo")).await;
    assert_eq!(c.next().await, err("s/c#1", "duplicate_call_id"));
    let t = Instant::now();
    c.send(json!({"op": "cancel", "call_id": "s/c#2"})).await;
    match c.next().await {
        Some(Response::Result { call_id, ok, .. }) => {
            assert_eq!(call_id, "s/c#2");
            assert!(!ok);
        }
        other => panic!("{other:?}"),
    }
    assert!(t.elapsed() < Duration::from_secs(2));
    assert_eq!(*d.fake.cancelled.lock().unwrap(), ["s/c#2"]);
    // A slot is free again.
    c.send(exec("s/c#6", "echo")).await;
    assert!(matches!(
        c.next().await,
        Some(Response::Result { ok: true, .. })
    ));
    // Cancel of an unknown call is ignored.
    c.send(json!({"op": "cancel", "call_id": "nope"})).await;
    c.ping().await;
}

#[tokio::test]
async fn a_runner_that_ignores_cancel_does_not_hang_the_call() {
    let d = start().await;
    let mut c = d.connect().await;
    c.send(exec("s/c#1", "stubborn")).await;
    c.ping().await;
    c.send(json!({"op": "cancel", "call_id": "s/c#1"})).await;
    match c.next().await {
        Some(Response::Result {
            call_id,
            ok,
            content,
            ..
        }) => {
            assert_eq!(call_id, "s/c#1");
            assert!(!ok);
            assert!(content.contains("cancel"), "{content}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_call_is_stopped_at_its_time_limit() {
    let d = start().await;
    let mut c = d.connect().await;
    let t = Instant::now();
    c.send(exec_in("s/c#1", "sess-1", "block", 1)).await;
    match c.next().await {
        Some(Response::Result { ok, .. }) => assert!(!ok),
        other => panic!("{other:?}"),
    }
    let e = t.elapsed();
    assert!(
        e >= Duration::from_millis(900) && e < Duration::from_secs(3),
        "{e:?}"
    );
}

#[tokio::test]
async fn invalid_session_ids_are_refused() {
    let d = start().await;
    let mut c = d.connect().await;
    for (i, bad) in ["", "..", "a/b", &"a".repeat(67)].iter().enumerate() {
        let id = format!("c#{i}");
        c.send(exec_in(&id, bad, "echo", 5)).await;
        assert_eq!(c.next().await, err(&id, "invalid_session_id"));
        c.send(json!({"op": "workspace_drop", "session_id": bad}))
            .await;
        assert_eq!(c.next().await, err("", "invalid_session_id"));
    }
    c.send(json!({"op": "workspace_drop", "session_id": "good_1"}))
        .await;
    c.ping().await;
    assert_eq!(*d.fake.dropped.lock().unwrap(), ["good_1"]);
}

#[tokio::test]
async fn a_profile_daemon_refuses_every_other_workspace() {
    let d = start_with(ServerCaps {
        only_workspace: Some("p_coder".into()),
        ..caps()
    })
    .await;
    let mut c = d.connect().await;
    c.send(exec_in("s/c#1", "p_other", "echo", 5)).await;
    assert_eq!(c.next().await, err("s/c#1", "workspace_refused"));
    c.send(json!({"op": "workspace_drop", "session_id": "p_other"}))
        .await;
    assert_eq!(c.next().await, err("", "workspace_refused"));
    c.send(json!({"op": "workspace_drop", "session_id": "p_coder"}))
        .await;
    c.ping().await;
    assert_eq!(*d.fake.dropped.lock().unwrap(), ["p_coder"]);
    c.send(exec_in("s/c#2", "p_coder", "echo", 5)).await;
    assert!(matches!(
        c.next().await,
        Some(Response::Result { ok: true, .. })
    ));
}

#[tokio::test]
async fn output_and_progress_are_clamped() {
    let d = start().await;
    let mut c = d.connect().await;
    let mut e = exec("s/c#1", "big");
    e["limits"]["max_output"] = json!(101);
    c.send(e).await;
    match c.next().await {
        Some(Response::Result {
            content, truncated, ..
        }) => {
            assert!(content.len() <= 101);
            assert_eq!(content.len(), 100, "cut on a char boundary");
            assert!(truncated);
        }
        other => panic!("{other:?}"),
    }
    c.send(exec("s/c#2", "chatty")).await;
    match c.next().await {
        Some(Response::Progress { call_id, chunk }) => {
            assert_eq!(call_id, "s/c#2");
            assert!(chunk.len() <= 4096);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn closing_the_connection_cancels_calls_in_flight() {
    let d = start().await;
    let mut c = d.connect().await;
    c.send(exec("s/c#1", "block")).await;
    c.ping().await;
    drop(c);
    let deadline = Instant::now() + Duration::from_secs(3);
    while d.fake.cancelled.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "call not cancelled");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[test]
fn preconditions_are_checked() {
    let cfg = neo_tools::daemon::Config::for_paths("/nonexistent/sock", "/nonexistent/ws");
    let r = neo_tools::daemon::check_preconditions(&cfg);
    #[cfg(not(target_os = "linux"))]
    assert!(r.unwrap_err().contains("Linux"));
    #[cfg(target_os = "linux")]
    if rustix::process::geteuid().is_root() {
        assert!(r.unwrap_err().contains("root"));
    } else {
        // openat2 is available on any supported kernel; cgroup is a warning.
        r.unwrap();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn root_is_accepted_only_with_allow_root() {
    if !rustix::process::geteuid().is_root() {
        return;
    }
    let mut cfg = neo_tools::daemon::Config::for_paths("/nonexistent/sock", "/nonexistent/ws");
    assert!(neo_tools::daemon::check_preconditions(&cfg).is_err());
    cfg.allow_root = true;
    let w = neo_tools::daemon::check_preconditions(&cfg).unwrap();
    assert!(w.iter().any(|m| m.contains("ROOT")));
}

/// The production callback timeout outlasts the longest legitimate wait of
/// a callback on the server: an approval (600 s at most for interactive
/// sessions, 1800 s planned for cron runs) followed by the nested tool's own
/// run (300 s at most for `shell_exec`); and the wall ceiling still leaves a
/// whole 300 s compute budget around one such wait.
#[test]
fn production_callback_timeout_outlasts_the_approval_waits() {
    let caps = ServerCaps::default();
    let longest_wait = Duration::from_secs(1800 + 300);
    assert!(
        caps.callback_timeout > longest_wait,
        "{:?}",
        caps.callback_timeout
    );
    assert!(caps.max_call_wall >= caps.callback_timeout + Duration::from_secs(300));
    assert_eq!(
        caps.callback_timeout,
        neo_tools::daemon::server::CALLBACK_TIMEOUT
    );
}

#[tokio::test]
async fn a_peer_uid_daemon_only_serves_that_uid() {
    // Another uid than ours: the connection is closed without a word.
    let me = unsafe { libc::geteuid() };
    let d = start_with(ServerCaps {
        peer_uid: Some(me.wrapping_add(1)),
        ..caps()
    })
    .await;
    let s = UnixStream::connect(&d.path).await.unwrap();
    let (r, _w) = s.into_split();
    let mut line = String::new();
    let n = BufReader::new(r).read_line(&mut line).await.unwrap();
    assert_eq!(n, 0, "closed with no frame, got {line:?}");

    // Our own uid: served as usual.
    let d = start_with(ServerCaps {
        peer_uid: Some(me),
        ..caps()
    })
    .await;
    let mut c = d.connect().await;
    c.ping().await;
}
