//! `config.set` and `model.options`.
//!
//! `model.options` follows the recording (`model_options.jsonl:8`): a single
//! `custom` provider holding the configured model. `config.set` changes the
//! MODEL of a live session (`key: "model"`, value `"<model> [--provider p]
//! [--session]"`, answer `{value}`) and the YOLO flag of a live session
//! (`key: "yolo"`, value `"1"`/`"0"`/`"true"`/`"false"`/`"on"`/`"off"`/`"yes"`/`"no"`,
//! answer `{key, value, scope}`; see [`set_yolo`]), the APPROVAL MODE of a live session
//! (`key: "approval_mode"`, `manual|smart|off|default`; see [`set_approval_mode`]), its REASONING
//! EFFORT (`key: "reasoning_effort"`; see [`set_reasoning_effort`]) and nothing else: every other key
//! (`tools.*`, `skills.*`, `memory.*`, `mcp.*`, `mcp_servers.*`) is refused
//! like the Python server refuses a key it does not know
//! (`methods_config_set.py:603`): code 4002, `unknown config key: <key>`.
//! These keys change only in the config file, on the host.

use std::sync::Arc;

use neo_protocol::RpcError;
use neo_store::{SessionId, StoreError};
use serde_json::{json, Value};

use super::{invalid_params, opt_string, params_object, store_error, SessionLayer};
use crate::ws::Ctx;

/// Refusal of an unknown or read-only key / invalid value.
const INVALID_CONFIG_VALUE: i64 = 4002;
/// A session-scoped key without a live session.
const NEEDS_SESSION: i64 = 4001;
/// Longest model name accepted, in bytes.
pub(super) const MAX_MODEL_BYTES: usize = 200;
/// Longest key echoed back in an error, in bytes.
const MAX_ECHOED_KEY: usize = 64;

fn echo(key: &str) -> String {
    let mut end = key.len().min(MAX_ECHOED_KEY);
    while !key.is_char_boundary(end) {
        end -= 1;
    }
    key[..end].to_owned()
}

pub(super) async fn set(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let key = match p.get("key") {
        Some(Value::String(k)) => k.as_str(),
        _ => return Err(invalid_params("invalid parameter type")),
    };
    if key == "yolo" {
        return set_yolo(layer, &p).await;
    }
    if key == "approval_mode" {
        return set_approval_mode(layer, &p).await;
    }
    if key == "fast" {
        return set_fast(layer, &p).await;
    }
    if key == "reasoning_effort" {
        return set_reasoning_effort(layer, &p).await;
    }
    if key == "plan_review" {
        return set_plan_review(layer, &p).await;
    }
    if key == "plan_mode" {
        return set_plan_mode(layer, &p).await;
    }
    if key == "fan_out" {
        return set_fan_out(layer, &p).await;
    }
    if key != "model" {
        return Err(RpcError::new(
            INVALID_CONFIG_VALUE,
            format!("unknown config key: {}", echo(key)),
        ));
    }
    let value = match p.get("value") {
        Some(Value::String(v)) => v.as_str(),
        _ => return Err(invalid_params("invalid parameter type")),
    };
    if opt_string(&p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set model requires a live session",
        ));
    }
    let session = layer.resolve(&p).await?;
    // `<model> --provider <p> --session`: only the model part counts (one
    // provider, the pick is always for the session).
    let model = value.split(" --").next().unwrap_or("").trim();
    if model.is_empty() || model.len() > MAX_MODEL_BYTES {
        return Err(RpcError::new(INVALID_CONFIG_VALUE, "invalid model name"));
    }
    // `models.allowed` of the profile (frozen with the session): only a listed model, and the alias
    // is what gets stored. Without a list the name is kept as given.
    let id = SessionId(session.stored_id.clone());
    let allowed = match layer.store.get_session(&id).await {
        Ok(rec) => {
            crate::aux_model::session_allowed(
                &layer.store,
                &layer.mcfg(),
                &layer.profiles,
                &id,
                &rec.profile,
            )
            .await
        }
        Err(e) => return Err(store_error(e)),
    };
    let model = match crate::aux_model::pick_session_model(&layer.mcfg(), allowed.as_deref(), model)
    {
        Ok(m) => m,
        Err(e) => return Err(RpcError::new(INVALID_CONFIG_VALUE, e.to_string())),
    };
    let model = model.as_str();
    match layer.store.set_session_model(&id, model).await {
        Ok(()) => Ok(json!({ "value": model })),
        Err(StoreError::InvalidContent(_)) | Err(StoreError::TooLarge { .. }) => {
            Err(RpcError::new(INVALID_CONFIG_VALUE, "invalid model name"))
        }
        Err(e) => Err(store_error(e)),
    }
}

