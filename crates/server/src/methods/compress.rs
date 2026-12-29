//! `session.compress` et `session.context_breakdown` (écran de contexte et bouton « Compress Now »
//! de hermes-conduit : `SessionCompressResult`, `ContextBreakdown`).
//!
//! La compression résume avec le créneau auxiliaire `compression` du profil (sinon le modèle de la
//! session) tout ce qui précède les derniers tours (`compression.protect_last_turns`), puis
//! remplace ces messages par UN message caché que le modèle lit encore. Le code est celui de la
//! compression AUTOMATIQUE de la boucle d'agent (`neo_core::Agent::compress_session`) : un seul
//! chemin, pas de copie. Écart assumé : les messages remplacés sont supprimés (pas de session
//! fille). La fenêtre de contexte vient de la config (`models.<nom>.context_window`), de la table
//! intégrée, sinon 128 000 ; les tokens sont estimés (usage réel du fournisseur quand il existe).

use std::sync::Arc;

use neo_core::context::{estimate_row, CutParams, MAX_FOCUS_CHARS};
use neo_core::tokens::{estimate_text, estimate_tools, UsageAnchor};
use neo_core::{CompressError, CompressOutcome, CompressParams};
use neo_protocol::RpcError;
use neo_store::{MessageRecord, SessionId, SessionRecord, SessionUsage};
use serde_json::{json, Value};

use super::events::emit_global;
use super::registry::BeginError;
use super::session::resume_rows;
use super::{opt_string, params_object, store_error, SessionLayer};
use crate::aux_model::model_for_session;
use crate::ws::Ctx;

const COMPRESS_FAILED: i64 = 5031;
/// Estimation forfaitaire d'un outil dont la définition n'est pas connue du coureur d'agent.
const FLAT_TOOL_TOKENS: u64 = 150;

fn aborted(message: &str) -> Value {
    json!({"status": "aborted", "message": message, "lock_held": false})
}

/// Compresses a stored session. Shared by `session.compress` and `session.mutate`.
pub(super) async fn compress_stored(
    layer: &SessionLayer,
    stored: &str,
    focus: Option<&str>,
) -> Result<Value, RpcError> {
    // Keeps a turn from starting (or runs nothing) while the rows are rewritten.
    let guard = match layer.registry.begin_delete(stored) {
        Ok(g) => g,
        Err(BeginError::Busy | BeginError::Unknown) => {
            return Ok(json!({
                "status": "pending",
                "lock_held": true,
                "message": "The session is busy; try again when it is idle.",
            }));
        }
    };
    let id = SessionId(stored.to_owned());
    let rec = layer.store.get_session(&id).await.map_err(store_error)?;
    let focus: Option<String> = focus
        .map(|f| f.trim().chars().take(MAX_FOCUS_CHARS).collect::<String>())
        .filter(|f| !f.is_empty());
    let settings = layer.root_config.compression;
    let aux = model_for_session(
        &layer.store,
        &layer.root_config,
        "compression",
        &id,
        &rec.profile,
        &rec.model,
    )
    .await;
    let params = CompressParams {
        summary_model: &aux.model,
        focus: focus.as_deref(),
        cut: CutParams {
            protect_last_turns: settings.protect_last_turns,
            allow_split: false,
            tail_budget_tokens: 0,
        },
    };
    let report = match layer.agent.compress_session(stored, params).await {
        Ok(CompressOutcome::Compressed(r)) => r,
        Ok(CompressOutcome::NothingToCompress) => return Ok(aborted("Nothing to compress yet.")),
        Ok(CompressOutcome::EmptySummary) => {
            return Ok(aborted("The model returned an empty summary."))
        }
        Err(e) => {
            // Class and cause only, never content: they are safe to log and to show, and without
            // them the refusal cannot be diagnosed.
            let (class, cause) = match &e {
                CompressError::Llm(e) => ("summary_call", e.log_cause()),
                CompressError::Repo(_) => ("storage", "database".to_owned()),
            };
            let model = &aux.model;
            layer.log.warn(&format!(
                "compression failed session={stored} model={model} class={class} cause={cause}"
            ));
            return Err(RpcError::new(
                COMPRESS_FAILED,
                format!("the summary could not be made (model {model}: {cause})"),
            ));
        }
    };
    drop(guard);
    let after = layer.store.load_messages(&id).await.map_err(store_error)?;
    let visible: Vec<MessageRecord> = after
        .into_iter()
        .filter(|m| m.display_kind.as_deref() != Some("hidden"))
        .collect();
    Ok(json!({
        "status": "compressed",
        "lock_held": false,
        "removed": report.removed,
        "messages": resume_rows(visible),
        "summary": {
            "headline": format!("Compressed {} messages into a summary", report.removed),
            "token_line": format!("~{} → ~{} tokens", report.before_tokens, report.after_tokens),
            "note": focus.map(|f| format!("Focus: {f}")),
            "aborted": false,
        },
    }))
}

