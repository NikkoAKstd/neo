//! Connection loop of the daemon: a few connections (the server, the CLI), one JSON
//! line per frame, at most [`ServerCaps::max_in_flight`] calls running.
//!
//! The loop knows nothing about tools: a [`ToolRunner`] executes them. It
//! validates frames, tracks the calls in flight, enforces the time limit and
//! the cancel grace, clamps output, and cancels everything when the
//! connection closes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot, watch, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::workspace::valid_session_id;
use super::Output;
use crate::clock::ComputeClock;
use crate::wire::{encode, read_frame, FrameError, Limits, Request, Response, MAX_FRAME};

/// Largest progress chunk forwarded to the server.
const PROGRESS_CHUNK_MAX: usize = 4096;
/// Progress bytes forwarded for one call; the rest is dropped.
const PROGRESS_TOTAL_MAX: usize = 256 * 1024;
/// Output cap, whatever the request asks (JSON escaping can expand it).
const OUTPUT_CAP: usize = 512 * 1024;
/// Longest accepted call id.
const CALL_ID_MAX: usize = 256;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExecCall {
    pub call_id: String,
    pub session_id: String,
    pub tool: String,
    pub args: Value,
    pub limits: Limits,
    /// Secrets passed from the server (from `tools.secrets_passthrough`).
    /// The daemon injects these into the tool's environment.
    #[serde(default)]
    pub env_secrets: std::collections::BTreeMap<String, String>,
    /// Plain variables of the call's environment (see [`super::envs`]), set by the daemon.
    #[serde(skip)]
    pub env_vars: std::collections::BTreeMap<String, String>,
    /// The connection the call came by: what it leaves running stops with that connection.
    #[serde(skip)]
    pub connection: u64,
}

pub struct CallCtx {
    /// Fires on `cancel`, on the time limit, and when the connection closes.
    pub cancel: CancellationToken,
    /// Partial output; chunks are clamped before they reach the server.
    pub progress: mpsc::Sender<String>,
    /// Asks the server to run a tool on behalf of this call.
    pub callbacks: CallbackPort,
}

/// `CallbackResult` frames that matched no outstanding callback (unknown call
/// or callback id, duplicates, late answers), since the process started.
/// Source of callback ids: unique across calls and connections.
static NEXT_CB_ID: AtomicU64 = AtomicU64::new(0);

static STALE_CALLBACK_RESULTS: AtomicU64 = AtomicU64::new(0);

pub fn stale_callback_results() -> u64 {
    STALE_CALLBACK_RESULTS.load(Ordering::Relaxed)
}

type CbAnswer = Result<String, String>;

/// Outstanding callbacks of one call, keyed by `cb_id`.
struct CbRouter {
    pending: Mutex<HashMap<String, oneshot::Sender<CbAnswer>>>,
    /// Number of callbacks currently waiting for the server.
    waiting: watch::Sender<usize>,
}

impl CbRouter {
    fn new() -> Arc<CbRouter> {
        Arc::new(CbRouter {
            pending: Mutex::new(HashMap::new()),
            waiting: watch::channel(0).0,
        })
    }

    /// Delivers an answer; `false` when no such callback is outstanding.
    fn answer(&self, cb_id: &str, ok: bool, content: String) -> bool {
        let tx = lock(&self.pending).remove(cb_id);
        match tx {
            Some(tx) => {
                let _ = tx.send(if ok { Ok(content) } else { Err(content) });
                true
            }
            None => false,
        }
    }
}

/// Removes the callback and updates the waiting count however `request` ends
/// (answer, cancel, timeout, or the future being dropped).
struct CbGuard<'a> {
    router: &'a CbRouter,
    cb_id: String,
    call_id: &'a str,
    out: &'a Out,
    cancel: &'a CancellationToken,
    /// Set once the server's answer was received.
    answered: bool,
}

