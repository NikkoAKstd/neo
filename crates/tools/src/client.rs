//! Server-side client of the tool daemon: one unix-socket connection, kept
//! alive with a bounded exponential backoff, multiplexing a few calls.
//!
//! Design notes:
//! - One background task owns the socket; reading and writing run inside it
//!   (no per-call tasks), and it is aborted when the client is dropped, which
//!   also closes the connection.
//! - Memory is bounded everywhere: frames (read with a hard limit), the request
//!   queue (by count and by bytes), the number of calls in flight, progress
//!   chunks (clamped on receipt, a full progress channel drops chunks instead
//!   of stalling the connection) and result content (clamped to the call's
//!   `max_output`).
//! - Every call has a unique wire id (`<session>/<call>#<n>`), so a late answer
//!   for a dropped or timed-out call can never complete a newer call.
//! - Readiness is a round trip: right after connecting the client sends a
//!   `Ping` and the daemon counts as ready (`is_available`) only once `Pong`
//!   comes back. A socket-activated socket accepts connections even when the
//!   service behind it is dead, so "connected" alone proves nothing. A
//!   connection that is not ready within `ready_timeout` is closed and
//!   retried with the backoff; calls made meanwhile fail at once with
//!   `NotReady`.
//! - When the connection is lost, every call in flight fails with a tool error
//!   at once; new calls fail fast while the daemon is unreachable. There is no
//!   heartbeat: a ready daemon that goes silent is bounded by the per-call
//!   deadline (`timeout_s` plus `answer_grace`, counted while no callback is
//!   being served, and an absolute `max_call_wall`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::ToolOutput;
use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, watch, Semaphore};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::clock::ComputeClock;
use crate::wire::{encode, read_frame, FrameError, Limits, Request, Response, MAX_FRAME};

/// Largest progress chunk kept; longer ones are cut.
pub const MAX_PROGRESS_CHUNK: usize = 4 * 1024;
/// Bytes of exec frames allowed to wait for the writer.
pub const MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;
/// A connection that lasted less than this does not reset the backoff.
const STABLE_AFTER: Duration = Duration::from_secs(1);

/// Tunables; the defaults are the production values.
#[derive(Debug, Clone)]
pub struct ClientCaps {
    /// Calls in flight at once; further calls wait for a slot.
    pub max_in_flight: usize,
    /// Frames waiting for the writer (by count).
    pub queue: usize,
    /// Largest frame accepted from the daemon.
    pub max_frame: usize,
    /// First reconnect delay; doubles up to `backoff_max`.
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// A frame that cannot be written within this long closes the connection.
    pub write_timeout: Duration,
    /// Extra time beyond a call's `timeout_s` before the client gives up on a
    /// daemon that stays silent.
    pub answer_grace: Duration,
    /// How long a call may wait for a free slot.
    pub slot_wait: Duration,
    /// How long to wait for the daemon's final result after a cancel.
    pub cancel_wait: Duration,
    /// Distinct callbacks served for one call; later ones are refused with
    /// `callback_overflow`.
    ///
    /// Memory bound of the callback bookkeeping, per call: the ids already
    /// seen (at most this many, each at most [`MAX_CB_ID`] bytes) plus at most
    /// [`MAX_QUEUED_CALLBACKS`] queued requests of at most one frame each;
    /// times the calls in flight (4).
    pub max_callbacks_per_call: usize,
    /// Wall-clock ceiling of one call, time spent serving callbacks included
    /// (plus `answer_grace`, so the daemon's own timeout result, bounded by
    /// its `ServerCaps::max_call_wall` of the same default, arrives first).
    /// The call's `timeout_s` (plus `answer_grace`) counts only the time no
    /// callback is being served: a call waiting for an approval is not
    /// killed by it.
    pub max_call_wall: Duration,
    /// How long a new connection may wait for the `Pong` answering the
    /// readiness `Ping` before it is closed and retried.
    pub ready_timeout: Duration,
}

impl Default for ClientCaps {
    fn default() -> ClientCaps {
        ClientCaps {
            max_in_flight: 4,
            queue: 64,
            max_frame: MAX_FRAME,
            backoff_min: Duration::from_millis(200),
            backoff_max: Duration::from_secs(5),
            write_timeout: Duration::from_secs(10),
            answer_grace: Duration::from_secs(15),
            slot_wait: Duration::from_secs(30),
            cancel_wait: Duration::from_secs(4),
            max_callbacks_per_call: 10_000,
            max_call_wall: Duration::from_secs(3600),
            ready_timeout: Duration::from_secs(3),
        }
    }
}

/// In the text of a command the daemon refused because it could not cut it off from the network.
pub const ISOLATION_REFUSED: &str = "network isolation the policy requires";

/// Why a call failed. The text is shown to the model as the tool result.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error(
        "the tool daemon is unavailable (is neo-tools.service running? \
         see `systemctl status neo-tools` and `journalctl -u neo-tools`)"
    )]
    Unavailable,
    /// The socket accepts connections but nothing answers behind it.
    #[error(
        "the tool daemon is not responding (is neo-tools.service running? \
         see `systemctl status neo-tools` and `journalctl -u neo-tools`)"
    )]
    NotReady,
    #[error("the tool daemon is busy, no free slot")]
    Busy,
    /// The local send queue is full (the daemon is up, but too many frames
    /// or bytes are waiting to be written).
    #[error("too many tool requests are waiting to be sent, try again in a moment")]
    QueueFull,
    #[error("the connection to the tool daemon was lost during the call")]
    Disconnected,
    #[error(
        "the tool daemon did not answer in time (is neo-tools.service running? \
         see `systemctl status neo-tools` and `journalctl -u neo-tools`)"
    )]
    Timeout,
    #[error("the tool call was cancelled")]
    Cancelled,
    #[error("the tool call was cancelled but the daemon did not confirm")]
    CancelUnconfirmed,
    #[error("the request is too large to send to the tool daemon")]
    RequestTooLarge,
    #[error("tool daemon error: {0}")]
    Daemon(String),
    /// The daemon ran the call and reported failure (`ok:false`); the text is
    /// its output.
    #[error("{0}")]
    Failed(String),
}

