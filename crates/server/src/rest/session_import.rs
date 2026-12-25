//! `POST /api/sessions/import` : remet dans un profil des sessions exportées (`GET
//! /api/sessions/{id}/export`) ou venues d'un autre hôte ; c'est ce que hermex emploie pour
//! dupliquer une session et pour « Passer à Neo ». Forme de `neo_state_portability.py`
//! (`import_sessions`) : `{ok, imported, skipped, detached, imported_ids, skipped_ids, errors}`.
//!
//! Écarts assumés :
//! - Une session importée reçoit le modèle, le prompt système, les outils et les permissions du
//!   profil TELS QU'ILS SONT MAINTENANT : un import apporte une conversation, jamais ce que la
//!   session peut faire. `model`, `system_prompt` et les outils du payload sont ignorés.
//! - Un id déjà présent est sauté (`skipped_ids`), comme upstream. `parent_session_id` est ignoré
//!   (`detached` vaut 0). Les messages inactifs ou compactés ne sont pas repris (pas de tampon
//!   d'archives ici).
//! - `request_id` et `expected_revision` sont acceptés et ignorés : ce serveur n'a pas de
//!   révision (voir `mutation-snapshot`).
//! - Au plus 50 sessions de 10 000 messages, 16 Mio de corps ; un tour de plus : 413.

use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::{ImportedMessage, NewMessage, Role};
use serde_json::{json, Map, Value};

use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;

const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_SESSIONS: usize = 50;
const MAX_MESSAGES: usize = 10_000;
const MAX_ID_BYTES: usize = 128;

fn id_is_valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn ms(v: Option<&Value>) -> Option<i64> {
    let secs = v?.as_f64()?;
    (secs.is_finite() && secs > 0.0).then_some((secs * 1000.0) as i64)
}

/// The text of a message `content`: a string, or the text parts of a list.
fn content_text(v: Option<&Value>) -> Result<String, &'static str> {
    match v {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Array(parts)) => Ok(parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n")),
        Some(_) => Err("content must be a string"),
    }
}

/// `None` for a message the import leaves out (inactive or compacted).
fn message(m: &Value) -> Result<Option<ImportedMessage>, &'static str> {
    let Some(o) = m.as_object() else {
        return Err("a message must be an object");
    };
    let inactive = |k: &str, off: bool| match o.get(k) {
        Some(Value::Bool(b)) => *b != off,
        Some(Value::Number(n)) => (n.as_i64() == Some(0)) == off,
        _ => false,
    };
    if inactive("active", true) || inactive("compacted", false) {
        return Ok(None);
    }
    let role = o
        .get("role")
        .and_then(Value::as_str)
        .and_then(Role::parse)
        .ok_or("a message needs a role of system, user, assistant or tool")?;
    let tool_calls_json = match o.get("tool_calls") {
        None | Some(Value::Null) => None,
        Some(v @ Value::Array(a)) if !a.is_empty() => Some(v.to_string()),
        Some(Value::Array(_)) => None,
        Some(_) => return Err("tool_calls must be a list"),
    };
    let tool_call_id = match o.get("tool_call_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::String(_)) => None,
        Some(_) => return Err("tool_call_id must be a string"),
    };
    Ok(Some(ImportedMessage {
        msg: NewMessage {
            role,
            content: content_text(o.get("content"))?,
            tool_calls_json,
            tool_call_id,
            interrupted: false,
            display_kind: (o.get("display_kind").and_then(Value::as_str) == Some("hidden"))
                .then(|| "hidden".to_owned()),
        },
        created_at: ms(o.get("timestamp")),
    }))
}

struct Parsed {
    id: String,
    title: Option<String>,
    cwd: Option<String>,
    created_at: Option<i64>,
    messages: Vec<ImportedMessage>,
}

fn session(item: &Value) -> Result<Parsed, &'static str> {
    let o = item.as_object().ok_or("a session must be an object")?;
    let id = o
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| id_is_valid(s))
        .ok_or("a session needs an id of letters, digits, `_` and `-`")?
        .to_owned();
    let list = o
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("a session needs a list of messages")?;
    if list.len() > MAX_MESSAGES {
        return Err("a session has too many messages");
    }
    let mut messages = Vec::with_capacity(list.len());
    for m in list {
        if let Some(m) = message(m)? {
            messages.push(m);
        }
    }
    let text = |k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Ok(Parsed {
        id,
        title: text("title"),
        cwd: text("cwd"),
        created_at: ms(o.get("started_at").or_else(|| o.get("created_at"))),
        messages,
    })
}

fn refused(errors: Vec<Value>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "detail": { "errors": errors } })),
    )
        .into_response()
}

/// `POST /api/sessions/import {sessions, profile?, request_id?, expected_revision?}`
pub(super) async fn import(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    let bytes = match to_bytes(req.into_body(), MAX_BODY).await {
        Ok(b) => b,
        Err(_) => {
            return RestError::Detail(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Session import payload is too large".into(),
            )
            .into_response()
        }
    };
    let body: Map<String, Value> = match serde_json::from_slice(&bytes) {
        Ok(Value::Object(m)) => m,
        _ => return RestError::bad_request("Invalid session import payload").into_response(),
    };
    let Some(items) = body.get("sessions").and_then(Value::as_array) else {
        return RestError::bad_request("Invalid session import payload").into_response();
    };
    if items.len() > MAX_SESSIONS {
        return RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Session import payload is too large".into(),
        )
        .into_response();
    }
    let profile = body
        .get("profile")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty());
    if app.sessions.choose_profile(profile).is_err() {
        return RestError::not_found("Profile does not exist.").into_response();
    }
    // Everything is checked before anything is written.
    let mut parsed = Vec::with_capacity(items.len());
    let mut errors = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match session(item) {
            Ok(p) => parsed.push(p),
            Err(reason) => errors.push(json!({
                "index": index,
                "session_id": item.get("id").and_then(Value::as_str).filter(|s| id_is_valid(s)),
                "error": reason,
            })),
        }
    }
    if !errors.is_empty() {
        return refused(errors);
    }
    let (mut imported, mut skipped) = (Vec::new(), Vec::new());
    for p in parsed {
        let id = p.id.clone();
        match app
            .sessions
            .import_session(
                Some(&login),
                profile,
                &p.id,
                p.title,
                p.created_at,
                p.cwd,
                p.messages,
            )
            .await
        {
            Ok(Some(_)) => imported.push(id),
            Ok(None) => skipped.push(id),
            Err(_) => return RestError::internal().into_response(),
        }
    }
    Json(json!({
        "ok": true,
        "imported": imported.len(),
        "skipped": skipped.len(),
        "detached": 0,
        "imported_ids": imported,
        "skipped_ids": skipped,
        "errors": [],
    }))
    .into_response()
}