impl Drop for CbGuard<'_> {
    fn drop(&mut self) {
        lock(&self.router.pending).remove(&self.cb_id);
        // Abandoned (timeout or dropped future): tell the server so it stops
        // working on it. Best effort and non-blocking; pointless when the
        // whole call is being cancelled (the server already knows).
        if !self.answered && !self.cancel.is_cancelled() {
            if let Some(b) = frame(&Response::CallbackCancel {
                call_id: self.call_id.to_string(),
                cb_id: self.cb_id.clone(),
            }) {
                let _ = self.out.try_send(b);
            }
        }
        self.router
            .waiting
            .send_modify(|n| *n = n.saturating_sub(1));
    }
}

/// How a runner calls back into the server during a call (nested tool calls).
/// Cheap to clone; usable from several tasks at once, each request gets a
/// fresh `cb_id`.
#[derive(Clone)]
pub struct CallbackPort {
    inner: Option<Arc<PortInner>>,
}

struct PortInner {
    call_id: String,
    out: Out,
    router: Arc<CbRouter>,
    cancel: CancellationToken,
    timeout: Duration,
}

impl CallbackPort {
    /// A port connected to nothing: every request fails with `no_server`.
    /// For tests and runners driven outside the connection loop.
    pub fn detached() -> CallbackPort {
        CallbackPort { inner: None }
    }

    /// Sends a `callback` frame and waits for the server's answer. `Err` is
    /// the server's error text, or one of `cancelled`, `connection_closed`,
    /// `callback_timeout`, `callback_too_large`, `no_server`.
    pub async fn request(&self, tool: &str, args: Value) -> Result<String, String> {
        let p = self.inner.as_ref().ok_or("no_server")?;
        if p.cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let cb_id = format!("cb{}", NEXT_CB_ID.fetch_add(1, Ordering::Relaxed));
        let bytes = encode(&Response::Callback {
            call_id: p.call_id.clone(),
            cb_id: cb_id.clone(),
            tool: tool.to_string(),
            args,
        })
        .map_err(|_| "callback_too_large".to_string())?;
        let (tx, rx) = oneshot::channel();
        lock(&p.router.pending).insert(cb_id.clone(), tx);
        p.router.waiting.send_modify(|n| *n += 1);
        let mut guard = CbGuard {
            router: &p.router,
            cb_id,
            call_id: &p.call_id,
            out: &p.out,
            cancel: &p.cancel,
            answered: false,
        };
        let wait = async {
            if p.out.send(bytes).await.is_err() {
                return Err("connection_closed".to_string());
            }
            rx.await.unwrap_or_else(|_| Err("connection_closed".into()))
        };
        tokio::select! {
            r = wait => {
                // `connection_closed` never got an answer; real answers did.
                guard.answered = !matches!(&r, Err(e) if e == "connection_closed");
                r
            }
            () = p.cancel.cancelled() => Err("cancelled".into()),
            () = tokio::time::sleep(p.timeout) => Err("callback_timeout".into()),
        }
    }

    /// Whether a callback is waiting for the server right now (the runner can
    /// stop its compute clock meanwhile).
    pub fn is_waiting(&self) -> bool {
        self.watch().is_some_and(|w| *w.borrow() > 0)
    }

    /// Number of callbacks waiting, as a watch channel; `None` when detached.
    pub fn watch(&self) -> Option<watch::Receiver<usize>> {
        self.inner.as_ref().map(|p| p.router.waiting.subscribe())
    }
}

#[async_trait::async_trait]
pub trait ToolRunner: Send + Sync + 'static {
    /// `Err(code)` means the call could not run (`unknown_tool`, ...).
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String>;
    async fn drop_workspace(&self, session_id: &str) -> Result<(), String>;
    /// The server's connection ended (after its calls were cancelled): whatever outlives a call
    /// (background processes) must go. Default: nothing to do.
    async fn connection_closed(&self, _connection: u64) {}
}

