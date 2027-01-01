//! `POST /api/audio/transcribe {data_url, mime_type?}` → `{ok, transcript, provider}` : la dictée de
//! hermex. Forme de `hermes_cli/web_routers/audio.py` (`transcribe_audio_upload`).
//!
//! Le texte vient d'un modèle de reconnaissance vocale que `config.yaml` DÉCLARE : l'usage `voice`
//! (`routing.voice`, un alias dont le provider est `openai-compatible` avec une clé présente), appelé
//! par `POST <base_url>/audio/transcriptions`. Sans ce routage, 400 : l'app garde la dictée d'iOS.
//!
//! Écarts assumés :
//! - Un seul réglage pour tout le serveur (`routing.voice`) : ni créneau `voice` de profil, ni
//!   `?profile=` (accepté et ignoré).
//! - Pas de filtre des hallucinations de Whisper sur un enregistrement silencieux : le texte du
//!   provider est rendu tel quel (vide : rien n'a été dit).
//! - `GET /api/audio/voice-config` répond `relais` pour la dictée et la synthèse (le micro et la
//!   lecture passent par ces routes ; jamais de clé au client). Pas de flux `*-stream`.
//! - `POST /api/audio/speak {text}` → `{ok, data_url, mime_type, provider}` : la synthèse vocale par le
//!   modèle que `routing.speech` DÉCLARE (provider `openai-compatible`, clé présente), appelé par
//!   `POST <base_url>/audio/speech`. Sans ce routage, 400 : l'app garde la voix d'iOS. Texte : 4 000
//!   caractères au plus.
//! - Le provider n'est jamais nommé au-delà de son nom déclaré ; la clé ne figure dans aucune
//!   réponse ni aucun journal.

use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_tools::stt_api::{transcribe, TranscribeRequest};
use neo_tools::tts_api::{synthesize, SpeechRequest};
use serde_json::{json, Value};

use super::{Params, RestError};
use crate::agent_tools::image_generate::target_of;
use crate::app::AppState;
use crate::routes_auth::authenticate;
use crate::uploads::decode_data_url;

/// Octets d'enregistrement au plus (comme upstream).
const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;
/// Corps JSON au plus : l'enregistrement en base64, plus l'enveloppe.
const MAX_BODY: usize = MAX_AUDIO_BYTES / 3 * 4 + 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(60);

fn detail(status: StatusCode, msg: &str) -> RestError {
    RestError::Detail(status, msg.to_owned())
}

/// Extension envoyée au provider, qui juge le format dessus (`audio/webm;codecs=opus` → `.webm`).
fn extension(mime: &str) -> &'static str {
    match mime.split(';').next().unwrap_or("").trim() {
        "audio/aac" => ".aac",
        "audio/flac" => ".flac",
        "audio/m4a" | "audio/x-m4a" => ".m4a",
        "audio/mp3" | "audio/mpeg" => ".mp3",
        "audio/mp4" => ".mp4",
        "audio/ogg" => ".ogg",
        "audio/wav" | "audio/wave" | "audio/x-wav" => ".wav",
        _ => ".webm",
    }
}

/// `POST /api/audio/transcribe`
pub(super) async fn transcribe_audio(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    match inner(&app, &login, uri.query(), req).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY).await.map_err(|_| {
        detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Audio recording is too large",
        )
    })?;
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(RestError::bad_request("Invalid audio payload"));
    };
    let url = body
        .get("data_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| RestError::bad_request("Invalid audio payload"))?;
    let (header_mime, audio) = decode_data_url(url).map_err(RestError::bad_request)?;
    let mime = body
        .get("mime_type")
        .and_then(Value::as_str)
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty())
        .or_else(|| Some(header_mime).filter(|m| !m.is_empty()))
        .unwrap_or_else(|| "audio/webm".to_owned());
    let kind = mime.split(';').next().unwrap_or("").trim();
    if !(kind.starts_with("audio/") || kind == "video/webm") {
        return Err(RestError::bad_request("Payload must be an audio recording"));
    }
    if audio.is_empty() {
        return Err(RestError::bad_request("Audio recording is empty"));
    }
    if audio.len() > MAX_AUDIO_BYTES {
        return Err(detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Audio recording is too large",
        ));
    }
    may_receive(
        app,
        login,
        query,
        app.models.config().routing.voice.as_deref(),
    )?;
    let (text, by) = hear(app, &audio, &mime)
        .await
        .map_err(|e| RestError::bad_request(&e))?;
    Ok(json!({"ok": true, "transcript": text, "provider": by}))
}

