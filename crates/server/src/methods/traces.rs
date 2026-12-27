//! `trace.list|get`: the local traces of a session (see `crate::tracing`). Read only; every method
//! names its session, so the isolation of sessions applies.

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use neo_store::{SessionId, SpanRow};
use serde_json::{json, Value};

use super::{invalid_params, opt_string, params_object, SessionLayer};
use crate::ws::Ctx;

/// Traces `trace.list` returns at most.
const LISTED: u32 = 50;

fn store_error() -> RpcError {
    RpcError::new(codes::INTERNAL, "storage error")
}

/// A span as the clients see it.
pub(crate) fn view(s: &SpanRow) -> Value {
    json!({
        "span_id": s.span_id,
        "parent_id": s.parent_id,
        "kind": s.kind,
        "name": s.name,
        "start_us": s.start_us,
        "duration_us": s.duration_us,
        "status": s.status,
        "attributes": serde_json::from_str::<Value>(&s.attrs).unwrap_or_default(),
    })
}

/// `trace.list {session_id}` -> `{traces}`, newest first.
pub(super) async fn list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    if let Some(t) = layer.tracing.get() {
        t.flush().await;
    }
    let traces = layer
        .store
        .trace_list(&SessionId(s.stored_id), LISTED)
        .await
        .map_err(|_| store_error())?;
    Ok(json!({"traces": traces}))
}

/// `trace.get {session_id, trace_id}` -> `{trace_id, spans}`, in the order they started.
pub(super) async fn get(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let id = opt_string(&p, "trace_id")?.ok_or_else(|| invalid_params("trace_id required"))?;
    if let Some(t) = layer.tracing.get() {
        t.flush().await;
    }
    let spans = layer
        .store
        .trace_get(&SessionId(s.stored_id), &id)
        .await
        .map_err(|_| store_error())?;
    Ok(json!({"trace_id": id, "spans": spans.iter().map(view).collect::<Vec<_>>()}))
}
