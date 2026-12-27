//! JSON-RPC method registry, per-connection context and dispatch.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use futures::FutureExt;
use neo_protocol::{codes, response_err, response_ok, RpcError, RpcRequest};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::limits::MAX_OUTBOUND_QUEUE_BYTES;
use crate::auth::Identity;

/// A method handler: gets the connection context and the request `params`
/// (any JSON value, validate it and answer `-32602` when unusable).
pub type Handler =
    Arc<dyn Fn(Ctx, Value) -> BoxFuture<'static, Result<Value, RpcError>> + Send + Sync>;

/// Why an outbound frame could not be queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmitError {
    /// The outbound queue is full: the peer is not reading. The connection
    /// has been scheduled for closing (code 1013).
    Overloaded,
    /// The connection is already closed.
    Closed,
}

/// Mutable state shared by everything running for one connection.
#[derive(Debug, Default)]
pub struct ConnState {
    server_requests: AtomicBool,
    /// Close code to send (0 = none requested yet); first request wins.
    close_code: AtomicU16,
    /// Bytes of the frames WAITING in the outbound queue: shared by every
    /// `Ctx`/`Emitter` clone of the connection, released by the writer as
    /// soon as it dequeues a frame (before writing it). See [`ConnState::reserve_bytes`].
    pending_bytes: AtomicUsize,
    /// `replay_epoch` of this server run (the one `gateway.ready` announced), for
    /// `session.events.since`. Empty when the connection was built without one (tests).
    replay_epoch: std::sync::OnceLock<Arc<str>>,
    /// The profile the connection's ticket named: requests that name none are for it.
    default_profile: std::sync::OnceLock<String>,
    /// The role of the login (`auth.readers`, `auth.operators`); administrator when never set.
    /// Refreshed at every message ([`Guard::admit`]): a role is not a property of the socket.
    role: Mutex<Option<neo_store::config::Role>>,
}

impl ConnState {
    pub fn set_role(&self, role: neo_store::config::Role) {
        *self.role.lock().unwrap_or_else(|p| p.into_inner()) = Some(role);
    }

    pub fn role(&self) -> neo_store::config::Role {
        self.role
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .unwrap_or(neo_store::config::Role::Admin)
    }

    pub fn set_default_profile(&self, profile: String) {
        let _ = self.default_profile.set(profile);
    }

    pub fn default_profile(&self) -> Option<&str> {
        self.default_profile.get().map(String::as_str)
    }

    pub fn set_replay_epoch(&self, epoch: Arc<str>) {
        let _ = self.replay_epoch.set(epoch);
    }

    pub fn replay_epoch(&self) -> Arc<str> {
        self.replay_epoch
            .get()
            .cloned()
            .unwrap_or_else(|| Arc::from(""))
    }

    /// Whether the client announced `server_requests` in `client.capabilities`.
    pub fn server_requests(&self) -> bool {
        self.server_requests.load(Ordering::SeqCst)
    }

    pub fn set_server_requests(&self, v: bool) {
        self.server_requests.store(v, Ordering::SeqCst);
    }

    /// Bytes currently waiting in the queue for the writer (test/diagnostic accessor).
    pub fn pending_bytes(&self) -> usize {
        self.pending_bytes.load(Ordering::SeqCst)
    }

    /// Accounts `len` more queued bytes unless that would exceed
    /// [`MAX_OUTBOUND_QUEUE_BYTES`]. A frame is ALWAYS admitted when nothing
    /// is waiting, even if it alone exceeds the budget (a huge
    /// `session.resume` response must be deliverable); the worst case per
    /// connection is therefore the budget waiting, plus the frame being
    /// written, plus at most one more oversize frame admitted behind it.
    fn reserve_bytes(&self, len: usize) -> bool {
        self.pending_bytes
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                if cur == 0 || cur.saturating_add(len) <= MAX_OUTBOUND_QUEUE_BYTES {
                    Some(cur.saturating_add(len))
                } else {
                    None
                }
            })
            .is_ok()
    }

    /// Gives back `len` bytes (writer on dequeue, or a failed enqueue);
    /// saturating, so the counter can never wrap.
    pub(crate) fn release_bytes(&self, len: usize) {
        let _ = self
            .pending_bytes
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                Some(cur.saturating_sub(len))
            });
    }

    /// Records the close code to use (the first one recorded wins).
    pub(crate) fn set_close_code(&self, code: u16) {
        let _ = self
            .close_code
            .compare_exchange(0, code, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// The recorded close code, if any.
    pub fn close_code(&self) -> Option<u16> {
        match self.close_code.load(Ordering::SeqCst) {
            0 => None,
            c => Some(c),
        }
    }
}

/// A task handed to a task owner: the connection loop ([`Ctx::spawn`]) or the
/// server's turn supervisor (`TurnSupervisor::spawn`).
pub type ConnTask = BoxFuture<'static, ()>;

/// Why [`Ctx::spawn`] or `TurnSupervisor::spawn` refused a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnError {
    /// The owner already has [`crate::ws::limits::SPAWN_QUEUE`] tasks
    /// waiting to be started.
    Full,
    /// The owner (connection or supervisor loop) is gone.
    Closed,
}

