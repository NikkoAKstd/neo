//! Server-side client of the MCP daemon (`neo-toolrunner --mcp`): one
//! unix-socket connection, kept alive with a bounded exponential backoff like
//! [`crate::client::ToolClient`], carrying the stdio MCP servers.
//!
//! A [`McpStdioHandle`] is the pipe of one server: whole JSON messages in
//! ([`McpStdioHandle::send`]) and out ([`McpStdioHandle::recv`]). The MCP
//! protocol itself is not here (it lives in `neo-extensions`, which adapts
//! a handle to its transport): this crate does not depend on it.
//!
//! - Readiness is a round trip (`Ping`/`Pong`), as for the tool daemon.
//! - When the connection is lost, the daemon stops every server of that
//!   connection: each handle then reports an exit with `lost: true` and new
//!   starts fail fast until the daemon is back.
//! - Memory is bounded: frames (read with a hard limit), the request queue,
//!   and the messages waiting in each handle; a handle whose reader falls
//!   that far behind is closed and its server stopped.
//! - Dropping a handle stops its server.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::netprobe::{Probe, Wire};
use crate::wire::{
    encode, read_frame, McpFiles, McpIsolation, McpLimits, Request, Response, MAX_FRAME,
    MCP_MAX_MESSAGE_BYTES,
};

/// A connection that lasted less than this does not reset the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(1);

/// Tunables; the defaults are the production values.
#[derive(Debug, Clone)]
pub struct McpClientCaps {
    /// First reconnect delay; doubles up to `backoff_max`.
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// How long a new connection may wait for the readiness `Pong`.
    pub ready_timeout: Duration,
    /// A frame that cannot be written within this long closes the connection.
    pub write_timeout: Duration,
    /// How long a start waits for `McpStarted`.
    pub start_timeout: Duration,
    /// How long a stop waits for `McpExited` (the daemon's grace is 5 s,
    /// then the kill).
    pub stop_timeout: Duration,
    /// Frames waiting for the writer.
    pub queue: usize,
    /// Messages of one server waiting for `recv`; beyond, the handle is
    /// closed and the server stopped.
    pub inbox: usize,
}

impl Default for McpClientCaps {
    fn default() -> McpClientCaps {
        McpClientCaps {
            backoff_min: Duration::from_millis(200),
            backoff_max: Duration::from_secs(5),
            ready_timeout: Duration::from_secs(3),
            write_timeout: Duration::from_secs(10),
            start_timeout: Duration::from_secs(15),
            stop_timeout: Duration::from_secs(15),
            queue: 32,
            inbox: 64,
        }
    }
}

/// What a server is allowed besides running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPolicy {
    /// `false`: no network at all.
    pub network: bool,
    pub files: McpFiles,
    /// Refused rather than started less isolated than [`McpIsolation::Full`].
    pub require_isolation: bool,
}

impl Default for McpPolicy {
    fn default() -> McpPolicy {
        McpPolicy {
            network: true,
            files: McpFiles::default(),
            require_isolation: false,
        }
    }
}

/// The end of a start: the isolation the daemon reported, or its code.
type Started = Result<McpIsolation, String>;

/// How a server ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    /// Last bytes of its stderr.
    pub stderr_tail: String,
    /// stdout lines the daemon dropped (too long, not UTF-8, not JSON).
    pub dropped_lines: u64,
    /// The connection to the daemon was lost (the daemon stops the servers
    /// of a closed connection); `code`, `signal` and `stderr_tail` are
    /// unknown.
    pub lost: bool,
}

impl ExitInfo {
    fn lost() -> ExitInfo {
        ExitInfo {
            code: None,
            signal: None,
            stderr_tail: String::new(),
            dropped_lines: 0,
            lost: true,
        }
    }
}

