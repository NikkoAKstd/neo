//! `POST /api/artifacts/{id}/ai-edit` et `POST /api/artifacts/{id}/image-service` : la retouche d'une image du Studio par le modèle de l'usage `image`
//! (`routing.image`), à la demande de la personne.
//!
//! Corps JSON : `{"prompt", "image", "mask"?, "marked"?}` ; `image`, `mask` (transparent là où l'on retouche, pour
//! `/images/edits`) et `marked` (l'image avec la zone teintée en rouge, pour `/chat/completions`) sont des PNG en
//! base64, que le navigateur a réduits. La réponse est l'image obtenue (octets, `Content-Type` jugé sur les octets) :
//! le Studio l'affiche, la personne la garde ou non, et l'enregistrement passe par le chemin habituel (nouvelle
//! version). Rien n'est écrit ici.
//!
//! `image-service` : même principe avec un service d'image auto-hébergé que l'administrateur a déclaré dans
//! `media.studio.services` (détourage `rembg`, agrandissement…) : `{"service", "image"}` ; l'adresse vient de la
//! configuration, jamais de la requête ; pas de plafond horaire (service local, sans coût de fournisseur).
//!
//! Un coût financier : l'artefact doit être une image que la personne peut modifier, le provider vient de
//! `routing.image` (jamais d'URL libre), au plus `media.image.max_per_hour` retouches par heure pour tout le
//! serveur (comptées à l'envoi : une requête partie est facturable), octets reçus au plus `media.image.max_bytes`,
//! délai `media.image.timeout_s`. Le coût rapporté par le provider est inscrit à la session de l'artefact.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use neo_core::media::sniff_image;
use neo_tools::image_api::{edit, service_call, Billed, EditApi, EditRequest};
use serde_json::Value;

use super::artifacts::{reachable, read_only, who};
use super::settings::done;
use super::RestError;
use crate::agent_tools::image_generate::target_of;
use crate::agent_tools::model_usage::record_media;
use crate::app::AppState;

/// Trois images PNG en base64 et leur JSON.
pub(super) const MAX_BODY: usize = 32 * 1024 * 1024;
/// Octets d'un PNG envoyé au provider, au plus.
const MAX_INPUT: usize = 8 * 1024 * 1024;
/// Octets du PNG envoyé à un service d'image local, au plus.
const MAX_SERVICE_INPUT: usize = 20 * 1024 * 1024;
/// Octets de l'image rendue par un service, au plus.
const MAX_SERVICE_OUTPUT: u64 = 64 * 1024 * 1024;
const MAX_PROMPT_CHARS: usize = 4_000;

static HOURLY: Mutex<VecDeque<Instant>> = Mutex::new(VecDeque::new());

/// Réserve une retouche sur le budget horaire du serveur.
fn reserve(max_per_hour: u32) -> Result<(), RestError> {
    let mut h = HOURLY.lock().unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    while h
        .front()
        .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(3600))
    {
        h.pop_front();
    }
    if h.len() >= max_per_hour as usize {
        return Err(RestError::Detail(
            StatusCode::TOO_MANY_REQUESTS,
            format!(
                "AI retouch limit reached for this hour ({max_per_hour}, media.image.max_per_hour); try again later"
            ),
        ));
    }
    h.push_back(now);
    Ok(())
}

fn png_field(
    v: &Value,
    key: &str,
    required: bool,
    max: usize,
) -> Result<Option<Vec<u8>>, RestError> {
    let Some(b64) = v.get(key).and_then(Value::as_str) else {
        return if required {
            Err(RestError::bad_request(&format!("{key} is required")))
        } else {
            Ok(None)
        };
    };
    if b64.len() / 4 * 3 > max + 3 {
        return Err(RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("{key} is too large"),
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| RestError::bad_request(&format!("{key} is not valid base64")))?;
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Err(RestError::bad_request(&format!(
            "{key} must be a PNG image"
        )));
    }
    Ok(Some(bytes))
}

