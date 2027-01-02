//! `/api/model-keys` (#167): one's own key for the providers that take it. A key is saved or removed, never read back.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::mcp::owner_of;
use super::RestError;
use crate::app::AppState;
use crate::model_keys;

fn reply(r: Result<Value, RestError>) -> Response {
    match r {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /api/model-keys`: the providers where the caller may put their own key, and whether they did.
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match owner_of(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let vault = neo_store::secrets::vault_for(&app.config.data_dir);
    let rows: Vec<Value> = model_keys::providers(&app.config)
        .into_iter()
        .map(|(name, required)| {
            let set = vault
                .as_ref()
                .is_some_and(|v| v.get(&model_keys::entry(&login, &name)).is_some());
            json!({"provider": name, "required": required, "set": set})
        })
        .collect();
    reply(Ok(json!({ "providers": rows })))
}

/// The vault entry of the caller for `provider`, if that provider takes a person's key.
async fn own_entry(
    app: &AppState,
    headers: &HeaderMap,
    provider: &str,
) -> Result<(String, String), Response> {
    let login = owner_of(app, headers).await?;
    if !model_keys::providers(&app.config)
        .iter()
        .any(|(name, _)| name == provider)
    {
        return Err(RestError::Detail(
            StatusCode::NOT_FOUND,
            "this provider takes no personal key".into(),
        )
        .into_response());
    }
    let entry = model_keys::entry(&login, provider);
    Ok((login, entry))
}

/// `PUT /api/model-keys/{provider}` `{key}`.
pub(super) async fn save(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(provider): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    let (login, entry) = match own_entry(&app, &headers, &provider).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let key = body
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if key.is_empty() {
        return reply(Err(RestError::bad_request("key is required")));
    }
    let Some(vault) = neo_store::secrets::vault_for(&app.config.data_dir) else {
        return reply(Err(RestError::bad_request("this server has no vault")));
    };
    if let Err(e) = vault.set(&entry, key) {
        return reply(Err(RestError::bad_request(&e.to_string())));
    }
    app.governance
        .audit(&login, "model_key.set", &provider, "ok", json!({}));
    reply(Ok(json!({"ok": true})))
}

/// `DELETE /api/model-keys/{provider}`.
pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(provider): Path<String>,
) -> Response {
    let (login, entry) = match own_entry(&app, &headers, &provider).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    if let Some(vault) = neo_store::secrets::vault_for(&app.config.data_dir) {
        if let Err(e) = vault.remove(&entry) {
            return reply(Err(RestError::bad_request(&e.to_string())));
        }
    }
    app.governance
        .audit(&login, "model_key.removed", &provider, "ok", json!({}));
    reply(Ok(json!({"ok": true})))
}