struct Slot {
    /// `seq` of the `McpStart` of this slot: only the answers carrying it
    /// settle the start.
    seq: u64,
    /// Until `McpStarted` (or the refusal) arrives.
    started: Option<oneshot::Sender<Started>>,
    /// The start timed out: a late `McpStarted` is stopped, a late refusal
    /// frees the name.
    abandoned: bool,
    /// `None` once the handle fell behind or its start was abandoned.
    msgs: Option<mpsc::Sender<Value>>,
    exit: watch::Sender<Option<ExitInfo>>,
}

#[derive(Default)]
struct State {
    connected: bool,
    ready: bool,
    servers: HashMap<String, Slot>,
}

struct Inner {
    state: Mutex<State>,
    ready_tx: watch::Sender<bool>,
    frames: mpsc::Sender<Vec<u8>>,
    /// Frames that matched no server, for debugging.
    stale: AtomicU64,
    /// Source of the `seq` of the starts.
    next_seq: AtomicU64,
    /// The probes that wait for their answer.
    probes: Mutex<HashMap<u64, oneshot::Sender<Probe>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    fn send(&self, req: &Request) -> Result<(), String> {
        let frame = encode(req).map_err(|_| "request_too_large".to_string())?;
        self.frames
            .try_send(frame)
            .map_err(|_| "queue_full".to_string())
    }

    fn send_stop(&self, server: &str) {
        let _ = self.send(&Request::McpStop {
            server: server.to_string(),
        });
    }

    fn set_ready(&self) {
        let mut st = lock(&self.state);
        if st.connected {
            st.ready = true;
            self.ready_tx
                .send_if_modified(|v| !std::mem::replace(v, true));
        }
    }

    /// Every server of the lost connection is gone (the daemon stops them).
    fn disconnect(&self) {
        let slots: Vec<Slot> = {
            let mut st = lock(&self.state);
            st.connected = false;
            st.ready = false;
            self.ready_tx
                .send_if_modified(|v| std::mem::replace(v, false));
            st.servers.drain().map(|(_, s)| s).collect()
        };
        for mut s in slots {
            if let Some(tx) = s.started.take() {
                let _ = tx.send(Err("disconnected".to_string()));
            }
            s.exit.send_replace(Some(ExitInfo::lost()));
        }
    }

