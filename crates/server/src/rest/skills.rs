//! `/api/skills*`: the skills screen of the app. Shapes and error texts are the recorded ones
//! (`tests/contract/recorded/skills.jsonl`, « Contrat relevé : skills, MCP, mémoire » in
//! `docs/fr/contributing/contract/tier1.md`), with these deliberate differences:
//!
//! - `GET /api/skills` -> bare array, one row per skill of the catalogue, enabled or not,
//!   `{name, description, category, locked, enabled, usage, provenance}`; skills are installed
//!   on the host, so `locked` is true (no edit offered) and `usage` is 0;
//! - `PUT /api/skills/toggle {name, enabled}` -> `{ok, name, enabled}`; the state goes to
//!   SQLite, never to `config.yaml`; an unknown name is accepted and stores nothing;
//! - `GET /api/skills/content?name=` -> `{name, content, path}` with a path relative to the
//!   host root; the name is only a key into the catalogue, never part of a file path;
//! - the hub is empty (`official`) or absent (empty 404) unless `skills.hub.enabled`
//!   (see `skills_hub.rs`); `POST /api/skills` and `PUT /api/skills/lock` are refused (405).
//!
//! Every route authenticates first, like the cron routes.

use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{header, HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::mutations::body_error;
use super::{session_profile, Params, RestError};
use crate::app::AppState;
use crate::extensions::Extensions;
use crate::routes_auth::authenticate;

/// Largest body accepted (a toggle is ~60 bytes).
const MAX_BODY: usize = 64 * 1024;
/// Longest name reflected in an answer or an error.
const MAX_SHOWN: usize = 64;

pub(super) async fn authed(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    authenticate(app, headers)
        .await
        .map(|_| ())
        .map_err(IntoResponse::into_response)
}

fn extensions(app: &AppState) -> Option<&std::sync::Arc<Extensions>> {
    app.sessions.extensions.as_ref()
}

/// A name worth echoing: short and made of the characters a skill name has; anything else
/// (hostile or huge) is never reflected.
fn shown(name: &str) -> &str {
    if name.len() <= MAX_SHOWN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        name
    } else {
        ""
    }
}

fn empty(status: StatusCode) -> Response {
    status.into_response()
}

/// `GET /api/skills`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let params = match Params::parse(uri.query()) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    // `profile`: the state this profile sees; absent or `all`: the global view.
    let scope = match session_profile(&app, params.get("profile")) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let rows = match extensions(&app) {
        Some(ext) => ext.skill_rows(scope.as_deref()).await,
        None => Vec::new(),
    };
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "name": r.name,
                "description": r.description,
                "category": r.category,
                "locked": true,
                "enabled": r.enabled,
                "usage": r.usage,
                "provenance": r.provenance,
            })
        })
        .collect();
    Json(rows).into_response()
}

/// The `input` a 422 carries: the body's own scalars, short and harmless only.
fn input_of(obj: &serde_json::Map<String, Value>) -> Value {
    let mut out = serde_json::Map::new();
    for (k, v) in obj.iter().take(8) {
        let kept = match v {
            Value::Bool(_) => v.clone(),
            Value::String(s) => json!(shown(s)),
            _ => Value::Null,
        };
        out.insert(shown(k).to_owned(), kept);
    }
    Value::Object(out)
}

pub(super) fn missing(field: &str, obj: &serde_json::Map<String, Value>) -> RestError {
    RestError::Validation(vec![json!({
        "type": "missing",
        "loc": ["body", field],
        "msg": "Field required",
        "input": input_of(obj),
    })])
}

