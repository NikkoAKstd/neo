//! `GET /api/automations` : les règles d'automatisation actives, les événements possibles et les tâches planifiées
//! qu'une règle peut lancer (id + nom). L'écriture passe par `PUT /api/server-config {key: "automations", value}`
//! (relue au redémarrage du serveur).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::json;

use super::settings::{authed, done};
use super::RestError;
use crate::app::AppState;

pub(super) async fn get(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(async {
        let cfg = app.models.config();
        let jobs = app.store.list_jobs().await.map_err(|_| RestError::internal())?;
        Ok(json!({
            "rules": cfg.automations,
            "events": neo_store::config::AUTOMATION_EVENTS,
            "jobs": jobs.iter().map(|j| json!({"id": j.id, "name": j.name})).collect::<Vec<_>>(),
        }))
    }
    .await)
}

/// `GET /api/role` -> `{"role": "admin"|"operator"|"reader"}` : le rôle de l'appelant, pour que l'interface
/// masque ce que le serveur refuserait de toute façon (les refus restent côté serveur).
pub(super) async fn role(State(app): State<AppState>, headers: HeaderMap) -> Response {
    match crate::routes_auth::authenticate(&app, &headers).await {
        Ok(id) => done(Ok(
            json!({"role": app.governance.role(&id.login).await.as_str(), "deployment": app.governance.describe()}),
        )),
        Err(e) => axum::response::IntoResponse::into_response(e),
    }
}