/// `session.compress {session_id, focus_topic?}`.
pub(super) async fn compress(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let focus = opt_string(&p, "focus_topic")?;
    let s = layer.resolve(&p).await?;
    let done = compress_stored(&layer, &s.stored_id, focus.as_deref()).await?;
    tell_if_compressed(&ctx, &done);
    Ok(done)
}

/// The other screens re-read the session once its rows were rewritten.
pub(super) fn tell_if_compressed(ctx: &Ctx, done: &Value) {
    if done["status"] == "compressed" {
        emit_global(ctx, "sessions.changed");
    }
}

fn to_row(m: &MessageRecord) -> neo_core::HistoryMessage {
    neo_core::HistoryMessage {
        role: m.role.as_str().to_owned(),
        content: m.model_content().into_owned(),
        interrupted: m.interrupted,
        display_kind: m.display_kind.clone(),
        tool_calls_json: m.tool_calls_json.clone(),
        tool_call_id: m.tool_call_id.clone(),
    }
}

fn breakdown(
    layer: &SessionLayer,
    rec: &SessionRecord,
    msgs: &[MessageRecord],
    usage: &SessionUsage,
) -> Value {
    let tool_names: Vec<String> = serde_json::from_str(&rec.tools_json).unwrap_or_default();
    let mut defs = layer.agent.tool_definitions(&tool_names);
    // The MCP tools frozen with the session (their definition is part of the request).
    let frozen: Vec<Value> = serde_json::from_str(&rec.mcp_tools_json).unwrap_or_default();
    defs.extend(
        frozen
            .iter()
            .filter(|t| t["deferred"] != true)
            .filter_map(|t| t.get("definition").cloned()),
    );
    let tools = if defs.is_empty() {
        tool_names.len() as u64 * FLAT_TOOL_TOKENS
    } else {
        estimate_tools(&defs)
    };
    let system = estimate_text(&rec.system_prompt);
    let (mut conv, mut results) = (0u64, 0u64);
    for m in msgs {
        let n = estimate_row(&to_row(m));
        if m.role == neo_store::Role::Tool {
            results += n;
        } else if m.role != neo_store::Role::System {
            conv += n;
        }
    }
    let estimated = system + tools + conv + results;
    // The provider's own count of the last request, plus what was added since, when it exists.
    let anchor = usage
        .anchor_rows
        .filter(|_| usage.last_prompt > 0)
        .map(|rows| UsageAnchor {
            prompt: usage.last_prompt,
            completion: usage.last_completion,
            messages: rows as usize,
        });
    let (used, source) = match anchor.filter(|a| a.messages <= msgs.len()) {
        Some(a) => {
            let after: u64 = msgs
                .iter()
                .skip(a.messages + 1)
                .map(|m| estimate_row(&to_row(m)))
                .sum();
            (a.prompt + a.completion + after, "provider_usage")
        }
        None => (estimated, "estimated"),
    };
    let meta = layer.model_meta(&rec.model);
    let max = meta.context_window;
    json!({
        "categories": [
            {"id": "system", "label": "System prompt", "tokens": system, "color": "blue"},
            {"id": "tools", "label": "Tool definitions", "tokens": tools, "color": "purple"},
            {"id": "messages", "label": "Messages", "tokens": conv, "color": "green"},
            {"id": "tool_results", "label": "Tool results", "tokens": results, "color": "amber"},
        ],
        "context_max": max,
        "context_used": used,
        "context_percent": (used as f64 / max as f64 * 100.0).min(100.0),
        "context_source": source,
        "context_max_source": meta.context_source.as_str(),
        "estimated_total": estimated,
        "model": rec.model,
    })
}

/// `session.context_breakdown {session_id}`.
pub(super) async fn context_breakdown(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    breakdown_stored(&layer, &s.stored_id).await
}

/// What fills the context window of a stored session.
pub(super) async fn breakdown_stored(
    layer: &SessionLayer,
    stored: &str,
) -> Result<Value, RpcError> {
    let id = SessionId(stored.to_owned());
    let rec = layer.store.get_session(&id).await.map_err(store_error)?;
    let msgs = layer.store.load_messages(&id).await.map_err(store_error)?;
    let usage = layer.store.session_usage(&id).await.map_err(store_error)?;
    Ok(breakdown(layer, &rec, &msgs, &usage))
}
