//! `workflow.list|cancel|resume`: the graphs of a session (see `crate::workflow`). Not upstream: an
//! extension of this server. Same rules as `fan_out.*`: a LIVE session is required, and another
//! session's run answers as one that does not exist. A resume here is a person's own request; each
//! risky action of its agents still asks.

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

/// `workflow.list {session_id}` -> `{runs}`, newest first.
pub(super) async fn list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let runs = match layer.workflows() {
        Some(w) => w.list(&s.stored_id).await,
        None => Vec::new(),
    };
    Ok(json!({"runs": runs}))
}

/// `workflow.cancel {session_id, run_id}` -> `{found}`: the agents end, what completed is reported.
pub(super) async fn cancel(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = run_id(&p)?;
    let found = layer
        .workflows()
        .is_some_and(|w| w.cancel(&s.stored_id, id));
    Ok(json!({"found": found, "run_id": id}))
}

/// `workflow.resume {session_id, run_id, limits?}` -> `{run_id}`: what did not complete runs again.
pub(super) async fn resume(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = run_id(&p)?;
    let asked = match p.get("limits") {
        None | Some(Value::Null) => None,
        Some(v) => {
            Some(serde_json::from_value(v.clone()).map_err(|_| invalid_params("invalid limits"))?)
        }
    };
    let Some(w) = layer.workflows() else {
        return Err(invalid_params("workflows are off on this server"));
    };
    if let Some(g) = layer.governance.get() {
        if !g.may_orchestrate_in(&s.stored_id).await {
            return Err(invalid_params(crate::governance::WORKFLOWS_CLOSED));
        }
    }
    let id = w
        .resume(&s.stored_id, id, asked)
        .await
        .map_err(|e| RpcError::new(neo_protocol::codes::INVALID_PARAMS, e))?;
    Ok(json!({"run_id": id}))
}