/// Source of the connection ids handed out by [`Ctx::new`].
static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);

/// Queues one frame on a connection's outbound queue without waiting, bounded
/// by frame count AND bytes; the shared policy of [`Ctx::emit`] and
/// [`Emitter::emit`].
fn try_emit(
    events: &mpsc::Sender<String>,
    state: &ConnState,
    cancel: &CancellationToken,
    frame: String,
) -> Result<(), EmitError> {
    let len = frame.len();
    if !state.reserve_bytes(len) {
        state.set_close_code(1013);
        cancel.cancel();
        return Err(EmitError::Overloaded);
    }
    match events.try_send(frame) {
        Ok(()) => Ok(()),
        Err(mpsc::error::TrySendError::Full(_)) => {
            state.release_bytes(len);
            state.set_close_code(1013);
            cancel.cancel();
            Err(EmitError::Overloaded)
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            state.release_bytes(len);
            Err(EmitError::Closed)
        }
    }
}

/// A handle that can queue frames on ONE connection's outbound queue after
/// the request that produced it is over: what a session keeps to stream its
/// events to the connections attached to it (see `methods::sinks`). It has
/// the same non-blocking policy as [`Ctx::emit`] (a full queue closes the
/// connection with 1013) and does not own anything of the connection but its
/// queue, so keeping one never keeps a connection's tasks alive.
#[derive(Clone)]
pub struct Emitter {
    conn_id: u64,
    events: mpsc::Sender<String>,
    state: Arc<ConnState>,
    cancel: CancellationToken,
}

impl Emitter {
    /// Queues one outbound frame WITHOUT waiting, see [`Ctx::emit`].
    pub fn emit(&self, frame: String) -> Result<(), EmitError> {
        try_emit(&self.events, &self.state, &self.cancel, frame)
    }

    /// Closes the connection with 1013 (same policy as a full queue): used
    /// when a session drops it from its sinks, so the client reconnects and
    /// resumes instead of staying connected without ever seeing a terminal.
    pub fn close_overloaded(&self) {
        self.state.set_close_code(1013);
        self.cancel.cancel();
    }

    /// Identifies the connection (unique per process run).
    pub fn conn_id(&self) -> u64 {
        self.conn_id
    }

    /// Whether the client announced `server_requests` (it can answer
    /// approval and clarify cards).
    pub fn server_requests(&self) -> bool {
        self.state.server_requests()
    }

    /// Whether the connection is closed or closing: nothing more can be sent.
    pub fn is_closed(&self) -> bool {
        self.cancel.is_cancelled() || self.events.is_closed()
    }
}

/// Per-connection context handed to every handler (cheap to clone).
///
/// The outbound sender is private: only [`Ctx::emit`] may queue a frame.
///
/// ```compile_fail,E0616
/// fn bypass(ctx: &neo_server::ws::Ctx) {
///     let _ = &ctx.events;
/// }
/// ```
#[derive(Clone)]
pub struct Ctx {
    /// The login that owned the ticket.
    pub identity: Identity,
    /// Bounded outbound queue (capacity [`crate::ws::limits::OUTBOUND_QUEUE`]).
    /// Private on purpose: only [`Ctx::emit`] may queue a frame, so that the
    /// "full queue closes the connection with 1013" policy cannot be bypassed
    /// (a `.send().await` would wait on a peer that does not read).
    events: mpsc::Sender<String>,
    /// Hands tasks to the connection loop (bounded).
    spawner: mpsc::Sender<ConnTask>,
    /// Cancelled when the connection closes; long-running handlers select on it.
    pub cancel: CancellationToken,
    /// Per-connection state (`server_requests` flag).
    pub state: Arc<ConnState>,
    /// Identifies the connection, see [`Emitter::conn_id`].
    conn_id: u64,
    /// Receiver of the "response has been queued" signal of the current
    /// request (see [`Ctx::response_sent`]).
    gate: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
}

