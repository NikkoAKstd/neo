//! Read-only links to a conversation.
//!
//! - `GET|POST /api/sessions/{id}/shares`, `DELETE /api/sessions/{id}/shares/{share}`: the links of a
//!   conversation, for whoever may open it (`roles_layer` checks that, and writes the audit log).
//! - `GET /api/shares/{share}`: what a link shows. No identity here: the caller proves it knows the secret of
//!   the link (`crate::hook_auth`), sent in a header. The link carries it after `#`, which browsers never send:
//!   it reaches neither the logs of this server nor those of a proxy.
//!
//! A link shows a copy made when it was created: the messages of the person and the answers, with the secrets
//! masked. Not the tools, their results, the reasoning nor the files. What is said afterwards is not in it.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use neo_core::redact::MASK;
use neo_store::{MessageRecord, Role, SessionId, Share, StoreError};
use serde_json::{json, Value};

use super::RestError;
use crate::app::AppState;
use crate::hook_auth;
use crate::routes_auth::authenticate;

/// Kind of the secret of a link (`hook_auth`).
const KIND: &str = "share";
/// Largest copy kept, in bytes.
const MAX_COPY: usize = 8 * 1024 * 1024;
/// Links of one conversation at a time.
const MAX_LINKS: usize = 20;
const DAY_S: i64 = 24 * 3600;

pub fn public_routes() -> Router<AppState> {
    Router::new().route("/api/shares/{share}", get(open))
}

fn failure(e: StoreError) -> RestError {
    match e {
        StoreError::NotFound(_) => RestError::not_found("Session not found"),
        _ => RestError::internal(),
    }
}

fn now() -> i64 {
    crate::clock::now_secs_f64() as i64
}

/// The longest life of a link, in days, as `config.yaml` says now; 0: no link.
async fn max_days(app: &AppState) -> i64 {
    i64::from(super::interface::current(app).await.share_days)
}

fn row(app: &AppState, s: &Share) -> Result<Value, RestError> {
    let home = app.db_path.parent().unwrap_or(std::path::Path::new("."));
    let secret = hook_auth::secret_for(home, KIND, &s.id, 1).map_err(|_| RestError::internal())?;
    Ok(json!({
        "id": s.id,
        "path": format!("/share/#{}.{secret}", s.id),
        "created_at": s.created_at,
        "expires_at": s.expires_at,
        "messages": s.messages,
        "views": s.views,
    }))
}

/// `GET /api/sessions/{id}/shares`
pub(super) async fn list(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let all = async {
        let days = max_days(&app).await;
        let rows = app.store.shares_of(&id, now()).await.map_err(failure)?;
        let rows: Result<Vec<Value>, RestError> = rows.iter().map(|s| row(&app, s)).collect();
        Ok::<_, RestError>(json!({"max_days": days, "shares": rows?}))
    };
    match all.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `POST /api/sessions/{id}/shares {"days": 7}` → the new link, with `masked`, how many secrets were hidden.
pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    let asked = serde_json::from_slice::<Value>(&body).unwrap_or_default();
    match make(&app, &login, &id, asked["days"].as_i64()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// What a reader sees of a conversation: the messages of the person and the answers, each through `clean`.
pub(super) fn said(rows: &[MessageRecord], mut clean: impl FnMut(&str) -> String) -> Vec<Value> {
    let shown = |m: &&MessageRecord| {
        matches!(m.role, Role::User | Role::Assistant)
            && m.display_kind.as_deref() != Some("hidden")
            && !m.content.trim().is_empty()
    };
    rows.iter()
        .filter(shown)
        .map(|m| json!({"role": m.role.as_str(), "text": clean(&m.content), "at": super::secs(m.created_at)}))
        .collect()
}

async fn make(
    app: &AppState,
    login: &str,
    id: &str,
    days: Option<i64>,
) -> Result<Value, RestError> {
    let max = max_days(app).await;
    if max == 0 {
        return Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "sharing links are turned off (interface.share_days)".into(),
        ));
    }
    if !crate::governance::may_share(&app.store, &app.config, login).await {
        return Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "you may not make sharing links: ask an administrator".into(),
        ));
    }
    let days = days
        .filter(|d| (1..=max).contains(d))
        .ok_or_else(|| RestError::bad_request(&format!("days must be in 1..={max}")))?;
    let session = SessionId(id.to_owned());
    let rec = app.store.get_session(&session).await.map_err(failure)?;
    let now = now();
    if app.store.shares_of(id, now).await.map_err(failure)?.len() >= MAX_LINKS {
        return Err(RestError::Detail(
            StatusCode::CONFLICT,
            "this conversation has too many links: remove one first".into(),
        ));
    }
    let mut masked = 0;
    let mut clean = |text: &str| {
        let out = app.secrets.redact(text);
        let hidden = |t: &str| t.matches(MASK).count();
        masked += hidden(&out).saturating_sub(hidden(text));
        out
    };
    let rows = app.store.load_messages(&session).await.map_err(failure)?;
    let said = said(&rows, &mut clean);
    if said.is_empty() {
        return Err(RestError::bad_request("there is nothing to share yet"));
    }
    let title = clean(rec.title.as_deref().unwrap_or(""));
    let share = Share {
        id: hook_auth::random_hex(8).map_err(|_| RestError::internal())?,
        session_id: id.to_owned(),
        title,
        messages: said.len() as u32,
        body: Value::Array(said).to_string(),
        login: login.to_owned(),
        created_at: now,
        expires_at: now + days * DAY_S,
        views: 0,
    };
    if share.body.len() > MAX_COPY {
        return Err(RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "this conversation is too long to share".into(),
        ));
    }
    let mut out = row(app, &share)?;
    app.store.create_share(&share).await.map_err(failure)?;
    out["masked"] = json!(masked);
    Ok(out)
}

/// `DELETE /api/sessions/{id}/shares/{share}`: the link stops working, and its copy is erased.
pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((id, share)): Path<(String, String)>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    match app.store.delete_share(&id, &share).await {
        Ok(true) => Json(json!({"ok": true})).into_response(),
        Ok(false) => RestError::not_found("no such link").into_response(),
        Err(e) => failure(e).into_response(),
    }
}

/// `GET /api/shares/{share}`. A wrong secret, a link that is over and one that never was look the same.
async fn open(State(app): State<AppState>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let gone = || RestError::not_found("this link is over, or was removed").into_response();
    let home = app.db_path.parent().unwrap_or(std::path::Path::new("."));
    let known = id.len() <= 64 && hook_auth::proves(home, KIND, &id, 1, &headers, b"");
    if !known || max_days(&app).await == 0 {
        return gone();
    }
    let share = match app.store.open_share(&id, now()).await {
        Ok(Some(s)) => s,
        Ok(None) => return gone(),
        Err(e) => return failure(e).into_response(),
    };
    // A link of someone who may no longer share stops, and works again if they may.
    if !crate::governance::may_share(&app.store, &app.config, &share.login).await {
        return gone();
    }
    let said = serde_json::from_str::<Value>(&share.body).unwrap_or_default();
    let body = json!({
        "title": share.title,
        "created_at": share.created_at,
        "expires_at": share.expires_at,
        "messages": said,
    });
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}
