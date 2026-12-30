//! `run.list|reconcile|resume|abandon`: the durable runs of a session (see `crate::runs`). Not
//! upstream: an extension of this server. Every method names its session, so the isolation of
//! sessions applies to it, and another session's run answers as one that does not exist.

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use neo_store::{RunRecord, RunStatus, StepRecord};
use serde_json::{json, Map, Value};

use super::prompt::{start_turn, Background};
use super::{invalid_params, opt_string, params_object, session_not_found, SessionLayer};
use crate::runs::{RunContext, RunError, Runs};
use crate::ws::Ctx;

/// Runs `run.list` returns at most.
const LISTED: u32 = 20;

fn runs(layer: &SessionLayer) -> Result<Arc<Runs>, RpcError> {
    layer
        .runs
        .get()
        .cloned()
        .ok_or_else(|| RpcError::new(codes::CONTRACT_REFUSAL, "runs are not recorded here"))
}

fn run_id(p: &Map<String, Value>) -> Result<String, RpcError> {
    opt_string(p, "run_id")?.ok_or_else(|| invalid_params("run_id required"))
}

fn refusal(e: RunError) -> RpcError {
    match e {
        RunError::NotFound => RpcError::new(codes::CONTRACT_REFUSAL, "no such run"),
        RunError::Refused(why) => RpcError::new(codes::CONTRACT_REFUSAL, why),
        RunError::Store(_) => RpcError::new(codes::INTERNAL, "storage error"),
    }
}

/// A run as the clients see it: its calls by name and status, never their arguments.
pub(crate) fn view(run: &RunRecord, steps: &[StepRecord]) -> Value {
    let context: RunContext = serde_json::from_str(&run.context).unwrap_or_default();
    json!({
        "run_id": run.id,
        "status": run.status.as_str(),
        "resumable": run.resumable,
        "resumed_from": run.resumed_from,
        "created_at": crate::clock::ms_to_secs(run.created_at),
        "finished_at": run.finished_at.map(crate::clock::ms_to_secs),
        "model": context.model,
        "steps": steps
            .iter()
            .map(|s| json!({
                "step": s.seq,
                "call_id": s.call_id,
                "tool": s.tool,
                "status": s.status.as_str(),
                "read_only": s.replay_safe,
                "note": s.note,
            }))
            .collect::<Vec<_>>(),
    })
}

/// The last run of `session` when it was cut short and waits for a person (`session.resume`).
pub(super) async fn waiting(layer: &SessionLayer, session: &str) -> Option<Value> {
    let runs = layer.runs.get()?;
    // A terminal or an editor may have gone in the middle of a turn since the server started.
    runs.recover_gone(Some(session)).await;
    let (run, steps) = runs.list(session, 1).await.ok()?.pop()?;
    (run.resumable
        && matches!(
            run.status,
            RunStatus::Interrupted | RunStatus::NeedsReconciliation
        ))
    .then(|| view(&run, &steps))
}

/// `run.list {session_id}` -> `{runs}`, newest first.
pub(super) async fn list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let list = runs(&layer)?
        .list(&s.stored_id, LISTED)
        .await
        .map_err(refusal)?;
    Ok(json!({"runs": list.iter().map(|(r, s)| view(r, s)).collect::<Vec<_>>()}))
}

/// `run.reconcile {session_id, run_id, step, happened, note?}` -> `{status}`.
pub(super) async fn reconcile(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let id = run_id(&p)?;
    let Some(step) = p.get("step").and_then(Value::as_i64) else {
        return Err(invalid_params("step required"));
    };
    // No default: saying nothing must not mean "it did not happen".
    let Some(happened) = p.get("happened").and_then(Value::as_bool) else {
        return Err(invalid_params("happened must be true or false"));
    };
    let note = opt_string(&p, "note")?;
    let status = runs(&layer)?
        .reconcile(&s.stored_id, &id, step, happened, note)
        .await
        .map_err(refusal)?;
    Ok(json!({"run_id": id, "status": status.as_str()}))
}

/// `run.abandon {session_id, run_id}` -> `{status}`.
pub(super) async fn abandon(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let id = run_id(&p)?;
    runs(&layer)?
        .abandon(&s.stored_id, &id)
        .await
        .map_err(refusal)?;
    Ok(json!({"run_id": id, "status": "abandoned"}))
}

/// `run.resume {session_id, run_id}` -> `{status:"streaming"}`: an ordinary turn of the session,
/// which says what is known of the calls that did not finish. Its events come as for a prompt.
pub(super) async fn resume(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let session = layer.resolve(&p).await?;
    let id = run_id(&p)?;
    if layer.watchdog.over_limit() {
        return Err(RpcError::new(
            codes::OVERLOADED,
            crate::stats::OVERLOADED_MESSAGE,
        ));
    }
    let runs = runs(&layer)?;
    let claim = runs
        .claim_resume(&session.stored_id, &id)
        .await
        .map_err(refusal)?;
    // Plan mode is not kept across a restart: a run that was in it goes on in it, never with more.
    if claim.plan_mode {
        layer.plan_modes.set(&session.stored_id, true);
    }
    let prompt = claim.prompt.clone();
    session.sinks.attach(ctx.emitter());
    let started = start_turn(
        &layer,
        &session.stored_id,
        &prompt,
        true,
        None,
        crate::tracing::Why::after("resume", &id),
        Box::pin(ctx.response_sent()),
    )
    .await;
    match started {
        Background::Started => Ok(json!({"status": "streaming", "run_id": id})),
        Background::Busy => {
            runs.release(&session.stored_id, &id, claim).await;
            Err(RpcError::new(codes::SESSION_BUSY, "session busy"))
        }
        Background::Gone => {
            runs.release(&session.stored_id, &id, claim).await;
            Err(session_not_found())
        }
    }
}