/// Re-sends `session.info` to the clients attached to a session after a setting changed.
pub(super) async fn broadcast_info(layer: &Arc<SessionLayer>, session: &super::SessionRef) {
    if let Ok(rec) = layer
        .store
        .get_session(&SessionId(session.stored_id.clone()))
        .await
    {
        layer.activate_policy(&rec).await;
        let since = layer.registry.running_since(&session.runtime_id);
        let info = layer.info(&rec, since.is_some(), since).await;
        layer
            .registry
            .broadcast(&session.runtime_id, "session.info", info);
    }
}

fn string_value(p: &serde_json::Map<String, Value>) -> Result<&str, RpcError> {
    match p.get("value") {
        Some(Value::String(v)) => Ok(v.trim()),
        _ => Err(invalid_params("invalid parameter type")),
    }
}

/// `config.set approval_mode` : le mode d'approbation (`manual`, `smart`, `off`) d'UNE session
/// vivante, pour ses prochains tours. Vide ou `default` : retour au mode de sa politique. Ne touche
/// ni le plancher (hardline, `approvals.deny`), ni la liste blanche, ni les racines : seule la
/// rigueur des cartes change, ce que le yolo permet déjà. Jamais persisté (un redémarrage l'efface).
async fn set_approval_mode(
    layer: Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
) -> Result<Value, RpcError> {
    use neo_core::ApprovalMode;
    let value = string_value(p)?.to_ascii_lowercase();
    let mode = match value.as_str() {
        "" | "default" => None,
        "manual" => Some(ApprovalMode::Manual),
        "smart" => Some(ApprovalMode::Smart),
        "off" => Some(ApprovalMode::Off),
        _ => {
            return Err(RpcError::new(
                INVALID_CONFIG_VALUE,
                "approval_mode must be one of: manual, smart, off",
            ))
        }
    };
    if opt_string(p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set approval_mode requires a live session",
        ));
    }
    let session = layer.resolve(p).await?;
    if !layer
        .registry
        .set_approval_override(&session.stored_id, mode)
    {
        return Err(RpcError::new(
            INVALID_CONFIG_VALUE,
            "too many sessions have their own approval mode; reset one first",
        ));
    }
    broadcast_info(&layer, &session).await;
    let now = layer.interaction.policies().effective(&session.stored_id);
    Ok(json!({
        "key": "approval_mode",
        "value": now.approvals.mode.as_str(),
        "scope": "session",
    }))
}

/// `config.set reasoning_effort` : l'effort de raisonnement d'UNE session vivante, envoyé au
/// fournisseur avec chaque requête (voir `neo_core::llm::EffortScale`). Vide : plus de
/// choix, le niveau médian du modèle ; `none` : sans raisonnement. Persisté avec la session.
async fn set_reasoning_effort(
    layer: Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
) -> Result<Value, RpcError> {
    let value = string_value(p)?.to_ascii_lowercase();
    if !value.is_empty() && !crate::aux_model::REASONING_EFFORTS.contains(&value.as_str()) {
        return Err(RpcError::new(
            INVALID_CONFIG_VALUE,
            "reasoning_effort must be one of: none, minimal, low, medium, high, xhigh, max, ultra",
        ));
    }
    if opt_string(p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set reasoning_effort requires a live session",
        ));
    }
    let session = layer.resolve(p).await?;
    let id = SessionId(session.stored_id.clone());
    let stored = (!value.is_empty()).then_some(value.as_str());
    layer
        .store
        .set_session_reasoning_effort(&id, stored)
        .await
        .map_err(store_error)?;
    broadcast_info(&layer, &session).await;
    Ok(json!({
        "key": "reasoning_effort",
        "value": stored.unwrap_or("none"),
        "scope": "session",
    }))
}

