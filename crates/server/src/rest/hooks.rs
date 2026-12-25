//! Inbound webhooks.
//!
//! - `POST /api/hooks/{id}`: the address of a scheduled job, called by an outside service. No identity
//!   here: the caller proves it knows the secret of the address (`crate::hook_auth`), or is refused. The
//!   answer never waits for the run: `202 {"accepted":true}`; `200` for a repeated delivery or a GitHub
//!   `ping`; `401` without a proof; `404` for an unknown address, or with `cron.hooks.enabled: false`;
//!   `409` while the job is paused; `413`, `415` for a body too large or not text; `429` past the rate, or
//!   with too many deliveries waiting.
//!   The same address with the id of a repository whose issues are handed to the agent (`code::issues`)
//!   only makes the server look at GitHub now.
//! - `GET|POST|DELETE /api/cron/hooks/{job}` (an administrator): reads, opens or renews, closes the
//!   address of a job. The secret is in the answer of `POST`, and nowhere else.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use neo_store::{CronHook, StoreError};
use serde_json::{json, Value};

use super::RestError;
use crate::app::AppState;
use crate::cron::hooks::{clean_event, readable, Delivered, KIND};
use crate::routes_auth::authenticate;

/// Largest body accepted. What the run receives is shorter (see `cron::hooks`).
const MAX_BODY: usize = 1024 * 1024;
/// Deliveries listed to the person.
const LISTED: usize = 10;
/// Longest delivery id a sender may give.
const MAX_DELIVERY_ID: usize = 128;

pub fn public_routes() -> Router<AppState> {
    Router::new().route(
        "/api/hooks/{id}",
        post(receive).layer(DefaultBodyLimit::max(MAX_BODY)),
    )
}

