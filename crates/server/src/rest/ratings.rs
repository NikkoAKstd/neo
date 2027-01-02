//! What people think of the answers (#160):
//!
//! * `GET /api/sessions/{id}/ratings`: the caller's ratings in this conversation;
//! * `PUT`/`DELETE /api/sessions/{id}/ratings/{message}`: rates an answer, or takes the rating back;
//! * `GET /api/ratings`: counts per agent and model (administrator): no conversation, no person;
//! * `GET /api/ratings/export`: each rating (administrator), with no person, conversation or comment.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::config::Role;
use neo_store::{Rating, StoreError};
use serde::Deserialize;
use serde_json::{json, Value};

use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;

async fn login(app: &AppState, headers: &HeaderMap) -> Result<String, Response> {
    authenticate(app, headers)
        .await
        .map(|id| id.login)
        .map_err(IntoResponse::into_response)
}

fn failed(e: StoreError) -> Response {
    match e {
        StoreError::NotFound(_) => RestError::not_found("Answer not found").into_response(),
        StoreError::InvalidContent(what) => {
            RestError::Detail(StatusCode::BAD_REQUEST, format!("invalid {what}")).into_response()
        }
        _ => RestError::internal().into_response(),
    }
}

/// `interface.ratings: false`: no rating is taken or changed. Those already given can still be taken back.
async fn turned_on(app: &AppState) -> Result<(), Response> {
    if super::interface::current(app).await.ratings {
        return Ok(());
    }
    Err(RestError::Detail(
        StatusCode::FORBIDDEN,
        "ratings are turned off (interface.ratings)".into(),
    )
    .into_response())
}

fn row(r: &Rating) -> Value {
    json!({"message_id": r.message_id, "good": r.good, "reason": r.reason, "comment": r.comment})
}

pub(super) async fn list(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, Response> {
    let login = login(&app, &headers).await?;
    let all = app.store.ratings_of(&id, &login).await.map_err(failed)?;
    Ok(Json(
        json!({"ratings": all.iter().map(row).collect::<Vec<_>>()}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Body {
    good: bool,
    reason: Option<String>,
    comment: Option<String>,
}

pub(super) async fn set(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((id, message)): Path<(String, i64)>,
    Json(body): Json<Body>,
) -> Result<Json<Value>, Response> {
    let login = login(&app, &headers).await?;
    turned_on(&app).await?;
    let rating = Rating {
        message_id: message,
        good: body.good,
        reason: body.reason,
        comment: body.comment,
    };
    app.store
        .rating_set(&id, &login, rating)
        .await
        .map_err(failed)?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((id, message)): Path<(String, i64)>,
) -> Result<Json<Value>, Response> {
    let login = login(&app, &headers).await?;
    app.store
        .rating_remove(&id, &login, message)
        .await
        .map_err(failed)?;
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn export(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, Response> {
    administrator(&app, &headers).await?;
    let all = app.store.rating_rows().await.map_err(failed)?;
    let rows: Vec<Value> = all
        .iter()
        .map(|r| json!({"agent": r.agent, "model": r.model, "good": r.good, "reason": r.reason, "day": r.day}))
        .collect();
    Ok(Json(json!({"ratings": rows})))
}

async fn administrator(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let login = login(app, headers).await?;
    if app.governance.role(&login).await != Role::Admin {
        return Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "your role does not allow this".into(),
        )
        .into_response());
    }
    Ok(())
}

pub(super) async fn totals(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, Response> {
    administrator(&app, &headers).await?;
    let totals = app.store.rating_totals().await.map_err(failed)?;
    let rows: Vec<Value> = totals
        .iter()
        .map(|t| json!({"agent": t.agent, "model": t.model, "count": t.count, "good": t.good}))
        .collect();
    Ok(Json(json!({"ratings": rows})))
}
