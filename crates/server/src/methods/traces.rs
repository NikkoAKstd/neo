//! `trace.list|get|timeline`: the local traces of a session (see `crate::tracing`). Read only; every method
//! names its session, so the isolation of sessions applies.

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use neo_store::{SessionId, SpanRow};
use serde_json::{json, Value};

use super::{invalid_params, opt_string, params_object, SessionLayer};
use crate::trace_timeline;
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

/// Writes what waits, and notes what a process that is gone (a terminal) left open.
async fn up_to_date(layer: &SessionLayer, session: &str) {
    if let Some(t) = layer.tracing.get() {
        t.flush().await;
    }
    if let Some(runs) = layer.runs.get() {
        crate::tracing::settle(&layer.store, &runs.owners(), Some(session), false).await;
    }
}

/// `trace.list {session_id}` -> `{traces}`, newest first.
pub(super) async fn list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    up_to_date(&layer, &s.stored_id).await;
    let traces = trace_timeline::traces(&layer.store, &SessionId(s.stored_id), LISTED)
        .await
        .map_err(|_| store_error())?;
    Ok(json!({"traces": traces}))
}

/// `trace.get {session_id, trace_id}` -> `{trace_id, spans, segments}`, in the order they started.
pub(super) async fn get(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let id = opt_string(&p, "trace_id")?.ok_or_else(|| invalid_params("trace_id required"))?;
    up_to_date(&layer, &s.stored_id).await;
    let session = SessionId(s.stored_id);
    let read = async {
        let spans = layer.store.trace_get(&session, &id).await?;
        let rows = layer.store.segments_of_trace(&session, &id).await?;
        Ok::<_, neo_store::StoreError>((spans, trace_timeline::pieces(&layer.store, &rows).await?))
    };
    let (spans, segments) = read.await.map_err(|_| store_error())?;
    let spans: Vec<Value> = spans.iter().map(view).collect();
    Ok(json!({"trace_id": id, "spans": spans, "segments": segments}))
}

/// `trace.timeline {session_id, id}` -> `{timeline}`: everything the work `id` went through (a trace, a run, a
/// workflow, a Matrix run, a sub-agent), restarts included; `null` when nothing is known of it.
pub(super) async fn timeline(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let id = opt_string(&p, "id")?.ok_or_else(|| invalid_params("id required"))?;
    up_to_date(&layer, &s.stored_id).await;
    let timeline = trace_timeline::read(&layer.store, &SessionId(s.stored_id), &id)
        .await
        .map_err(|_| store_error())?;
    Ok(json!({"timeline": timeline}))
}
