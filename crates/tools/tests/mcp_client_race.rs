//! `McpDaemonClient` against a scripted fake MCP daemon: the answers to a
//! start are correlated (`request` and `seq`), so a late refusal of an earlier
//! send or stop is never taken for the failure of a new start. Portable.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use neo_tools::mcp_client::{McpClientCaps, McpDaemonClient, McpPolicy};
use neo_tools::wire::{encode, McpLimits, Request, Response};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixListener;

fn limits() -> McpLimits {
    McpLimits {
        memory_max_bytes: 128 * 1024 * 1024,
        tasks_max: 64,
    }
}

fn caps() -> McpClientCaps {
    McpClientCaps {
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        start_timeout: Duration::from_secs(2),
        ..McpClientCaps::default()
    }
}

/// The daemon side of one connection, driven by the test.
struct Fake {
    rd: BufReader<OwnedReadHalf>,
    wr: OwnedWriteHalf,
}

impl Fake {
    async fn next(&mut self) -> Request {
        loop {
            let mut line = Vec::new();
            let n =
                tokio::time::timeout(Duration::from_secs(5), self.rd.read_until(b'\n', &mut line))
                    .await
                    .expect("the client sent a frame in time")
                    .unwrap();
            assert!(n > 0, "the client closed the connection");
            match Request::parse(&line).unwrap() {
                // Readiness: answered at once.
                Request::Ping {} => self.send(Response::Pong).await,
                r => return r,
            }
        }
    }
    async fn send(&mut self, r: Response) {
        self.wr.write_all(&encode(&r).unwrap()).await.unwrap();
    }
    async fn start_seq(&mut self, want: &str) -> u64 {
        match self.next().await {
            Request::McpStart { server, seq, .. } if server == want => seq,
            other => panic!("expected the start of {want}, got {other:?}"),
        }
    }
}

async fn setup() -> (McpDaemonClient, Fake, tempfile::TempDir) {
    let dir = tempfile::Builder::new().prefix("hr").tempdir().unwrap();
    let path: PathBuf = dir.path().join("f.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let client = McpDaemonClient::connect_with(&path, caps());
    let (s, _) = listener.accept().await.unwrap();
    let (r, w) = s.into_split();
    let mut fake = Fake {
        rd: BufReader::new(r),
        wr: w,
    };
    // Serve the readiness ping.
    let ready = client.wait_ready(Duration::from_secs(5));
    let ping = async {
        let mut line = Vec::new();
        fake.rd.read_until(b'\n', &mut line).await.unwrap();
        assert!(matches!(Request::parse(&line).unwrap(), Request::Ping {}));
        fake.send(Response::Pong).await;
    };
    let (ok, ()) = tokio::join!(ready, ping);
    assert!(ok);
    (client, fake, dir)
}

fn exited(server: &str) -> Response {
    Response::McpExited {
        server: server.into(),
        code: Some(1),
        signal: None,
        stderr_tail: String::new(),
        dropped_lines: 0,
    }
}

#[tokio::test]
async fn a_late_refusal_of_a_send_is_not_the_failure_of_a_new_start() {
    let (client, mut fake, _dir) = setup().await;
    let env = BTreeMap::new();
    let first = {
        let policy = McpPolicy::default();
        let start = client.start("files", "/bin/cat", &[], &env, limits(), &policy);
        let serve = async {
            let seq = fake.start_seq("files").await;
            fake.send(Response::McpStarted {
                server: "files".into(),
                seq,
                isolation: None,
            })
            .await;
        };
        tokio::join!(start, serve).0.unwrap()
    };
    // The server crashes while the client sends to it.
    first
        .send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled"}))
        .unwrap();
    assert!(matches!(fake.next().await, Request::McpSend { .. }));
    fake.send(exited("files")).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while first.exited().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    // A restart; the daemon's late `mcp_unknown` for the send arrives
    // before the answer to the start, and so does a start refusal that is
    // not for this start (another seq).
    let policy = McpPolicy::default();
    let start = client.start("files", "/bin/cat", &[], &env, limits(), &policy);
    let serve = async {
        let seq = fake.start_seq("files").await;
        fake.send(Response::McpError {
            server: "files".into(),
            code: "mcp_unknown".into(),
            request: "send".into(),
            seq: 0,
        })
        .await;
        fake.send(Response::McpError {
            server: "files".into(),
            code: "mcp_limit".into(),
            request: "start".into(),
            seq: seq.wrapping_add(1000),
        })
        .await;
        fake.send(Response::McpStarted {
            server: "files".into(),
            seq,
            isolation: None,
        })
        .await;
    };
    let (h, ()) = tokio::join!(start, serve);
    let h = h.expect("the restart succeeds despite the late refusals");
    assert!(h.exited().is_none());
}

#[tokio::test]
async fn a_start_refusal_is_matched_by_its_seq() {
    let (client, mut fake, _dir) = setup().await;
    let env = BTreeMap::new();
    let policy = McpPolicy::default();
    let start = client.start("a", "/bin/cat", &[], &env, limits(), &policy);
    let serve = async {
        let seq = fake.start_seq("a").await;
        fake.send(Response::McpError {
            server: "a".into(),
            code: "mcp_limit".into(),
            request: "start".into(),
            seq,
        })
        .await;
    };
    let (r, ()) = tokio::join!(start, serve);
    assert_eq!(r.err().as_deref(), Some("mcp_limit"));
    // The name is free again at once.
    let policy = McpPolicy::default();
    let start = client.start("a", "/bin/cat", &[], &env, limits(), &policy);
    let serve = async {
        let seq = fake.start_seq("a").await;
        fake.send(Response::McpStarted {
            server: "a".into(),
            seq,
            isolation: None,
        })
        .await;
    };
    assert!(tokio::join!(start, serve).0.is_ok());
}

#[tokio::test]
async fn a_start_answered_after_its_timeout_is_stopped_and_frees_the_name() {
    let (client, mut fake, _dir) = setup().await;
    let env = BTreeMap::new();
    // No answer within the 2 s of `caps()`.
    let policy = McpPolicy::default();
    let start = client.start("slow", "/bin/cat", &[], &env, limits(), &policy);
    let serve = async { fake.start_seq("slow").await };
    let (r, seq) = tokio::join!(start, serve);
    assert_eq!(r.err().as_deref(), Some("timeout"));
    assert!(matches!(fake.next().await, Request::McpStop { server } if server == "slow"));
    // The late refusal of that start frees the name.
    fake.send(Response::McpError {
        server: "slow".into(),
        code: "mcp_limit".into(),
        request: "start".into(),
        seq,
    })
    .await;
    // (the client reads it in the background)
    tokio::time::sleep(Duration::from_millis(200)).await;
    let policy = McpPolicy::default();
    let start = client.start("slow", "/bin/cat", &[], &env, limits(), &policy);
    let serve = async {
        let seq = fake.start_seq("slow").await;
        fake.send(Response::McpStarted {
            server: "slow".into(),
            seq,
            isolation: None,
        })
        .await;
    };
    assert!(tokio::join!(start, serve).0.is_ok());
}

#[tokio::test]
async fn an_unexpected_mcp_started_is_stopped() {
    let (_client, mut fake, _dir) = setup().await;
    fake.send(Response::McpStarted {
        server: "ghost".into(),
        seq: 42,
        isolation: None,
    })
    .await;
    match fake.next().await {
        Request::McpStop { server } => assert_eq!(server, "ghost"),
        other => panic!("expected a stop of the orphan, got {other:?}"),
    }
}
