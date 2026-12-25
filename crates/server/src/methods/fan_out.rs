//! `fan_out.list|stop|pause` and the `fan_out.update` event: the runs of a session (see
//! `crate::fan_out`). Not upstream: an extension of this server. Same rules as `subagent.*`: a LIVE
//! session is required, and another session's run answers as one that does not exist.

use std::sync::Arc;

use neo_protocol::RpcError;
use serde_json::{json, Map, Value};

use super::subagent::live_session;
use super::{invalid_params, params_object, SessionLayer};
use crate::ws::Ctx;

fn run_id(p: &Map<String, Value>) -> Result<&str, RpcError> {
    p.get("run_id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_params("run_id required"))
}

/// `fan_out.list {session_id}` -> `{runs}`, newest first.
pub(super) async fn list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let runs = layer
        .fan_out()
        .map(|f| f.list(&s.stored_id))
        .unwrap_or_default();
    Ok(json!({"runs": runs}))
}

/// `fan_out.stop {session_id, run_id}` -> `{found}`: the agents end, what is done is delivered.
pub(super) async fn stop(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = run_id(&p)?;
    let found = layer.fan_out().is_some_and(|f| f.stop(&s.stored_id, id));
    Ok(json!({"found": found, "run_id": id}))
}

/// `fan_out.pause {session_id, run_id, paused}` -> `{found}`: the agents at work finish, no other
/// starts until `paused: false`.
pub(super) async fn pause(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = run_id(&p)?;
    let Some(on) = p.get("paused").and_then(Value::as_bool) else {
        return Err(invalid_params("paused must be true or false"));
    };
    let found = layer
        .fan_out()
        .is_some_and(|f| f.pause(&s.stored_id, id, on));
    Ok(json!({"found": found, "run_id": id, "paused": on}))
}

/// Sends the state of a run to the clients of its session.
pub fn publish(layer: &SessionLayer, parent: &str, run: &Value) {
    if let Some(s) = layer.registry.session_by_stored(parent) {
        s.broadcast("fan_out.update", run.clone());
    }
}