/// Longest a callback waits for the server's answer (production value, the
/// one `neo-toolrunner` uses). The server answers a callback after its
/// approval (`tools.approval_timeout_s`, at most 600 s for interactive
/// sessions; 1800 s planned for cron runs) AND the nested tool's run (up to
/// 300 s for `shell_exec`), so it must exceed 1800 + 300 s, or the daemon
/// would abandon a callback the server is still legitimately serving. Not
/// configurable: 40 minutes covers both with a margin, and the call's wall
/// ceiling ([`ServerCaps::max_call_wall`], one hour) still bounds a script.
pub const CALLBACK_TIMEOUT: Duration = Duration::from_secs(2400);

#[derive(Debug, Clone)]
pub struct ServerCaps {
    /// Calls running at once, all connections together (the unit file of the daemon is sized for it).
    pub max_in_flight: usize,
    /// How long a cancelled call gets to stop before it is abandoned.
    pub cancel_grace: Duration,
    /// Longest a callback waits for the server's answer; default
    /// [`CALLBACK_TIMEOUT`].
    pub callback_timeout: Duration,
    /// Wall-clock ceiling of one call, waits for callbacks included. A
    /// call's `timeout_s` counts compute time only (the time no callback of
    /// the call is waiting for the server, see [`crate::clock`]); this bounds
    /// the rest. One hour: a 300 s script plus one approval wait of up to
    /// 1800 s (the cron approval timeout) fits with room to spare; a script
    /// that keeps waiting on cards beyond that is stopped.
    pub max_call_wall: Duration,
    /// A daemon that serves one profile (`--profile`): the workspace key it accepts (`p_<profile>`,
    /// and the shared workspaces `s_<name>` the server routes to their owner's daemon), a defence in
    /// depth behind its own Linux user. `None`: any key.
    pub only_workspace: Option<String>,
    /// Only this uid may connect (`--peer-uid`, checked with `SO_PEERCRED`); any other peer is closed
    /// without a word. For a daemon that binds its own socket (no systemd socket unit whose mode and
    /// owner keep the daemon's own uid out): the commands it runs share its uid and could otherwise
    /// open the socket and call the tools behind the server's approvals. `None`: file permissions only.
    pub peer_uid: Option<u32>,
}

/// May this daemon serve workspace `key`? A profile's daemon: its own, and the shared ones.
fn workspace_allowed(only: Option<&str>, key: &str) -> bool {
    let kept_here = [
        crate::client::SHARED_WORKSPACE_PREFIX,
        crate::client::CODE_WORKSPACE_PREFIX,
        crate::client::ENV_WORKSPACE_PREFIX,
    ];
    only.is_none_or(|k| k == key || kept_here.iter().any(|p| key.starts_with(p)))
}

impl Default for ServerCaps {
    fn default() -> Self {
        ServerCaps {
            max_in_flight: 4,
            cancel_grace: Duration::from_secs(2),
            callback_timeout: CALLBACK_TIMEOUT,
            max_call_wall: Duration::from_secs(3600),
            only_workspace: None,
            peer_uid: None,
        }
    }
}

/// Does the peer of `stream` have the uid the daemon serves? A peer whose credentials cannot be read
/// does not.
pub(super) fn peer_allowed(stream: &UnixStream, peer_uid: Option<u32>) -> bool {
    match peer_uid {
        None => true,
        Some(uid) => stream.peer_cred().map(|c| c.uid() == uid).unwrap_or(false),
    }
}

struct CallEntry {
    token: CancellationToken,
    router: Arc<CbRouter>,
}

type Calls = Arc<Mutex<HashMap<String, CallEntry>>>;
pub(super) type Out = mpsc::Sender<Vec<u8>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Clients served at once: `neo-server`, plus a few `neo` in terminals. They have the same uid
/// and the same rights, so nothing is separated between them but the calls they made.
pub const MAX_CONNECTIONS: usize = 4;

/// Longest a call waits for one of the `max_in_flight` places, when another connection has them all.
const SLOT_WAIT: Duration = Duration::from_secs(5);

