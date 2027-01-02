//! `GET /api/interface` : les choix d'affichage par défaut de `config.yaml` (`interface:`), pour toute personne
//! connectée. Relus à chaque appel : un changement vaut au prochain chargement de la page, sans redémarrage.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use neo_store::config::Config;
use neo_store::interface_config::InterfaceSettings;
use serde_json::json;

use super::settings::{authed, done};
use crate::app::AppState;

pub(super) async fn get(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let i = current(&app).await;
    done(Ok(
        json!({ "reasoning": i.reasoning, "share_days": i.share_days, "ratings": i.ratings }),
    ))
}

/// `interface:` tel que le fichier le dit maintenant. Un fichier devenu invalide n'empêche pas d'afficher une
/// conversation : les valeurs du démarrage.
pub(crate) async fn current(app: &AppState) -> InterfaceSettings {
    let home = app.db_path.parent().map(|p| p.to_path_buf());
    tokio::task::spawn_blocking(move || Config::load(&home.unwrap_or_default()).ok())
        .await
        .ok()
        .flatten()
        .map_or_else(|| app.config.interface.clone(), |c| c.interface)
}
