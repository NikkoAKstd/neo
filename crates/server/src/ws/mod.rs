//! WebSocket endpoint `GET /api/ws?ticket=…` and JSON-RPC dispatch. The ticket may also come as the
//! `neo-gateway-ticket.<ticket>` WebSocket subprotocol (hermex), see [`subprotocol_ticket`].
//!
//! Handshake (recorded in `tests/contract/recorded/ws_ready.jsonl`): the
//! ticket comes from `POST /api/auth/ws-ticket` and is single use. A missing,
//! unknown, expired or reused ticket is refused BEFORE the upgrade with
//! HTTP 401 and a fixed JSON body (R23a). The app reports the HTTP status of a
//! refused upgrade (`DashboardWebSocketSession.onRefused`) and never relies
//! on a WebSocket close code for it; the Python server closes pre-accept
//! sockets (HTTP 403 at the ASGI layer), so a refusal status is the
//! established behaviour. After the upgrade the first frame is `gateway.ready`.
//!
//! Keep-alive: the app sends a JSON-RPC `ping` request after 30 s (foreground)
//! or 45 s (background) without any frame and tolerates `-32601` for it
//! (`HermesClient.ping`); the Python gateway also answers `gateway.ping` with
//! `{"ok":true}`. Both are frames, so they reset the 90 s idle timer; WS-level
//! ping/pong does too (tungstenite answers pings itself).

pub(crate) mod connection;
pub mod dispatch;

use std::sync::Arc;
use std::time::Duration;

use crate::auth::{os_random, AuthError, RngFn};
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::http::{header::SEC_WEBSOCKET_PROTOCOL, HeaderMap};
use axum::response::{IntoResponse, Response};
use neo_protocol::{codes, RpcError};
use serde::Deserialize;
use serde_json::{json, Map, Value};

pub use dispatch::{ConnState, ConnTask, Ctx, Dispatcher, EmitError, Emitter, Handler, SpawnError};

use crate::app::{now_secs, AppState};
use crate::routes_auth::invalid_ticket;

/// Transport limits, in one place so they are easy to tune.
pub mod limits {
    use std::time::Duration;

    /// Maximum size of one incoming message (and frame): 36 MiB. Room for a `file.attach` whose
    /// file the app may pick up to 25 MB (about 33.4 MB once base64-encoded): a larger file then
    /// gets a clean RPC error (the daemon takes 10 MiB at most) instead of a dropped connection.
    /// The RPC layer still limits what a prompt may say (1 MiB of text). Above it the connection
    /// is closed with 1009.
    pub const MAX_TRANSPORT_MESSAGE_BYTES: usize = 36 * 1024 * 1024;
    /// No frame of any kind (data, ping, pong) for this long: close 1001.
    pub const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
    /// Capacity of the per-connection outbound queue; full means close 1013.
    pub const OUTBOUND_QUEUE: usize = 64;
    /// Bytes the outbound queue of one connection may hold WAITING (the frame
    /// being written is not counted): past it the
    /// connection is closed with 1013. An empty queue always admits a frame,
    /// even one larger than this (see `ConnState::reserve_bytes`).
    pub const MAX_OUTBOUND_QUEUE_BYTES: usize = 8 * 1024 * 1024;
    /// A single outbound write may stall this long before close 1013.
    pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
    /// Maximum requests running at once on one connection.
    pub const MAX_INFLIGHT: usize = 32;
    /// How long the writer may take to flush the Close frame.
    pub const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_secs(1);
    /// Tasks a handler may have queued for the connection loop at once.
    pub const SPAWN_QUEUE: usize = 8;
    /// How long closing waits for the connection's tasks before aborting them.
    pub const CLOSE_GRACE: Duration = Duration::from_secs(2);
}

/// Reason text of the 1013 (try again later) close frame sent to a slow or
/// evicted connection.
pub const CLOSE_REASON_OVERLOADED: &str = "overloaded";

/// Reason text of the 1008 (policy) close frame: what the login may do changed since the socket opened.
pub const CLOSE_REASON_ACCESS: &str = "access changed";

/// Runtime WebSocket settings (defaults come from [`limits`]).
#[derive(Debug, Clone)]
pub struct WsConfig {
    pub idle_timeout: Duration,
    pub write_timeout: Duration,
    pub max_message_bytes: usize,
    pub outbound_queue: usize,
    pub max_inflight: usize,
    /// Identifies this server run in `gateway.ready` (32 hex digits).
    pub replay_epoch: Arc<str>,
    /// The recorded default skin, parsed once when the settings are built
    /// (`null` if the embedded file were ever malformed).
    skin: Arc<Value>,
}

impl Default for WsConfig {
    /// Never panics: should the OS random source fail, the epoch falls back
    /// to a time/pid derived value (it only identifies a run, it is not a
    /// secret). The server binary calls [`WsConfig::try_new`] at startup and
    /// refuses to run when the random source is unavailable.
    fn default() -> Self {
        Self::try_new(os_random).unwrap_or_else(|_| Self::with_epoch(fallback_epoch()))
    }
}

/// Epoch derived from the clock and the pid (random source unavailable).
fn fallback_epoch() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{:032x}", nanos ^ (u128::from(std::process::id()) << 96))
}

