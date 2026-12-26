//! `/api/approvals/rules`: the rules a person made from their approval cards ("stop asking for this"), each person's
//! own. A rule is only made from a card (`approval.respond`, choice `rule`).
//!
//! - `GET /api/approvals/rules` → `{"rules": [{id, profile, place, command, created_at, used, used_at}]}`, the
//!   latest first;
//! - `DELETE /api/approvals/rules/{id}`: the command asks again.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::settings::done;
use super::{secs, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    let rules = app.store.approval_rules_of(&login).await;
    done(rules.map_err(|_| RestError::internal()).map(|all| {
        let rows = all.iter().map(|r| {
            json!({
                "id": r.id, "profile": r.profile, "place": r.place, "command": r.command,
                "created_at": secs(r.created_at), "used": r.used, "used_at": r.used_at.map(secs),
            })
        });
        json!({"rules": rows.collect::<Vec<_>>()})
    }))
}

pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    done(match app.store.approval_rule_delete(&login, &id).await {
        Ok(true) => Ok(json!({"ok": true})),
        Ok(false) => Err(RestError::not_found("no such rule")),
        Err(_) => Err(RestError::internal()),
    })
}
