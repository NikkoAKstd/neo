//! Mods d'interface (`/api/dashboard/mods`, `/api/dashboard/agent-plugins/{nom}/mod*`). Toutes authentifient
//! d'abord. Voir `crate::plugins::mods` (validation), `crate::plugins::mod_state` (consentement, hooks ajoutés).
//!
//! - `GET /api/dashboard/mods` : mods des plugins ACTIFS, validés.
//! - `GET …/{nom}/mod` : la vue validée d'un plugin installé, actif ou non (aperçu, fiche) avec l'état de ce que
//!   l'humain a accordé (`panels_consented`, `hooks[].approved`).
//! - `POST|DELETE …/{nom}/mod/panels/consent` : accorde ou retire l'exécution des panneaux (code dans le
//!   navigateur), liée à l'empreinte du plugin.
//! - `GET …/{nom}/mod/panels/{id}` : `{title, data, html}`, seulement pour un plugin ACTIF dont les panneaux
//!   sont consentis ; la page est vérifiée (autonome, bornée, sans lien).
//! - `POST|DELETE …/{nom}/mod/hooks/{index}` : ajoute ou retire un hook PROPOSÉ (le texte vient du manifeste,
//!   pas de la requête) ; il prend effet au redémarrage du serveur, comme `hooks.*`.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::plugins::{detail, loaded, service, valid};
use super::skills::authed;
use crate::app::AppState;
use crate::plugins::manifest::ModFiles;
use crate::plugins::{mod_state, mods, Status};

/// La vue d'un mod, avec ce que l'humain a accordé.
fn decorated(root: &std::path::Path, name: &str, f: &ModFiles) -> Value {
    let mut v = mods::view(name, &root.join(name), f);
    v["panels_consented"] = json!(!f.panels.is_empty() && mod_state::panels_consented(root, name));
    if let Some(list) = v["hooks"].as_array_mut() {
        for (h, d) in list.iter_mut().zip(&f.hooks) {
            h["approved"] = json!(mod_state::hook_approved(root, name, d));
        }
    }
    v
}

/// `GET /api/dashboard/mods`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(svc) = service(&app) else {
        return Json(json!({"mods": []})).into_response();
    };
    let l = loaded(&svc).await;
    let root = svc.root();
    let out: Vec<Value> = l
        .rows
        .iter()
        .filter(|r| r.status == Status::Enabled)
        .filter_map(|r| {
            let f = &r.manifest.as_ref()?.mod_files;
            (!f.is_empty()).then(|| decorated(&root, &r.name, f))
        })
        .collect();
    Json(json!({"mods": out})).into_response()
}

async fn mod_of(
    app: &AppState,
    name: &str,
) -> Result<
    (
        std::sync::Arc<crate::plugins::service::PluginService>,
        ModFiles,
        bool,
    ),
    Response,
> {
    let Some(svc) = service(app).filter(|_| valid(name)) else {
        return Err(detail(StatusCode::NOT_FOUND, "no such plugin"));
    };
    let l = loaded(&svc).await;
    let found = l
        .rows
        .iter()
        .find(|r| r.name == name)
        .and_then(|r| {
            r.manifest
                .as_ref()
                .map(|m| (m.mod_files.clone(), r.status == Status::Enabled))
        })
        .filter(|(f, _)| !f.is_empty());
    match found {
        Some((f, active)) => Ok((svc, f, active)),
        None => Err(detail(
            StatusCode::NOT_FOUND,
            "this plugin has no interface mod",
        )),
    }
}

/// `GET /api/dashboard/agent-plugins/{name}/mod`
pub(super) async fn one(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    match mod_of(&app, &name).await {
        Ok((svc, f, _)) => Json(decorated(&svc.root(), &name, &f)).into_response(),
        Err(r) => r,
    }
}

/// `POST …/mod/panels/consent`
pub(super) async fn consent(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let (svc, f, _) = match mod_of(&app, &name).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if f.panels.is_empty() {
        return detail(StatusCode::NOT_FOUND, "this mod has no panel");
    }
    let root = svc.root();
    let n = name.clone();
    match tokio::task::spawn_blocking(move || mod_state::grant_panels(&root, &n)).await {
        Ok(Ok(())) => Json(json!({"ok": true, "panels_consented": true})).into_response(),
        Ok(Err(m)) => detail(StatusCode::CONFLICT, m),
        Err(_) => detail(StatusCode::CONFLICT, "aborted"),
    }
}

/// `DELETE …/mod/panels/consent`
pub(super) async fn revoke(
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
    match tokio::task::spawn_blocking(move || mod_state::revoke_panels(&root, &name)).await {
        Ok(Ok(())) => Json(json!({"ok": true, "panels_consented": false})).into_response(),
        Ok(Err(m)) => detail(StatusCode::CONFLICT, m),
        Err(_) => detail(StatusCode::CONFLICT, "aborted"),
    }
}

/// `GET …/mod/panels/{id}`
pub(super) async fn panel(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((name, id)): Path<(String, String)>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let (svc, f, active) = match mod_of(&app, &name).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let Some(p) = f.panels.iter().find(|p| p.id == id).cloned() else {
        return detail(StatusCode::NOT_FOUND, "no such panel");
    };
    if !active {
        return detail(StatusCode::FORBIDDEN, "the plugin is not active");
    }
    let root = svc.root();
    let n = name.clone();
    let consented = tokio::task::spawn_blocking(move || mod_state::panels_consented(&root, &n))
        .await
        .unwrap_or(false);
    if !consented {
        return detail(
            StatusCode::FORBIDDEN,
            "panels need your consent (Settings › Plugins)",
        );
    }
    let dir = svc.root().join(&name);
    let p2 = p.clone();
    match tokio::task::spawn_blocking(move || mods::panel_html(&dir, &p2)).await {
        Ok(Ok(html)) => {
            Json(json!({"title": p.title, "data": p.data, "html": html})).into_response()
        }
        Ok(Err(m)) => detail(StatusCode::UNPROCESSABLE_ENTITY, m),
        Err(_) => detail(StatusCode::UNPROCESSABLE_ENTITY, "aborted"),
    }
}

async fn hook_change(
    app: AppState,
    headers: HeaderMap,
    name: String,
    index: usize,
    add: bool,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let (svc, f, _) = match mod_of(&app, &name).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let Some(decl) = f.hooks.get(index).cloned() else {
        return detail(StatusCode::NOT_FOUND, "no such proposed hook");
    };
    let root = svc.root();
    let n = name.clone();
    let r = tokio::task::spawn_blocking(move || {
        if add {
            mod_state::approve_hook(&root, &n, &decl)
        } else {
            mod_state::remove_hook(&root, &n, &decl)
        }
    })
    .await;
    match r {
        Ok(Ok(())) => {
            Json(json!({"ok": true, "approved": add, "restart_required": true})).into_response()
        }
        Ok(Err(m)) => detail(StatusCode::CONFLICT, m),
        Err(_) => detail(StatusCode::CONFLICT, "aborted"),
    }
}

/// `POST …/mod/hooks/{index}`
pub(super) async fn hook_add(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((name, index)): Path<(String, usize)>,
) -> Response {
    hook_change(app, headers, name, index, true).await
}

/// `DELETE …/mod/hooks/{index}`
pub(super) async fn hook_remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((name, index)): Path<(String, usize)>,
) -> Response {
    hook_change(app, headers, name, index, false).await
}
