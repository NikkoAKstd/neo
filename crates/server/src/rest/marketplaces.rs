//! Marketplaces de plugins (`/api/dashboard/marketplaces*`) : parcourir les catalogues (Hermes Agent, Claude
//! Code, sources de l'utilisateur) et en installer une entrée. Toutes authentifient d'abord. Voir
//! `crate::plugins::marketplace` pour les formats, la confiance et ce que l'installation garantit.
//!
//! - `GET    /api/dashboard/marketplaces` : `{install_enabled, marketplaces: [...]}`.
//! - `POST   /api/dashboard/marketplaces {label, format, repo | url, ref?}` : ajoute une source
//!   (jamais vérifiée) ; `DELETE …/{id}` la retire (les intégrées restent).
//! - `GET    …/{id}/plugins?q=&tier=&category=&refresh=&offset=&limit=` : entrées filtrées.
//! - `POST   …/{id}/install {name, confirm_unverified?, accept_caution?}` : installe, DÉSACTIVÉ. Un verdict `caution`
//!   répond 409 avec `scan.findings` ; renvoyer avec `accept_caution: true` après lecture. `dangerous` : jamais.
//!
//! Aucune réponse ne contient de chemin d'hôte ni de texte d'erreur réseau brut.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::plugins::{body_json, detail, service};
use super::skills::authed;
use crate::app::AppState;
use crate::plugins::marketplace::{Entry, Format, Install, MpError, Source, Tier};

const DEFAULT_LIMIT: usize = 60;
const MAX_LIMIT: usize = 200;

fn error(e: &MpError) -> Response {
    // Verdict `caution` : les constats accompagnent le refus, pour que l'humain décide en connaissance de cause.
    if let MpError::Caution(msg, findings) = e {
        return (
            StatusCode::CONFLICT,
            Json(json!({"detail": msg, "scan": {"verdict": "caution", "findings": findings}})),
        )
            .into_response();
    }
    let status = match e {
        MpError::Closed(_) => StatusCode::FORBIDDEN,
        MpError::Invalid(_) => StatusCode::BAD_REQUEST,
        MpError::NotFound(_) => StatusCode::NOT_FOUND,
        MpError::Conflict(_) | MpError::Caution(..) => StatusCode::CONFLICT,
        MpError::Refused(_) => StatusCode::UNPROCESSABLE_ENTITY,
        MpError::Network(_) => StatusCode::BAD_GATEWAY,
    };
    detail(status, e.message())
}

fn source_json(s: &Source) -> Value {
    json!({
        "id": s.id,
        "label": s.label,
        "format": s.format.as_str(),
        "builtin": s.builtin,
        "verified": s.builtin,
        "origin": s.origin(),
    })
}

fn entry_json(e: &Entry, installed: bool) -> Value {
    let (mut installable, mut reason, pinned) = match &e.install {
        Install::Git { sha, .. } => (true, Value::Null, sha.is_some()),
        Install::Unsupported(why) => (false, json!(why), false),
    };
    // Le plugin demande une version de Neo que celle-ci n'a pas : l'installeur le refuserait.
    if let Some(why) =
        neo_plugins::requires_neo_error(&e.requires_neo, neo_plugins::running_neo_version())
    {
        installable = false;
        reason = json!(why);
    }
    json!({
        "name": e.name,
        "description": e.description,
        "category": e.category,
        "version": e.version,
        "tier": e.tier.as_str(),
        "author": e.author,
        "homepage": e.homepage,
        "installable": installable,
        "unsupported_reason": reason,
        "pinned": pinned,
        "installed": installed,
    })
}