/// With `data_levels`, the voice of a conversation only goes to a provider that may receive the data of its agent
/// (`?profile=`, the default agent without it). An unknown agent counts as the default one.
fn may_receive(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    alias: Option<&str>,
) -> Result<(), RestError> {
    let cfg = app.models.config();
    let Some(model) = alias.and_then(|a| cfg.effective_models().remove(a)) else {
        return Ok(()); // no model: the call says so itself
    };
    let params = Params::parse(query)?;
    let agent = params
        .get("profile")
        .and_then(|p| neo_store::profile::canonical_profile_name(p).ok())
        .filter(|p| app.sessions.profiles.exists(p))
        .unwrap_or_else(|| neo_store::profile::DEFAULT_PROFILE.to_owned());
    if neo_store::data_levels::provider_may(&cfg, &app.sessions.profiles, &agent, &model.provider) {
        return Ok(());
    }
    app.governance.audit(
        login,
        "data_levels.refused",
        &agent,
        "denied",
        json!({"what": "voice", "provider": model.provider}),
    );
    Err(detail(
        StatusCode::FORBIDDEN,
        "the voice provider may not receive the data of this agent (data_levels)",
    ))
}

/// The text of a recording and the model that heard it. The error is already cleaned: it never holds the key.
pub(crate) async fn hear(
    app: &AppState,
    audio: &[u8],
    mime: &str,
) -> Result<(String, String), String> {
    let cfg = app.models.config();
    let target = target_of(&cfg, &app.config.data_dir, cfg.routing.voice.as_deref())
        .await
        .ok_or(
            "No speech-to-text model is set: declare one in `models` and name it in \
             `routing.voice` (a provider that is openai-compatible, with its API key)",
        )?;
    let mut raw = [0u8; 12];
    crate::auth::os_random(&mut raw).map_err(|_| "internal error")?;
    let boundary: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let text = transcribe(&TranscribeRequest {
        base_url: &target.base_url,
        key: &target.key,
        headers: &target.headers,
        query: &target.query,
        model_id: &target.model_id,
        audio,
        filename: &format!("audio{}", extension(mime)),
        mime_type: mime.split(';').next().unwrap_or("").trim(),
        boundary: &boundary,
        timeout: TIMEOUT,
    })
    .await?;
    Ok((text, target.alias))
}

/// Longest text one synthesis takes, in characters.
const MAX_SPEAK_CHARS: usize = 4000;
/// The voice asked from the provider (OpenAI's default voice).
const SPEAK_VOICE: &str = "alloy";
const SPEAK_FORMAT: &str = "mp3";
/// What [`say`] returns.
pub(crate) const SPOKEN_AS: &str = "audio/mpeg";

/// `GET /api/audio/voice-config`: the app's voice runs through this server for both directions.
pub(super) async fn voice_config(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let relay = json!({"mode": "relay"});
    let routing = &app.models.config().routing;
    // `*_ready`: the routing that serves each direction is declared (the web mic and read-aloud hide themselves otherwise).
    Json(json!({
        "ok": true,
        "stt": relay,
        "tts": relay,
        "stt_ready": routing.voice.is_some(),
        "tts_ready": routing.speech.is_some(),
    }))
    .into_response()
}

/// `POST /api/audio/speak`
pub(super) async fn speak(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    match speak_inner(&app, &login, uri.query(), req).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn speak_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    use base64::Engine as _;
    let bytes = to_bytes(req.into_body(), 64 * 1024)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "Text is too large"))?;
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(RestError::bad_request("Invalid speech payload"));
    };
    let text = body
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| RestError::bad_request("Text is required"))?;
    if text.chars().count() > MAX_SPEAK_CHARS {
        return Err(detail(StatusCode::PAYLOAD_TOO_LARGE, "Text is too large"));
    }
    may_receive(
        app,
        login,
        query,
        app.models.config().routing.speech.as_deref(),
    )?;
    let (audio, by) = say(app, text)
        .await
        .map_err(|e| RestError::bad_request(&e))?;
    let mime = SPOKEN_AS;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&audio);
    Ok(json!({
        "ok": true,
        "data_url": format!("data:{mime};base64,{encoded}"),
        "mime_type": mime,
        "provider": by,
    }))
}

/// `text` spoken, and the model that spoke.
pub(crate) async fn say(app: &AppState, text: &str) -> Result<(Vec<u8>, String), String> {
    let cfg = app.models.config();
    let target = target_of(&cfg, &app.config.data_dir, cfg.routing.speech.as_deref())
        .await
        .ok_or(
            "No text-to-speech model is set: declare one in `models` and name it in \
             `routing.speech` (a provider that is openai-compatible, with its API key)",
        )?;
    let audio = synthesize(&SpeechRequest {
        base_url: &target.base_url,
        key: &target.key,
        headers: &target.headers,
        query: &target.query,
        model_id: &target.model_id,
        voice: SPEAK_VOICE,
        reference: None,
        text,
        format: SPEAK_FORMAT,
        timeout: TIMEOUT,
    })
    .await?;
    Ok((audio, target.alias))
}