/// `{name, enabled[, profile]}`, read the way the recorded server does (FastAPI 422s).
fn parse_toggle(bytes: &[u8]) -> Result<(String, bool, Option<String>), RestError> {
    if bytes.is_empty() {
        return Err(body_error("missing", None, "Field required", &Value::Null));
    }
    let doc: Value = serde_json::from_slice(bytes)
        .map_err(|_| body_error("json_invalid", None, "JSON decode error", &Value::Null))?;
    let Value::Object(obj) = doc else {
        return Err(body_error(
            "model_attributes_type",
            None,
            "Input should be a valid dictionary or object to extract fields from",
            &Value::Null,
        ));
    };
    let name = match obj.get("name") {
        None | Some(Value::Null) => return Err(missing("name", &obj)),
        Some(Value::String(s)) => s.clone(),
        Some(v) => {
            return Err(body_error(
                "string_type",
                Some("name"),
                "Input should be a valid string",
                v,
            ))
        }
    };
    let enabled = match obj.get("enabled") {
        None | Some(Value::Null) => return Err(missing("enabled", &obj)),
        Some(Value::Bool(b)) => *b,
        Some(v) => {
            return Err(body_error(
                "bool_type",
                Some("enabled"),
                "Input should be a valid boolean",
                v,
            ))
        }
    };
    let profile = match obj.get("profile") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(v) => {
            return Err(body_error(
                "string_type",
                Some("profile"),
                "Input should be a valid string",
                v,
            ))
        }
    };
    Ok((name, enabled, profile))
}

/// `PUT /api/skills/toggle`
pub(super) async fn toggle(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    match toggle_inner(&app, &who.login, uri.query(), req).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

pub(super) fn too_large() -> RestError {
    RestError::Detail(
        StatusCode::PAYLOAD_TOO_LARGE,
        "request body too large".into(),
    )
}

async fn toggle_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let query_scope = session_profile(app, Params::parse(query)?.get("profile"))?;
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > MAX_BODY) {
        return Err(too_large());
    }
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| too_large())?;
    let (name, enabled, profile) = parse_toggle(&bytes)?;
    // The body's profile wins over the query's (as upstream); absent or `all`: global.
    let scope = session_profile(app, profile.as_deref())?.or(query_scope);
    if let Some(ext) = extensions(app) {
        // An unknown name is accepted and stores nothing (recorded: upstream answers `ok`).
        // Switching on a held agent skill accepts it.
        if enabled && ext.lifecycle().is_held(&name) {
            super::skill_lifecycle::accept_by_switch(app, ext, &name, login).await?;
        }
        ext.set_skill_enabled(&name, enabled, scope.as_deref())
            .await
            .map_err(|_| RestError::internal())?;
    }
    Ok(json!({ "ok": true, "name": shown(&name), "enabled": enabled }))
}

/// `GET /api/skills/content?name=`
pub(super) async fn content(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    match content_inner(&app, uri.query()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn content_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let params = Params::parse(query)?;
    session_profile(app, params.get("profile"))?;
    let Some(name) = params.get("name") else {
        return Err(RestError::Validation(vec![json!({
            "type": "missing",
            "loc": ["query", "name"],
            "msg": "Field required",
            "input": null,
        })]));
    };
    let found = match extensions(app) {
        Some(ext) => ext.skill_content(name).await,
        None => None,
    };
    match found {
        Some((content, path)) => Ok(json!({ "name": name, "content": content, "path": path })),
        None => Err(RestError::not_found(&format!(
            "Skill '{}' not found.",
            shown(name)
        ))),
    }
}

/// Every other hub route: absent, empty 404 (the app reads it as "no such route").
pub(super) async fn hub_absent(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    empty(StatusCode::NOT_FOUND)
}

/// `POST /api/skills`, `PUT /api/skills/lock`: skills are installed on the host.
pub(super) async fn installed_on_host(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    RestError::Detail(
        StatusCode::METHOD_NOT_ALLOWED,
        "skills are installed on the host (<home>/skills)".into(),
    )
    .into_response()
}

/// `POST /api/skills/delete {name}` (administrator): deletes a skill of the host (backup kept).
pub(super) async fn delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let r: Result<Value, RestError> = async {
        let bytes = to_bytes(req.into_body(), MAX_BODY)
            .await
            .map_err(|_| too_large())?;
        let v: Value = serde_json::from_slice(&bytes)
            .map_err(|_| RestError::bad_request("a JSON body is required"))?;
        let name = v
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RestError::bad_request("name is required"))?
            .to_owned();
        let ext = extensions(&app).ok_or_else(RestError::internal)?;
        let out = ext.delete_skill(&name).await;
        app.governance.audit(
            &who.login,
            "skill.delete",
            shown(&name),
            if out.is_ok() { "ok" } else { "refused" },
            json!({}),
        );
        let backup = out.map_err(|e| RestError::bad_request(&e))?;
        Ok(json!({"ok": true, "name": shown(&name), "backup": backup}))
    }
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}
