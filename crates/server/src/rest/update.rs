//! `GET /api/update`, `POST /api/update/check` et `POST /api/update/install` : la version courante, la dernière release
//! connue, une vérification à la demande et l'installation (qui redémarre le serveur). Administrateur seulement.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::json;

use super::settings::{authed, done};
use super::RestError;
use crate::app::AppState;
use crate::updater::{self, Installed, RootRun, RootUpdate};

fn view(app: &AppState) -> serde_json::Value {
    let u = &app.models.config().update;
    // Une mise à jour faite par le service root se suit ici : ce serveur est redémarré au milieu.
    let (running, failed) = match RootUpdate::here().state() {
        Some(RootRun::Running) => (true, None),
        Some(RootRun::Failed(why)) => (false, Some(why)),
        _ => (false, None),
    };
    json!({
        "status": app.updater.status(),
        "manual": updater::manual(&u.repo),
        "running": running,
        "failed": failed,
        "check": u.check,
        "auto_install": u.auto_install,
        "interval_h": u.check_interval_h,
    })
}

pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(Ok(view(&app)))
}

pub(super) async fn check(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let cfg = app.models.config().update.clone();
    done(match app.updater.check(&cfg).await {
        Ok(_) => Ok(view(&app)),
        Err(m) => Err(RestError::bad_request(&m)),
    })
}

pub(super) async fn install(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    if !app.updater.status().available {
        return done(Err(RestError::bad_request(
            "no newer release is known: check first",
        )));
    }
    let repo = app.models.config().update.repo.clone();
    done(match updater::install(&repo).await {
        Ok(Installed::ByRoot) => Ok(json!({"ok": true, "restarting": false})),
        Ok(Installed::Restart) => {
            crate::app::request_restart(&app.shutdown);
            Ok(json!({"ok": true, "restarting": true}))
        }
        Err(m) => Err(RestError::bad_request(&m)),
    })
}
