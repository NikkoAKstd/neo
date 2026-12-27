//! `/api/chat/accounts`: the Slack and Teams accounts linked to the person who asks (`crate::chat`).
//!
//! - `GET` → `{platforms: [{name, open, connected}], accounts: [{id, platform, name, account, created_at}], waiting:
//!   [{id, platform, name, account, expires_at}]}`: `waiting`, the accounts that sent a code and are not confirmed;
//! - `POST` → `{code, expires_in}`: a code to send from the account to link;
//! - `POST /api/chat/accounts/{id}`: confirms an account that waits;
//! - `DELETE /api/chat/accounts/{id}`: removes a link, or refuses an account that waits.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use neo_store::{ChatLink, StoreError};
use serde_json::{json, Value};

use super::settings::done;
use super::{secs, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

fn row(l: &ChatLink, date: &str) -> Value {
    json!({
        "id": l.id, "platform": l.who.platform, "name": l.who.name, "account": l.who.account,
        date: secs(l.created_at),
    })
}

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    let platforms: Vec<Value> = app
        .chat
        .status()
        .iter()
        .map(|(name, open, connected)| json!({"name": name, "open": open, "connected": connected}))
        .collect();
    let all = app.store.chat_links(&login).await;
    done(
        all.map_err(|_| RestError::internal())
            .map(|(linked, waiting)| {
                json!({
                    "platforms": platforms,
                    "accounts": linked.iter().map(|l| row(l, "created_at")).collect::<Vec<_>>(),
                    "waiting": waiting.iter().map(|l| row(l, "expires_at")).collect::<Vec<_>>(),
                })
            }),
    )
}

pub(super) async fn code(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    let made = async {
        if !app.chat.status().iter().any(|(_, open, _)| *open) {
            return Err(RestError::bad_request(
                "Slack and Teams are off on this server (chat.slack.enabled, chat.teams.enabled)",
            ));
        }
        let (code, hash) = crate::chat::new_code().map_err(|_| RestError::internal())?;
        let ttl = crate::chat::CODE_TTL;
        app.store
            .chat_code_new(&login, &hash, ttl.as_millis() as i64)
            .await
            .map_err(|_| RestError::internal())?;
        Ok(json!({"code": code, "expires_in": ttl.as_secs()}))
    };
    let mut resp = done(made.await);
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub(super) async fn confirm(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    done(match app.store.chat_link_confirm(&login, &id).await {
        Ok(Some(l)) => {
            app.governance.audit(
                &login,
                "chat.link",
                &l.id,
                "ok",
                json!({"platform": l.who.platform, "account": l.who.account}),
            );
            Ok(json!({"ok": true}))
        }
        Ok(None) => Err(RestError::not_found("no account waits here any more")),
        Err(StoreError::Conflict(_)) => Err(RestError::bad_request(
            "too many linked accounts: remove one first",
        )),
        Err(_) => Err(RestError::internal()),
    })
}

pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    done(match app.store.chat_link_remove(&login, &id).await {
        Ok(true) => {
            app.governance
                .audit(&login, "chat.unlink", &id, "ok", json!({}));
            Ok(json!({"ok": true}))
        }
        Ok(false) => Err(RestError::not_found("no such account")),
        Err(_) => Err(RestError::internal()),
    })
}
