//! `/api/api-keys`: the keys of the OpenAI-compatible API (`crate::openai_api`), each person's own.
//!
//! - `GET` → `{enabled, keys: [{id, name, agents, wait_cards, memory, created_at, expires_at, last_used_at}]}`;
//! - `POST {name, agents, expires_in_days?, wait_cards?, memory?}` → `{key, row}`: the key is in this answer and
//!   nowhere else;
//! - `DELETE /api/api-keys/{id}`: refused from the next call on, and the calls at work stop.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::{ApiKey, NewApiKey, StoreError};
use serde::Deserialize;
use serde_json::{json, Value};

use super::settings::done;
use super::{secs, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

const MAX_NAME: usize = 80;
const MAX_DAYS: i64 = 3650;
const DAY_MS: i64 = 86_400_000;

fn row(k: &ApiKey) -> Value {
    json!({
        "id": k.id, "name": k.name, "agents": k.agents, "wait_cards": k.wait_cards, "memory": k.memory,
        "created_at": secs(k.created_at), "expires_at": k.expires_at.map(secs),
        "last_used_at": k.last_used_at.map(secs),
    })
}

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    let keys = app.store.api_keys_of(&login).await;
    done(keys.map_err(|_| RestError::internal()).map(|all| {
        json!({"enabled": app.config.api.enabled, "keys": all.iter().map(row).collect::<Vec<_>>()})
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct New {
    name: String,
    agents: Vec<String>,
    /// Absent: the key does not expire.
    #[serde(default)]
    expires_in_days: Option<i64>,
    #[serde(default)]
    wait_cards: bool,
    #[serde(default)]
    memory: bool,
}

async fn make(app: &AppState, login: &str, new: New) -> Result<Value, RestError> {
    if !app.config.api.enabled {
        return Err(RestError::bad_request(
            "the API is off on this server (api.enabled)",
        ));
    }
    if !crate::governance::may_hold_api_key(&app.store, &app.config, login).await {
        return Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "You may not use API keys (enterprise.api_key_access). Ask an administrator.".into(),
        ));
    }
    let name = new.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(RestError::bad_request("a name of 1 to 80 characters"));
    }
    if new
        .expires_in_days
        .is_some_and(|d| !(1..=MAX_DAYS).contains(&d))
    {
        return Err(RestError::bad_request(
            "expires_in_days must be in 1..=3650",
        ));
    }
    let mut agents = Vec::new();
    for a in &new.agents {
        let info = app
            .sessions
            .profiles
            .get(a)
            .map_err(|_| RestError::bad_request("no such agent"))?;
        if !agents.contains(&info.name) {
            agents.push(info.name);
        }
    }
    if agents.is_empty() {
        return Err(RestError::bad_request("choose at least one agent"));
    }
    let (key, hash) = crate::openai_api::new_key().map_err(|_| RestError::internal())?;
    let made = app
        .store
        .api_key_create(NewApiKey {
            owner: login.to_owned(),
            name,
            hash,
            agents,
            wait_cards: new.wait_cards,
            memory: new.memory,
            expires_at: new
                .expires_in_days
                .map(|d| crate::clock::now_secs_f64() as i64 * 1000 + d * DAY_MS),
        })
        .await
        .map_err(|e| match e {
            StoreError::Conflict(_) => RestError::bad_request("too many keys: remove one first"),
            _ => RestError::internal(),
        })?;
    app.governance.audit(
        login,
        "api_key.create",
        &made.id,
        "ok",
        json!({"name": made.name, "agents": made.agents}),
    );
    Ok(json!({"key": key, "row": row(&made)}))
}

pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<New>, JsonRejection>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    let mut resp = match body {
        Ok(Json(new)) => done(make(&app, &login, new).await),
        Err(_) => RestError::bad_request("invalid body").into_response(),
    };
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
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
    done(match app.store.api_key_delete(&login, &id).await {
        Ok(Some(k)) => {
            app.api.cut(&k.id);
            app.governance.audit(
                &login,
                "api_key.delete",
                &k.id,
                "ok",
                json!({"name": k.name}),
            );
            Ok(json!({"ok": true}))
        }
        Ok(None) => Err(RestError::not_found("no such key")),
        Err(_) => Err(RestError::internal()),
    })
}