/// Accepts connections forever, at most [`MAX_CONNECTIONS`] at once: the next one is told
/// `busy_connection` and closed.
pub async fn serve(listener: UnixListener, runner: Arc<dyn ToolRunner>, caps: ServerCaps) {
    let slot = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let running = Arc::new(Semaphore::new(caps.max_in_flight));
    let mut connection = 0;
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(_) => {
                // Out of descriptors or similar: do not spin.
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        if !peer_allowed(&stream, caps.peer_uid) {
            drop(stream);
            continue;
        }
        match slot.clone().try_acquire_owned() {
            Ok(permit) => {
                connection += 1;
                let runner = runner.clone();
                let caps = caps.clone();
                let running = running.clone();
                tokio::spawn(async move {
                    handle(stream, runner, caps, connection, running).await;
                    drop(permit);
                });
            }
            Err(_) => {
                tokio::spawn(refuse(stream));
            }
        }
    }
}

pub(super) async fn refuse(mut stream: UnixStream) {
    if let Some(b) = frame(&error("", "busy_connection")) {
        let _ = stream.write_all(&b).await;
    }
    let _ = stream.shutdown().await;
}

pub(super) fn error(call_id: &str, code: &str) -> Response {
    Response::Error {
        call_id: call_id.to_string(),
        code: code.to_string(),
    }
}

pub(super) fn frame(r: &Response) -> Option<Vec<u8>> {
    encode(r).ok()
}

pub(super) async fn send(out: &Out, r: &Response) {
    if let Some(b) = frame(r) {
        let _ = out.send(b).await;
    }
}

/// The `call_id` of a frame that failed to parse, when it is an `exec` that
/// still names its call, so the client does not wait for it forever.
pub(super) fn call_id_of(line: &[u8]) -> String {
    serde_json::from_slice::<Value>(line)
        .ok()
        .filter(|v| v["op"] == "exec")
        .and_then(|v| v["call_id"].as_str().map(str::to_string))
        .filter(|id| id.len() <= CALL_ID_MAX)
        .unwrap_or_default()
}

/// Cuts `s` to at most `max` bytes on a character boundary.
pub(crate) fn clamp(mut s: String, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    (crate::wire::drop_partial_tail(s), true)
}

/// Encodes a result, shrinking the content until the frame fits.
fn result_frame(call_id: &str, ok: bool, content: String, truncated: bool) -> Vec<u8> {
    let mut content = content;
    let mut truncated = truncated;
    loop {
        let r = Response::Result {
            call_id: call_id.to_string(),
            ok,
            content: content.clone(),
            truncated,
        };
        match encode(&r) {
            Ok(b) => return b,
            Err(FrameError::TooLarge) => {
                let half = content.len() / 2;
                content = clamp(content, half).0;
                truncated = true;
            }
            Err(_) => return Vec::new(),
        }
    }
}

