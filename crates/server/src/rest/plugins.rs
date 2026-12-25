//! Routes de plugins lues par l'app (`/api/dashboard/agent-plugins*`, `plugins/hub`,
//! `plugins/catalog`, `plugin-providers`). Toutes authentifient d'abord.
//!
//! - ACTIVATION : `POST …/{nom}/enable|disable` écrivent l'état d'activation de l'app
//!   (`plugins/app-state.json`, jamais `config.yaml`), sous `plugins.app_activation` (défaut vrai ;
//!   faux : 403). Un plugin épinglé par `plugins.enabled` ne se désactive pas ici (409). Garde-fous :
//!   quarantaine, scan `dangerous`, manifeste invalide, dépendances. Skills et MCP sont rechargés
//!   aussitôt ; les sessions déjà ouvertes gardent leurs outils figés.
//! - L'installation, la mise à jour et la désinstallation exigent `plugins.install.enabled`
//!   (fermé par défaut) ; un plugin installé arrive DÉSACTIVÉ.
//! - Aucune réponse ne contient de chemin d'hôte ni de texte d'erreur réseau brut.

use axum::body::{to_bytes, Body};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::skills::authed;
use super::RestError;
use crate::app::AppState;
use crate::plugins::service::{PluginService, ToggleError};
use crate::plugins::view::{catalog_json, git_installed, row_json_git};
use crate::skills_hub::HubError;

const MAX_BODY: usize = 16 * 1024;

pub(super) fn service(app: &AppState) -> Option<std::sync::Arc<PluginService>> {
    app.sessions
        .extensions
        .as_ref()
        .map(|e| e.plugins().clone())
}

pub(super) fn detail(status: StatusCode, msg: impl Into<String>) -> Response {
    RestError::Detail(status, msg.into()).into_response()
}

fn hub_error(e: &HubError) -> Response {
    let status = match e {
        HubError::Disabled(_) | HubError::Blocked { .. } => StatusCode::FORBIDDEN,
        HubError::NotFound(_) => StatusCode::NOT_FOUND,
        HubError::Invalid(_) => StatusCode::BAD_REQUEST,
        HubError::Conflict(_) => StatusCode::CONFLICT,
        HubError::Network(_) => StatusCode::BAD_GATEWAY,
    };
    detail(status, e.message())
}

pub(super) async fn body_json(req: Request<Body>) -> Result<Value, Response> {
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"))?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| detail(StatusCode::UNPROCESSABLE_ENTITY, "invalid JSON body"))
}

pub(super) fn valid(name: &str) -> bool {
    neo_store::plugins_config::valid_plugin_slug(name)
}

pub(super) async fn loaded(svc: &std::sync::Arc<PluginService>) -> crate::plugins::Loaded {
    let s = svc.clone();
    tokio::task::spawn_blocking(move || s.load_now())
        .await
        .unwrap_or_default()
}

/// `GET /api/dashboard/plugins/hub` -> `{plugins: [...]}`.
pub(super) async fn hub(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app) else {
        return Json(json!({"plugins": []})).into_response();
    };
    let removable = svc.install_enabled();
    let l = loaded(&svc).await;
    let git = git_installed(&svc.root());
    let rows: Vec<Value> = l
        .rows
        .iter()
        .map(|r| row_json_git(r, removable, &git))
        .collect();
    Json(json!({"plugins": rows})).into_response()
}

/// `GET /api/dashboard/plugins/catalog` -> `{entries: [...]}` ; vide (`supported: false`) quand
/// l'installation est fermée ou qu'aucune source n'est déclarée.
pub(super) async fn catalog(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app).filter(|s| s.install_enabled()) else {
        return Json(json!({"entries": [], "supported": false})).into_response();
    };
    match svc.catalog().await {
        Ok(rows) => Json(json!({
            "entries": rows.iter().map(catalog_json).collect::<Vec<_>>(),
            "supported": true,
        }))
        .into_response(),
        Err(e) => hub_error(&e),
    }
}

/// `GET /api/dashboard/plugin-providers` : ce que le serveur sait du fournisseur de mémoire.
pub(super) async fn providers(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let (memory, available) = crate::extensions::memory_provider_summary(&app);
    Json(json!({
        "supported": false,
        "memory_provider": memory,
        "memory_providers": available,
        "context_engine": "",
        "context_engines": [],
    }))
    .into_response()
}

/// `PUT /api/dashboard/plugin-providers` : le choix du fournisseur est un réglage humain
/// (`memory.provider`, plancher de l'outil `config`) : refusé avec cette raison.
pub(super) async fn set_providers(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    detail(
        StatusCode::FORBIDDEN,
        "providers are chosen by editing memory.provider in config.yaml (restart required)",
    )
}

/// `GET /api/dashboard/agent-plugins/{name}`
pub(super) async fn get_one(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app).filter(|_| valid(&name)) else {
        return detail(StatusCode::NOT_FOUND, "no such plugin");
    };
    let removable = svc.install_enabled();
    let l = loaded(&svc).await;
    let Some(r) = l.rows.iter().find(|r| r.name == name) else {
        return detail(StatusCode::NOT_FOUND, "no such plugin");
    };
    let mut v = row_json_git(r, removable, &git_installed(&svc.root()));
    let servers: Vec<Value> = r
        .manifest
        .iter()
        .flat_map(|m| m.mcp_servers.iter())
        .map(|(k, e)| {
            json!({
                "name": crate::plugins::mcp_name(&r.name, k),
                "transport": if e.url.is_some() { "http" } else { "stdio" },
                "url": e.url.as_deref().map(crate::extensions::mcp::shown_url),
                "require_approval": true,
            })
        })
        .collect();
    v["mcp_servers"] = json!(servers);
    Json(v).into_response()
}

