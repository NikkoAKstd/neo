//! `/api/semantic`: the index of the search by meaning (`crate::semantic`), for an administrator.
//!
//! - `GET` → `{enabled: false}`, or its model, where the text goes, what is indexed, what waits, today's tokens and
//!   the last problem;
//! - `POST {paused}`: stops or resumes the indexing; searches go on with what is indexed.

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::settings::done;
use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;

async fn now(app: &AppState) -> Result<Value, RestError> {
    match &app.semantic {
        Some(s) => s.status().await.map_err(|_| RestError::internal()),
        None => Ok(json!({"enabled": false})),
    }
}

pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    done(now(&app).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pause {
    paused: bool,
}

pub(super) async fn pause(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<Pause>, JsonRejection>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let (Ok(Json(p)), Some(s)) = (body, &app.semantic) else {
        return RestError::bad_request("the search by meaning is off, or `paused` is missing")
            .into_response();
    };
    if s.pause(p.paused).await.is_err() {
        return RestError::internal().into_response();
    }
    done(now(&app).await)
}
