//! MCP frames of the wire protocol, and the roles: the MCP daemon refuses the
//! tool requests, the tool daemon refuses the MCP ones. Portable (macOS too).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use neo_tools::daemon::mcp::{serve_mcp, Confinement, McpDaemon, McpOptions};
use neo_tools::daemon::server::{serve, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use neo_tools::wire::{
    encode, FrameError, McpFiles, McpIsolation, McpLimits, Request, Response, MAX_FRAME,
    MCP_MAX_MESSAGE_BYTES, MCP_STDERR_TAIL,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};

fn limits() -> McpLimits {
    McpLimits {
        memory_max_bytes: 128 * 1024 * 1024,
        tasks_max: 64,
    }
}

fn start_req() -> Request {
    Request::McpStart {
        server: "files".into(),
        seq: 5,
        command: "/usr/bin/true".into(),
        args: vec!["--stdio".into()],
        env: BTreeMap::from([("API_KEY".to_string(), "s3cret".to_string())]),
        limits: limits(),
        network: true,
        files: McpFiles::default(),
        require_isolation: false,
    }
}

#[test]
fn constants_are_the_spec_values() {
    assert_eq!(MCP_MAX_MESSAGE_BYTES, 960 * 1024);
    assert_eq!(MCP_STDERR_TAIL, 8192);
    const { assert!(MCP_MAX_MESSAGE_BYTES < MAX_FRAME) };
}

#[test]
fn every_mcp_request_round_trips_with_its_op() {
    let reqs = [
        (start_req(), "mcp_start"),
        (
            Request::McpSend {
                server: "files".into(),
                message: json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
            },
            "mcp_send",
        ),
        (
            Request::McpStop {
                server: "files".into(),
            },
            "mcp_stop",
        ),
    ];
    for (r, op) in reqs {
        let b = encode(&r).unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["op"], op);
        assert_eq!(Request::parse(&b).unwrap(), r);
    }
    let v: Value = serde_json::from_slice(&encode(&start_req()).unwrap()).unwrap();
    assert_eq!(
        v["limits"],
        json!({"memory_max_bytes": 134217728u64, "tasks_max": 64})
    );
    assert_eq!(v["env"], json!({"API_KEY": "s3cret"}));
}

#[test]
fn every_mcp_response_round_trips_with_its_op() {
    let resps = [
        (
            Response::McpStarted {
                server: "a".into(),
                seq: 5,
                isolation: Some(McpIsolation::Full),
            },
            "mcp_started",
        ),
        (
            Response::McpMessage {
                server: "a".into(),
                message: json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
            },
            "mcp_message",
        ),
        (
            Response::McpExited {
                server: "a".into(),
                code: Some(3),
                signal: None,
                stderr_tail: "boom".into(),
                dropped_lines: 2,
            },
            "mcp_exited",
        ),
        (
            Response::McpExited {
                server: "a".into(),
                code: None,
                signal: Some(9),
                stderr_tail: String::new(),
                dropped_lines: 0,
            },
            "mcp_exited",
        ),
        (
            Response::McpError {
                server: "a".into(),
                code: "mcp_limit".into(),
                request: "start".into(),
                seq: 5,
            },
            "mcp_error",
        ),
    ];
    for (r, op) in resps {
        let b = encode(&r).unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["op"], op);
        assert_eq!(Response::parse(&b).unwrap(), r);
    }
    // Responses stay lenient: an older daemon without `dropped_lines`, a
    // newer one with extra fields.
    let r = Response::parse(
        br#"{"op":"mcp_exited","server":"a","code":0,"signal":null,"stderr_tail":"","new":1}"#,
    )
    .unwrap();
    assert!(matches!(
        r,
        Response::McpExited {
            dropped_lines: 0,
            ..
        }
    ));
}