impl Ctx {
    /// The server run's `replay_epoch` (see [`ConnState::replay_epoch`]).
    pub fn replay_epoch(&self) -> Arc<str> {
        self.state.replay_epoch()
    }

    pub fn new(
        identity: Identity,
        events: mpsc::Sender<String>,
        spawner: mpsc::Sender<ConnTask>,
        cancel: CancellationToken,
        state: Arc<ConnState>,
    ) -> Ctx {
        Ctx {
            identity,
            events,
            spawner,
            cancel,
            state,
            conn_id: NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed),
            gate: Arc::default(),
        }
    }

    /// A copy of this context for ONE request, with its own response gate;
    /// the returned sender must be fired once the response frame is queued.
    pub(crate) fn for_request(&self) -> (Ctx, oneshot::Sender<()>) {
        let (tx, rx) = oneshot::channel();
        let mut ctx = self.clone();
        ctx.gate = Arc::new(Mutex::new(Some(rx)));
        (ctx, tx)
    }

    /// A future that completes once the response of the request being handled
    /// has been queued on the outbound queue (or the request was dropped).
    /// A task spawned by a handler awaits it before its first event, so a
    /// response always precedes the events it announces. Usable once; later
    /// calls (and contexts without a request) complete at once.
    pub fn response_sent(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let rx = self.gate.lock().unwrap_or_else(|p| p.into_inner()).take();
        async move {
            if let Some(rx) = rx {
                let _ = rx.await;
            }
        }
    }

    /// Queues one outbound text frame WITHOUT waiting (`try_send`). When the
    /// queue is full the peer is not draining: the connection is closed with
    /// 1013 (its tasks are cancelled) and `Err(Overloaded)` is returned, so
    /// memory never grows with a stalled reader and no other connection is
    /// affected.
    pub fn emit(&self, frame: String) -> Result<(), EmitError> {
        try_emit(&self.events, &self.state, &self.cancel, frame)
    }

    /// A handle on this connection's outbound queue that outlives the
    /// request (see [`Emitter`]).
    pub fn emitter(&self) -> Emitter {
        Emitter {
            conn_id: self.conn_id,
            events: self.events.clone(),
            state: self.state.clone(),
            cancel: self.cancel.clone(),
        }
    }

    /// Runs `task` in the connection's `JoinSet` (never a detached task): it
    /// is aborted when the connection ends, so it is for work that belongs to
    /// the connection. Turns do NOT go through here: they belong to the
    /// session and are handed to the `TurnSupervisor`. Does not wait: a full
    /// spawn queue is an error the caller reports.
    pub fn spawn(&self, task: ConnTask) -> Result<(), SpawnError> {
        match self.spawner.try_send(task) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => Err(SpawnError::Full),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(SpawnError::Closed),
        }
    }
}

/// A check run before every method (session isolation of the `enterprise` mode) and a note after it
/// (audit log).
#[async_trait::async_trait]
pub trait Guard: Send + Sync {
    /// May this login still talk to the server? Asked before anything else, for every message: the ticket only
    /// proved it when the socket opened. Refreshes the role the message is judged with.
    async fn admit(&self, ctx: &Ctx, method: &str) -> Result<(), RpcError>;
    /// `false`: the method is refused (`your role does not allow this`).
    async fn allow(&self, ctx: &Ctx, method: &str, params: &Value) -> bool;
    /// Called once the method ran (or was refused).
    fn after(&self, ctx: &Ctx, method: &str, params: &Value, outcome: &'static str);
}

/// Method registry.
#[derive(Default)]
pub struct Dispatcher {
    handlers: HashMap<String, Handler>,
    guard: Option<Arc<dyn Guard>>,
}

impl Dispatcher {
    pub fn new() -> Dispatcher {
        Dispatcher::default()
    }

    /// Registers (or replaces) the handler of `method`.
    pub fn register(&mut self, method: &str, h: Handler) {
        self.handlers.insert(method.to_owned(), h);
    }