type CallResult = Result<ToolOutput, ToolError>;

/// Boxed future, the return type of a callback handler.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A tool call the daemon asks the server to run on behalf of a running call.
#[derive(Debug, Clone, PartialEq)]
pub struct CallbackReq {
    pub cb_id: String,
    pub tool: String,
    pub args: Value,
}

/// The server's answer to a [`CallbackReq`]; `ok:false` carries the error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackAnswer {
    pub ok: bool,
    pub content: String,
}

/// Callbacks of one call waiting for the handler (it serves them one at a
/// time); beyond this the daemon is told `callback_overflow`.
const MAX_QUEUED_CALLBACKS: usize = 16;
/// Longest accepted `cb_id`; a longer one is a protocol violation (ignored
/// and counted), which keeps the per-call set of seen ids small.
pub const MAX_CB_ID: usize = 64;
/// Capacity of the channel from the reader to the call (requests and cancels).
const CB_EVENTS: usize = 64;

enum CbEvent {
    Req(CallbackReq),
    Cancel(String),
}
/// Cap on the content of a callback answer, so its frame fits.
const MAX_CALLBACK_ANSWER: usize = 512 * 1024;

struct Entry {
    /// `None` for a plain `exec`: callbacks are refused.
    callbacks: Option<mpsc::Sender<CbEvent>>,
    progress: mpsc::Sender<String>,
    done: oneshot::Sender<CallResult>,
    max_output: usize,
}

#[derive(Default)]
struct State {
    /// The first connection attempt is over (refused, or it got this far): until then a call
    /// waits for it instead of failing.
    attempted: bool,
    connected: bool,
    /// The daemon answered the readiness ping on this connection.
    ready: bool,
    pending: HashMap<String, Entry>,
}

struct Inner {
    state: Mutex<State>,
    /// Mirrors `State::ready`, for observers that log the transitions.
    ready_tx: watch::Sender<bool>,
    frames: mpsc::Sender<Vec<u8>>,
    queued_bytes: AtomicUsize,
    /// Results or progress that matched no call (late answers), for debugging.
    stale: AtomicU64,
}

