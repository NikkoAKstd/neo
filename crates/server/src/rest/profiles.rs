//! `GET/POST /api/profiles` and `DELETE /api/profiles/{name}`: the profiles
//! (« bots ») of the app. Shapes follow upstream (`web_routers/profiles.py`), see
//! `docs/fr/contributing/contract/bot-profiles.md`.
//!
//! A profile owns a `default_model`, a persona (`SOUL.md`), a description and a
//! display name. Skills, tools, MCP servers and cron jobs are still shared by
//! every profile (the root's): their routes only take `default`/`all`.

use axum::body::{to_bytes, Body};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_extensions::skills::SkillSource;
use neo_store::profiles::{NewProfile, ProfileInfo, RegistryError};
use serde_json::{json, Map, Value};

use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// Largest request body (the persona is at most 32 KiB).
const MAX_BODY: usize = 64 * 1024;

fn refusal(e: RegistryError) -> RestError {
    match e {
        RegistryError::NotFound(_) => RestError::not_found("Profile does not exist."),
        RegistryError::Io(_) => RestError::internal(),
        // Profile / Exists / Invalid / DefaultProtected: the caller's mistake (upstream: 400).
        other => RestError::bad_request(&other.to_string()),
    }
}

/// One row of the list, shaped like upstream's `_profile_to_dict`.
fn row(app: &AppState, p: &ProfileInfo) -> Value {
    let resolved = app
        .config
        .resolve_model(p.default_model.as_deref())
        .or_else(|_| app.config.resolve_model(None))
        .ok();
    json!({
        "name": p.name,
        // Never the absolute path of the host.
        "path": format!("profiles/{}", p.name),
        "is_default": p.is_default,
        "model": resolved.as_ref().map(|m| m.model_id.clone()),
        "provider": resolved.as_ref().map(|m| m.provider.clone()),
        "has_env": p.has_env,
        "skill_count": app
            .sessions
            .extensions
            .as_ref()
            .map_or(0, |e| e.enabled_catalog(&p.name).skills().len()),
        "gateway_running": false,
        "description": p.meta.description,
        "description_auto": p.meta.description_auto,
        "examples": p.meta.examples,
        "display_name": p.meta.display_name,
        "bot_title": p.meta.bot_title,
        "ui_meta": p.meta.ui_meta,
        "avatar": app.sessions.profiles.pixel_avatar(&p.name),
        "distribution_name": null,
        "distribution_version": null,
        "distribution_source": null,
        "has_alias": false,
    })
}

/// `GET /api/profiles/active`: `active` is the sticky default (`neo profile use`), `current`
/// the profile this server is scoped to. The Rust server has no sticky profile: both are `default`.
pub(super) async fn active(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, Response> {
    authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    Ok(Json(json!({ "active": "default", "current": "default" })))
}

/// `GET /api/profiles`
pub(super) async fn list(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, Response> {
    let login = authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?
        .login;
    let registry = app.sessions.profiles.clone();
    let profiles = tokio::task::spawn_blocking(move || registry.list())
        .await
        .map_err(|_| RestError::internal().into_response())?;
    let preferred = app.governance.group_agent(&login).await;
    let mut rows: Vec<Value> = Vec::new();
    for p in &profiles {
        if app.governance.may_use_agent(&login, &p.name).await {
            let mut r = row(&app, p);
            if preferred.as_deref() == Some(p.name.as_str()) {
                r["preferred"] = true.into();
            }
            rows.push(r);
        }
    }
    Ok(Json(json!({ "profiles": rows })))
}

fn text(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, RestError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(RestError::bad_request(&format!("{key} must be a string"))),
    }
}

/// Upstream creation options this server does not implement: accepted, reported in `warnings`.
const UNSUPPORTED: [&str; 9] = [
    "clone_from",
    "clone_from_default",
    "clone_all",
    "clone_channels",
    "no_skills",
    "mcp_servers",
    "keep_skills",
    "hub_skills",
    "provider",
];

/// `POST /api/profiles`
pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Result<Json<Value>, Response> {
    authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    create_inner(&app, req)
        .await
        .map_err(IntoResponse::into_response)
}

async fn create_inner(app: &AppState, req: Request<Body>) -> Result<Json<Value>, RestError> {
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    let too_large = || {
        RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large".into(),
        )
    };
    if declared.is_some_and(|n| n > MAX_BODY) {
        return Err(too_large());
    }
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| too_large())?;
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(RestError::bad_request("body must be a JSON object"));
    };
    let name = text(&obj, "name")?.ok_or_else(|| RestError::bad_request("name is required"))?;
    let new = NewProfile {
        name,
        display_name: text(&obj, "display_name")?,
        description: text(&obj, "description")?,
        soul: text(&obj, "soul")?,
        default_model: text(&obj, "model")?
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty()),
        // Written by the person calling the API.
        description_auto: false,
    };
    let warnings: Vec<String> = UNSUPPORTED
        .iter()
        .filter(|k| {
            obj.get(**k)
                .is_some_and(|v| !v.is_null() && *v != json!(false) && *v != json!([]))
        })
        .map(|k| format!("option not supported, ignored: {k}"))
        .collect();
    let known: Vec<String> = app.models.config().effective_models().into_keys().collect();
    let registry = app.sessions.profiles.clone();
    let soul_set = new.soul.is_some();
    let model_set = new.default_model.is_some();
    let created = tokio::task::spawn_blocking(move || registry.create(new, &known))
        .await
        .map_err(|_| RestError::internal())?
        .map_err(refusal)?;
    Ok(Json(json!({
        "ok": true,
        "name": created.name,
        "path": format!("profiles/{}", created.name),
        "model_set": model_set,
        "model_error": null,
        "mcp_written": 0,
        "skills_disabled": 0,
        "hub_installs": [],
        "soul_set": soul_set,
        "warnings": warnings,
    })))
}