    /// The names of the methods, sorted.
    pub fn methods(&self) -> Vec<String> {
        let mut names: Vec<String> = self.handlers.keys().cloned().collect();
        names.sort();
        names
    }

    /// Sets the check run around every method (see [`Guard`]).
    pub fn set_guard(&mut self, g: Arc<dyn Guard>) {
        self.guard = Some(g);
    }

    /// Runs one request. Returns the response frame, or `None` for a
    /// notification (no `id`): a notification is executed when its method
    /// exists but is never answered, not even with an error. An unknown
    /// method gives `-32601`; a panicking handler gives `-32603`.
    pub async fn dispatch(&self, ctx: Ctx, req: RpcRequest) -> Option<String> {
        let RpcRequest {
            id,
            method,
            mut params,
        } = req;
        bind_profile(&ctx, &method, &mut params);
        let guard = self.guard.clone();
        if let Some(g) = &guard {
            if let Err(e) = g.admit(&ctx, &method).await {
                log_failure(&method, e.code);
                return id.map(|id| response_err(Some(id), e));
            }
        }
        let role = ctx.state.role();
        let allowed = match (&guard, self.handlers.contains_key(&method)) {
            (Some(g), true) if crate::roles::ws_allowed(role, &method) => {
                g.allow(&ctx, &method, &params).await
            }
            (_, true) => crate::roles::ws_allowed(role, &method),
            _ => true,
        };
        let noted = guard.as_ref().map(|_| (ctx.clone(), params.clone()));
        let outcome = match self.handlers.get(&method) {
            Some(_) if !allowed => Err(RpcError::new(
                codes::INVALID_REQUEST,
                "your role does not allow this",
            )),
            None => Err(RpcError::new(codes::METHOD_NOT_FOUND, "method not found")),
            Some(h) => {
                let h = h.clone();
                match AssertUnwindSafe(async move { h(ctx, params).await })
                    .catch_unwind()
                    .await
                {
                    Ok(r) => r,
                    Err(_) => Err(RpcError::new(codes::INTERNAL, "internal error")),
                }
            }
        };
        if let (Some(g), Some((c, p))) = (&guard, &noted) {
            let tag = match &outcome {
                _ if !allowed => "denied",
                Ok(_) => "ok",
                Err(_) => "error",
            };
            g.after(c, &method, p, tag);
        }
        if let Err(e) = &outcome {
            log_failure(&method, e.code);
        }
        let id = id?;
        Some(match outcome {
            Ok(v) => response_ok(id, v),
            Err(e) => response_err(Some(id), e),
        })
    }
}

/// The methods that read a `profile` parameter and mean « the default profile » without it: on a
/// socket opened with a profile ticket, a request that names no profile is for that profile.
const PROFILE_SCOPED: &[&str] = &[
    "session.create",
    "session.list",
    "session.most_recent",
    "insights.get",
    "subagent.roster",
];

fn bind_profile(ctx: &Ctx, method: &str, params: &mut Value) {
    let Some(profile) = ctx.state.default_profile() else {
        return;
    };
    if !PROFILE_SCOPED.contains(&method) {
        return;
    }
    match params {
        Value::Null => *params = serde_json::json!({"profile": profile}),
        Value::Object(o) if !o.contains_key("profile") => {
            o.insert("profile".to_owned(), Value::String(profile.to_owned()));
        }
        _ => {}
    }
}

/// One journal line for a request that failed: the method and the code, never the message nor the
/// parameters (they may carry what the client sent). The method is logged only when it looks like a
/// method name, so that a client calling one this server does not have is visible too. Rate limited.
fn log_failure(method: &str, code: i64) {
    static LIMIT: std::sync::LazyLock<crate::log::RateLimitedWarn> =
        std::sync::LazyLock::new(|| {
            crate::log::RateLimitedWarn::new(std::time::Duration::from_millis(100))
        });
    let name = !method.is_empty()
        && method.len() <= 64
        && method.starts_with(|c: char| c.is_ascii_lowercase())
        && method
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.');
    let line = if code == codes::METHOD_NOT_FOUND && name {
        format!("rpc {method} -> method not found")
    } else if name {
        format!("rpc {method} -> error {code}")
    } else {
        format!("rpc -> error {code}")
    };
    LIMIT.warn(&crate::log::Logger::stderr(), &line);
}
