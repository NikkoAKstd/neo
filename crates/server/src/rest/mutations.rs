//! `PATCH /api/sessions/{id}` and `DELETE /api/sessions/{id}`.
//!
//! Shapes and rules: `rest_session_patch_delete.jsonl`. The app talks to this
//! server with BARE writes (its `mutation-snapshot` read answers 404 "Not
//! Found"), so the mutation identity (`request_id`, `expected_revision`,
//! `expected_generation`) is accepted and ignored: there is no concurrency
//! control. The one exception is the PRESENCE of `expected_generation` on a
//! DELETE of an unknown id, which the recording makes decisive (see
//! [`delete_session`]). See "Écarts assumés (REST, écriture)" in
//! `docs/fr/contributing/contract/tier1.md`.

use axum::body::{to_bytes, Body};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::{SessionId, SessionPatch, StoreError};
use serde_json::{json, Map, Value};

use super::sessions::MAX_ID_BYTES;
use super::{echo, session_profile, Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// Largest PATCH body accepted (the app's own is ~150 bytes).
const MAX_BODY: usize = 16 * 1024;
/// Longest title, in characters (recorded).
const MAX_TITLE_CHARS: usize = 100;
/// `revision` of every answer: the app never reads it (bare writes), see the
/// "Écarts assumés" section.
const REVISION: u64 = 1;
/// `execution_generation` of every answer.
const GENERATION: u64 = 0;

fn store_failure(_: StoreError) -> RestError {
    RestError::internal()
}

fn invalid_params() -> RestError {
    RestError::bad_request("invalid_params")
}

fn session_not_found() -> RestError {
    RestError::not_found("not_found")
}

/// A FastAPI body-validation error (`loc` is `["body", field]`); the `input`
/// is repeated only when it is a short, harmless scalar.
pub(super) fn body_error(kind: &str, field: Option<&str>, msg: &str, input: &Value) -> RestError {
    let mut loc = vec![json!("body")];
    loc.extend(field.map(|f| json!(f)));
    RestError::Validation(vec![json!({
        "type": kind,
        "loc": loc,
        "msg": msg,
        "input": echo_value(input),
    })])
}

fn echo_value(v: &Value) -> Value {
    match v {
        Value::Bool(_) => v.clone(),
        Value::Number(n) if n.to_string().len() <= 16 => v.clone(),
        Value::String(s) => json!(echo(s)),
        _ => Value::Null,
    }
}

/// What a PATCH body asks for.
struct Changes {
    /// `Some(None)` clears the title.
    title: Option<Option<String>>,
    archived: Option<bool>,
    pinned: Option<bool>,
    unread: Option<bool>,
    hidden: Option<bool>,
    profile: Option<String>,
    /// With `archived`: the work a code session has not pushed may be lost.
    discard: bool,
}

/// Reads the body the way the recorded server does: unknown keys ignored,
/// `null` means "absent", wrong types are FastAPI 422s.
fn parse_changes(bytes: &[u8]) -> Result<Changes, RestError> {
    if bytes.is_empty() {
        return Err(body_error("missing", None, "Field required", &Value::Null));
    }
    // serde_json refuses nesting beyond 128 levels: no stack exhaustion.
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
    let field = |name: &str| obj.get(name).filter(|v| !v.is_null());
    let string = |name: &str| -> Result<Option<String>, RestError> {
        match field(name) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => Err(body_error(
                "string_type",
                Some(name),
                "Input should be a valid string",
                v,
            )),
        }
    };
    let boolean = |name: &str| -> Result<Option<bool>, RestError> {
        match field(name) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(v) => Err(body_error(
                "bool_type",
                Some(name),
                "Input should be a valid boolean",
                v,
            )),
        }
    };
    // The mutation identity: validated (as recorded) then dropped.
    for name in ["expected_revision", "expected_generation"] {
        if let Some(v) = field(name) {
            if !(v.is_i64() || v.is_u64()) {
                return Err(body_error(
                    "int_type",
                    Some(name),
                    "Input should be a valid integer",
                    v,
                ));
            }
        }
    }
    string("request_id")?;
    Ok(Changes {
        title: string("title")?.map(Some),
        archived: boolean("archived")?,
        pinned: boolean("pinned")?,
        unread: boolean("unread")?,
        hidden: boolean("hidden")?,
        profile: string("profile")?,
        discard: boolean("discard")?.unwrap_or(false),
    })
}

/// The title to store: trimmed, `None` (cleared) when blank.
fn normalize_title(raw: &str) -> Result<Option<String>, RestError> {
    let t = raw.trim();
    if t.contains('\0') {
        return Err(invalid_params());
    }
    let chars = t.chars().count();
    if chars > MAX_TITLE_CHARS {
        return Err(RestError::bad_request(&format!(
            "Title too long ({chars} chars, max {MAX_TITLE_CHARS})"
        )));
    }
    Ok((!t.is_empty()).then(|| t.to_owned()))
}

fn too_large() -> RestError {
    RestError::Detail(
        StatusCode::PAYLOAD_TOO_LARGE,
        "request body too large".into(),
    )
}