async fn handle(
    stream: UnixStream,
    runner: Arc<dyn ToolRunner>,
    caps: ServerCaps,
    connection: u64,
    running: Arc<Semaphore>,
) {
    let (rd, mut wr) = stream.into_split();
    let (out, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    let writer = tokio::spawn(async move {
        while let Some(b) = out_rx.recv().await {
            if wr.write_all(&b).await.is_err() {
                break;
            }
        }
        let _ = wr.shutdown().await;
    });

    let mut rd = BufReader::with_capacity(8192, rd);
    let mut buf = Vec::new();
    let calls: Calls = Arc::new(Mutex::new(HashMap::new()));
    let mut tasks: JoinSet<()> = JoinSet::new();

    loop {
        while tasks.try_join_next().is_some() {}
        match read_frame(&mut rd, &mut buf, MAX_FRAME).await {
            Ok(true) => {}
            Ok(false) => break,
            Err(FrameError::TooLarge) => {
                send(&out, &error("", "frame_too_large")).await;
                break;
            }
            Err(_) => break,
        }
        let req = match Request::parse(&buf) {
            Ok(r) => r,
            Err(_) => {
                send(&out, &error(&call_id_of(&buf), "bad_frame")).await;
                continue;
            }
        };
        match req {
            Request::Ping {} => send(&out, &Response::Pong).await,
            // Role: the stdio MCP servers run in the MCP daemon
            // (`neo-toolrunner --mcp`, another uid), never here.
            // The tool daemon probes through an `Exec` call.
            Request::NetProbe { .. } => send(&out, &error("", "role_refused")).await,
            Request::McpStart { server, seq, .. } => {
                let r = super::mcp::mcp_error(server, "role_refused", "start", seq);
                send(&out, &r).await;
            }
            Request::McpSend { server, .. } => {
                let r = super::mcp::mcp_error(server, "role_refused", "send", 0);
                send(&out, &r).await;
            }
            Request::McpStop { server } => {
                let r = super::mcp::mcp_error(server, "role_refused", "stop", 0);
                send(&out, &r).await;
            }
            // Role: the external harnesses run in the engine daemon (`--engine`).
            Request::EngineStart { run, .. } | Request::EngineStop { run } => {
                let r = Response::EngineError {
                    run: clamp(run, 64).0,
                    code: "role_refused".to_string(),
                };
                send(&out, &r).await;
            }
            Request::Cancel { call_id } => {
                if let Some(e) = lock(&calls).get(&call_id) {
                    e.token.cancel();
                }
            }
            Request::CallbackResult {
                call_id,
                cb_id,
                ok,
                content,
            } => {
                let router = lock(&calls).get(&call_id).map(|e| e.router.clone());
                let delivered = router.is_some_and(|r| r.answer(&cb_id, ok, content));
                if !delivered {
                    STALE_CALLBACK_RESULTS.fetch_add(1, Ordering::Relaxed);
                }
            }
            Request::WorkspaceDrop { session_id } => {
                if !valid_session_id(&session_id) {
                    send(&out, &error("", "invalid_session_id")).await;
                } else if !workspace_allowed(caps.only_workspace.as_deref(), &session_id) {
                    send(&out, &error("", "workspace_refused")).await;
                } else if runner.drop_workspace(&session_id).await.is_err() {
                    send(&out, &error("", "workspace_drop_failed")).await;
                }
            }
            Request::Exec {
                call_id,
                session_id,
                tool,
                args,
                limits,
                env_secrets, // <-- Ajouter ici
            } => {
                if call_id.is_empty() || call_id.len() > CALL_ID_MAX {
                    send(&out, &error("", "bad_frame")).await;
                    continue;
                }
                if !valid_session_id(&session_id) {
                    send(&out, &error(&call_id, "invalid_session_id")).await;
                    continue;
                }
                if !workspace_allowed(caps.only_workspace.as_deref(), &session_id) {
                    send(&out, &error(&call_id, "workspace_refused")).await;
                    continue;
                }
                let token = CancellationToken::new();
                let router = CbRouter::new();
                let refusal = {
                    let mut m = lock(&calls);
                    if m.contains_key(&call_id) {
                        Some("duplicate_call_id")
                    } else if m.len() >= caps.max_in_flight {
                        Some("busy")
                    } else {
                        m.insert(
                            call_id.clone(),
                            CallEntry {
                                token: token.clone(),
                                router: router.clone(),
                            },
                        );
                        None
                    }
                };
                if let Some(code) = refusal {
                    send(&out, &error(&call_id, code)).await;
                    continue;
                }
                let id = call_id.clone();
                let call = ExecCall {
                    call_id,
                    session_id,
                    tool,
                    args,
                    limits,
                    env_secrets,
                    env_vars: Default::default(),
                    connection,
                };
                let work = run_call(
                    runner.clone(),
                    call,
                    token.clone(),
                    router,
                    calls.clone(),
                    out.clone(),
                    caps.clone(),
                );
                let (running, calls, out) = (running.clone(), calls.clone(), out.clone());
                tasks.spawn(async move {
                    let place = tokio::select! {
                        p = tokio::time::timeout(SLOT_WAIT, running.acquire()) => p.ok(),
                        _ = token.cancelled() => None,
                    };
                    if place.is_some() {
                        return work.await;
                    }
                    lock(&calls).remove(&id);
                    let code = if token.is_cancelled() {
                        "cancelled"
                    } else {
                        "busy"
                    };
                    send(&out, &error(&id, code)).await;
                });
            }
        }
    }

    // The connection is over: stop every call, give them a moment, then
    // abandon what is left before its place is given back.
    for e in lock(&calls).values() {
        e.token.cancel();
    }
    let drain = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(caps.cancel_grace + Duration::from_secs(1), drain)
        .await
        .is_err()
    {
        tasks.abort_all();
    }
    drop(tasks);
    runner.connection_closed(connection).await;
    drop(out);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}

async fn run_call(
    runner: Arc<dyn ToolRunner>,
    call: ExecCall,
    token: CancellationToken,
    router: Arc<CbRouter>,
    calls: Calls,
    out: Out,
    caps: ServerCaps,
) {
    let grace = caps.cancel_grace;
    let call_id = call.call_id.clone();
    let max_output = call.limits.max_output.min(OUTPUT_CAP);
    let timeout = Duration::from_secs(call.limits.timeout_s.clamp(1, 3600));

    let (ptx, mut prx) = mpsc::channel::<String>(8);
    let mut forwarder = {
        let out = out.clone();
        let id = call_id.clone();
        tokio::spawn(async move {
            let mut total = 0usize;
            while let Some(chunk) = prx.recv().await {
                if total >= PROGRESS_TOTAL_MAX {
                    continue; // keep draining so the runner never blocks
                }
                let (chunk, _) = clamp(chunk, PROGRESS_CHUNK_MAX);
                total += chunk.len();
                send(
                    &out,
                    &Response::Progress {
                        call_id: id.clone(),
                        chunk,
                    },
                )
                .await;
            }
        })
    };

    // `timeout_s` is compute time: the clock stops while a callback of the
    // call waits for the server; the wall ceiling bounds those waits.
    let clock = ComputeClock::new(timeout);
    let waiting = router.waiting.subscribe();
    let ctx = CallCtx {
        cancel: token.clone(),
        progress: ptx,
        callbacks: CallbackPort {
            inner: Some(Arc::new(PortInner {
                call_id: call_id.clone(),
                out: out.clone(),
                router,
                cancel: token.clone(),
                timeout: caps.callback_timeout,
            })),
        },
    };
    let mut fut = Box::pin(runner.exec(call, ctx));
    let mut timed_out = false;
    let first = tokio::select! {
        r = &mut fut => Some(r),
        _ = token.cancelled() => None,
        () = clock.run_out(Some(waiting)) => {
            timed_out = true;
            token.cancel();
            None
        }
        () = tokio::time::sleep(caps.max_call_wall.max(timeout)) => {
            timed_out = true;
            token.cancel();
            None
        }
    };
    let outcome = match first {
        Some(r) => r,
        None => match tokio::time::timeout(grace, &mut fut).await {
            Ok(r) => r,
            Err(_) => Ok(Output {
                ok: false,
                content: if timed_out {
                    "timed out; the tool did not stop in time".to_string()
                } else {
                    "cancelled; the tool did not stop in time".to_string()
                },
                truncated: false,
            }),
        },
    };
    // The call is over: whatever the runner left behind (a task holding a
    // clone of the callback port) is cancelled and cannot reach the server.
    token.cancel();
    // Dropping the future drops the progress sender, which ends the forwarder.
    drop(fut);
    if tokio::time::timeout(Duration::from_millis(500), &mut forwarder)
        .await
        .is_err()
    {
        forwarder.abort();
    }

    // Free the slot before answering: the client may send the next call the
    // moment it reads this result.
    lock(&calls).remove(&call_id);
    let bytes = match outcome {
        Ok(o) => {
            let (content, cut) = clamp(o.content, max_output);
            result_frame(&call_id, o.ok, content, o.truncated || cut)
        }
        Err(code) => {
            let (code, _) = clamp(code, 64);
            frame(&error(&call_id, &code)).unwrap_or_default()
        }
    };
    if !bytes.is_empty() {
        let _ = out.send(bytes).await;
    }
}
