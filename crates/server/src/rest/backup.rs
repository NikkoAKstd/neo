//! `GET /api/backup`, `POST /api/backup/run` et `POST /api/backup/restore` : la sauvegarde vers un dépôt Git privé
//! (`backup`, voir `crate::backup`). Administrateur seulement. Aucun jeton, aucune URL complète ne sort d'ici.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::json;

use super::settings::{authed, done};
use super::RestError;
use crate::app::AppState;

/// L'hôte du dépôt seulement.
fn host_of(url: &str) -> String {
    url.strip_prefix("https://")
        .and_then(|r| r.split('/').next())
        .unwrap_or("")
        .to_owned()
}

pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let cfg = app.models.config().backup.clone();
    done(Ok(json!({
        "configured": cfg.repo.is_some(),
        "enabled": cfg.enabled,
        "host": cfg.repo.as_deref().map(host_of),
        "branch": cfg.branch,
        "interval_h": cfg.interval_h,
        "has_token": cfg.token_env.is_some(),
        "last": app.backup.status(),
        "whitelist": crate::backup::WHITELIST,
    })))
}

pub(super) async fn run(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let cfg = app.models.config().backup.clone();
    if cfg.repo.is_none() {
        return done(Err(RestError::bad_request(
            "backup.repo is not set in config.yaml",
        )));
    }
    done(Ok(json!({"ok": true, "last": app.backup.run(&cfg).await})))
}

pub(super) async fn restore(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let cfg = app.models.config().backup.clone();
    if cfg.repo.is_none() {
        return done(Err(RestError::bad_request(
            "backup.repo is not set in config.yaml",
        )));
    }
    done(match app.backup.restore(&cfg).await {
        Ok((aside, files)) => Ok(json!({
            "ok": true,
            "files": files,
            "previous_kept_in": aside.file_name().map(|n| n.to_string_lossy().into_owned()),
            "restart_required": true,
        })),
        Err(m) => Err(RestError::bad_request(&m)),
    })
}