/// `config.set plan_review` : la validation du plan d'UNE session vivante (`on`, `off`, `1`, `0`, un
/// booléen). Active : quand l'agent écrit ou refond son plan (`todo_list`), une carte demande de l'accepter,
/// de le modifier ou de le refuser AVANT qu'il l'exécute. Désactivée par défaut : le plan est alors validé
/// d'office. Persisté avec la session. Valider un plan n'approuve aucune action : chaque action à risque garde sa
/// propre carte.
async fn set_plan_review(
    layer: Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
) -> Result<Value, RpcError> {
    let on = match p.get("value") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "true" | "yes" => true,
            "0" | "off" | "false" | "no" | "" => false,
            _ => {
                return Err(RpcError::new(
                    INVALID_CONFIG_VALUE,
                    "plan_review must be on or off",
                ))
            }
        },
        _ => {
            return Err(RpcError::new(
                INVALID_CONFIG_VALUE,
                "plan_review must be on or off",
            ))
        }
    };
    if opt_string(p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set plan_review requires a live session",
        ));
    }
    let session = layer.resolve(p).await?;
    let id = SessionId(session.stored_id.clone());
    layer
        .store
        .set_session_plan_review(&id, on)
        .await
        .map_err(store_error)?;
    broadcast_info(&layer, &session).await;
    Ok(json!({"key": "plan_review", "value": on, "scope": "session"}))
}

/// `config.set plan_mode` : le mode plan d'UNE session vivante (`on`, `off`, `1`, `0`, un booléen).
/// Actif : seuls les outils de lecture sont permis et l'agent doit soumettre un plan (`exit_plan_mode`)
/// que l'utilisateur approuve avant que les outils qui écrivent ou exécutent redeviennent disponibles.
/// Jamais persisté (comme le yolo) : un redémarrage ramène la session en exécution normale.
async fn set_plan_mode(
    layer: Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
) -> Result<Value, RpcError> {
    let bad = || RpcError::new(INVALID_CONFIG_VALUE, "plan_mode must be on or off");
    let on = match p.get("value") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "true" | "yes" => true,
            "0" | "off" | "false" | "no" | "" => false,
            _ => return Err(bad()),
        },
        _ => return Err(bad()),
    };
    if opt_string(p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set plan_mode requires a live session",
        ));
    }
    let session = layer.resolve(p).await?;
    if !layer.plan_modes.set(&session.stored_id, on) {
        return Err(RpcError::new(
            INVALID_CONFIG_VALUE,
            "too many sessions are in plan mode",
        ));
    }
    broadcast_info(&layer, &session).await;
    Ok(json!({"key": "plan_mode", "value": on, "scope": "session"}))
}

/// `config.set fan_out` : ce que l'agent peut faire de la session (`on`, `off`, `1`, `0`, un booléen) :
/// disperser un travail entre beaucoup de sous-agents (voir `crate::fan_out`). Persisté avec la session.
async fn set_fan_out(
    layer: Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
) -> Result<Value, RpcError> {
    let on = match p.get("value") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "true" | "yes" => Some(true),
            "0" | "off" | "false" | "no" | "" => Some(false),
            _ => None,
        },
        _ => None,
    }
    .ok_or_else(|| RpcError::new(INVALID_CONFIG_VALUE, "fan_out must be on or off"))?;
    if opt_string(p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set fan_out requires a live session",
        ));
    }
    if on && layer.fan_out().is_none() {
        return Err(RpcError::new(
            INVALID_CONFIG_VALUE,
            "the fan-out is off on this server (tools, or delegation.fan_out.enabled)",
        ));
    }
    let session = layer.resolve(p).await?;
    let id = SessionId(session.stored_id.clone());
    layer
        .store
        .set_session_fan_out(&id, on)
        .await
        .map_err(store_error)?;
    broadcast_info(&layer, &session).await;
    Ok(json!({"key": "fan_out", "value": on, "scope": "session"}))
}

/// `config.set fast` : le mode rapide d'UNE session vivante (`on`, `off`, `fast`, `normal`, un
/// booléen). Persisté avec la session. Il n'agit que si le modèle déclare un `fast_tier` : sinon rien
/// n'est envoyé de plus et la réponse le dit (`supported: false`).
async fn set_fast(
    layer: Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
) -> Result<Value, RpcError> {
    let on = match p.get("value") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "true" | "yes" | "fast" => true,
            "0" | "off" | "false" | "no" | "normal" | "" => false,
            _ => {
                return Err(RpcError::new(
                    INVALID_CONFIG_VALUE,
                    "fast must be on, off, fast or normal",
                ))
            }
        },
        _ => {
            return Err(RpcError::new(
                INVALID_CONFIG_VALUE,
                "fast must be on or off",
            ))
        }
    };
    if opt_string(p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set fast requires a live session",
        ));
    }
    let session = layer.resolve(p).await?;
    let id = SessionId(session.stored_id.clone());
    layer
        .store
        .set_session_fast(&id, on)
        .await
        .map_err(store_error)?;
    let model = layer
        .store
        .get_session(&id)
        .await
        .map_err(store_error)?
        .model;
    let supported = layer
        .mcfg()
        .effective_models()
        .get(&model)
        .is_some_and(|m| m.fast_tier.is_some());
    broadcast_info(&layer, &session).await;
    Ok(json!({
        "key": "fast",
        "value": if on { "fast" } else { "normal" },
        "scope": "session",
        "supported": supported,
    }))
}

