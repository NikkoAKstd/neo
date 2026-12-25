//! `skills.reload {session_id?, profile?}`: rescans the skills directory, replaces the shared
//! catalogue and answers the real delta (recorded: `skills.jsonl:43-47`, with `commands` equal
//! to the total). The sessions already open keep the prompt and tools frozen at their
//! creation: only the sessions created afterwards see the new catalogue.

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use serde_json::{json, Value};

use super::{invalid_params, opt_string, params_object, SessionLayer};
use crate::extensions::mcp::{McpService, TestOutcome};
use crate::rest::mcp_shape::{rest_row, shown};
use crate::ws::Ctx;

/// Appended to the recorded text: a reload never changes a running session.
const APPLIES_LATER: &str = "Changes apply to new sessions.";

fn listing(title: &str, items: &[(String, String)]) -> String {
    let mut out = format!("{title}:");
    for (name, _) in items {
        out.push_str("\n  - ");
        out.push_str(name);
    }
    out
}

pub(super) async fn reload(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    // Both are accepted and ignored: one profile, and a reload is global.
    opt_string(&p, "session_id")?;
    match opt_string(&p, "profile")?.as_deref() {
        None | Some("default") | Some("all") => {}
        Some(_) => return Err(invalid_params("unknown profile")),
    }
    let (diff, total) = match &layer.extensions {
        Some(ext) => {
            let r = ext.reload_skills().await;
            (r.diff, r.total)
        }
        None => Default::default(),
    };
    let mut parts = vec!["Reloading skills...".to_owned()];
    if diff.added.is_empty() && diff.removed.is_empty() {
        parts.push("No new skills detected.".to_owned());
    }
    if !diff.added.is_empty() {
        parts.push(listing("Added skills", &diff.added));
    }
    if !diff.removed.is_empty() {
        parts.push(listing("Removed skills", &diff.removed));
    }
    parts.push(format!("{total} skill(s) available"));
    parts.push(APPLIES_LATER.to_owned());
    let pair = |l: &[(String, String)]| -> Vec<Value> {
        l.iter()
            .map(|(n, d)| json!({ "name": n, "description": d }))
            .collect()
    };
    Ok(json!({
        "output": parts.join("\n"),
        "result": {
            "added": pair(&diff.added),
            "removed": pair(&diff.removed),
            "unchanged": diff.unchanged,
            "total": total,
            "commands": total,
        },
    }))
}

// ------------------------------------------------------------------ MCP

/// `mcp.servers.test` without `name` / with an unknown one (recorded, `mcp_rpc.jsonl:16, 20`).
const NAME_REQUIRED: i64 = 4063;
const SERVER_NOT_FOUND: i64 = 4064;

fn check_profile(p: &serde_json::Map<String, Value>) -> Result<(), RpcError> {
    match opt_string(p, "profile")?.as_deref() {
        None | Some("default") | Some("all") => Ok(()),
        Some(_) => Err(invalid_params("unknown profile")),
    }
}

fn mcp(layer: &SessionLayer) -> Result<Arc<McpService>, RpcError> {
    layer
        .extensions
        .as_ref()
        .and_then(|e| e.mcp().cloned())
        .ok_or_else(|| RpcError::new(codes::INTERNAL, "MCP is not available"))
}

/// `mcp.servers.list {profile?}` : la ligne REST, `env` en noms, `oauth_tokens_present:null`
/// (`mcp_rpc.jsonl:8`).
pub(super) async fn mcp_list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    check_profile(&params_object(&params)?)?;
    let rows = mcp(&layer)?.rows().await;
    let servers: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut v = rest_row(r);
            v["env"] = json!(r.env.iter().map(|(k, _)| k).collect::<Vec<_>>());
            v["oauth_tokens_present"] = Value::Null;
            v
        })
        .collect();
    Ok(json!({ "servers": servers }))
}

/// `mcp.servers.test {name, profile?}` (`mcp_rpc.jsonl:11-20`).
pub(super) async fn mcp_test(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    check_profile(&p)?;
    let Some(name) = opt_string(&p, "name")?.filter(|n| !n.is_empty()) else {
        return Err(RpcError::new(NAME_REQUIRED, "name required"));
    };
    match mcp(&layer)?.test(&name).await {
        TestOutcome::Unknown => Err(RpcError::new(
            SERVER_NOT_FOUND,
            format!("server '{}' not found", shown(&name)),
        )),
        TestOutcome::Ok(tools) => Ok(json!({
            "ok": true,
            "tools": tools
                .iter()
                .map(|t| json!({ "name": t.name, "description": t.description }))
                .collect::<Vec<_>>(),
            "prompts": 0,
            "resources": 0,
            "oauth_needed": false,
            "oauth_tokens_present": null,
        })),
        TestOutcome::Failed(error) => Ok(json!({
            "ok": false,
            "error": error,
            "tools": [],
            "oauth_needed": false,
            "oauth_tokens_present": null,
        })),
    }
}

/// `mcp.catalog {profile?}` : le catalogue intégré, dans la forme lue par l'app.
pub(super) async fn mcp_catalog(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    check_profile(&params_object(&params)?)?;
    let rows = mcp(&layer)?.rows().await;
    let servers: Vec<Value> = crate::rest::mcp_catalog_entries()
        .iter()
        .map(|x| {
            let row = rows.iter().find(|r| r.name == x.name);
            json!({
                "name": x.name,
                "description": x.description,
                "connector_slug": x.name,
                "installed": row.is_some(),
                "enabled": row.map(|r| r.enabled).unwrap_or(false),
                "requires": x.required_env(),
                "transport": "http",
            })
        })
        .collect();
    Ok(json!({ "servers": servers }))
}

/// `reload.mcp {session_id?, confirm?, always?}` : relit `mcp_servers` de `config.yaml` et
/// répond toujours `reloaded` (pas de porte de confirmation, le prompt d'une
/// session ne se recompose jamais) ; la session courante garde ses outils figés.
pub(super) async fn reload_mcp(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    opt_string(&p, "session_id")?;
    let rev = mcp(&layer)?
        .reload()
        .await
        .map_err(|m| RpcError::new(codes::INTERNAL, m))?;
    Ok(json!({ "status": "reloaded", "loaded_rev": rev }))
}

/// `plugins.manage {action, key?, values?, profile?}` : `list` rend les plugins (forme lue par
/// l'app) ; tout le reste est refusé proprement (l'activation et les réglages sont humains).
pub(super) async fn plugins_manage(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let action = opt_string(&p, "action")?.unwrap_or_else(|| "list".into());
    let svc = layer.extensions.as_ref().map(|e| e.plugins().clone());
    match action.as_str() {
        "list" => {
            let Some(svc) = svc else {
                return Ok(json!({"plugins": []}));
            };
            let removable = svc.install_enabled();
            let git = crate::plugins::view::git_installed(&svc.root());
            let l = tokio::task::spawn_blocking(move || svc.load_now())
                .await
                .unwrap_or_default();
            let rows: Vec<Value> = l
                .rows
                .iter()
                .map(|r| crate::plugins::view::row_json_git(r, removable, &git))
                .collect();
            Ok(json!({"plugins": rows}))
        }
        "settings" => Ok(json!({
            "ok": false,
            "error": "plugin settings are not supported by this server",
        })),
        _ => Ok(json!({
            "ok": false,
            "supported": false,
            "error": "plugins are activated with the app's routes (POST /api/dashboard/agent-plugins/{name}/enable) or plugins.enabled in config.yaml",
        })),
    }
}
