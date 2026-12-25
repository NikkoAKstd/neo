//! `/api/commands` : les commandes personnalisées (`<home>/commands/<nom>.md`, voir `neo_extensions::commands`).
//!
//! `GET` les liste avec leur texte, `PUT /{nom} {text}` en écrit une, `DELETE /{nom}` la retire. Écrire est réservé aux
//! administrateurs ([`crate::roles`]) : une commande vaut pour tous les logins.

use std::path::PathBuf;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_extensions::commands::{self, Command};
use serde::Deserialize;
use serde_json::{json, Value};

use super::settings::done;
use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;

#[derive(Deserialize)]
pub(super) struct Body {
    text: String,
}

fn row(c: &Command) -> Value {
    json!({"name": c.name, "description": c.description, "hint": c.hint, "text": c.text})
}

fn dir(app: &AppState) -> PathBuf {
    app.config.data_dir.join(commands::DIR)
}

/// Une écriture sur un fil bloquant, consignée au journal d'audit.
async fn write<T: Send + 'static>(
    app: &AppState,
    who: &str,
    action: &'static str,
    name: &str,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, RestError> {
    let out = tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| RestError::internal())?;
    // Un nom refusé n'est pas recopié dans le journal.
    let shown = commands::check_name(name).map_or("", |()| name);
    let result = if out.is_ok() { "ok" } else { "refused" };
    app.governance.audit(who, action, shown, result, json!({}));
    out.map_err(|e| RestError::bad_request(&e))
}

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let dir = dir(&app);
    let Ok((found, refused)) = tokio::task::spawn_blocking(move || commands::load(&dir)).await
    else {
        return RestError::internal().into_response();
    };
    done(Ok(json!({
        "commands": found.iter().map(row).collect::<Vec<_>>(),
        "refused": refused
            .iter()
            .map(|(name, reason)| json!({"name": name, "reason": reason}))
            .collect::<Vec<_>>(),
    })))
}

pub(super) async fn save(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    let (dir, n) = (dir(&app), name.clone());
    let work = move || commands::save(&dir, &n, &body.text);
    let saved = write(&app, &who, "command.save", &name, work).await;
    done(saved.map(|c| row(&c)))
}

pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    let (dir, n) = (dir(&app), name.clone());
    let work = move || commands::remove(&dir, &n);
    done(
        match write(&app, &who, "command.delete", &name, work).await {
            Ok(true) => Ok(json!({"ok": true})),
            Ok(false) => Err(RestError::Detail(
                StatusCode::NOT_FOUND,
                "no such command".into(),
            )),
            Err(e) => Err(e),
        },
    )
}