/// Words `config.set yolo` understands (upstream `_BOOL_WORDS`). Anything else is refused: a typo
/// must never turn the bypass on (upstream toggles on an unknown word; here it is an error).
fn yolo_word(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "true" | "yes" => Some(true),
            "0" | "off" | "false" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// `config.set yolo` : le yolo d'UNE session vivante. Les cartes de `shell_exec`, `write_file` et
/// `patch_file` sont sautées, SAUF le plancher (hardline et `approvals.deny`, voir
/// `neo_core::approval`). L'état vit dans le registre de sessions : jamais persisté (un
/// redémarrage l'efface, l'app le ré-affirme), effacé à la suppression de la session. Le yolo
/// n'a pas d'effet sur les runs sans humain (cron, Kanban). `scope: "global"` (qui changerait
/// `approvals.mode`) est refusé : ce réglage est un fichier à éditer à la main.
async fn set_yolo(
    layer: Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
) -> Result<Value, RpcError> {
    let on = p
        .get("value")
        .and_then(yolo_word)
        .ok_or_else(|| RpcError::new(INVALID_CONFIG_VALUE, "invalid yolo value (use 1 or 0)"))?;
    if matches!(p.get("scope"), Some(Value::String(s)) if s.trim().eq_ignore_ascii_case("global")) {
        return Err(RpcError::new(
            INVALID_CONFIG_VALUE,
            "yolo scope=global is not supported: approvals.mode is set in config.yaml",
        ));
    }
    if opt_string(p, "session_id")?.is_none() {
        return Err(RpcError::new(
            NEEDS_SESSION,
            "config.set yolo requires a live session",
        ));
    }
    let session = layer.resolve(p).await?;
    if !layer.registry.set_yolo(&session.stored_id, on) {
        return Err(RpcError::new(
            INVALID_CONFIG_VALUE,
            "too many sessions are in yolo mode; turn one off first",
        ));
    }
    // Les clients attachés voient le nouvel état tout de suite (comme upstream `_emit_session_info`).
    if let Ok(rec) = layer
        .store
        .get_session(&SessionId(session.stored_id.clone()))
        .await
    {
        layer.activate_policy(&rec).await;
        let since = layer.registry.running_since(&session.runtime_id);
        let info = layer.info(&rec, since.is_some(), since).await;
        layer
            .registry
            .broadcast(&session.runtime_id, "session.info", info);
    }
    Ok(json!({
        "key": "yolo",
        "value": if on { "1" } else { "0" },
        "scope": "session",
    }))
}

/// Recorded `aliases` of the `custom` provider.
const ALIASES: [&str; 5] = [
    "custom",
    "custom endpoint",
    "custom-endpoint",
    "custom:custom",
    "custom:custom-endpoint",
];

pub(super) async fn model_options(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    // `explicit_only` and `refresh` change nothing: one provider, no catalog.
    let model = match opt_string(&p, "session_id")? {
        Some(_) => {
            let s = layer.resolve(&p).await?;
            layer
                .store
                .get_session(&SessionId(s.stored_id.clone()))
                .await
                .map_err(store_error)?
                .model
        }
        None => layer.model.clone(),
    };
    Ok(json!({
        "providers": [{
            "slug": "custom",
            "name": "Custom endpoint",
            "is_current": true,
            "is_user_defined": true,
            "models": [model],
            "total_models": 1,
            "source": "model-config",
            "api_url": layer.base_url,
            "native_catalog_empty": false,
            "authenticated": true,
            "capabilities": { model.clone(): { "fast": layer.mcfg().effective_models().get(&model).is_some_and(|m| m.fast_tier.is_some()), "reasoning": true } },
            "featured_models": [],
            "aliases": ALIASES,
        }],
        "model": model,
        "provider": "custom",
    }))
}