/// Cuts `s` to at most `max` bytes on a char boundary.
fn clamp(mut s: String, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s.truncate(cut);
    (crate::wire::drop_partial_tail(s), true)
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The outcome of a connection attempt, written at once: a call that saw "attempted" without "connected" in between
    /// would report a daemon that has just accepted as unavailable.
    fn set_attempted(&self, connected: bool) {
        let mut st = self.lock();
        st.attempted = true;
        st.connected = connected;
    }

    fn set_ready(&self) {
        let mut st = self.lock();
        if st.connected {
            st.ready = true;
            self.ready_tx
                .send_if_modified(|v| !std::mem::replace(v, true));
        }
    }

    /// Marks the daemon unreachable and fails every call in flight.
    fn disconnect(&self) {
        let drained: Vec<Entry> = {
            let mut st = self.lock();
            st.connected = false;
            st.ready = false;
            self.ready_tx
                .send_if_modified(|v| std::mem::replace(v, false));
            st.pending.drain().map(|(_, e)| e).collect()
        };
        for e in drained {
            let _ = e.done.send(Err(ToolError::Disconnected));
        }
    }

    fn dispatch(&self, line: &[u8]) {
        let Ok(resp) = Response::parse(line) else {
            return; // garbage or an op from the future: ignored
        };
        match resp {
            Response::Progress { call_id, chunk } => {
                let st = self.lock();
                match st.pending.get(&call_id) {
                    Some(e) => {
                        let (chunk, _) = clamp(chunk, MAX_PROGRESS_CHUNK);
                        let _ = e.progress.try_send(chunk);
                    }
                    None => {
                        self.stale.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            Response::Result {
                call_id,
                ok,
                content,
                truncated,
            } => {
                let entry = self.lock().pending.remove(&call_id);
                match entry {
                    Some(e) => {
                        let r = if ok {
                            let (content, cut) = clamp(content, e.max_output);
                            Ok(ToolOutput {
                                content,
                                truncated: truncated || cut,
                            })
                        } else {
                            Err(ToolError::Failed(clamp(content, e.max_output).0))
                        };
                        let _ = e.done.send(r);
                    }
                    None => {
                        self.stale.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            Response::Error { call_id, code } => {
                let entry = self.lock().pending.remove(&call_id);
                match entry {
                    Some(e) => {
                        let _ = e.done.send(Err(ToolError::Daemon(clamp(code, 256).0)));
                    }
                    None => {
                        self.stale.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            Response::Callback {
                call_id,
                cb_id,
                tool,
                args,
            } => {
                if cb_id.len() > MAX_CB_ID {
                    self.stale.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                let refusal = {
                    let st = self.lock();
                    match st.pending.get(&call_id) {
                        // Finished or unknown call: counted, and refused at
                        // once so the daemon's request does not wait for
                        // its callback timeout.
                        None => {
                            self.stale.fetch_add(1, Ordering::Relaxed);
                            "unknown_call"
                        }
                        Some(Entry {
                            callbacks: Some(tx),
                            ..
                        }) => match tx.try_send(CbEvent::Req(CallbackReq {
                            cb_id: cb_id.clone(),
                            tool,
                            args,
                        })) {
                            Ok(()) => return,
                            Err(_) => "callback_overflow",
                        },
                        Some(_) => "callbacks_unsupported",
                    }
                };
                self.send_callback_result(&call_id, &cb_id, false, refusal.to_string());
            }
            Response::CallbackCancel { call_id, cb_id } => {
                let st = self.lock();
                match st.pending.get(&call_id) {
                    None => {
                        self.stale.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(e) => {
                        if let Some(tx) = &e.callbacks {
                            let _ = tx.try_send(CbEvent::Cancel(cb_id));
                        }
                    }
                }
            }
            Response::Pong => self.set_ready(),
            // Frames of the MCP role: never sent by the tool daemon.
            Response::McpStarted { .. }
            | Response::McpMessage { .. }
            | Response::McpExited { .. }
            | Response::McpError { .. }
            | Response::EngineStarted { .. }
            | Response::EngineLine { .. }
            | Response::EngineExited { .. }
            | Response::EngineError { .. }
            | Response::NetProbed { .. } => {
                self.stale.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Sends the answer to a callback. The content is clamped, then shrunk
    /// until the frame fits, so a huge answer never breaks the connection.
    fn send_callback_result(&self, call_id: &str, cb_id: &str, ok: bool, content: String) {
        let mut content = clamp(content, MAX_CALLBACK_ANSWER).0;
        loop {
            let r = Request::CallbackResult {
                call_id: call_id.to_string(),
                cb_id: cb_id.to_string(),
                ok,
                content: content.clone(),
            };
            match encode(&r) {
                Ok(frame) => {
                    let _ = self.send_frame(frame, true);
                    return;
                }
                Err(FrameError::TooLarge) => {
                    let half = content.len() / 2;
                    content = clamp(content, half).0;
                }
                Err(_) => return,
            }
        }
    }

    /// Queues a frame. Exec frames are bounded by bytes as well as by count;
    /// small control frames (cancel, workspace drop) skip the byte bound so a
    /// full queue of big execs cannot swallow a cancel.
    fn send_frame(&self, frame: Vec<u8>, control: bool) -> Result<(), ToolError> {
        let n = frame.len();
        let before = self.queued_bytes.fetch_add(n, Ordering::AcqRel);
        if !control && before + n > MAX_QUEUED_BYTES {
            self.queued_bytes.fetch_sub(n, Ordering::AcqRel);
            return Err(ToolError::QueueFull);
        }
        if self.frames.try_send(frame).is_err() {
            self.queued_bytes.fetch_sub(n, Ordering::AcqRel);
            return Err(ToolError::QueueFull);
        }
        Ok(())
    }

    fn send_cancel(&self, wire_id: &str) {
        if let Ok(frame) = encode(&Request::Cancel {
            call_id: wire_id.to_string(),
        }) {
            let _ = self.send_frame(frame, true);
        }
    }
}

/// Removes the call from the table when its future ends or is dropped; if the
/// daemon had not answered yet, tells it to cancel (best effort).
struct CallGuard {
    inner: Arc<Inner>,
    wire_id: String,
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        let was_pending = self.inner.lock().pending.remove(&self.wire_id).is_some();
        if was_pending {
            self.inner.send_cancel(&self.wire_id);
        }
    }
}

/// Which workspace a session works in. The daemon names a workspace by the `session_id` of a request:
/// the server sends the key of the session's PROFILE there (`docs/fr/contributing/notes/workspaces.md`), so every
/// session of a profile shares one workspace instead of creating a directory of its own.
pub trait WorkspaceResolver: Send + Sync {
    /// Where the calls of `session_id` go, or `None` when the session is unknown.
    fn route<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Option<WorkspaceRoute>>;
}

/// Where the tool calls of a session run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRoute {
    /// The workspace key sent to the daemon: `p_<profile>`, or `s_<name>` for a shared workspace.
    pub key: String,
    /// The profile whose daemon holds that workspace (its owner, for a shared one).
    pub daemon: String,
    /// A read-only member of a shared workspace: only the tools that read files are allowed.
    pub readonly: bool,
}

/// The tools a read-only member may use in a shared workspace (they cannot write, nor run anything).
pub const READONLY_TOOLS: &[&str] = &[
    "read_file",
    "list_dir",
    "search_files",
    "code_intel",
    "read_bytes",
    "roots_info",
    "web_fetch",
];

/// The workspace key of a shared workspace: `s_<name>`.
pub fn shared_workspace_key(name: &str) -> String {
    format!("s_{name}")
}

/// Prefix of the workspace key of a shared workspace.
pub const SHARED_WORKSPACE_PREFIX: &str = "s_";

/// Route of a Studio save next to the media of a deleted session: the profile's workspace, writable. Only
/// `POST /api/fs/upload-media` uses it, after checking the name and who may see the artifact. A session id never
/// starts with it.
pub const ORPHAN_MEDIA_PREFIX: &str = "o_";

/// Route to a shared workspace for the PERSON, not for an agent: the files of a project, put or read from its
/// page. Only `rest/fs.rs` uses it (`/project/<id>/…`). A session id never starts with it.
pub const PROJECT_FILES_PREFIX: &str = "w_";

/// The workspace key of a profile: `p_<profile>`. A session id never starts with `p_`, so the
/// daemon's start-up purge can tell the workspaces of the old per-session model from these.
pub fn profile_workspace_key(profile: &str) -> String {
    format!("p_{profile}")
}

/// Prefix of every workspace key of a profile.
pub const PROFILE_WORKSPACE_PREFIX: &str = "p_";

/// Workspace of one code session: its clone, destroyed with it. In the daemon of the session's profile.
pub const CODE_WORKSPACE_PREFIX: &str = "c_";

/// Workspace of a code environment: what it installed (tools, caches), kept between its sessions.
pub const ENV_WORKSPACE_PREFIX: &str = "e_";

/// Sessions whose workspace key is remembered before the memory is emptied (it refills on use).
const LAST_KEYS_MAX: usize = 4096;

struct PerProfile {
    /// The provisioning service (`neo-provisioner`): when set, a profile whose socket does not exist yet
    /// is provisioned on its first tool call (docs/fr/contributing/notes/workspaces.md).
    provisioner: Option<PathBuf>,
    /// Serializes the requests to it, and remembers a refusal for a while (the service rate-limits anyway).
    provisioning: tokio::sync::Mutex<HashMap<String, (Instant, String)>>,
    template: String,
    caps: ClientCaps,
    env_secrets: std::collections::BTreeMap<String, String>,
    clients: Mutex<HashMap<String, Arc<ToolClient>>>,
}

tokio::task_local! {
    /// The sub-agent whose tool calls run on this task.
    static AGENT: Arc<Agent>;
}

/// The tools of ONE sub-agent, in pods of its own (`tools.mode: agents` of the Helm chart): made at its first tool
/// call, removed when this is dropped.
pub struct Agent {
    service: PathBuf,
    caps: ClientCaps,
    env_secrets: std::collections::BTreeMap<String, String>,
    /// By profile: a sub-agent that works in a workspace shared by another profile needs that one's files.
    pods: tokio::sync::Mutex<HashMap<String, AgentTools>>,
}

struct AgentTools {
    client: Arc<ToolClient>,
    pod: crate::agent_pods::AgentPod,
}

impl Agent {
    async fn client(&self, profile: &str) -> Result<Arc<ToolClient>, ToolError> {
        let mut pods = self.pods.lock().await;
        // A socket that is gone: the service restarted, and removed the pod.
        if let Some(t) = pods.get(profile).filter(|t| t.pod.socket.exists()) {
            return Ok(t.client.clone());
        }
        pods.remove(profile);
        let pod = crate::agent_pods::request(&self.service, profile)
            .await
            .map_err(|why| ToolError::Failed(format!("this sub-agent has no tools: {why}")))?;
        let client = Arc::new(ToolClient::connect_with_secrets(
            &pod.socket,
            self.caps.clone(),
            self.env_secrets.clone(),
        ));
        pods.insert(
            profile.to_owned(),
            AgentTools {
                client: client.clone(),
                pod,
            },
        );
        Ok(client)
    }
}

/// Runs `work` as the sub-agent `agent`: every tool call it makes goes to that sub-agent's pod.
pub async fn as_agent<F: std::future::Future>(agent: Option<Arc<Agent>>, work: F) -> F::Output {
    match agent {
        Some(a) => AGENT.scope(a, work).await,
        None => work.await,
    }
}

/// Profiles served by the ROOT daemon (`tools.root_profiles`, development only): their own client.
struct RootRoute {
    profiles: Vec<String>,
    client: Arc<ToolClient>,
}

pub struct ToolClient {
    /// The service that makes the pods of the sub-agents, when they have their own.
    agent_service: Option<PathBuf>,
    /// The profiles whose tools run under root, through a daemon of their own; checked before anything else.
    root: Option<RootRoute>,
    /// One daemon per profile: the socket template (`{profile}`) and the clients of the profiles
    /// other than `default` (which this client's own connection serves), started on first use.
    per_profile: Option<PerProfile>,
    /// Maps a session to the key of its workspace (the profile's); `None`: a session is its own key.
    resolver: std::sync::OnceLock<Arc<dyn WorkspaceResolver>>,
    /// The workspace key of the last call of each session (see [`ToolClient::last_key`]).
    last_keys: Mutex<HashMap<String, String>>,
    inner: Arc<Inner>,
    slots: Semaphore,
    caps: ClientCaps,
    seq: AtomicU64,
    task: JoinHandle<()>,
    /// Secrets to inject into every tool call (from tools.secrets_passthrough).
    env_secrets: std::collections::BTreeMap<String, String>,
    /// When the client was created: until its first connection had a chance (`ready_timeout`), a
    /// call waits for readiness instead of failing at once (a profile's client is created by its
    /// first call, before its background task has even connected).
    born: Instant,
}

impl ToolClient {
    /// Starts connecting in the background and returns at once; use
    /// [`ToolClient::is_available`] to see whether the daemon is reachable.
    /// Must be called inside a tokio runtime.
    pub fn connect(path: impl AsRef<Path>, caps: ClientCaps) -> ToolClient {
        Self::connect_with_secrets(path, caps, std::collections::BTreeMap::new())
    }

    /// Creates a client that injects `env_secrets` into every tool call.
    pub fn connect_with_secrets(
        path: impl AsRef<Path>,
        caps: ClientCaps,
        env_secrets: std::collections::BTreeMap<String, String>,
    ) -> ToolClient {
        let (frames, rx) = mpsc::channel(caps.queue.max(1));
        let inner = Arc::new(Inner {
            state: Mutex::new(State::default()),
            ready_tx: watch::channel(false).0,
            frames,
            queued_bytes: AtomicUsize::new(0),
            stale: AtomicU64::new(0),
        });
        let task = tokio::spawn(run(
            inner.clone(),
            path.as_ref().to_path_buf(),
            rx,
            caps.clone(),
        ));
        ToolClient {
            agent_service: None,
            root: None,
            per_profile: None,
            resolver: std::sync::OnceLock::new(),
            last_keys: Mutex::default(),
            inner,
            slots: Semaphore::new(caps.max_in_flight.max(1)),
            caps,
            seq: AtomicU64::new(0),
            task,
            env_secrets,
            born: Instant::now(),
        }
    }

    /// True once the daemon answered the readiness `Ping` on the current
    /// connection (an accepted connection alone is not enough).
    pub fn is_available(&self) -> bool {
        self.inner.lock().ready
    }

    /// True while a connection to the daemon is open (ready or not).
    pub fn is_connected(&self) -> bool {
        self.inner.lock().connected
    }

    /// Cold start of a socket-activated daemon: the socket accepts at once
    /// but the service behind it answers the readiness `Ping` a moment later.
    /// Waits up to `max` for that answer, only while a connection is open
    /// (nothing to wait for when the socket refuses). Returns readiness.
    pub async fn wait_ready_if_connecting(&self, max: Duration) -> bool {
        let mut rx = self.subscribe_ready();
        let _ = tokio::time::timeout(max, async {
            loop {
                if *rx.borrow_and_update() || !self.is_connected() {
                    return;
                }
                // Also wake up to re-check `connected` (a refused socket
                // never flips the watch).
                let _ = tokio::time::timeout(Duration::from_millis(25), rx.changed()).await;
            }
        })
        .await;
        self.is_available()
    }

    /// Observes readiness changes (`true` = ready). Only real transitions
    /// reach the watch, but it keeps the latest value only: a quick
    /// true-false-true may be seen as its last state, so observers log the
    /// state after each wake-up, not a guaranteed count of events.
    pub fn subscribe_ready(&self) -> watch::Receiver<bool> {
        self.inner.ready_tx.subscribe()
    }

    /// Answers from the daemon that matched no call (late results of calls that
    /// were dropped, timed out or cancelled), since the client started.
    pub fn stale_answers(&self) -> u64 {
        self.inner.stale.load(Ordering::Relaxed)
    }

    /// [`ToolClient::exec_with_cancel`] with a token that never fires.
    pub async fn exec(
        &self,
        session_id: &str,
        call_id: &str,
        tool: &str,
        args: Value,
        limits: Limits,
        progress: mpsc::Sender<String>,
    ) -> Result<ToolOutput, ToolError> {
        self.exec_with_cancel(
            session_id,
            call_id,
            tool,
            args,
            limits,
            progress,
            &CancellationToken::new(),
        )
        .await
    }

    /// Runs one call. Waits (bounded, and observing `cancel`) for a free slot;
    /// if `cancel` fired by the time the slot is obtained, nothing is sent.
    /// When `cancel` fires while the call runs, the daemon is told to cancel
    /// and the call waits (bounded by `cancel_wait`) for its final result,
    /// which carries the interrupted output. Dropping the future cancels the
    /// call on the daemon (best effort). Chunks of partial output go to
    /// `progress` when it has room.
    #[allow(clippy::too_many_arguments)]
    pub async fn exec_with_cancel(
        &self,
        session_id: &str,
        call_id: &str,
        tool: &str,
        args: Value,
        limits: Limits,
        progress: mpsc::Sender<String>,
        cancel: &CancellationToken,
    ) -> Result<ToolOutput, ToolError> {
        self.exec_inner(
            session_id, call_id, tool, args, limits, progress, cancel, None,
        )
        .await
    }

    /// [`ToolClient::exec_with_cancel`] for a call that may ask the server to
    /// run tools (`callback` frames, e.g. `execute_code`).
    ///
    /// Callbacks of one call are served **one at a time, in arrival order**:
    /// `on_callback` is polled for one request until it answers, then the
    /// `CallbackResult` frame is sent and the next one starts (up to 16 wait in
    /// a queue, the rest is refused with `callback_overflow`). A callback runs
    /// inside the call's own slot, so the in-flight cap is unchanged. The
    /// handler future is dropped, no longer polled, as soon as the call is
    /// cancelled, times out or ends. A repeated `cb_id` is refused without
    /// calling the handler.
    #[allow(clippy::too_many_arguments)]
    pub async fn exec_with_callbacks<F>(
        &self,
        session_id: &str,
        call_id: &str,
        tool: &str,
        args: Value,
        limits: Limits,
        progress: mpsc::Sender<String>,
        cancel: &CancellationToken,
        mut on_callback: F,
    ) -> Result<ToolOutput, ToolError>
    where
        F: FnMut(CallbackReq) -> BoxFuture<'static, CallbackAnswer> + Send,
    {
        self.exec_inner(
            session_id,
            call_id,
            tool,
            args,
            limits,
            progress,
            cancel,
            Some(&mut on_callback),
        )
        .await
    }

    /// Resolves the workspace of the session, picks the daemon that serves it (this one, or the
    /// profile's own), and runs the call there.
    #[allow(clippy::too_many_arguments)]
    async fn exec_inner(
        &self,
        session_id: &str,
        call_id: &str,
        tool: &str,
        args: Value,
        limits: Limits,
        progress: mpsc::Sender<String>,
        cancel: &CancellationToken,
        handler: Option<&mut (dyn FnMut(CallbackReq) -> BoxFuture<'static, CallbackAnswer> + Send)>,
    ) -> Result<ToolOutput, ToolError> {
        let route = self.route_of(session_id).await?;
        self.remember_key(session_id, &route.key);
        if route.readonly && !READONLY_TOOLS.contains(&tool) {
            return Err(ToolError::Failed(
                "this shared workspace is read-only for this profile: only reading tools are allowed"
                    .to_string(),
            ));
        }
        let child = match self.agent_client(&route.daemon, cancel).await? {
            Some(c) => Some(c),
            None => {
                self.ensure_daemon(&route.daemon).await?;
                self.client_for(&route.daemon)?
            }
        };
        let target: &ToolClient = child.as_deref().unwrap_or(self);
        let workspace = route.key;
        target
            .exec_on(
                session_id, &workspace, call_id, tool, args, limits, progress, cancel, handler,
            )
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn exec_on(
        &self,
        session_id: &str,
        workspace: &str,
        call_id: &str,
        tool: &str,
        args: Value,
        limits: Limits,
        progress: mpsc::Sender<String>,
        cancel: &CancellationToken,
        mut handler: Option<
            &mut (dyn FnMut(CallbackReq) -> BoxFuture<'static, CallbackAnswer> + Send),
        >,
    ) -> Result<ToolOutput, ToolError> {
        self.wait_first_connection().await;
        self.check_ready()?;
        let _slot = tokio::select! {
            p = self.slots.acquire() => p.map_err(|_| ToolError::Unavailable)?,
            () = cancel.cancelled() => return Err(ToolError::Cancelled),
            () = tokio::time::sleep(self.caps.slot_wait) => return Err(ToolError::Busy),
        };
        if cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let wire_id = format!("{session_id}/{call_id}#{n}");
        // Encoded after the permit so only calls in flight hold a big frame.
        let frame = encode(&Request::Exec {
            call_id: wire_id.clone(),
            session_id: workspace.to_string(),
            tool: tool.to_string(),
            args,
            limits,
            env_secrets: self.env_secrets.clone(),
        })
        .map_err(|e| match e {
            FrameError::TooLarge => ToolError::RequestTooLarge,
            other => ToolError::Failed(other.to_string()),
        })?;
        let (done, mut waiting) = oneshot::channel();
        let (cb_tx, mut cb_rx) = mpsc::channel(CB_EVENTS);
        {
            let mut st = self.inner.lock();
            if !st.ready {
                return Err(not_ready_error(&st));
            }
            st.pending.insert(
                wire_id.clone(),
                Entry {
                    callbacks: handler.is_some().then_some(cb_tx),
                    progress,
                    done,
                    max_output: limits.max_output,
                },
            );
        }
        let _guard = CallGuard {
            inner: self.inner.clone(),
            wire_id: wire_id.clone(),
        };
        self.inner.send_frame(frame, false)?;
        // Compute budget, paused while a callback is queued or being served
        // (the daemon is waiting for us then), and a wall ceiling.
        let budget = Duration::from_secs(limits.timeout_s) + self.caps.answer_grace;
        let clock = ComputeClock::new(budget);
        let wall_end = tokio::time::Instant::now()
            + budget.max(self.caps.max_call_wall + self.caps.answer_grace);
        let overall = || {
            let at = clock.deadline().map_or(wall_end, |d| d.min(wall_end));
            tokio::time::sleep_until(at)
        };
        let mut seen: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<CallbackReq> = VecDeque::new();
        'serving: loop {
            // Take the next queued callback, or wait for events.
            let req = match queue.pop_front() {
                Some(r) => {
                    clock.pause();
                    r
                }
                None => tokio::select! {
                    r = &mut waiting => return r.unwrap_or(Err(ToolError::Disconnected)),
                    () = { clock.resume(); overall() } => return Err(ToolError::Timeout),
                    () = cancel.cancelled() => break 'serving,
                    Some(ev) = cb_rx.recv() => {
                        self.on_cb_event(&wire_id, ev, &mut queue);
                        continue 'serving;
                    }
                },
            };
            let cb_id = req.cb_id.clone();
            let answer = match handler.as_deref_mut() {
                Some(_) if seen.contains(&cb_id) => CallbackAnswer {
                    ok: false,
                    content: "duplicate_callback".into(),
                },
                Some(_) if seen.len() >= self.caps.max_callbacks_per_call => CallbackAnswer {
                    ok: false,
                    content: "callback_overflow".into(),
                },
                Some(h) => {
                    seen.insert(cb_id.clone());
                    let mut fut = h(req);
                    // Dropping `fut` (cancel, daemon abandoned this callback)
                    // stops the handler at once.
                    loop {
                        tokio::select! {
                            a = &mut fut => break a,
                            r = &mut waiting => return r.unwrap_or(Err(ToolError::Disconnected)),
                            () = overall() => return Err(ToolError::Timeout),
                            () = cancel.cancelled() => break 'serving,
                            Some(ev) = cb_rx.recv() => {
                                if matches!(&ev, CbEvent::Cancel(id) if *id == cb_id) {
                                    continue 'serving; // daemon no longer waits: no answer
                                }
                                self.on_cb_event(&wire_id, ev, &mut queue);
                            }
                        }
                    }
                }
                None => CallbackAnswer {
                    ok: false,
                    content: "callbacks_unsupported".into(),
                },
            };
            self.inner
                .send_callback_result(&wire_id, &cb_id, answer.ok, answer.content);
        }
        // Cancelled while running: ask the daemon to stop, then take its final
        // result (the interrupted output) for a bounded time.
        self.inner.send_cancel(&wire_id);
        match tokio::time::timeout(self.caps.cancel_wait, &mut waiting).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(ToolError::Disconnected),
            Err(_) => Err(ToolError::CancelUnconfirmed),
        }
    }

    /// Applies a reader event to the queue of callbacks waiting for the
    /// handler: a request is queued (refused when the queue is full), a cancel
    /// removes a still-queued request.
    fn on_cb_event(&self, wire_id: &str, ev: CbEvent, queue: &mut VecDeque<CallbackReq>) {
        match ev {
            CbEvent::Req(r) if queue.len() >= MAX_QUEUED_CALLBACKS => {
                self.inner.send_callback_result(
                    wire_id,
                    &r.cb_id,
                    false,
                    "callback_overflow".into(),
                );
            }
            CbEvent::Req(r) => queue.push_back(r),
            CbEvent::Cancel(id) => queue.retain(|r| r.cb_id != id),
        }
    }

    /// A client created moments ago has not connected yet (a profile's client is created by its
    /// first call): waits for its first connection attempt and, when the socket accepts, for the
    /// readiness answer, within `ready_timeout` of the client's creation. No wait once ready, when
    /// that first attempt was refused (a daemon that is down fails fast), nor later on.
    async fn wait_first_connection(&self) {
        let Some(left) = self.caps.ready_timeout.checked_sub(self.born.elapsed()) else {
            return;
        };
        let mut rx = self.subscribe_ready();
        let _ = tokio::time::timeout(left, async {
            loop {
                {
                    let st = self.inner.lock();
                    if st.ready || (st.attempted && !st.connected) {
                        return;
                    }
                }
                // Also wake up to re-check the attempt (a refused socket never flips the watch).
                let _ = tokio::time::timeout(Duration::from_millis(10), rx.changed()).await;
            }
        })
        .await;
    }

    /// Fails at once unless the daemon is ready: `Unavailable` when there is
    /// no connection, `NotReady` when connected but no `Pong` yet.
    fn check_ready(&self) -> Result<(), ToolError> {
        let st = self.inner.lock();
        if st.ready {
            Ok(())
        } else {
            Err(not_ready_error(&st))
        }
    }

    /// One tool daemon per profile (`docs/fr/contributing/notes/workspaces.md`): `default` is served by the
    /// connection to `default_socket`, any other profile by the socket `template` names (`{profile}`),
    /// connected on first use. A profile whose socket does not exist has no daemon: its calls are
    /// refused with a message that names the provisioning command.
    pub fn connect_per_profile(
        default_socket: impl AsRef<Path>,
        template: &str,
        caps: ClientCaps,
        env_secrets: std::collections::BTreeMap<String, String>,
    ) -> ToolClient {
        ToolClient::connect_per_profile_with(default_socket, template, None, caps, env_secrets)
    }

    /// [`ToolClient::connect_per_profile`] with the socket of the provisioning service: a profile that has
    /// no daemon yet is provisioned automatically on its first call.
    pub fn connect_per_profile_with(
        default_socket: impl AsRef<Path>,
        template: &str,
        provisioner: Option<PathBuf>,
        caps: ClientCaps,
        env_secrets: std::collections::BTreeMap<String, String>,
    ) -> ToolClient {
        let mut c =
            ToolClient::connect_with_secrets(default_socket, caps.clone(), env_secrets.clone());
        c.per_profile = Some(PerProfile {
            provisioner,
            provisioning: tokio::sync::Mutex::new(HashMap::new()),
            template: template.to_string(),
            caps,
            env_secrets,
            clients: Mutex::new(HashMap::new()),
        });
        c
    }

    /// Gives each sub-agent a pod of its own, made by `service` ([`crate::agent_pods`]).
    #[must_use]
    pub fn with_agent_pods(mut self, service: impl Into<PathBuf>) -> ToolClient {
        self.agent_service = Some(service.into());
        self
    }

    /// The tools of a new sub-agent, for [`as_agent`]; `None` when sub-agents share the daemon of their parent.
    pub fn new_agent(&self) -> Option<Arc<Agent>> {
        self.agent_service.as_ref().map(|service| {
            Arc::new(Agent {
                service: service.clone(),
                caps: self.caps.clone(),
                env_secrets: self.env_secrets.clone(),
                pods: tokio::sync::Mutex::default(),
            })
        })
    }

    /// The client of the pod of the sub-agent running on this task, if there is one.
    async fn agent_client(
        &self,
        daemon: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<Arc<ToolClient>>, ToolError> {
        let Some(agent) = AGENT.try_with(Clone::clone).ok() else {
            return Ok(None);
        };
        // Without a daemon per profile, they all share the files of `default`'s.
        let profile = if self.per_profile.is_some() {
            daemon
        } else {
            "default"
        };
        tokio::select! {
            got = agent.client(profile) => got.map(Some),
            () = cancel.cancelled() => Err(ToolError::Cancelled),
        }
    }

    /// Sends the profiles of `profiles` to the ROOT daemon on `socket` (`tools.root_profiles`). Everything
    /// else keeps its usual daemon. Development only: see `docs/fr/contributing/security/root-tools.md`.
    #[must_use]
    pub fn with_root_route(
        mut self,
        socket: impl AsRef<Path>,
        profiles: Vec<String>,
        caps: ClientCaps,
        env_secrets: std::collections::BTreeMap<String, String>,
    ) -> ToolClient {
        if !profiles.is_empty() {
            let client = Arc::new(ToolClient::connect_with_secrets(socket, caps, env_secrets));
            self.root = Some(RootRoute { profiles, client });
        }
        self
    }

    /// The client that serves the daemon of `profile`: this one, or the profile's own.
    fn client_for(&self, profile: &str) -> Result<Option<Arc<ToolClient>>, ToolError> {
        if let Some(r) = &self.root {
            if r.profiles.iter().any(|p| p == profile) {
                return Ok(Some(r.client.clone()));
            }
        }
        let Some(pp) = &self.per_profile else {
            return Ok(None);
        };
        if profile == "default" {
            return Ok(None);
        }
        let path = pp.template.replace("{profile}", profile);
        let mut g = pp
            .clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(c) = g.get(profile) {
            return Ok(Some(c.clone()));
        }
        if !Path::new(&path).exists() {
            return Err(ToolError::Failed(format!(
                "profile {profile} has no tool daemon (not provisioned): run `neo-provision-profile {profile}` as root, or on Kubernetes add it to `tools.profiles` of the chart"
            )));
        }
        let c = Arc::new(ToolClient::connect_with_secrets(
            &path,
            pp.caps.clone(),
            pp.env_secrets.clone(),
        ));
        g.insert(profile.to_string(), c.clone());
        Ok(Some(c))
    }

    /// Provisions the daemon of `profile` through the provisioning service when its socket is missing. No-op
    /// without a service, for `default`, or when the daemon exists. A refusal is remembered for a minute.
    pub async fn ensure_daemon(&self, profile: &str) -> Result<(), ToolError> {
        // The root daemon is never provisioned: it is installed by hand (neo-tools-root.socket).
        if self
            .root
            .as_ref()
            .is_some_and(|r| r.profiles.iter().any(|p| p == profile))
        {
            return Ok(());
        }
        let Some(pp) = &self.per_profile else {
            return Ok(());
        };
        let Some(service) = &pp.provisioner else {
            return Ok(());
        };
        let socket = pp.template.replace("{profile}", profile);
        if profile == "default" || Path::new(&socket).exists() {
            return Ok(());
        }
        let mut memo = pp.provisioning.lock().await;
        // Someone else may have done it while we waited for the lock.
        if Path::new(&socket).exists() {
            return Ok(());
        }
        if let Some((at, why)) = memo.get(profile) {
            if at.elapsed() < Duration::from_secs(60) {
                return Err(ToolError::Failed(why.clone()));
            }
        }
        let outcome =
            crate::provision::request(service, crate::provision::Op::Provision, profile).await;
        let outcome = match outcome {
            Ok(()) => {
                // systemd creates the socket when it enables it: give it a moment.
                let mut seen = false;
                for _ in 0..60 {
                    if Path::new(&socket).exists() {
                        seen = true;
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if seen {
                    Ok(())
                } else {
                    Err(
                        "the tool daemon of this profile did not appear after provisioning"
                            .to_string(),
                    )
                }
            }
            Err(e) => Err(e),
        };
        match outcome {
            Ok(()) => {
                memo.remove(profile);
                Ok(())
            }
            Err(why) => {
                let why = format!(
                    "profile {profile} has no tool daemon and could not be provisioned: {why}"
                );
                memo.insert(profile.to_string(), (Instant::now(), why.clone()));
                Err(ToolError::Failed(why))
            }
        }
    }

    /// The profile was deleted: its daemon is stopped and disabled through the provisioning service (its
    /// Linux user and files are NOT removed: that is an administrator's act). Best effort.
    pub async fn retire_profile(&self, profile: &str) -> Result<(), String> {
        let Some(pp) = &self.per_profile else {
            return Ok(());
        };
        pp.clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(profile);
        pp.provisioning.lock().await.remove(profile);
        match &pp.provisioner {
            Some(service) => {
                crate::provision::request(service, crate::provision::Op::Disable, profile).await
            }
            None => Ok(()),
        }
    }

    /// Installs the session -> workspace mapping (once; a second call is ignored).
    pub fn set_workspace_resolver(&self, resolver: Arc<dyn WorkspaceResolver>) {
        let _ = self.resolver.set(resolver);
    }

    /// Where the calls of `session_id` go (its workspace key and the profile whose daemon holds it).
    pub async fn route_of(&self, session_id: &str) -> Result<WorkspaceRoute, ToolError> {
        match self.resolver.get() {
            None => Ok(WorkspaceRoute {
                key: session_id.to_string(),
                daemon: "default".to_string(),
                readonly: false,
            }),
            Some(r) => r
                .route(session_id)
                .await
                .ok_or_else(|| ToolError::Failed("unknown session".to_string())),
        }
    }

    fn remember_key(&self, session_id: &str, key: &str) {
        let mut keys = self.last_keys.lock().unwrap_or_else(|e| e.into_inner());
        if keys.get(session_id).is_some_and(|k| k == key) {
            return;
        }
        if keys.len() >= LAST_KEYS_MAX {
            keys.clear();
        }
        keys.insert(session_id.to_owned(), key.to_owned());
    }

    /// The workspace key of the last call of the session, `None` before the first one. It may have changed since:
    /// what is decided from it is checked against [`ToolClient::route_of`] when the call runs.
    pub(crate) fn last_key(&self, session_id: &str) -> Option<String> {
        let keys = self.last_keys.lock().unwrap_or_else(|e| e.into_inner());
        keys.get(session_id).cloned()
    }

    /// Tells the daemon to delete a workspace (by key: `p_<profile>`, or a session id without resolver).
    pub async fn workspace_drop(&self, session_id: &str) -> Result<(), ToolError> {
        // The key `p_<profile>` names the daemon; a shared workspace is dropped with
        // `workspace_drop_on(owner, key)`.
        let profile = session_id
            .strip_prefix(PROFILE_WORKSPACE_PREFIX)
            .unwrap_or("default");
        self.workspace_drop_on(profile, session_id).await
    }

    /// Tells the daemon of `profile` to delete the workspace `key`.
    pub async fn workspace_drop_on(&self, profile: &str, key: &str) -> Result<(), ToolError> {
        let session_id = key;
        let child = self.client_for(profile)?;
        let target: &ToolClient = child.as_deref().unwrap_or(self);
        let frame = encode(&Request::WorkspaceDrop {
            session_id: session_id.to_string(),
        })
        .map_err(|_| ToolError::RequestTooLarge)?;
        target.check_ready()?;
        target.inner.send_frame(frame, true)
    }
}

fn not_ready_error(st: &State) -> ToolError {
    if st.connected {
        ToolError::NotReady
    } else {
        ToolError::Unavailable
    }
}

impl Drop for ToolClient {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Connection manager: connect, serve, fail the calls, back off, repeat. The
/// backoff only resets after a connection that stayed up for a while, so a
/// daemon that accepts and closes at once is not hammered.
async fn run(inner: Arc<Inner>, path: PathBuf, mut rx: mpsc::Receiver<Vec<u8>>, caps: ClientCaps) {
    let mut delay = caps.backoff_min;
    loop {
        let conn = UnixStream::connect(&path).await;
        if let Ok(stream) = conn {
            // Frames queued for a dead connection must not reach the new one.
            while let Ok(f) = rx.try_recv() {
                inner.queued_bytes.fetch_sub(f.len(), Ordering::AcqRel);
            }
            inner.set_attempted(true);
            let up = serve(&inner, stream, &mut rx, &caps).await;
            inner.disconnect();
            // Only a connection that was ready and stayed up counts as stable.
            if up.is_some_and(|t| t.elapsed() >= STABLE_AFTER) {
                delay = caps.backoff_min;
            }
        } else {
            inner.set_attempted(false);
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(caps.backoff_max);
    }
}

async fn serve(
    inner: &Inner,
    stream: UnixStream,
    rx: &mut mpsc::Receiver<Vec<u8>>,
    caps: &ClientCaps,
) -> Option<Instant> {
    let (r, mut w) = stream.into_split();
    let mut rd = BufReader::with_capacity(8192, r);
    let reader = async {
        let mut buf = Vec::new();
        // Any read error, an oversized frame included, ends the connection.
        while let Ok(true) = read_frame(&mut rd, &mut buf, caps.max_frame).await {
            inner.dispatch(&buf);
        }
    };
    // The readiness ping goes first, written here so nothing queued can pass
    // it; the reader flips `ready` when the `Pong` comes back.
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
            *ready_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            std::future::pending::<()>().await;
        }
    };
    let writer = async {
        while let Some(frame) = rx.recv().await {
            inner.queued_bytes.fetch_sub(frame.len(), Ordering::AcqRel);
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
    let at = ready_at.lock().unwrap_or_else(|e| e.into_inner()).take();
    at
}

#[cfg(all(test, unix))]
mod first_connection {
    use super::*;

    /// A first call gives up on "attempted, not connected": with a daemon that accepts, that state never shows, even
    /// for an instant.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_daemon_that_accepts_is_never_seen_as_refusing() {
        let d = tempfile::tempdir().unwrap();
        let socket = d.path().join("daemon.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let mut accepted = Vec::new();
        for _ in 0..300 {
            let client = ToolClient::connect(&socket, ClientCaps::default());
            let inner = client.inner.clone();
            let seen = tokio::task::spawn_blocking(move || loop {
                let st = inner.lock();
                if st.attempted {
                    return st.connected;
                }
            });
            // Kept open: nothing here makes the client lose its connection.
            accepted.push(listener.accept().await.unwrap());
            assert!(seen.await.unwrap(), "seen as refused while accepted");
        }
    }
}