/// `DELETE /api/profiles/{name}`: removes the profile **and its sessions**, as the app's « Delete bot »
/// confirmation says (a permanent delete, like upstream). If any of its sessions has a turn running,
/// nothing is deleted (409): stop the turn and retry.
pub(super) async fn delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Response> {
    authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let name = name.map(|Path(s)| s).unwrap_or_default();
    delete_inner(&app, &name)
        .await
        .map_err(IntoResponse::into_response)
}

async fn delete_inner(app: &AppState, name: &str) -> Result<Json<Value>, RestError> {
    let canon = neo_store::profile::canonical_profile_name(name)
        .map_err(|_| RestError::not_found("Profile does not exist."))?;
    if canon == neo_store::profile::DEFAULT_PROFILE {
        return Err(refusal(RegistryError::DefaultProtected));
    }
    if !app.sessions.profiles.exists(&canon) {
        return Err(RestError::not_found("Profile does not exist."));
    }
    // Sessions first, all or none: a running turn owns its session, so every deletion is claimed
    // before the first one happens (a refusal leaves the profile and its sessions intact).
    let ids = app
        .store
        .session_ids_of_profile(&canon)
        .await
        .map_err(|_| RestError::internal())?;
    for id in &ids {
        if app.governance.held_session(id).await {
            return Err(RestError::Detail(
                StatusCode::CONFLICT,
                crate::governance::HELD.into(),
            ));
        }
    }
    let mut guards = Vec::with_capacity(ids.len());
    for id in &ids {
        match app.sessions.registry.begin_delete(id) {
            Ok(g) => guards.push((id.clone(), g)),
            Err(_) => {
                return Err(RestError::Detail(
                    StatusCode::CONFLICT,
                    "A session of this profile is running; stop it and retry.".into(),
                ))
            }
        }
    }
    for (id, guard) in guards {
        let had_tools = app
            .store
            .get_session(&neo_store::SessionId(id.clone()))
            .await
            .is_ok_and(|rec| {
                serde_json::from_str::<Vec<String>>(&rec.tools_json).map_or(true, |v| !v.is_empty())
            });
        match app
            .store
            .delete_session(&neo_store::SessionId(id.clone()))
            .await
        {
            Ok(()) | Err(neo_store::StoreError::NotFound(_)) => {
                guard.commit();
                app.sessions.agent.forget_session(&id);
                app.sessions.drop_deleted_workspace(&id, had_tools).await;
            }
            Err(_) => return Err(RestError::internal()),
        }
    }
    // What was allowed to it goes before the profile itself: left behind, a later profile of the same name
    // would inherit it. On a failure the profile is still there, and its deletion can be asked again.
    app.store
        .forget_profile_approvals(&canon)
        .await
        .map_err(|_| RestError::internal())?;
    app.store
        .forget_profile_api_keys(&canon)
        .await
        .map_err(|_| RestError::internal())?;
    app.store
        .clear_profile_extensions(&canon)
        .await
        .map_err(|_| RestError::internal())?;
    let registry = app.sessions.profiles.clone();
    let target = canon.clone();
    tokio::task::spawn_blocking(move || registry.delete(&target))
        .await
        .map_err(|_| RestError::internal())?
        .map_err(refusal)?;
    // Its tool workspace goes with it (shared by all its sessions, so only now).
    app.sessions.drop_profile_workspace(&canon).await;
    app.sessions.retire_profile_daemon(&canon).await;
    // Its shared workspaces go too (their files are in its daemon); it leaves the others.
    if let Ok(owned) = app.store.forget_profile_shared(&canon).await {
        for name in owned {
            app.sessions.drop_shared_workspace(&canon, &name).await;
        }
    }
    // Its environments of the code mode (their files were in its daemon).
    for e in app
        .store
        .code_environments(&canon)
        .await
        .unwrap_or_default()
    {
        let none = std::collections::BTreeSet::new();
        app.secrets.forget_of_environment(&e.id, &none);
    }
    let _ = app.store.forget_profile_code(&canon).await;
    if let Some(ext) = app.sessions.extensions.as_ref() {
        ext.refresh_overrides().await;
    }
    Ok(Json(
        json!({ "ok": true, "path": format!("profiles/{canon}") }),
    ))
}

/// `PUT /api/profiles/{name}/avatar {"avatar": {...} | null}` : le personnage en pixel art de l'agent
/// (`null` : retour au personnage par défaut, tiré du nom).
pub(super) async fn put_avatar(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = authenticate(&app, &headers).await {
        return r.into_response();
    }
    let name = name.map(|Path(s)| s).unwrap_or_default();
    let r = async {
        let v: Value =
            serde_json::from_slice(&body).map_err(|_| RestError::bad_request("invalid JSON"))?;
        let spec = v.get("avatar").filter(|a| !a.is_null());
        let reg = app.sessions.profiles.clone();
        let (n, s) = (name.clone(), spec.cloned());
        tokio::task::spawn_blocking(move || reg.set_pixel_avatar(&n, s.as_ref()))
            .await
            .map_err(|_| RestError::internal())?
            .map_err(refusal)?;
        Ok::<Value, RestError>(json!({"ok": true}))
    }
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}