/// Noms des dossiers déjà présents dans le stock de plugins.
fn installed_names(root: &std::path::Path) -> std::collections::BTreeSet<String> {
    std::fs::read_dir(root)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// `GET /api/dashboard/marketplaces`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app) else {
        return Json(json!({"install_enabled": false, "marketplaces": []})).into_response();
    };
    match svc.marketplaces().sources() {
        Ok(v) => Json(json!({
            "install_enabled": svc.marketplaces().install_enabled(),
            "marketplaces": v.iter().map(source_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => error(&e),
    }
}

/// `POST /api/dashboard/marketplaces {label, format, repo | url, ref?}`
pub(super) async fn add(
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
    let text = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned()
    };
    let format = match text("format").as_str() {
        "hermes" => Format::Hermes,
        "" | "claude" => Format::Claude,
        _ => return detail(StatusCode::BAD_REQUEST, "format: `hermes` or `claude`"),
    };
    let label = text("label");
    // L'identifiant se déduit du nom affiché : `[a-z0-9-]`.
    let mut id: String = label
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    id.truncate(32);
    let id = id.trim_matches('-').to_owned();
    let git_ref = Some(text("ref"))
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "main".into());
    let source = Source {
        id,
        label,
        format,
        repo: text("repo"),
        git_ref,
        url: text("url"),
        builtin: false,
    };
    match svc.marketplaces().add(source).await {
        Ok(s) => (StatusCode::CREATED, Json(source_json(&s))).into_response(),
        Err(e) => error(&e),
    }
}

/// `DELETE /api/dashboard/marketplaces/{id}`
pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app) else {
        return detail(StatusCode::NOT_FOUND, "no such marketplace");
    };
    match svc.marketplaces().remove(&id).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => error(&e),
    }
}

#[derive(Deserialize)]
pub(super) struct PluginsQuery {
    q: Option<String>,
    tier: Option<String>,
    category: Option<String>,
    refresh: Option<bool>,
    offset: Option<usize>,
    limit: Option<usize>,
}

/// `GET /api/dashboard/marketplaces/{id}/plugins`
pub(super) async fn plugins(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<PluginsQuery>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app) else {
        return detail(StatusCode::NOT_FOUND, "no such marketplace");
    };
    let all = match svc
        .marketplaces()
        .entries(&id, q.refresh.unwrap_or(false))
        .await
    {
        Ok(v) => v,
        Err(e) => return error(&e),
    };
    let needle = q.q.as_deref().unwrap_or("").trim().to_lowercase();
    let tier = q.tier.as_deref().unwrap_or("");
    let category = q.category.as_deref().unwrap_or("");
    let matches: Vec<&Entry> = all
        .iter()
        .filter(|e| tier.is_empty() || e.tier.as_str() == tier)
        .filter(|e| category.is_empty() || e.category == category)
        .filter(|e| {
            needle.is_empty()
                || e.name.to_lowercase().contains(&needle)
                || e.description.to_lowercase().contains(&needle)
                || e.author.to_lowercase().contains(&needle)
        })
        .collect();
    let mut categories: Vec<&str> = all
        .iter()
        .map(|e| e.category.as_str())
        .filter(|c| !c.is_empty())
        .collect();
    categories.sort_unstable();
    categories.dedup();
    let tiers: serde_json::Map<String, Value> = [
        Tier::Official,
        Tier::Verified,
        Tier::Community,
        Tier::Unverified,
    ]
    .into_iter()
    .map(|t| {
        (
            t.as_str().to_owned(),
            json!(all.iter().filter(|e| e.tier == t).count()),
        )
    })
    .filter(|(_, n)| n.as_u64().unwrap_or(0) > 0)
    .collect();
    let have = installed_names(&svc.root());
    let offset = q.offset.unwrap_or(0);
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    Json(json!({
        "total": matches.len(),
        "offset": offset,
        "categories": categories,
        "tiers": tiers,
        "entries": matches
            .iter()
            .skip(offset)
            .take(limit)
            .map(|e| entry_json(e, have.contains(&e.name)))
            .collect::<Vec<_>>(),
    }))
    .into_response()
}

/// `POST /api/dashboard/marketplaces/{id}/install {name, confirm_unverified?}`
pub(super) async fn install(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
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
    let Some(name) = body.get("name").and_then(Value::as_str) else {
        return detail(StatusCode::UNPROCESSABLE_ENTITY, "name is required");
    };
    let confirm = body
        .get("confirm_unverified")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let accept_caution = body
        .get("accept_caution")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match svc
        .marketplaces()
        .install(&id, name, confirm, accept_caution)
        .await
    {
        Ok(i) => Json(json!({
            "ok": true,
            "name": i.name,
            "revision": i.revision.chars().take(12).collect::<String>(),
            "pinned": i.pinned,
            "warnings": i.warnings,
            // Jamais activé par l'installation.
            "enabled": false,
        }))
        .into_response(),
        Err(e) => error(&e),
    }
}
