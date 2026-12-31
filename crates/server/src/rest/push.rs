//! `GET /api/plugins/hermex-push/{pairing,capabilities}` : ce que l'app de hermex lit pour appairer le
//! téléphone aux notifications push (voir `crate::push`). Le serveur EST le plugin : aucune
//! installation ni aucun redémarrage n'est nécessaire.
//!
//! - `pairing` : 409 tant que `HERMEX_PUSH_RELAY_URL` n'est pas réglée (l'app l'écrit alors par
//!   `PUT /api/env` et relit) ; 500 si les clés ne se lisent pas.
//! - `capabilities` : `{plugin_version, routes}` ; seules les routes de ce fichier sont annoncées
//!   (pas de `git` d'écriture réseau, de `restart` ni de `provider-quota`).

use crate::push::web::DEVICES;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::RestError;
use crate::app::AppState;
use crate::push::{PairingError, CONTRACT_VERSION};
use crate::routes_auth::authenticate;

pub(super) async fn pairing(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let Some(push) = app.sessions.push.get() else {
        return RestError::not_found("Plugin not found").into_response();
    };
    match push.pairing() {
        Ok(v) => Json(v).into_response(),
        Err(PairingError::RelayUnset) => RestError::Detail(
            StatusCode::CONFLICT,
            "HERMEX_PUSH_RELAY_URL is not set".into(),
        )
        .into_response(),
        Err(PairingError::Keys) => RestError::internal().into_response(),
    }
}

pub(super) async fn capabilities(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    Json(json!({
        "plugin_version": CONTRACT_VERSION,
        "routes": ["GET /pairing", "GET /capabilities"],
    }))
    .into_response()
}

// ---------------------------------------------------------------- Web Push (WebUI installée)

use serde::Deserialize;

use crate::push::web::{Delivery, WebPushError};

#[derive(Deserialize)]
pub(super) struct SubKeys {
    p256dh: String,
    auth: String,
}

/// Une `PushSubscription.toJSON()` du navigateur.
#[derive(Deserialize)]
pub(super) struct SubscribeBody {
    endpoint: String,
    keys: SubKeys,
    /// La langue de l'interface, pour les libellés de la notification.
    #[serde(default)]
    lang: String,
}

#[derive(Deserialize)]
pub(super) struct EndpointBody {
    endpoint: String,
}

/// `GET /api/push/web` : la clé publique VAPID (pour `pushManager.subscribe`) et le nombre d'appareils.
pub(super) async fn web_key(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let Some(push) = app.sessions.push.get() else {
        return RestError::not_found("Push is not available").into_response();
    };
    match push.web().public_key() {
        Ok(k) => Json(json!({"public_key": k, "devices": push.web().count()})).into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}

/// `POST /api/push/web/subscribe`
pub(super) async fn web_subscribe(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<SubscribeBody>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(w) => w,
        Err(e) => return e.into_response(),
    };
    let Some(push) = app.sessions.push.get() else {
        return RestError::not_found("Push is not available").into_response();
    };
    match push.web().subscribe(
        &b.endpoint,
        &b.keys.p256dh,
        &b.keys.auth,
        &b.lang,
        &who.login,
    ) {
        Ok((mine, all)) => {
            // Said once, by the subscription that crosses the line.
            let mut warned = DEVICES.near(all - 1, &mut false).is_some();
            app.sessions.warn_limit(DEVICES.near(all, &mut warned));
            Json(json!({"ok": true, "devices": mine})).into_response()
        }
        Err(WebPushError::Invalid) => RestError::bad_request(
            "this subscription does not come from a known browser push service",
        )
        .into_response(),
        Err(WebPushError::Full(full)) => {
            RestError::bad_request(&full.message(
                "remove one first (on that device, Settings › Appearance › Notifications)",
            ))
            .into_response()
        }
        Err(WebPushError::Io) => RestError::internal().into_response(),
    }
}

/// `POST /api/push/web/unsubscribe`
pub(super) async fn web_unsubscribe(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<EndpointBody>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let Some(push) = app.sessions.push.get() else {
        return RestError::not_found("Push is not available").into_response();
    };
    let removed = push.web().unsubscribe(&b.endpoint);
    Json(json!({"ok": true, "removed": removed, "devices": push.web().count()})).into_response()
}

/// `POST /api/push/web/test` : une notification d'essai, à cet appareil seulement.
pub(super) async fn web_test(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<EndpointBody>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let Some(push) = app.sessions.push.get() else {
        return RestError::not_found("Push is not available").into_response();
    };
    match push.web().test(&b.endpoint).await {
        None => RestError::not_found("this device is not subscribed").into_response(),
        Some(Delivery::Sent) => Json(json!({"ok": true})).into_response(),
        Some(Delivery::Gone) => RestError::Detail(
            StatusCode::GONE,
            "the push service dropped this subscription: turn notifications on again".into(),
        )
        .into_response(),
        Some(Delivery::Failed) => RestError::Detail(
            StatusCode::BAD_GATEWAY,
            "the push service did not accept the message".into(),
        )
        .into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct AnswerBody {
    request_id: String,
    choice: String,
}

/// `POST /api/sessions/{id}/approval` : les boutons d'une notification (`sw.js`), application fermée. Même jeton et
/// mêmes contrôles que l'écran ; rien de durable ne s'accorde d'ici (`once` ou `deny`). `resolved: 0` : la carte
/// n'attend plus.
pub(super) async fn answer_approval(
    State(app): State<AppState>,
    Path(session): Path<String>,
    headers: HeaderMap,
    Json(b): Json<AnswerBody>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(w) => w,
        Err(e) => return e.into_response(),
    };
    if !matches!(b.choice.as_str(), "once" | "deny") {
        return RestError::bad_request("the choice must be once or deny").into_response();
    }
    let params = json!({"session_id": session, "request_id": b.request_id, "choice": b.choice});
    let sent = Box::pin(async {});
    match crate::methods::approvals::answer(&app.sessions, &who.login, &params, sent).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => RestError::not_found("Session not found").into_response(),
    }
}