fn answer(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn refuse(status: StatusCode, detail: &str) -> Response {
    answer(status, json!({"detail": detail}))
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// The sender's own id of this delivery: the same one twice is one delivery.
fn delivery_id(headers: &HeaderMap) -> Option<&str> {
    [
        "x-github-delivery",
        "x-neo-delivery",
        "x-gitlab-event-uuid",
        "idempotency-key",
    ]
    .iter()
    .find_map(|h| text(headers, h))
    .filter(|v| v.len() <= MAX_DELIVERY_ID)
}

fn event(headers: &HeaderMap) -> String {
    ["x-github-event", "x-neo-event", "x-gitlab-event"]
        .iter()
        .find_map(|h| text(headers, h))
        .map(clean_event)
        .unwrap_or_default()
}

async fn receive(
    State(app): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let settings = &app.config.cron.hooks;
    let unknown = || refuse(StatusCode::NOT_FOUND, "not found");
    if !settings.enabled {
        return unknown();
    }
    if id.starts_with(crate::code::issues::ID_PREFIX) {
        return repository_moved(&app, &id, &headers, &body).await;
    }
    let hook = match app.store.cron_hook(&id).await {
        Ok(Some(h)) => h,
        Ok(None) => return unknown(),
        Err(_) => return refuse(StatusCode::SERVICE_UNAVAILABLE, "try again later"),
    };
    if !crate::hook_auth::proves(
        &app.config.data_dir,
        KIND,
        &hook.id,
        hook.generation,
        &headers,
        &body,
    ) {
        app.governance
            .audit("webhook", "hook.call", &hook.job_id, "denied", json!({}));
        return refuse(StatusCode::UNAUTHORIZED, "signature or token required");
    }
    let event = event(&headers);
    if event == "ping" {
        return answer(StatusCode::OK, json!({"ok": true, "ping": true}));
    }
    let form = text(&headers, "content-type")
        .is_some_and(|c| c.starts_with("application/x-www-form-urlencoded"));
    let Some(content) = readable(&body, form) else {
        return refuse(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "the body must be UTF-8 text (JSON, a form, plain text)",
        );
    };
    match app
        .cron
        .deliver_hook(
            &hook,
            delivery_id(&headers),
            &event,
            &content,
            settings.max_per_minute,
        )
        .await
    {
        Delivered::Queued => answer(StatusCode::ACCEPTED, json!({"accepted": true})),
        Delivered::Repeated => answer(StatusCode::OK, json!({"accepted": false, "repeated": true})),
        Delivered::Stopped => refuse(StatusCode::CONFLICT, "this job is paused"),
        Delivered::TooMany => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            Json(json!({"detail": "too many deliveries"})),
        )
            .into_response(),
        Delivered::Failed => refuse(StatusCode::SERVICE_UNAVAILABLE, "try again later"),
    }
}

/// The forge says that something happened in a repository whose issues are handed to the agent: it is looked at
/// now. What the call holds is not read, only its proof.
async fn repository_moved(app: &AppState, id: &str, headers: &HeaderMap, body: &[u8]) -> Response {
    let unknown = || refuse(StatusCode::NOT_FOUND, "not found");
    let Some(code) = app.sessions.code.get() else {
        return unknown();
    };
    let w = match app.store.issue_watch(id).await {
        Ok(Some(w)) if w.generation > 0 => w,
        Ok(_) => return unknown(),
        Err(_) => return refuse(StatusCode::SERVICE_UNAVAILABLE, "try again later"),
    };
    let kind = crate::code::issues::KIND;
    if !crate::hook_auth::proves(
        &app.config.data_dir,
        kind,
        &w.id,
        w.generation,
        headers,
        body,
    ) {
        app.governance
            .audit("webhook", "hook.call", &w.repo, "denied", json!({}));
        return refuse(StatusCode::UNAUTHORIZED, "signature or token required");
    }
    if event(headers) == "ping" {
        return answer(StatusCode::OK, json!({"ok": true, "ping": true}));
    }
    code.look_soon();
    answer(StatusCode::ACCEPTED, json!({"accepted": true}))
}

fn storage(e: StoreError) -> RestError {
    match e {
        StoreError::NotFound(_) => RestError::not_found("Job not found"),
        StoreError::InvalidContent(m) => RestError::bad_request(&m),
        _ => RestError::internal(),
    }
}

/// The address as the person copies it: complete when the server knows its public name.
fn hook_json(app: &AppState, hook: &CronHook) -> Value {
    json!({
        "path": format!("/api/hooks/{}", hook.id),
        "public_url": app.config.cron.hooks.public_url.trim_end_matches('/'),
        "enabled": app.config.cron.hooks.enabled,
        "created_by": hook.created_by,
        "created_at": hook.created_at / 1000,
    })
}

fn reply(r: Result<Value, RestError>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /api/cron/hooks/{job}` -> `{"hook": null | {…}, "deliveries": […]}`
pub(super) async fn show(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(job): Path<String>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    reply(
        async {
            app.store.get_job(&job).await.map_err(storage)?;
            let hook = app.store.cron_hook_of(&job).await.map_err(storage)?;
            let list = app
                .store
                .hook_deliveries(&job, LISTED)
                .await
                .map_err(storage)?;
            let deliveries: Vec<Value> = list
                .iter()
                .map(|d| {
                    json!({"event": d.event, "received_at": d.received_at / 1000,
                           "waiting": d.taken_at.is_none()})
                })
                .collect();
            Ok(json!({
                "hook": hook.map(|h| hook_json(&app, &h)),
                "deliveries": deliveries,
            }))
        }
        .await,
    )
}

/// `POST /api/cron/hooks/{job}`: opens the address, or gives the one it has a new secret.
pub(super) async fn open(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(job): Path<String>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    reply(
        async {
            let (hook, secret) = app.cron.open_hook(&job, &who).await.map_err(storage)?;
            let mut v = hook_json(&app, &hook);
            v["secret"] = json!(secret);
            Ok(json!({ "hook": v }))
        }
        .await,
    )
}

/// `DELETE /api/cron/hooks/{job}`: the address answers 404 from now on.
pub(super) async fn close(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(job): Path<String>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    reply(
        async {
            app.store.get_job(&job).await.map_err(storage)?;
            let closed = app.store.close_cron_hook(&job).await.map_err(storage)?;
            Ok(json!({"ok": true, "closed": closed}))
        }
        .await,
    )
}
