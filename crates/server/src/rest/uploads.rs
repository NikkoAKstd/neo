//! `POST /api/chat/image-upload {filename, data_url}` → `{ok, path, name, bytes, mime_type}` : garde
//! une image envoyée par l'app pour que `vision_analyze` puisse la lire (voir [`crate::uploads`]).
//! `path` est `/uploads/<nom>` ; le paramètre `profile` est accepté et ignoré.

use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;
use crate::uploads::{self, UploadError};

/// Corps JSON au plus : l'image (25 Mio) en base64, plus l'enveloppe.
const MAX_BODY: usize = uploads::MAX_IMAGE_BYTES / 3 * 4 + 64 * 1024;

fn detail(status: StatusCode, msg: &str) -> RestError {
    RestError::Detail(status, msg.to_owned())
}

/// `POST /api/chat/image-upload`
pub(super) async fn image(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    match image_inner(&app, req).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn image_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY).await.map_err(|_| {
        detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Image is too large; cap is 25 MB",
        )
    })?;
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(RestError::bad_request("the body must be a JSON object"));
    };
    let url = body
        .get("data_url")
        .and_then(Value::as_str)
        .ok_or_else(|| RestError::bad_request("data_url is required"))?;
    let filename = body.get("filename").and_then(Value::as_str).unwrap_or("");
    let (mime, data) = uploads::decode_data_url(url).map_err(RestError::bad_request)?;
    if !mime.starts_with("image/") {
        return Err(RestError::bad_request("Upload payload must be an image"));
    }
    let dir = app.config.data_dir.clone();
    let name_in = filename.to_owned();
    let stored = tokio::task::spawn_blocking(move || {
        uploads::store_image(&dir, &name_in, &data, crate::auth::os_random)
            .map(|(n, k)| (n, k, data.len()))
    })
    .await
    .map_err(|_| RestError::internal())?;
    match stored {
        Ok((name, kind, len)) => Ok(json!({
            "ok": true,
            "path": format!("{}{name}", uploads::UPLOAD_PREFIX),
            "name": name,
            "bytes": len,
            "mime_type": kind.mime(),
        })),
        Err(UploadError::NotAnImage) => Err(RestError::bad_request("Unsupported image type")),
        Err(UploadError::TooLarge) => Err(detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Image is too large; cap is 25 MB",
        )),
        Err(UploadError::Storage) => Err(detail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not write image",
        )),
    }
}
