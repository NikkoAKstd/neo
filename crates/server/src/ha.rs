//! Haute disponibilité (PostgreSQL) : attendre d'être le serveur actif, puis le rester.
//!
//! Avant de devenir actif, le serveur se tient en *standby* : il écoute déjà sur son adresse, mais
//! ne répond que `/api/health` (200, `"role": "standby"`, pour la sonde de vie) et 503 à tout le
//! reste (la sonde de disponibilité, `/api/status`, le tient hors du trafic). Une fois le verrou
//! obtenu ([`neo_store::ha::Leadership`]), il démarre normalement ; s'il le perd, il s'arrête
//! sur-le-champ (le superviseur le relance, en standby).

use std::net::SocketAddr;

use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use neo_store::ha::Leadership;
use serde_json::json;

use crate::log::Logger;

/// Le code de sortie d'un leader qui a perdu son verrou.
pub const LOST_LEADERSHIP_EXIT: u8 = 76;

/// The variable the documentation and the Helm chart give the PostgreSQL URL in.
pub const DATABASE_URL_ENV: &str = "NEO_DATABASE_URL";

/// A data folder without a `config.yaml` is a first launch, or a shared volume that is not mounted. When the
/// environment names a PostgreSQL database, it is the second: going on would write a default configuration and
/// serve an empty SQLite database next to the real one.
pub fn refuse_a_folder_that_is_not_there(
    home: &std::path::Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    if env(DATABASE_URL_ENV).is_none_or(|v| v.trim().is_empty()) {
        return Ok(());
    }
    Err(format!(
        "{DATABASE_URL_ENV} is set but {home} has no {file}: is the shared data folder mounted? \
         Nothing was written. For a new installation, first run \
         `neo config set database.url_env {DATABASE_URL_ENV}`",
        home = home.display(),
        file = neo_store::config::CONFIG_FILE,
    ))
}

async fn standby(uri: Uri) -> Response {
    if uri.path() == "/api/health" {
        return Json(json!({
            "ok": true,
            "role": "standby",
            "version": crate::VERSION,
        }))
        .into_response();
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::RETRY_AFTER, "5")],
        Json(json!({"detail": "standby: another Neo server is active"})),
    )
        .into_response()
}

/// Attend le verrou du serveur actif en répondant en standby sur `listen`. Rend le verrou, le
/// port libéré.
pub async fn wait_for_leadership(
    url: &str,
    listen: SocketAddr,
    log: &Logger,
) -> Result<Leadership, String> {
    let listener = crate::app::bind_listener(listen)
        .await
        .map_err(|e| e.to_string())?;
    let stop = tokio_util::sync::CancellationToken::new();
    let server = {
        let stop = stop.clone();
        tokio::spawn(async move {
            let app = Router::new().fallback(standby);
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move { stop.cancelled().await })
                .await;
        })
    };
    let mut last = String::new();
    let leadership = Leadership::acquire(url, |why| {
        // Une ligne quand la raison change, pas à chaque essai.
        if why != last {
            log.info(&format!("ha: standby ({why}), waiting"));
            last = why.to_owned();
        }
    })
    .await;
    stop.cancel();
    let _ = server.await;
    let l = leadership?;
    log.info("ha: this server is now the active one");
    Ok(l)
}

/// Surveille le verrou ; s'il n'est plus sûr, le processus s'arrête aussitôt (pas d'arrêt en
/// douceur : un autre serveur va prendre la main, celui-ci ne doit plus rien écrire).
pub fn watch(leadership: Leadership, log: Logger) {
    tokio::spawn(async move {
        let why = leadership.lost().await;
        log.warn(&format!("ha: lost the active role ({why}); exiting"));
        std::process::exit(i32::from(LOST_LEADERSHIP_EXIT));
    });
}
