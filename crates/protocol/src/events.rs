//! Server-to-client frames: events and server-initiated requests.

use serde::Serialize;
use serde_json::{json, Map, Value};

/// `params` of an event as recorded: `type`, optional `session_id`, `payload`.
/// Global events are recorded with `session_id: ""`; `gateway.ready` has none.
/// (`seq` is added by the session layer when the event is sequenced.)
pub fn event_params(kind: &str, session_id: Option<&str>, payload: Value) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), json!(kind));
    if let Some(s) = session_id {
        m.insert("session_id".into(), json!(s));
    }
    m.insert("payload".into(), payload);
    Value::Object(m)
}

/// Event envelope `{"jsonrpc":"2.0","method":"event","params":…}`, one line.
pub fn event_frame(params: Value) -> String {
    json!({"jsonrpc": "2.0", "method": "event", "params": params}).to_string()
}

/// First server frame: a `gateway.ready` event (no `session_id`).
pub fn gateway_ready_frame(payload: Value) -> String {
    event_frame(event_params("gateway.ready", None, payload))
}

/// JSON-RPC request from server to client (approval, clarify, ...); `id` is `srq-<hex>`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServerRequest {
    pub id: String,
    pub method: String,
    pub params: Value,
}

/// One-line JSON-RPC 2.0 request frame for a [`ServerRequest`].
pub fn server_request_frame(req: &ServerRequest) -> String {
    json!({"jsonrpc": "2.0", "id": req.id, "method": req.method, "params": req.params}).to_string()
}