fn toggle_error(e: &ToggleError) -> Response {
    let status = match e {
        ToggleError::Closed(_) | ToggleError::Refused(_) => StatusCode::FORBIDDEN,
        ToggleError::NotFound(_) => StatusCode::NOT_FOUND,
        ToggleError::Conflict(_) => StatusCode::CONFLICT,
    };
    detail(status, e.message())
}

async fn toggle(app: AppState, headers: HeaderMap, name: String, enable: bool) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app) else {
        return detail(StatusCode::FORBIDDEN, "plugins are not available");
    };
    let out = match svc.app_set_enabled(&name, enable).await {
        Ok(o) => o,
        Err(e) => return toggle_error(&e),
    };
    // Prise en compte immédiate : le catalogue de skills et les serveurs MCP des plugins. Ce
    // qu'on ne peut pas appliquer à chaud est dit (`restart_required`), jamais passé sous silence.
    let mut restart = false;
    let mut notes: Vec<&str> = Vec::new();
    if let Some(ext) = app.sessions.extensions.as_ref() {
        if out.skills_changed {
            ext.reload_skills().await;
        }
        if out.mcp_changed {
            match ext.mcp() {
                Some(m) => {
                    if m.reload().await.is_err() {
                        restart = true;
                        notes.push("MCP servers could not be reloaded");
                    }
                }
                None => {
                    restart = true;
                    notes.push("MCP servers are not managed by this server instance");
                }
            }
        }
    } else if out.skills_changed || out.mcp_changed {
        restart = true;
    }
    let mut note = if out.unchanged {
        "nothing to change".to_owned()
    } else {
        "applied now; sessions already open keep their frozen tools until they are recreated"
            .to_owned()
    };
    for n in notes {
        note = format!("{note}; {n}: restart the server to apply them");
    }
    Json(json!({
        "ok": true,
        "plugin_name": out.name,
        "name": out.name,
        "enabled": out.enabled,
        "enabled_by": out.enabled_by.map(|b| b.as_str()),
        "unchanged": out.unchanged,
        "restart_required": restart,
        "skills_reloaded": out.skills_changed,
        "mcp_reloaded": out.mcp_changed && !restart,
        "inactive_dependents": out.inactive_dependents,
        "scan_verdict": out.scan_verdict,
        "note": note,
    }))
    .into_response()
}

/// `POST …/{name}/enable`
pub(super) async fn enable(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    toggle(app, headers, name, true).await
}

/// `POST …/{name}/disable`
pub(super) async fn disable(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    toggle(app, headers, name, false).await
}

fn outcome(i: &crate::plugins::service::Installed) -> Value {
    json!({
        "ok": true,
        "plugin_name": i.name,
        "identifier": i.identifier,
        "version": i.version,
        "missing_env": i.missing_env,
        // Installé désactivé : rien à recharger tant qu'un humain ne l'a pas activé.
        "restart_required": false,
        "enabled": false,
        "unchanged": i.unchanged,
        "note": "installed disabled: activate it from the app (or list it in plugins.enabled in config.yaml)",
    })
}

/// `POST /api/dashboard/agent-plugins/install {identifier, catalog_name, enable}`
pub(super) async fn install(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app) else {
        return detail(StatusCode::FORBIDDEN, "plugins are not available");
    };
    let body = match body_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    // `enable` est ignoré : l'installation n'active jamais.
    let id = body.get("identifier").and_then(Value::as_str).unwrap_or("");
    let identifier = if !id.is_empty() {
        id.to_owned()
    } else if let Some(n) = body
        .get("catalog_name")
        .and_then(Value::as_str)
        .filter(|n| valid(n))
    {
        match svc.resolve_name(n).await {
            Ok(i) => i,
            Err(e) => return hub_error(&e),
        }
    } else {
        return detail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "identifier or catalog_name is required",
        );
    };
    match svc.install(&identifier, false).await {
        Ok(i) => Json(outcome(&i)).into_response(),
        Err(e) => hub_error(&e),
    }
}

/// `POST /api/dashboard/agent-plugins/{name}/update {accept_capabilities?}`
pub(super) async fn update(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app).filter(|_| valid(&name)) else {
        return detail(StatusCode::NOT_FOUND, "no such plugin");
    };
    let root = svc.root();
    let n = name.clone();
    let lock = tokio::task::spawn_blocking(move || crate::plugins::PluginLock::read(&root))
        .await
        .unwrap_or_else(|_| Err("aborted".into()));
    let ident = match lock {
        Ok(l) => match l.installed.get(&n) {
            Some(e) => e.identifier.clone(),
            None => {
                return detail(
                    StatusCode::NOT_FOUND,
                    "this plugin was not installed from a source",
                )
            }
        },
        Err(m) => return detail(StatusCode::CONFLICT, m),
    };
    match svc.install(&ident, true).await {
        Ok(i) => Json(outcome(&i)).into_response(),
        Err(e) => hub_error(&e),
    }
}

#[derive(serde::Deserialize, Default)]
pub(super) struct RemoveQuery {
    #[serde(default)]
    force: bool,
}

/// `DELETE /api/dashboard/agent-plugins/{name}[?force=true]` : `force` supprime tout ce qui porte ce
/// nom (dossier, enregistrement, verrou, activation, config), même si le plugin n'est plus reconnu.
pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Query(q): Query<RemoveQuery>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app).filter(|_| valid(&name)) else {
        return detail(StatusCode::NOT_FOUND, "no such plugin");
    };
    let done = if q.force {
        svc.force_remove(&name).await
    } else {
        svc.uninstall(&name).await
    };
    match done {
        Ok(()) => Json(json!({"ok": true, "restart_required": true})).into_response(),
        Err(e) => hub_error(&e),
    }
}