#[test]
fn mcp_requests_refuse_unknown_and_missing_fields() {
    for bad in [
        r#"{"op":"mcp_start","server":"a","command":"/x","args":[],"env":{},"limits":{"memory_max_bytes":1,"tasks_max":1},"extra":1}"#,
        r#"{"op":"mcp_start","server":"a","command":"/x","args":[],"env":{},"limits":{"memory_max_bytes":1,"tasks_max":1,"cpu":1}}"#,
        r#"{"op":"mcp_start","server":"a","command":"/x","args":[],"limits":{"memory_max_bytes":1,"tasks_max":1}}"#,
        r#"{"op":"mcp_start","server":"a","command":"/x","args":[],"env":{"A":1},"limits":{"memory_max_bytes":1,"tasks_max":1}}"#,
        r#"{"op":"mcp_send","server":"a","message":{},"extra":1}"#,
        r#"{"op":"mcp_send","server":"a"}"#,
        r#"{"op":"mcp_stop","server":"a","extra":1}"#,
        r#"{"op":"mcp_stop"}"#,
    ] {
        assert!(Request::parse(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn a_one_mib_message_is_refused_by_encode() {
    let r = Request::McpSend {
        server: "a".into(),
        message: Value::String("x".repeat(MAX_FRAME)),
    };
    assert!(matches!(encode(&r), Err(FrameError::TooLarge)));
    let r = Response::McpMessage {
        server: "a".into(),
        message: Value::String("x".repeat(MAX_FRAME)),
    };
    assert!(matches!(encode(&r), Err(FrameError::TooLarge)));
}

// ---- roles, over a real socket ----

struct Conn {
    rd: BufReader<OwnedReadHalf>,
    wr: OwnedWriteHalf,
}

impl Conn {
    async fn open(path: &PathBuf) -> Conn {
        let s = UnixStream::connect(path).await.unwrap();
        let (r, w) = s.into_split();
        Conn {
            rd: BufReader::new(r),
            wr: w,
        }
    }
    async fn send(&mut self, v: Value) {
        let mut b = serde_json::to_vec(&v).unwrap();
        b.push(b'\n');
        self.wr.write_all(&b).await.unwrap();
    }
    async fn next(&mut self) -> Option<Response> {
        let mut line = Vec::new();
        let n = tokio::time::timeout(Duration::from_secs(5), self.rd.read_until(b'\n', &mut line))
            .await
            .expect("answered in time")
            .unwrap_or(0);
        (n > 0).then(|| Response::parse(&line).expect("valid response"))
    }
}

struct NoTools;

#[async_trait]
impl ToolRunner for NoTools {
    async fn exec(&self, _call: ExecCall, _ctx: CallCtx) -> Result<Output, String> {
        Err("unknown_tool".into())
    }
    async fn drop_workspace(&self, _session_id: &str) -> Result<(), String> {
        Ok(())
    }
}

fn mcp_requests() -> Vec<Value> {
    vec![
        json!({"op": "mcp_start", "server": "a", "seq": 9, "command": "/usr/bin/true",
               "args": [], "env": {},
               "limits": {"memory_max_bytes": 67108864u64, "tasks_max": 8}}),
        json!({"op": "mcp_send", "server": "a", "message": {}}),
        json!({"op": "mcp_stop", "server": "a"}),
    ]
}

#[test]
fn debug_never_shows_secrets_or_messages() {
    let s = format!("{:?}", start_req());
    assert!(!s.contains("s3cret"), "{s}");
    assert!(!s.contains("--stdio"), "arguments may hold tokens: {s}");
    assert!(s.contains("API_KEY") && s.contains("files"), "{s}");
    let m = Request::McpSend {
        server: "a".into(),
        message: json!({"params": {"token": "t0p"}}),
    };
    let s = format!("{m:?}");
    assert!(!s.contains("t0p"), "{s}");
}

#[test]
fn a_start_without_seq_still_parses() {
    let r = Request::parse(
        br#"{"op":"mcp_start","server":"a","command":"/x","args":[],"env":{},"limits":{"memory_max_bytes":1,"tasks_max":1}}"#,
    )
    .unwrap();
    assert!(matches!(r, Request::McpStart { seq: 0, .. }));
}

#[tokio::test]
async fn the_tool_daemon_refuses_mcp_requests() {
    let dir = tempfile::Builder::new().prefix("hw").tempdir().unwrap();
    let path = dir.path().join("t.sock");
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(serve(listener, Arc::new(NoTools), ServerCaps::default()));
    let mut c = Conn::open(&path).await;
    for (req, (request, seq)) in
        mcp_requests()
            .into_iter()
            .zip([("start", 9), ("send", 0), ("stop", 0)])
    {
        c.send(req).await;
        assert_eq!(
            c.next().await,
            Some(Response::McpError {
                server: "a".into(),
                code: "role_refused".into(),
                request: request.into(),
                seq,
            })
        );
    }
    c.send(json!({"op": "ping"})).await;
    assert_eq!(c.next().await, Some(Response::Pong));
}

async fn mcp_daemon(dir: &tempfile::TempDir) -> PathBuf {
    let path = dir.path().join("m.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let d = McpDaemon::new(
        McpOptions::new(dir.path().join("state")),
        Confinement::UnconfinedForTests,
    )
    .unwrap();
    tokio::spawn(serve_mcp(listener, Arc::new(d)));
    path
}

#[tokio::test]
async fn the_mcp_daemon_refuses_tool_requests() {
    let dir = tempfile::Builder::new().prefix("hw").tempdir().unwrap();
    let path = mcp_daemon(&dir).await;
    let mut c = Conn::open(&path).await;
    let reqs = [
        (
            json!({"op": "exec", "call_id": "c1", "session_id": "s", "tool": "read_file",
                   "args": {}, "limits": {"timeout_s": 1, "max_output": 10}}),
            "c1",
        ),
        (json!({"op": "cancel", "call_id": "c2"}), "c2"),
        (json!({"op": "workspace_drop", "session_id": "s"}), ""),
        (
            json!({"op": "callback_result", "call_id": "c3", "cb_id": "1", "ok": true,
                   "content": ""}),
            "c3",
        ),
    ];
    for (req, id) in reqs {
        c.send(req).await;
        assert_eq!(
            c.next().await,
            Some(Response::Error {
                call_id: id.into(),
                code: "role_refused".into()
            })
        );
    }
    c.send(json!({"op": "ping"})).await;
    assert_eq!(c.next().await, Some(Response::Pong));
}

#[tokio::test]
async fn the_mcp_daemon_closes_on_an_oversized_frame_and_rejects_garbage() {
    let dir = tempfile::Builder::new().prefix("hw").tempdir().unwrap();
    let path = mcp_daemon(&dir).await;
    let mut c = Conn::open(&path).await;
    c.wr.write_all(b"{\"op\":\"mcp_stop\"}\n").await.unwrap();
    assert_eq!(
        c.next().await,
        Some(Response::Error {
            call_id: String::new(),
            code: "bad_frame".into()
        })
    );
    let mut big = br#"{"op":"mcp_send","server":"a","message":""#.to_vec();
    big.extend(std::iter::repeat_n(b'x', MAX_FRAME));
    big.extend_from_slice(b"\"}\n");
    let _ = c.wr.write_all(&big).await;
    assert_eq!(
        c.next().await,
        Some(Response::Error {
            call_id: String::new(),
            code: "frame_too_large".into()
        })
    );
    assert_eq!(c.next().await, None, "the connection is closed");
}

#[tokio::test]
async fn the_mcp_daemon_serves_one_connection_at_a_time() {
    let dir = tempfile::Builder::new().prefix("hw").tempdir().unwrap();
    let path = mcp_daemon(&dir).await;
    let mut a = Conn::open(&path).await;
    a.send(json!({"op": "ping"})).await;
    assert_eq!(a.next().await, Some(Response::Pong));
    let mut b = Conn::open(&path).await;
    assert_eq!(
        b.next().await,
        Some(Response::Error {
            call_id: String::new(),
            code: "busy_connection".into()
        })
    );
    assert_eq!(b.next().await, None);
}
