//! L'écran « Mémoire » de hermex : `GET /api/files/read`, `POST /api/files/upload`, `GET /api/memory`
//! et `GET|PUT /api/profiles/{name}/soul`. Formes de `hermes_cli/web_routers/files.py` et de
//! `profiles.py` de hermes-agent ; rien n'a été essayé avec l'app réelle.
//!
//! Hermex ne passe pas par un outil mais par des fichiers : il lit le champ `path` d'une ligne de
//! `profiles.list`, y ajoute `/memories` et lit ou écrit `MEMORY.md` et `USER.md` par
//! `/api/files/read` et `/api/files/upload`. Le serveur ne voit pas les dossiers de l'hôte : ces
//! chemins sont VIRTUELS (`profiles/<nom>/memories/MEMORY.md|USER.md`) et désignent le magasin de
//! mémoire du serveur (`neo_extensions::memory`), avec ses refus (cible désactivée, motif de
//! menace, plafond de caractères). Toute autre route de fichier de ce genre répond 404.
//!
//! Écarts assumés :
//! - La mémoire est UNE pour tout le serveur : `MEMORY.md` et `USER.md` sont les mêmes quel que soit
//!   le profil du chemin (seul le soul est propre à chaque profil).
//! - Le texte lu est celui que l'éditeur de l'app écrit (entrées nettoyées, séparées par `\n§\n`).
//! - Une modification vaut pour les NOUVELLES sessions : le bloc de mémoire est figé à la création.

use axum::body::{to_bytes, Body};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use neo_extensions::memory::{MemoryOp, MemoryRefusal, MemoryTarget};
use neo_store::profiles::RegistryError;
use serde_json::{json, Value};

use super::{Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;
use crate::uploads::decode_data_url;

/// Texte d'un fichier de mémoire qu'on accepte d'écrire (la config limite déjà les caractères).
const MAX_BODY: usize = 1024 * 1024;
/// Dossier virtuel de la mémoire d'un profil, sous le `path` de ce profil.
pub const MEMORIES_DIR: &str = "memories";

fn detail(status: StatusCode, msg: &str) -> RestError {
    RestError::Detail(status, msg.to_owned())
}

fn done(r: Result<Value, RestError>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `profiles/<nom>/memories/MEMORY.md|USER.md` (une `/` en tête est permise) → le fichier visé.
fn target_of(raw: &str) -> Option<MemoryTarget> {
    let path = raw.trim().trim_start_matches('/');
    let mut parts = path.split('/');
    let (root, name, dir, file) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    if root != "profiles" || dir != MEMORIES_DIR || parts.next().is_some() || name.is_empty() {
        return None;
    }
    match file {
        "MEMORY.md" => Some(MemoryTarget::Memory),
        "USER.md" => Some(MemoryTarget::User),
        _ => None,
    }
}

/// Le profil que nomme le chemin doit exister.
fn profile_exists(app: &AppState, raw: &str) -> bool {
    let name = raw
        .trim()
        .trim_start_matches('/')
        .split('/')
        .nth(1)
        .unwrap_or("");
    neo_store::profile::canonical_profile_name(name).is_ok_and(|n| app.sessions.profiles.exists(&n))
}

/// The memory the path names: the profile's own with `memory.per_profile`, else the server's. In `enterprise` mode
/// `USER.md` is that of the login who asks, whoever they are.
fn store_of(
    app: &AppState,
    login: &str,
    raw: &str,
) -> Option<std::sync::Arc<neo_extensions::memory::MemoryStore>> {
    let name = raw
        .trim()
        .trim_start_matches('/')
        .split('/')
        .nth(1)
        .unwrap_or("");
    let profile = neo_store::profile::canonical_profile_name(name).ok()?;
    app.sessions
        .extensions
        .as_ref()?
        .memory_of(&profile, Some(login))
}

fn file_name(t: MemoryTarget) -> &'static str {
    t.file_name()
}

/// `GET /api/files/read?path=` → `{path, name, size, mime_type, data_url}` ; 404 si le chemin n'est
/// pas un fichier de mémoire (l'app lit ce 404 comme « fichier vide »).
pub(super) async fn read(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    done(read_inner(&app, &login, uri.query()))
}

fn read_inner(app: &AppState, login: &str, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let raw = p
        .get("path")
        .ok_or_else(|| RestError::bad_request("path is required"))?;
    let (Some(target), true) = (target_of(raw), profile_exists(app, raw)) else {
        return Err(RestError::not_found("Path not found"));
    };
    let store = store_of(app, login, raw).ok_or_else(|| RestError::not_found("Path not found"))?;
    let text = store
        .read_text(target)
        .map_err(|e| detail(StatusCode::FORBIDDEN, &e.error))?;
    Ok(json!({
        "path": raw.trim(),
        "name": file_name(target),
        "size": text.len(),
        "mime_type": "text/markdown",
        "data_url": format!(
            "data:text/markdown;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
        ),
    }))
}

/// `POST /api/files/upload {path, data_url, overwrite?}` → `{ok, path, name, size}` : remplace le
/// fichier de mémoire. Refus : 400 (texte rejeté ou trop long), 403 (cible désactivée), 404.
pub(super) async fn upload(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    done(upload_inner(&app, &login, req).await)
}

async fn upload_inner(app: &AppState, login: &str, req: Request<Body>) -> Result<Value, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"))?;
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(RestError::bad_request("the body must be a JSON object"));
    };
    let raw = body
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| RestError::bad_request("path is required"))?;
    let url = body
        .get("data_url")
        .and_then(Value::as_str)
        .ok_or_else(|| RestError::bad_request("data_url is required"))?;
    let (Some(target), true) = (target_of(raw), profile_exists(app, raw)) else {
        return Err(RestError::not_found("Path not found"));
    };
    let (_, data) = decode_data_url(url).map_err(RestError::bad_request)?;
    let text = String::from_utf8(data)
        .map_err(|_| RestError::bad_request("the file must be UTF-8 text"))?;
    let store = store_of(app, login, raw).ok_or_else(|| RestError::not_found("Path not found"))?;
    let outcome = tokio::task::spawn_blocking(move || store.replace_all(target, &text))
        .await
        .map_err(|_| RestError::internal())?
        .map_err(refused)?;
    Ok(json!({
        "ok": true,
        "path": raw.trim(),
        "name": file_name(target),
        "entries": outcome.entry_count,
        "usage": outcome.usage,
    }))
}