    fn dispatch(&self, line: &[u8]) {
        let Ok(resp) = Response::parse(line) else {
            self.stale.fetch_add(1, Ordering::Relaxed);
            return;
        };
        match resp {
            Response::Pong => self.set_ready(),
            Response::NetProbed { seq, probe } => {
                if let Some(tx) = lock(&self.probes).remove(&seq) {
                    let _ = tx.send(probe);
                }
            }
            Response::McpStarted {
                server,
                seq,
                isolation,
            } => {
                let mut st = lock(&self.state);
                match st.servers.get_mut(&server) {
                    Some(slot) if slot.seq == seq => {
                        if let Some(tx) = slot.started.take() {
                            // An older daemon says nothing: it isolates nothing.
                            let _ = tx.send(Ok(isolation.unwrap_or(McpIsolation::Shared)));
                        } else if slot.abandoned {
                            // Started after its timeout: nobody holds it.
                            drop(st);
                            self.send_stop(&server);
                        } else {
                            self.stale.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Some(_) => {
                        self.stale.fetch_add(1, Ordering::Relaxed);
                    }
                    None => {
                        // A process nobody waits for would keep a slot of
                        // the daemon: stop it.
                        drop(st);
                        self.stale.fetch_add(1, Ordering::Relaxed);
                        self.send_stop(&server);
                    }
                }
            }
            Response::McpError {
                server,
                code,
                request,
                seq,
            } => {
                let mut st = lock(&self.state);
                // Only the refusal of THIS start settles it; a late refusal
                // of a send or stop (`mcp_unknown`, `mcp_backlog`) or of
                // another start is not about it.
                let settles = request == "start"
                    && st
                        .servers
                        .get(&server)
                        .is_some_and(|s| s.seq == seq && (s.started.is_some() || s.abandoned));
                if settles {
                    if let Some(mut s) = st.servers.remove(&server) {
                        if let Some(tx) = s.started.take() {
                            let _ = tx.send(Err(code));
                        }
                    }
                } else {
                    // The MCP layer above times the request out.
                    self.stale.fetch_add(1, Ordering::Relaxed);
                }
            }
            Response::McpMessage { server, message } => {
                let mut st = lock(&self.state);
                let Some(slot) = st.servers.get_mut(&server) else {
                    self.stale.fetch_add(1, Ordering::Relaxed);
                    return;
                };
                let full = match &slot.msgs {
                    Some(tx) => matches!(
                        tx.try_send(message),
                        Err(mpsc::error::TrySendError::Full(_))
                    ),
                    None => false,
                };
                if full {
                    // The reader fell too far behind: close the handle and
                    // stop the server rather than buffer without bound.
                    slot.msgs = None;
                    drop(st);
                    self.send_stop(&server);
                }
            }
            Response::McpExited {
                server,
                code,
                signal,
                stderr_tail,
                dropped_lines,
            } => {
                let slot = lock(&self.state).servers.remove(&server);
                match slot {
                    Some(mut s) => {
                        if let Some(tx) = s.started.take() {
                            let _ = tx.send(Err("mcp_exited".to_string()));
                        }
                        s.exit.send_replace(Some(ExitInfo {
                            code,
                            signal,
                            stderr_tail,
                            dropped_lines,
                            lost: false,
                        }));
                    }
                    None => {
                        self.stale.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            // Frames of the tool role (`role_refused`, `busy_connection`, ...).
            _ => {
                self.stale.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

pub struct McpDaemonClient {
    inner: Arc<Inner>,
    caps: McpClientCaps,
    task: JoinHandle<()>,
}

impl McpDaemonClient {
    /// Starts connecting in the background and returns at once. Must be
    /// called inside a tokio runtime.
    pub fn connect(path: impl AsRef<Path>) -> McpDaemonClient {
        McpDaemonClient::connect_with(path, McpClientCaps::default())
    }

    pub fn connect_with(path: impl AsRef<Path>, caps: McpClientCaps) -> McpDaemonClient {
        let (frames, rx) = mpsc::channel(caps.queue.max(1));
        let inner = Arc::new(Inner {
            state: Mutex::new(State::default()),
            ready_tx: watch::channel(false).0,
            frames,
            stale: AtomicU64::new(0),
            next_seq: AtomicU64::new(1),
            probes: Mutex::new(HashMap::new()),
        });
        let task = tokio::spawn(run(
            inner.clone(),
            path.as_ref().to_path_buf(),
            rx,
            caps.clone(),
        ));
        McpDaemonClient { inner, caps, task }
    }

    /// True once the daemon answered the readiness `Ping`.
    pub fn is_available(&self) -> bool {
        lock(&self.inner.state).ready
    }

    /// Waits up to `max` for the daemon to be ready; returns readiness.
    pub async fn wait_ready(&self, max: Duration) -> bool {
        let mut rx = self.inner.ready_tx.subscribe();
        let _ = tokio::time::timeout(max, rx.wait_for(|r| *r)).await;
        self.is_available()
    }

    /// Asks the daemon whether it reaches `host:port`; `None` when it does not answer (an older
    /// daemon, or none).
    pub async fn probe(&self, host: &str, port: u16, wire: Wire) -> Option<Probe> {
        if !self.is_available() {
            return None;
        }
        let seq = self.inner.next_seq.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.inner.probes).insert(seq, tx);
        let sent = self.inner.send(&Request::NetProbe {
            seq,
            host: host.to_owned(),
            port,
            wire,
        });
        let answered = match sent {
            // Name, connection and handshake, each within its time.
            Ok(()) => tokio::time::timeout(crate::netprobe::PATIENCE * 4, rx)
                .await
                .ok()
                .and_then(Result::ok),
            Err(_) => None,
        };
        lock(&self.inner.probes).remove(&seq);
        answered
    }

    /// Frames from the daemon that matched no server, since the start.
    pub fn stale_frames(&self) -> u64 {
        self.inner.stale.load(Ordering::Relaxed)
    }

    /// Starts the stdio server `server`. `Err` is the daemon's code
    /// (`mcp_limit`, `mcp_not_absolute`, ... see [`Response::McpError`]) or
    /// one of `unavailable`, `not_ready`, `mcp_exists` (already started by
    /// this client), `request_too_large`, `queue_full`, `disconnected`,
    /// `timeout`. `env` may hold secrets: it is only put on the wire.
    pub async fn start(
        &self,
        server: &str,
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        limits: McpLimits,
        policy: &McpPolicy,
    ) -> Result<McpStdioHandle, String> {
        let (stx, srx) = oneshot::channel();
        let (mtx, mrx) = mpsc::channel(self.caps.inbox.max(1));
        let (etx, erx) = watch::channel(None);
        let seq = self.inner.next_seq.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = lock(&self.inner.state);
            if !st.ready {
                return Err(if st.connected {
                    "not_ready"
                } else {
                    "unavailable"
                }
                .to_string());
            }
            if st.servers.contains_key(server) {
                return Err("mcp_exists".to_string());
            }
            st.servers.insert(
                server.to_string(),
                Slot {
                    seq,
                    started: Some(stx),
                    abandoned: false,
                    msgs: Some(mtx),
                    exit: etx,
                },
            );
        }
        let req = Request::McpStart {
            server: server.to_string(),
            seq,
            command: command.to_string(),
            args: args.to_vec(),
            env: env.clone(),
            limits,
            network: policy.network,
            files: policy.files.clone(),
            require_isolation: policy.require_isolation,
        };
        if let Err(e) = self.inner.send(&req) {
            lock(&self.inner.state).servers.remove(server);
            return Err(e);
        }
        match tokio::time::timeout(self.caps.start_timeout, srx).await {
            Ok(Ok(Ok(isolation))) => Ok(McpStdioHandle {
                server: server.to_string(),
                isolation,
                inner: self.inner.clone(),
                rx: tokio::sync::Mutex::new(mrx),
                exit: erx,
                stop_timeout: self.caps.stop_timeout,
            }),
            Ok(Ok(Err(code))) => Err(code),
            Ok(Err(_)) => Err("disconnected".to_string()),
            Err(_) => {
                // It may still start: stop it, and keep the slot until its
                // exit so the name is not reused meanwhile.
                if let Some(s) = lock(&self.inner.state).servers.get_mut(server) {
                    if s.seq == seq {
                        s.started = None;
                        s.abandoned = true;
                        s.msgs = None;
                    }
                }
                self.inner.send_stop(server);
                Err("timeout".to_string())
            }
        }
    }
}

impl Drop for McpDaemonClient {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The pipe of one running stdio server.
pub struct McpStdioHandle {
    server: String,
    isolation: McpIsolation,
    inner: Arc<Inner>,
    rx: tokio::sync::Mutex<mpsc::Receiver<Value>>,
    exit: watch::Receiver<Option<ExitInfo>>,
    stop_timeout: Duration,
}

impl McpStdioHandle {
    pub fn server(&self) -> &str {
        &self.server
    }

    /// What keeps this server from the others, as the daemon reported it.
    pub fn isolation(&self) -> McpIsolation {
        self.isolation
    }

    /// Queues one message for the server's stdin. `Err`: `exited`,
    /// `message_too_large` (over [`MCP_MAX_MESSAGE_BYTES`] once
    /// serialized), `queue_full`.
    pub fn send(&self, message: Value) -> Result<(), String> {
        if self.exit.borrow().is_some() {
            return Err("exited".to_string());
        }
        if serialized_len(&message) > MCP_MAX_MESSAGE_BYTES {
            return Err("message_too_large".to_string());
        }
        self.inner.send(&Request::McpSend {
            server: self.server.clone(),
            message,
        })
    }

    /// The next message of the server; `None` once it exited (after the
    /// messages it sent before) or the handle was closed.
    pub async fn recv(&self) -> Option<Value> {
        self.rx.lock().await.recv().await
    }

    /// Stops the server and waits (bounded) for its exit.
    pub async fn stop(&self) -> Option<ExitInfo> {
        if self.exit.borrow().is_none() {
            self.inner.send_stop(&self.server);
            let mut rx = self.exit.clone();
            let _ = tokio::time::timeout(self.stop_timeout, rx.wait_for(Option::is_some)).await;
        }
        self.exited()
    }

    /// How the server ended, once it did.
    pub fn exited(&self) -> Option<ExitInfo> {
        self.exit.borrow().clone()
    }
}

impl Drop for McpStdioHandle {
    fn drop(&mut self) {
        if self.exit.borrow().is_none() {
            self.inner.send_stop(&self.server);
        }
    }
}

/// Serialized size of a value, without allocating it.
fn serialized_len(v: &Value) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut c = Count(0);
    let _ = serde_json::to_writer(&mut c, v);
    c.0
}

/// Connection manager: connect, serve, mark the servers lost, back off,
/// repeat. The backoff only resets after a connection that was ready and
/// stayed up for a while.
async fn run(
    inner: Arc<Inner>,
    path: PathBuf,
    mut rx: mpsc::Receiver<Vec<u8>>,
    caps: McpClientCaps,
) {
    let mut delay = caps.backoff_min;
    loop {
        if let Ok(stream) = UnixStream::connect(&path).await {
            // Frames queued for a dead connection must not reach the new one.
            while rx.try_recv().is_ok() {}
            lock(&inner.state).connected = true;
            let up = serve(&inner, stream, &mut rx, &caps).await;
            inner.disconnect();
            if up.is_some_and(|t| t.elapsed() >= STABLE_AFTER) {
                delay = caps.backoff_min;
            }
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(caps.backoff_max);
    }
}

async fn serve(
    inner: &Inner,
    stream: UnixStream,
    rx: &mut mpsc::Receiver<Vec<u8>>,
    caps: &McpClientCaps,
) -> Option<Instant> {
    let (r, mut w) = stream.into_split();
    let mut rd = BufReader::with_capacity(64 * 1024, r);
    let reader = async {
        let mut buf = Vec::new();
        while let Ok(true) = read_frame(&mut rd, &mut buf, MAX_FRAME).await {
            inner.dispatch(&buf);
        }
    };
    if let Ok(ping) = encode(&Request::Ping {}) {
        match tokio::time::timeout(caps.write_timeout, w.write_all(&ping)).await {
            Ok(Ok(())) => {}
            _ => return None,
        }
    }
    let ready_at: Mutex<Option<Instant>> = Mutex::new(None);
    let watch_ready = async {
        let mut sub = inner.ready_tx.subscribe();
        let wait = async { sub.wait_for(|r| *r).await.is_ok() };
        if matches!(
            tokio::time::timeout(caps.ready_timeout, wait).await,
            Ok(true)
        ) {
            *lock(&ready_at) = Some(Instant::now());
            std::future::pending::<()>().await;
        }
    };
    let writer = async {
        while let Some(frame) = rx.recv().await {
            match tokio::time::timeout(caps.write_timeout, w.write_all(&frame)).await {
                Ok(Ok(())) => {}
                _ => return,
            }
        }
    };
    tokio::select! {
        () = reader => {}
        () = writer => {}
        () = watch_ready => {}
    }
    let at = lock(&ready_at).take();
    at
}