pub(super) async fn ai_edit(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let id = id.map(|Path(i)| i).unwrap_or_default();
    match run(&app, &w, &id, &body).await {
        Ok((bytes, mime)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime.to_owned()),
                (header::CACHE_CONTROL, "no-store".to_owned()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => done(Err::<Value, _>(e)),
    }
}

/// `POST /api/artifacts/{id}/image-service` : l'image courante passe par un service déclaré, l'image rendue revient.
pub(super) async fn image_service(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let id = id.map(|Path(i)| i).unwrap_or_default();
    match run_service(&app, &w, &id, &body).await {
        Ok((bytes, mime)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime.to_owned()),
                (header::CACHE_CONTROL, "no-store".to_owned()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => done(Err::<Value, _>(e)),
    }
}

async fn run_service(
    app: &AppState,
    w: &super::artifacts::Who,
    id: &str,
    body: &[u8],
) -> Result<(Vec<u8>, &'static str), RestError> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| RestError::bad_request("Body must be a JSON object"))?;
    let a = reachable(app, &w.only, id).await?;
    if !w.can_write(app, &a) {
        return Err(read_only());
    }
    if a.kind != "image" {
        return Err(RestError::bad_request("Only an image can be processed"));
    }
    let cfg = app.models.config();
    let name = v.get("service").and_then(Value::as_str).unwrap_or("");
    let sv = cfg
        .media
        .studio
        .services
        .iter()
        .find(|s| s.id == name)
        .ok_or_else(|| RestError::bad_request("Unknown image service"))?;
    let image = png_field(&v, "image", true, MAX_SERVICE_INPUT)?.unwrap_or_default();
    let max = cfg.media.studio.max_bytes().min(MAX_SERVICE_OUTPUT) as usize;
    let bytes = service_call(
        &sv.url,
        &sv.protocol,
        &sv.field,
        &image,
        Duration::from_secs(sv.timeout_s),
        max,
    )
    .await
    .map_err(|e| RestError::bad_request(&e))?;
    let kind = sniff_image(&bytes).ok_or_else(|| {
        RestError::bad_request("the service returned something that is not an image")
    })?;
    Ok((bytes, kind.mime()))
}

async fn run(
    app: &AppState,
    w: &super::artifacts::Who,
    id: &str,
    body: &[u8],
) -> Result<(Vec<u8>, &'static str), RestError> {
    let v: Value = serde_json::from_slice(body)
        .map_err(|_| RestError::bad_request("Body must be a JSON object"))?;
    let a = reachable(app, &w.only, id).await?;
    if !w.can_write(app, &a) {
        return Err(read_only());
    }
    if a.kind != "image" {
        return Err(RestError::bad_request("Only an image can be retouched"));
    }
    let prompt: String = v
        .get("prompt")
        .and_then(Value::as_str)
        .map(|p| {
            p.chars()
                .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
                .collect::<String>()
        })
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty() && p.chars().count() <= MAX_PROMPT_CHARS)
        .ok_or_else(|| {
            RestError::bad_request(&format!(
                "prompt must be a non-empty string of at most {MAX_PROMPT_CHARS} characters"
            ))
        })?;
    let image = png_field(&v, "image", true, MAX_INPUT)?.unwrap_or_default();
    let mask = png_field(&v, "mask", false, MAX_INPUT)?;
    let marked = png_field(&v, "marked", false, MAX_INPUT)?;

    let cfg = app.models.config();
    let target = target_of(&cfg, &app.config.data_dir, cfg.routing.image.as_deref())
        .await
        .ok_or_else(|| {
            RestError::bad_request(
                "No image model is usable: declare one in `models`, name it in `routing.image` \
                 (a provider that is openai-compatible, with its API key set)",
            )
        })?;
    let s = &cfg.media.image;
    reserve(s.max_per_hour)?;
    let timeout = Duration::from_secs(s.timeout_s);
    let req = EditRequest {
        base_url: &target.base_url,
        key: &target.key,
        headers: &target.headers,
        query: &target.query,
        model_id: &target.model_id,
        prompt: &prompt,
        api: EditApi::choose(&s.edit_api, &target.model_id),
        image: &image,
        mask: mask.as_deref(),
        marked: marked.as_deref(),
        max_bytes: s.max_bytes as usize,
        timeout,
        site: cfg
            .web
            .policy
            .build()
            .ok()
            .filter(|p| !p.is_empty())
            .map(std::sync::Arc::new),
    };
    let mut billed = Billed::default();
    let answer = match tokio::time::timeout(timeout, edit(&req, &mut billed)).await {
        Ok(r) => r,
        Err(_) => Err(format!(
            "the image provider did not answer within {} s",
            timeout.as_secs()
        )),
    };
    // A billed answer is a cost, whatever happens to the bytes.
    if let Some(session) = &a.session_id {
        if answer.is_ok() || billed != Billed::default() {
            record_media(&app.store, session, &target.alias, billed).await;
        }
    }
    let bytes = answer.map_err(|e| RestError::bad_request(&e))?;
    let kind = sniff_image(&bytes).ok_or_else(|| {
        RestError::bad_request("the provider returned something that is not an image")
    })?;
    Ok((bytes, kind.mime()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_png_field_is_checked() {
        let png = base64::engine::general_purpose::STANDARD
            .encode([0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3]);
        let v = json!({"image": png, "mask": "AAAA", "bad": "***"});
        assert_eq!(
            png_field(&v, "image", true, MAX_INPUT)
                .ok()
                .flatten()
                .unwrap()
                .len(),
            11
        );
        assert!(png_field(&v, "marked", false, MAX_INPUT)
            .ok()
            .flatten()
            .is_none());
        assert!(png_field(&v, "marked", true, MAX_INPUT).is_err());
        assert!(
            png_field(&v, "mask", false, MAX_INPUT).is_err(),
            "not a PNG"
        );
        assert!(
            png_field(&v, "bad", false, MAX_INPUT).is_err(),
            "not base64"
        );
    }

    #[test]
    fn the_hourly_budget_is_enforced() {
        {
            HOURLY.lock().unwrap().clear();
        }
        for _ in 0..3 {
            assert!(reserve(3).is_ok());
        }
        assert!(reserve(3).is_err());
        HOURLY.lock().unwrap().clear();
    }
}
