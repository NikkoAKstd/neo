//! `GET /api/studio` (ce qui est installé) et `POST /api/studio/{éditeur}/install` (installer un éditeur, en
//! arrière-plan). L'état se lit à tout rôle ; l'installation est réservée à l'administrateur
//! (`/api/studio` est dans `ADMIN_WRITE`, voir `roles.rs`).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::settings::{authed, done};
use super::RestError;
use crate::app::AppState;
use crate::studio::{self, Editor, Source};

pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let mut st = studio::status(&app.config.data_dir);
    // La taille maximale d'un média que le Studio écrit (`media.studio.max_mb`) : les éditeurs d'image et de vidéo la lisent.
    st["media_max_bytes"] = json!(app.config.media.studio.max_bytes());
    // La retouche d'image par IA a besoin d'un modèle `routing.image` utilisable (provider, clé).
    let cfg = app.models.config();
    st["ai_image"] = json!(crate::agent_tools::image_generate::available(
        &cfg,
        &app.config.data_dir
    ));
    // Les services d'image que l'administrateur a déclarés (libellés seulement : jamais leur adresse).
    st["services"] = json!(app
        .models
        .config()
        .media
        .studio
        .services
        .iter()
        .map(|s| json!({"id": s.id, "label": s.label}))
        .collect::<Vec<_>>());
    st["drawio_mcp"] = crate::drawio_mcp::status(&app.config.data_dir);
    done(Ok(st))
}

pub(super) async fn install_editor(
    State(app): State<AppState>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    if name == "drawio-mcp" {
        return install_drawio_mcp(app, headers).await;
    }
    let Some(editor) = Editor::parse(&name) else {
        return done(Err(RestError::bad_request("unknown editor")));
    };
    if studio::status(&app.config.data_dir)[editor.id()]["state"] == "installing" {
        return done(Err(RestError::bad_request(
            "an installation is already running",
        )));
    }
    let dir = app.config.data_dir.clone();
    // Le téléchargement et l'extraction durent : on répond tout de suite, l'état se lit par `GET`.
    tokio::spawn(async move {
        let _ = studio::install(&dir, editor, Source::Download).await;
    });
    (
        StatusCode::ACCEPTED,
        axum::Json(json!({"ok": true, "state": "installing"})),
    )
        .into_response()
}

/// Installe le serveur MCP draw.io puis déclare `mcp_servers.drawio` (administrateur seulement : l'entrée lance un
/// programme sur l'hôte) et recharge le pool MCP.
async fn install_drawio_mcp(app: AppState, headers: HeaderMap) -> Response {
    let actor = match super::mcp::owner_of(&app, &headers).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    if crate::drawio_mcp::status(&app.config.data_dir)["state"] == "installing" {
        return done(Err(RestError::bad_request(
            "an installation is already running",
        )));
    }
    tokio::spawn(async move {
        let dir = app.config.data_dir.clone();
        if crate::drawio_mcp::install(&dir, None).await.is_err() {
            return;
        }
        match crate::drawio_mcp::declare(&dir, false).await {
            Ok(written) => {
                app.governance.audit(
                    &actor,
                    "mcp.server.add",
                    crate::drawio_mcp::SERVER_NAME,
                    "ok",
                    json!({"launches_program": true, "from": "studio", "declared": written}),
                );
                if let Ok(svc) = super::mcp::service(&app) {
                    let _ = svc.reload().await;
                }
            }
            Err(m) => {
                app.governance.audit(
                    &actor,
                    "mcp.server.add",
                    crate::drawio_mcp::SERVER_NAME,
                    "refused",
                    json!({"error": m}),
                );
            }
        }
    });
    (
        StatusCode::ACCEPTED,
        axum::Json(json!({"ok": true, "state": "installing"})),
    )
        .into_response()
}
