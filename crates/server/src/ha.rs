//! Haute disponibilité (PostgreSQL) : attendre d'être le serveur actif, puis le rester.
//!
//! Avant de devenir actif, le serveur se tient en *standby* : il écoute déjà sur son adresse, mais
//! ne répond que `/api/health` (200, `"role": "standby"`, pour la sonde de vie) et 503 à tout le
//! reste (la sonde de disponibilité, `/api/status`, le tient hors du trafic). Une fois le verrou
//! obtenu ([`neo_store::ha::Leadership`]), il démarre normalement ; s'il le perd, il s'arrête
//! sur-le-champ (le superviseur le relance, en standby).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    home: &Path,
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

/// How long one look at the shared folder may take.
const FOLDER_WAIT: Duration = Duration::from_secs(5);
/// The pause between two looks while all is well.
const FOLDER_EVERY: Duration = Duration::from_secs(5);
/// How many looks in a row must fail before the folder is given up.
const FOLDER_FAILURES: u32 = 3;

/// One look at the shared folder: its mark, if it has one yet. Done on a thread of its own, because a network file
/// system that does not answer blocks its caller without an error.
fn look(
    wait: Duration,
    see: impl FnOnce() -> std::io::Result<Option<String>> + Send + 'static,
) -> Result<Option<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("shared-folder".into())
        .spawn(move || {
            let _ = tx.send(see());
        })
        .map_err(|e| e.to_string())?;
    match rx.recv_timeout(wait) {
        Ok(seen) => seen.map_err(|e| e.to_string()),
        Err(_) => Err(format!("no answer in {} s", wait.as_secs())),
    }
}

/// Watches the shared folder of the active server, from the moment it holds the lock: a folder that is gone, silent or
/// replaced by another one ends the process at once, which frees the lock for a server that can reach it. It does not
/// use the async runtime, which calls blocked on the folder could hold.
pub fn watch_folder(home: PathBuf, log: Logger) {
    std::thread::spawn(move || {
        let (mut mark, mut failures) = (None, 0);
        loop {
            let dir = home.clone();
            let seen = look(FOLDER_WAIT, move || {
                dir.join(neo_store::config::CONFIG_FILE).metadata()?;
                neo_store::folder::read(&dir)
            });
            let why = match seen {
                Ok(seen) if mark.is_none() || seen == mark => {
                    mark = seen;
                    failures = 0;
                    std::thread::sleep(FOLDER_EVERY);
                    continue;
                }
                Ok(_) => "it is not the same folder any more".to_owned(),
                Err(e) => e,
            };
            failures += 1;
            log.warn(&format!(
                "ha: the shared data folder {} is unavailable ({why}), {failures}/{FOLDER_FAILURES}",
                home.display()
            ));
            if failures >= FOLDER_FAILURES {
                log.warn("ha: giving up the active role; exiting");
                std::process::exit(i32::from(LOST_LEADERSHIP_EXIT));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_does_not_answer_is_given_up_in_time() {
        let begun = std::time::Instant::now();
        let seen = look(Duration::from_millis(100), || {
            std::thread::sleep(Duration::from_secs(30));
            Ok(None)
        });
        assert!(seen.unwrap_err().contains("no answer"));
        assert!(begun.elapsed() < Duration::from_secs(10));
    }
}
