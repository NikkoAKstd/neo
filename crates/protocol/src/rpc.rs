//! JSON-RPC 2.0 frame types and parsing.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// JSON-RPC ids may be integers or strings; serialized back identically.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Num(i64),
    Str(String),
}

/// A client request (or notification when `id` is `None`).
///
/// Unknown-field policy: `params` is kept verbatim as a `Value` (nested unknown
/// fields survive); unknown TOP-LEVEL keys of a request, response or error
/// object are ignored by design (parsing succeeds, they are not reproduced):
/// the server answers, it does not relay. `RpcError::data` is also verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcRequest {
    pub id: Option<RpcId>,
    pub method: String,
    pub params: Value,
}

/// JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }
}

pub mod codes {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    pub const SESSION_BUSY: i64 = -32000;
    /// The server refuses work because it is saturated (per-connection
    /// in-flight cap, memory watchdog, turn start queue full). Distinct from
    /// `SESSION_BUSY`, which means "this session already runs a turn".
    pub const OVERLOADED: i64 = -32001;
    /// A well-formed session id that designates no (or an evicted) session.
    /// The app recognises 4001 (or the message "session not found") as a
    /// lost session.
    pub const SESSION_NOT_FOUND: i64 = 4001;
    /// The gateway's contract check refused an unknown key (registry.py:148).
    pub const CONTRACT_REFUSAL: i64 = 4000;
}

/// A frame received from the client: a request or the response to a
/// server-initiated request (`srq-<hex>` ids).
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Request(RpcRequest),
    Response {
        id: RpcId,
        result: Option<Value>,
        error: Option<RpcError>,
    },
}

fn invalid(msg: &str) -> RpcError {
    RpcError::new(codes::INVALID_REQUEST, msg)
}

fn parse_id(v: &Value) -> Result<RpcId, RpcError> {
    match v {
        Value::String(s) => Ok(RpcId::Str(s.clone())),
        Value::Number(n) => n
            .as_i64()
            .map(RpcId::Num)
            .ok_or_else(|| invalid("invalid id")),
        _ => Err(invalid("invalid id")),
    }
}

/// Parses one client line into a request or a response.
///
/// Errors: `PARSE_ERROR` for invalid JSON, `INVALID_REQUEST` for any JSON that
/// is not a JSON-RPC 2.0 request/response object. In particular `"id": null`
/// is invalid (it is NOT a notification: only an absent `id` is), and a frame
/// carrying both `result` and `error` is invalid.
///
/// `params` of a request may be any JSON value (object, array, scalar or
/// absent = `null`); the parser does not constrain it. Handlers must validate
/// the shape they need and answer `INVALID_PARAMS` (-32602).
pub fn parse_incoming(line: &str) -> Result<Incoming, RpcError> {
    let v: Value = serde_json::from_str(line)
        .map_err(|e| RpcError::new(codes::PARSE_ERROR, format!("parse error: {e}")))?;
    let Value::Object(mut o) = v else {
        return Err(invalid("frame is not an object"));
    };
    if o.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid("missing jsonrpc 2.0"));
    }
    let id = match o.get("id") {
        None => None,
        Some(v) => Some(parse_id(v)?),
    };
    if let Some(m) = o.remove("method") {
        let Value::String(method) = m else {
            return Err(invalid("method must be a string"));
        };
        let params = o.remove("params").unwrap_or(Value::Null);
        return Ok(Incoming::Request(RpcRequest { id, method, params }));
    }
    let has_result = o.contains_key("result");
    if has_result && o.contains_key("error") {
        return Err(invalid("both result and error"));
    }
    let error = match o.remove("error") {
        Some(e) => {
            Some(serde_json::from_value::<RpcError>(e).map_err(|_| invalid("invalid error"))?)
        }
        None => None,
    };
    match (id, has_result || error.is_some()) {
        (Some(id), true) => Ok(Incoming::Response {
            id,
            result: o.remove("result"),
            error,
        }),
        _ => Err(invalid("not a request or response")),
    }
}

/// Best-effort id of a frame that failed [`parse_incoming`]: JSON-RPC says the
/// error response echoes the request id whenever it can be determined (valid
/// JSON object with a string or integer `id`, whatever else is wrong with it).
/// `None` for invalid JSON, non-objects, absent or invalid ids.
pub fn salvage_id(line: &str) -> Option<RpcId> {
    let v: Value = serde_json::from_str(line).ok()?;
    parse_id(v.as_object()?.get("id")?).ok()
}

/// Strict request parser, implemented on top of [`parse_incoming`]: a
/// well-formed response frame is rejected with `INVALID_REQUEST`. Use
/// `parse_incoming` wherever the client may answer server requests.
pub fn parse_frame(line: &str) -> Result<RpcRequest, RpcError> {
    match parse_incoming(line)? {
        Incoming::Request(r) => Ok(r),
        Incoming::Response { .. } => Err(invalid("expected a request, got a response")),
    }
}

pub fn response_ok(id: RpcId, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

/// Error response; `id` is `null` when the request id is unknown (e.g. parse error).
pub fn response_err(id: Option<RpcId>, e: RpcError) -> String {
    let mut m = Map::new();
    m.insert("jsonrpc".into(), json!("2.0"));
    m.insert("id".into(), json!(id));
    m.insert("error".into(), json!(e));
    Value::Object(m).to_string()
}
