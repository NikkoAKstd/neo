//! `session.mutate {session_id, operation, payload, request_id?, expected_revision?,
//! expected_generation?, profile?}` : les changements d'une session par un seul verbe, comme
//! hermes-conduit les envoie à un gateway « autorité de session ».
//!
//! Opérations : `rename {title}`, `pin {pinned}`, `archive {archived}`, `workspace {cwd}`,
//! `compress {focus?}`, `branch {title?, through_message_id?}`, `model {model, provider?}`.
//!
//! Écarts assumés : ce serveur ne s'annonce PAS « autorité » dans `gateway.ready`, donc l'app garde
//! ses RPC historiques ; `session.mutate` sert les clients qui l'emploient quand même. Pas de contrôle
//! de concurrence : `expected_revision` et `expected_generation` sont acceptés et ignorés ;
//! `revision` rendu est l'`updated_at` de la session, `execution_generation` vaut 0.

use std::sync::Arc;

use neo_protocol::RpcError;
use neo_store::{SessionId, SessionPatch};
use serde_json::{json, Map, Value};

use super::compress::{compress_stored, tell_if_compressed};
use super::events::emit_global;
use super::{invalid_params, opt_string, params_object, store_error, validate_title, SessionLayer};
use crate::ws::Ctx;

const UNKNOWN_OPERATION: i64 = 4120;

fn payload(p: &Map<String, Value>) -> Result<Map<String, Value>, RpcError> {
    match p.get("payload") {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(m)) => Ok(m.clone()),
        Some(_) => Err(invalid_params("payload must be an object")),
    }
}

fn flag(m: &Map<String, Value>, key: &'static str) -> Result<bool, RpcError> {
    match m.get(key) {
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(invalid_params("invalid parameter type")),
    }
}

/// Adds the fences to an operation's result.
async fn with_fences(
    layer: &SessionLayer,
    stored: &str,
    mut result: Value,
) -> Result<Value, RpcError> {
    let rec = layer
        .store
        .get_session(&SessionId(stored.to_owned()))
        .await
        .map_err(store_error)?;
    if let Value::Object(m) = &mut result {
        m.insert("stored_session_id".into(), json!(stored));
        m.insert("revision".into(), json!(rec.updated_at));
        m.insert("execution_generation".into(), json!(0));
        m.entry("title")
            .or_insert(json!(rec.title.unwrap_or_default()));
        m.entry("cwd").or_insert(json!(rec.cwd.unwrap_or_default()));
    }
    Ok(result)
}

pub(super) async fn mutate(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let op = opt_string(&p, "operation")?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid_params("operation is required"))?;
    let body = payload(&p)?;
    let s = layer.resolve(&p).await?;
    let stored = s.stored_id.clone();
    let id = SessionId(stored.clone());
    let result = match op.as_str() {
        "rename" => {
            let title = validate_title(
                body.get("title")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid_params("invalid title"))?,
            )?;
            layer
                .store
                .set_title(&id, &title)
                .await
                .map_err(store_error)?;
            emit_global(&ctx, "sessions.changed");
            json!({ "title": title })
        }
        "pin" | "archive" => {
            let mut patch = SessionPatch::default();
            if op == "pin" {
                patch.pinned = Some(flag(&body, "pinned")?);
            } else {
                patch.archived = Some(flag(&body, "archived")?);
            }
            let archived = patch.archived == Some(true);
            if archived {
                // `discard`: the work a code session has not pushed may be lost.
                let discard = body
                    .get("discard")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                layer
                    .archive_code(&stored, discard)
                    .await
                    .map_err(|e| RpcError::new(neo_protocol::codes::INVALID_PARAMS, e))?;
            }
            layer
                .store
                .update_session_flags(&id, patch)
                .await
                .map_err(store_error)?;
            // A session archived by the user is over: the external memory provider is told
            // (`on_session_end`: the id only, through its bounded queue).
            if archived {
                if let Some(m) = layer
                    .extensions
                    .as_ref()
                    .and_then(|e| e.memory_manager())
                    .filter(|m| m.has_external())
                {
                    m.session_end_all(&id.0);
                }
            }
            emit_global(&ctx, "sessions.changed");
            json!({})
        }
        "workspace" => {
            let cwd = body
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|c| !c.trim().is_empty())
                .ok_or_else(|| invalid_params("cwd is required"))?;
            layer
                .store
                .set_session_cwd(&id, Some(cwd))
                .await
                .map_err(|e| match e {
                    neo_store::StoreError::InvalidContent(_) => invalid_params("invalid cwd"),
                    other => store_error(other),
                })?;
            layer.roots.set_cwd(&id.0, Some(cwd));
            emit_global(&ctx, "sessions.changed");
            emit_global(&ctx, "projects.changed");
            json!({})
        }
        "compress" => {
            let focus = body.get("focus").and_then(Value::as_str);
            let done = compress_stored(&layer, &stored, focus).await?;
            tell_if_compressed(&ctx, &done);
            done
        }
        "branch" => {
            let title = match body.get("title").and_then(Value::as_str) {
                Some(t) if !t.trim().is_empty() => Some(validate_title(t)?),
                _ => None,
            };
            let through = match body.get("through_message_id") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_i64()
                        .ok_or_else(|| invalid_params("invalid message id"))?,
                ),
            };
            // `workspace: true`: the copy also gets the files as they were at that message.
            let with_files = body
                .get("workspace")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let cut_ms = match through {
                Some(mid) => layer
                    .store
                    .load_messages(&id)
                    .await
                    .map_err(store_error)?
                    .into_iter()
                    .find(|m| m.id == mid)
                    .map(|m| m.created_at),
                None => None,
            };
            let branch = layer
                .store
                .branch_session(&id, through, title)
                .await
                .map_err(store_error)?;
            if let Some(code) = layer.code.get() {
                code.fork(&id.0, &branch.id.0).await;
            }
            let workspace = if with_files {
                Some(super::fork::fork_workspace(&layer, &id.0, &branch, cut_ms).await)
            } else {
                None
            };
            emit_global(&ctx, "sessions.changed");
            match workspace {
                Some(w) => json!({ "branched_session_id": branch.id.0, "workspace": w }),
                None => json!({ "branched_session_id": branch.id.0 }),
            }
        }
        "model" => {
            let model = body
                .get("model")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid_params("model is required"))?;
            let r = super::config::set(
                layer.clone(),
                ctx.clone(),
                json!({"key": "model", "value": model, "session_id": stored}),
            )
            .await?;
            json!({ "model": r["value"], "confirm_required": false })
        }
        _ => return Err(RpcError::new(UNKNOWN_OPERATION, "unknown operation")),
    };
    with_fences(&layer, &stored, result).await
}
