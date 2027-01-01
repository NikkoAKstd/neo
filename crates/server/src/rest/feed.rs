//! `GET /api/feed[?limit=&before=&event=]` et `POST /api/feed/seen` : le journal de notifications (fins de tâches
//! planifiées, Kanban, tours en échec…), du plus récent au plus ancien. Identifiants et statuts seulement.

use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use neo_store::config::Role;
use serde_json::json;

use super::settings::{authed, done};
use super::{Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    done(list_inner(&app, &login, &uri).await)
}

/// Whether `login` may read this entry: one that names a conversation follows the conversation.
async fn readable(app: &AppState, login: &str, role: Role, entry: &serde_json::Value) -> bool {
    // How full the server is concerns who runs it.
    let upkeep = entry["event"]
        .as_str()
        .is_some_and(|e| e == "limit.near" || e == "account.work_left" || e.starts_with("backup."));
    if upkeep && app.governance.enterprise() && role != Role::Admin {
        return false;
    }
    for key in ["session_id", "parent_session_id", "stored_session_id"] {
        if let Some(id) = entry["data"][key].as_str() {
            if !app.governance.can_read_session(login, role, id).await {
                return false;
            }
        }
    }
    true
}

async fn list_inner(
    app: &AppState,
    login: &str,
    uri: &Uri,
) -> Result<serde_json::Value, RestError> {
    let p = Params::parse(uri.query())?;
    let num = |k: &str| p.get(k).and_then(|v| v.parse::<i64>().ok());
    let limit = num("limit").unwrap_or(50).clamp(1, 200) as u32;
    let role = app.governance.role(login).await;
    let event = p.get("event").filter(|e| !e.is_empty());
    let mut before = num("before");
    let mut shown = Vec::new();
    // Until the page is full or the journal ends (it is bounded): a client that sees a short page stops there.
    'pages: loop {
        let entries = app
            .store
            .feed_list(limit, before, event)
            .await
            .map_err(|_| RestError::internal())?;
        let last = entries.len() < limit as usize;
        for e in entries {
            before = Some(e.id);
            let e = serde_json::to_value(e).map_err(|_| RestError::internal())?;
            if readable(app, login, role, &e).await {
                shown.push(e);
                if shown.len() == limit as usize {
                    break 'pages;
                }
            }
        }
        if last {
            break;
        }
    }
    let unseen = app
        .store
        .feed_unseen()
        .await
        .map_err(|_| RestError::internal())?;
    Ok(json!({"entries": shown, "unseen": unseen}))
}

pub(super) async fn seen(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        app.store
            .feed_mark_seen()
            .await
            .map(|n| json!({"ok": true, "marked": n}))
            .map_err(|_| RestError::internal()),
    )
}

/// `POST /api/feed {"title","status"?,"link"?}` : une entrée libre du journal (un script, un déploiement, une
/// alerte maison). Le texte est une donnée : borné, jamais interprété ; l'événement est toujours `custom`.
pub(super) async fn post(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(post_inner(&app, &body).await)
}

async fn post_inner(app: &AppState, body: &[u8]) -> Result<serde_json::Value, RestError> {
    let v: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| RestError::bad_request("invalid JSON"))?;
    let title = v.get("title").and_then(|t| t.as_str()).unwrap_or("").trim();
    if title.is_empty() {
        return Err(RestError::bad_request("title is required"));
    }
    let status = v.get("status").and_then(|t| t.as_str()).unwrap_or("");
    if status.chars().count() > 40 {
        return Err(RestError::bad_request("status is too long"));
    }
    let link = v.get("link").and_then(|t| t.as_str()).unwrap_or("");
    if !link.is_empty() && !link.starts_with("https://") && !link.starts_with("http://") {
        return Err(RestError::bad_request("link must be an http(s) URL"));
    }
    let id = app
        .store
        .feed_add(
            "custom",
            status,
            title,
            &json!({"link": link.chars().take(500).collect::<String>()}),
        )
        .await
        .map_err(|_| RestError::internal())?;
    Ok(json!({"ok": true, "id": id}))
}
