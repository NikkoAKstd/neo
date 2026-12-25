//! `/api/voices` : les voix clonées de l'appelant (voir [`crate::voices`]). L'audio entre en `data:` et ne
//! ressort que comme essai synthétisé ; l'échantillon n'est jamais rendu.

use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use serde_json::{json, Value};

use super::settings::done;
use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;
use crate::voices;

/// Un échantillon de 15 Mio en base64, plus l'enveloppe JSON.
pub(super) const MAX_BODY: usize = 21 * 1024 * 1024;
const SAMPLE_TEXT: &str = "Bonjour, voici un essai de ma voix clonée.";

async fn login(app: &AppState, headers: &HeaderMap) -> Result<String, Response> {
    authenticate(app, headers)
        .await
        .map(|id| id.login)
        .map_err(IntoResponse::into_response)
}

fn row(v: &voices::Voice) -> Value {
    json!({"id": v.id, "name": v.name, "model": v.model, "created_at": v.created_at})
}

fn not_found() -> RestError {
    RestError::Detail(StatusCode::NOT_FOUND, "no such voice".into())
}

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let who = match login(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let home = &app.config.data_dir;
    done(Ok(json!({
        "available": voices::provider(&app.models.config(), home).is_some(),
        "models": voices::MODELS,
        "voices": voices::list(home, &who).iter().map(row).collect::<Vec<_>>(),
    })))
}

/// `POST /api/voices {name, model, consent: true, audio: "data:audio/wav;base64,…"}`.
pub(super) async fn add(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let who = match login(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    done(add_inner(&app, &who, req).await)
}

async fn add_inner(app: &AppState, who: &str, req: Request<Body>) -> Result<Value, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY).await.map_err(|_| {
        RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the sample is too large".into(),
        )
    })?;
    let body: Value =
        serde_json::from_slice(&bytes).map_err(|_| RestError::bad_request("invalid JSON"))?;
    if body["consent"] != json!(true) {
        return Err(RestError::bad_request(
            "`consent` must be true: only record your own voice",
        ));
    }
    let wav = body["audio"]
        .as_str()
        .and_then(|a| a.strip_prefix("data:audio/wav;base64,"))
        .and_then(|a| base64::engine::general_purpose::STANDARD.decode(a).ok())
        .ok_or_else(|| RestError::bad_request("`audio` must be a base64 WAV data URL"))?;
    let v = voices::add(
        &app.config.data_dir,
        who,
        body["name"].as_str().unwrap_or(""),
        body["model"].as_str().unwrap_or(""),
        &wav,
    )
    .map_err(|m| RestError::bad_request(&m))?;
    app.governance
        .audit(who, "voice.create", &v.id, "ok", json!({"model": v.model}));
    Ok(json!({"voice": row(&v)}))
}

pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let who = match login(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    done(match voices::remove(&app.config.data_dir, &who, &id) {
        Ok(true) => {
            app.governance
                .audit(&who, "voice.delete", &id, "ok", json!({}));
            Ok(json!({"ok": true}))
        }
        Ok(false) => Err(not_found()),
        Err(_) => Err(RestError::internal()),
    })
}

/// `POST /api/voices/{id}/test` : une courte phrase dite avec la voix (un appel payant).
pub(super) async fn test(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let who = match login(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    done(test_inner(&app, &who, &id).await)
}

async fn test_inner(app: &AppState, who: &str, id: &str) -> Result<Value, RestError> {
    let home = &app.config.data_dir;
    let name = voices::list(home, who)
        .into_iter()
        .find(|v| v.id == id)
        .ok_or_else(not_found)?
        .name;
    let (v, sample) = voices::find(home, who, &name).map_err(|_| RestError::internal())?;
    let audio = voices::speak(
        &app.models.config(),
        home,
        &v,
        &sample,
        SAMPLE_TEXT,
        Duration::from_secs(60),
    )
    .await
    .map_err(|m| RestError::Detail(StatusCode::BAD_GATEWAY, m))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(audio);
    Ok(json!({"data_url": format!("data:audio/mpeg;base64,{b64}")}))
}
