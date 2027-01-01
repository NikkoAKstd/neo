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
        "full": full(&app),
    })))
}

/// The state of the full copies, without any address or key.
fn full(app: &AppState) -> serde_json::Value {
    let config = app.models.config();
    let cfg = &config.backup.full;
    let state = crate::fullbackup::State::read(&config.data_dir);
    let now = chrono::Utc::now().timestamp_millis();
    let storage = cfg.to.as_deref().map(|to| match to.split_once("://") {
        Some((scheme, _)) => scheme,
        None => "folder",
    });
    json!({
        "enabled": cfg.enabled,
        "storage": storage,
        "interval_h": cfg.interval_h,
        "encrypted": cfg.key_env.is_some(),
        "last_good": state.last_good,
        "verified_ms": state.verified_ms,
        "error": state.error,
        "too_old": cfg.enabled && state.too_old(cfg, now),
    })
}

pub(super) async fn run_full(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let config = app.models.config();
    if config.backup.full.to.is_none() {
        return done(Err(RestError::bad_request(
            "backup.full.to is not set in config.yaml",
        )));
    }
    done(
        match crate::fullbackup::run(&config.data_dir, &config.backup.full).await {
            Ok(_) => Ok(json!({"ok": true, "full": full(&app)})),
            Err(e) => Err(RestError::bad_request(&e.0)),
        },
    )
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