impl WsConfig {
    /// Settings with a fresh `replay_epoch` drawn from `rng`; fails closed
    /// with [`AuthError::Rng`] instead of panicking.
    pub fn try_new(rng: RngFn) -> Result<WsConfig, AuthError> {
        let mut buf = [0u8; 16];
        rng(&mut buf)?;
        let epoch: String = buf.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self::with_epoch(epoch))
    }

    fn with_epoch(epoch: String) -> WsConfig {
        WsConfig {
            idle_timeout: limits::IDLE_TIMEOUT,
            write_timeout: limits::WRITE_TIMEOUT,
            max_message_bytes: limits::MAX_TRANSPORT_MESSAGE_BYTES,
            outbound_queue: limits::OUTBOUND_QUEUE,
            max_inflight: limits::MAX_INFLIGHT,
            replay_epoch: epoch.into(),
            skin: Arc::new(serde_json::from_str(include_str!("skin.json")).unwrap_or(Value::Null)),
        }
    }
}

impl WsConfig {
    /// `gateway.ready` payload, keys and values as recorded (the skin is the
    /// recorded default skin; `replay_epoch` is per server run).
    pub(crate) fn ready_payload(&self) -> Value {
        json!({
            "skin": &*self.skin,
            "change_events": true,
            "heartbeat": true,
            "replay_epoch": &*self.replay_epoch,
        })
    }
}

#[derive(Deserialize)]
pub struct TicketQuery {
    ticket: Option<String>,
}

/// The public subprotocol the server selects (the one that carries no credential).
pub const GATEWAY_PROTOCOL: &str = "neo-gateway-v1";
/// Prefix of the subprotocol that carries the ticket: `neo-gateway-ticket.<ticket>`.
const TICKET_PROTOCOL_PREFIX: &str = "neo-gateway-ticket.";

/// The ticket offered as a subprotocol: `Ok(None)` when none is offered, `Err(())` when the offer is
/// ambiguous (as upstream: it must name [`GATEWAY_PROTOCOL`] and exactly one non-empty ticket).
fn subprotocol_ticket(headers: &HeaderMap) -> Result<Option<String>, ()> {
    let offered: Vec<&str> = headers
        .get_all(SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let tickets: Vec<&str> = offered
        .iter()
        .filter_map(|p| p.strip_prefix(TICKET_PROTOCOL_PREFIX))
        .collect();
    match tickets.as_slice() {
        [] => Ok(None),
        [t] if !t.is_empty() && offered.contains(&GATEWAY_PROTOCOL) => Ok(Some((*t).to_owned())),
        _ => Err(()),
    }
}

/// `GET /api/ws?ticket=…`, or the ticket as the `neo-gateway-ticket.` subprotocol.
pub async fn ws_route(
    State(app): State<AppState>,
    Query(q): Query<TicketQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    // Why an upgrade is refused is logged (never the ticket): « hermex cannot connect » comes down to
    // one of these, or to a proxy that never forwarded the request.
    let refuse = |why: &str| {
        crate::log::Logger::stderr().warn(&format!("ws upgrade refused: {why}"));
        invalid_ticket().into_response()
    };
    let from_protocol = match subprotocol_ticket(&headers) {
        Ok(t) => t,
        Err(()) => {
            return refuse(
                "the Sec-WebSocket-Protocol offer is ambiguous (it needs neo-gateway-v1 and exactly one neo-gateway-ticket.<ticket>)",
            )
        }
    };
    let via = if from_protocol.is_some() {
        "subprotocol"
    } else {
        "query"
    };
    let Some(ticket) = from_protocol.or(q.ticket) else {
        return refuse("no ticket (neither a neo-gateway-ticket. subprotocol nor ?ticket=)");
    };
    let (identity, profile) = match app
        .auth
        .tokens
        .consume_ticket_with_profile(&ticket, now_secs())
    {
        Ok(i) => i,
        Err(_) => {
            return refuse(&format!(
                "the ticket offered as {via} is unknown, expired or already used"
            ))
        }
    };
    let max = app.ws.max_message_bytes;
    // Only the public protocol is ever selected: the one that carries the ticket is a credential and
    // is never echoed back.
    ws.protocols([GATEWAY_PROTOCOL])
        .max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |socket| connection::run(socket, identity, profile, app))
}

fn invalid_params(msg: &str) -> RpcError {
    RpcError::new(codes::INVALID_PARAMS, msg)
}

/// Reads the `server_requests` boolean of `client.capabilities` params.
fn announced_server_requests(params: &Value) -> Result<bool, RpcError> {
    let obj: &Map<String, Value> = match params {
        // Absent params: nothing announced.
        Value::Null => return Ok(false),
        Value::Object(o) => o,
        _ => return Err(invalid_params("params must be an object")),
    };
    match obj.get("server_requests") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(invalid_params("server_requests must be a boolean")),
    }
}

/// Dispatcher with the methods of this layer: `client.capabilities` and
/// `gateway.ping`. Later tasks register the session methods on top of it.
pub fn default_dispatcher() -> Dispatcher {
    let mut d = Dispatcher::new();
    d.register(
        "client.capabilities",
        Arc::new(|ctx: Ctx, params: Value| {
            Box::pin(async move {
                let announced = announced_server_requests(&params)?;
                ctx.state.set_server_requests(announced);
                Ok(json!({
                    "server_requests": [
                        "approval", "clarify", "display.install.sudo", "preview.act",
                        "preview.read", "secret", "setup_beat", "sudo", "terminal.read",
                        "theme.apply", "theme.pick", "tour", "vault.code",
                        "vault.save_login", "vault.unlock_prompt", "window.read"
                    ],
                    "declines_not_shown": true,
                    "canonical_clarify_batch": true,
                }))
            })
        }),
    );
    d.register(
        "gateway.ping",
        Arc::new(|_ctx: Ctx, _params: Value| Box::pin(async { Ok(json!({"ok": true})) })),
    );
    d
}