fn refused(r: MemoryRefusal) -> RestError {
    let status = if r.error.contains("disabled") {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::BAD_REQUEST
    };
    detail(status, &r.error)
}

/// `POST /api/memory/entries {profile?, target: memory|user, content}` → `{ok, usage}`: adds one entry,
/// leaving the others alone (`upload` replaces the whole file).
pub(super) async fn add_entry(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    done(add_inner(&app, &login, req).await)
}

async fn add_inner(app: &AppState, login: &str, req: Request<Body>) -> Result<Value, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"))?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|_| RestError::bad_request("the body must be a JSON object"))?;
    let target = body["target"]
        .as_str()
        .and_then(MemoryTarget::parse)
        .ok_or_else(|| RestError::bad_request("target must be memory or user"))?;
    let content = body["content"]
        .as_str()
        .ok_or_else(|| RestError::bad_request("content is required"))?
        .to_owned();
    let profile = body["profile"].as_str().unwrap_or("default");
    let path = format!("profiles/{profile}/{MEMORIES_DIR}/{}", target.file_name());
    let store = Some(())
        .filter(|_| target_of(&path).is_some() && profile_exists(app, &path))
        .and_then(|_| store_of(app, login, &path))
        .ok_or_else(|| RestError::not_found("Profile not found"))?;
    let add = vec![MemoryOp::Add { content }];
    let outcome = tokio::task::spawn_blocking(move || store.apply(target, add))
        .await
        .map_err(|_| RestError::internal())?
        .map_err(refused)?;
    Ok(json!({"ok": true, "usage": outcome.usage}))
}

/// `GET /api/memory?profile=` → `{active, providers}` : le fournisseur de mémoire en service.
pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let (active, providers) = crate::extensions::memory_provider_summary(&app);
    Json(json!({ "active": active, "providers": providers })).into_response()
}

// ------------------------------------------------------------------ consolidation

fn consolidation_of(
    app: &AppState,
) -> Result<&std::sync::Arc<crate::memory_curator::MemoryCurator>, RestError> {
    app.memory_curator
        .as_ref()
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Memory is not available."))
}

/// `GET /api/memory/consolidation` → `{enabled, interval_days, proposals: [{profile, target,
/// created_at, before, after, summary, stale}]}` : les consolidations proposées, à approuver.
pub(super) async fn consolidation(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    done(consolidation_of(&app).map(|c| {
        let proposals: Vec<Value> = c
            .list()
            .into_iter()
            .map(|(p, stale)| {
                json!({
                    "profile": p.profile, "target": p.target, "created_at": p.created_at,
                    "before": p.before, "after": p.after, "summary": p.summary, "stale": stale,
                })
            })
            .collect();
        json!({
            "enabled": c.enabled(),
            "interval_days": app.config.memory.consolidation.interval_days,
            "proposals": proposals,
        })
    }))
}