/// `PATCH /api/sessions/{id}`
pub(super) async fn patch_session(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Result<Json<Value>, Response> {
    // Authentication first: nothing is parsed, and nothing about a session id
    // is revealed, without it.
    authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let id = id.map(|Path(s)| s).unwrap_or_default();
    patch_inner(&app, &id, req)
        .await
        .map_err(IntoResponse::into_response)
}

async fn patch_inner(
    app: &AppState,
    id: &str,
    req: Request<Body>,
) -> Result<Json<Value>, RestError> {
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > MAX_BODY) {
        return Err(too_large());
    }
    // A streamed body over the limit, or a body that fails mid-way (the peer
    // is gone), both end here.
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| too_large())?;
    let ch = parse_changes(&bytes)?;
    session_profile(app, ch.profile.as_deref())?;
    let title = ch
        .title
        .as_ref()
        .map(|t| normalize_title(t.as_deref().unwrap_or("")))
        .transpose()?;
    if title.is_none()
        && ch.archived.is_none()
        && ch.pinned.is_none()
        && ch.unread.is_none()
        && ch.hidden.is_none()
    {
        return Err(invalid_params());
    }

    // A session without any message does not exist for the app (recorded 404).
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(session_not_found());
    }
    let sid = SessionId(id.to_owned());
    if app.store.message_count(&sid).await.map_err(store_failure)? == 0 {
        return Err(session_not_found());
    }
    if ch.archived == Some(true) {
        app.sessions
            .archive_code(id, ch.discard)
            .await
            .map_err(|e| RestError::Detail(StatusCode::CONFLICT, e))?;
    }
    app.store
        .update_session_flags(
            &sid,
            SessionPatch {
                title: title.clone(),
                archived: ch.archived,
                pinned: ch.pinned,
                unread: ch.unread,
                hidden: ch.hidden,
            },
        )
        .await
        .map_err(|e| match e {
            StoreError::NotFound(_) => session_not_found(),
            _ => RestError::internal(),
        })?;

    // The answer carries the fields that changed, not a session row.
    let mut out = Map::new();
    out.insert("ok".into(), json!(true));
    out.insert("session_id".into(), json!(id));
    out.insert("revision".into(), json!(REVISION));
    out.insert("execution_generation".into(), json!(GENERATION));
    out.insert("operation".into(), json!("sidebar"));
    if let Some(t) = title {
        out.insert("title".into(), json!(t));
    }
    for (name, v) in [
        ("archived", ch.archived),
        ("pinned", ch.pinned),
        ("unread", ch.unread),
        ("hidden", ch.hidden),
    ] {
        if let Some(v) = v {
            out.insert(name.into(), json!(v));
        }
    }
    Ok(Json(Value::Object(out)))
}

/// `DELETE /api/sessions/{id}`
pub(super) async fn delete_session(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let id = id.map(|Path(s)| s).unwrap_or_default();
    delete_inner(&app, &id, uri.query())
        .await
        .map_err(IntoResponse::into_response)
}

async fn delete_inner(
    app: &AppState,
    id: &str,
    query: Option<&str>,
) -> Result<Json<Value>, RestError> {
    let p = Params::parse(query)?;
    session_profile(app, p.get("profile"))?;
    // Recorded: an id that does not exist is "already absent" when the caller
    // states an `expected_generation` (any value), `invalid_params` otherwise.
    let absent = || -> Result<Json<Value>, RestError> {
        if p.get("expected_generation").is_some() {
            Ok(Json(json!({ "ok": true, "already_absent": true })))
        } else {
            Err(invalid_params())
        }
    };
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return absent();
    }
    if app.governance.held_session(id).await {
        return Err(RestError::Detail(
            StatusCode::CONFLICT,
            crate::governance::HELD.into(),
        ));
    }
    // A running turn owns the session: refuse (our own rule, not recorded).
    // The guard also keeps a turn from starting while the rows are deleted.
    let guard = app
        .sessions
        .registry
        .begin_delete(id)
        .map_err(|_| RestError::Detail(StatusCode::CONFLICT, "session busy".into()))?;
    // Whether it was created with tools (so may have a workspace), read
    // before its row goes.
    let had_tools = app
        .store
        .get_session(&SessionId(id.to_owned()))
        .await
        .is_ok_and(|rec| {
            serde_json::from_str::<Vec<String>>(&rec.tools_json).map_or(true, |v| !v.is_empty())
        });
    match app.store.delete_session(&SessionId(id.to_owned())).await {
        Ok(()) => {
            guard.commit();
            // Its remembered approvals go with it, and its tool workspace is
            // dropped on a best-effort basis: a failed or skipped drop is
            // logged and the directory stays (the daemon's start-up purge
            // keeps session-shaped directories; it cannot tell which
            // sessions still exist).
            app.sessions.agent.forget_session(id);
            app.sessions.drop_deleted_workspace(id, had_tools).await;
            Ok(Json(json!({
                "ok": true,
                "session_id": id,
                "revision": REVISION,
                "execution_generation": GENERATION,
                "operation": "delete",
                "deleted_ids": [id],
            })))
        }
        Err(StoreError::NotFound(_)) => absent(),
        Err(e) => Err(store_failure(e)),
    }
}
