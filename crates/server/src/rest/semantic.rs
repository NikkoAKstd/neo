//! `/api/semantic`: the index of the search by meaning (`crate::semantic`), for an administrator.
//!
//! - `GET` → `{enabled: false}`, or its model, where the text goes, what is indexed, what waits, what is kept out,
//!   today's tokens and the last problem. `next`: what the configuration file would do at the next start, when it is
//!   not what runs, so that the model and the scope are known before anything is turned on;
//! - `POST {paused}`: stops or resumes the indexing; searches go on with what is indexed;
//! - `DELETE`: drops the whole index and pauses it.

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
use crate::semantic::outlook;
use neo_store::config::Config;

async fn now(app: &AppState) -> Result<Value, RestError> {
    let mut v = match &app.semantic {
        Some(s) => s.status().await.map_err(|_| RestError::internal())?,
        None => json!({"enabled": false}),
    };
    let home = app.secrets.home.clone();
    let file = tokio::task::spawn_blocking(move || Config::load(&home).ok());
    if let Ok(Some(file)) = file.await {
        let next = outlook(&file);
        // Off and never set up: there is nothing to announce.
        if next != outlook(&app.config) || (app.semantic.is_none() && next["provider"] != "") {
            v["next"] = next;
        }
    }
    Ok(v)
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

pub(super) async fn erase(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let Some(s) = &app.semantic else {
        return RestError::bad_request("the search by meaning is off: its index is already gone")
            .into_response();
    };
    if s.erase().await.is_err() {
        return RestError::internal().into_response();
    }
    done(now(&app).await)
}