/// `POST /api/memory/consolidation/run` → `{reviewed, proposed, skipped, error}` : une revue tout de suite.
pub(super) async fn consolidation_run(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    match consolidation_of(&app) {
        Ok(c) => Json(c.run_cycle().await).into_response(),
        Err(e) => e.into_response(),
    }
}

fn apply_failure(e: crate::memory_curator::ApplyError) -> RestError {
    use crate::memory_curator::ApplyError;
    match e {
        ApplyError::NotFound => detail(StatusCode::NOT_FOUND, "No such proposal."),
        ApplyError::Stale => detail(
            StatusCode::CONFLICT,
            "The memory changed since this proposal was made; it was dropped.",
        ),
        ApplyError::Refused(m) => detail(StatusCode::UNPROCESSABLE_ENTITY, &m),
        ApplyError::Io(_) => RestError::internal(),
    }
}

/// `POST /api/memory/consolidation/{profile}/{target}/approve` : applique (après sauvegarde).
pub(super) async fn consolidation_approve(
    State(app): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let Ok(Path((profile, target))) = path else {
        return detail(StatusCode::NOT_FOUND, "No such proposal.").into_response();
    };
    done(match consolidation_of(&app) {
        Ok(c) => c
            .approve(&profile, &target)
            .await
            .map(|()| json!({"ok": true}))
            .map_err(apply_failure),
        Err(e) => Err(e),
    })
}

/// `POST /api/memory/consolidation/{profile}/{target}/reject` : écarte la proposition.
pub(super) async fn consolidation_reject(
    State(app): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let Ok(Path((profile, target))) = path else {
        return detail(StatusCode::NOT_FOUND, "No such proposal.").into_response();
    };
    done(match consolidation_of(&app) {
        Ok(c) => c
            .reject(&profile, &target)
            .await
            .map(|()| json!({"ok": true}))
            .map_err(apply_failure),
        Err(e) => Err(e),
    })
}

// ------------------------------------------------------------------ soul

fn registry_failure(e: RegistryError) -> RestError {
    match e {
        RegistryError::NotFound(_) => RestError::not_found("Profile does not exist."),
        RegistryError::Io(_) => RestError::internal(),
        other => RestError::bad_request(&other.to_string()),
    }
}

fn canonical(app: &AppState, name: &str) -> Result<String, RestError> {
    match neo_store::profile::canonical_profile_name(name) {
        Ok(n) if app.sessions.profiles.exists(&n) => Ok(n),
        _ => Err(RestError::not_found("Profile does not exist.")),
    }
}

/// `GET /api/profiles/{name}/soul` → `{name, content}` (`content` vide sans soul).
pub(super) async fn soul(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let name = name.map(|Path(s)| s).unwrap_or_default();
    done(canonical(&app, &name).map(|n| {
        let content = app.sessions.profiles.soul(&n).unwrap_or_default();
        json!({ "name": n, "content": content })
    }))
}

/// `PUT /api/profiles/{name}/soul {content}` → `{ok, name}` ; vide : retire le soul.
pub(super) async fn set_soul(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let name = name.map(|Path(s)| s).unwrap_or_default();
    done(set_soul_inner(&app, &name, req).await)
}

async fn set_soul_inner(
    app: &AppState,
    name: &str,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let name = canonical(app, name)?;
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"))?;
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(RestError::bad_request("the body must be a JSON object"));
    };
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| RestError::bad_request("content must be a string"))?
        .to_owned();
    if let Some(why) = crate::backup::secret_in(&content) {
        return Err(RestError::bad_request(&why));
    }
    let registry = app.sessions.profiles.clone();
    let current = registry.soul(&name).unwrap_or_default();
    super::agent_builder::unchanged(&body, json!(current))?;
    let n = name.clone();
    tokio::task::spawn_blocking(move || registry.set_soul(&n, &content))
        .await
        .map_err(|_| RestError::internal())?
        .map_err(registry_failure)?;
    Ok(json!({ "ok": true, "name": name }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_memory_files_of_a_profile_are_named() {
        for (p, t) in [
            ("profiles/default/memories/MEMORY.md", MemoryTarget::Memory),
            ("/profiles/coder/memories/USER.md", MemoryTarget::User),
            ("  profiles/a/memories/MEMORY.md ", MemoryTarget::Memory),
        ] {
            assert_eq!(target_of(p), Some(t), "{p}");
        }
        for p in [
            "",
            "profiles",
            "profiles/default/memories",
            "profiles/default/memories/OTHER.md",
            "profiles/default/memories/MEMORY.md/x",
            "profiles/default/notes/MEMORY.md",
            "profiles//memories/MEMORY.md",
            "other/default/memories/MEMORY.md",
            "../profiles/default/memories/MEMORY.md",
            "/etc/passwd",
        ] {
            assert_eq!(target_of(p), None, "{p}");
        }
    }
}
