//! `GET /api/doctor` (les contrôles) et `POST /api/doctor/fix {fix}` (un correctif de la liste fermée). `/api/doctor/live` :
//! `GET` dit ce que l'essai réel ferait, `POST {id}` fait un de ces essais ([`crate::live_check`]). Administrateur.

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::settings::{authed, body_object, done};
use super::{Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    // `?models=1` : les modèles déclarés seulement, demandés à leurs providers ; `?network=1` : les hôtes
    // nécessaires, essayés d'où ils sont joints (la route est réservée aux administrateurs).
    let params = Params::parse(uri.query());
    let asked = |name: &str| params.as_ref().is_ok_and(|q| q.get(name) == Some("1"));
    let checks = if asked("network") {
        crate::netcheck::run(&app).await
    } else if asked("models") {
        crate::model_check::run(&app.models.config(), &app.secrets.home).await
    } else {
        crate::doctor::run(&app).await
    };
    let failed = checks.iter().filter(|c| c.level == "fail").count();
    let warned = checks.iter().filter(|c| c.level == "warn").count();
    done(Ok(
        json!({"checks": checks, "failed": failed, "warned": warned}),
    ))
}

pub(super) async fn fix(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(fix_inner(&app, req).await)
}

async fn fix_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let id = body.get("fix").and_then(Value::as_str).unwrap_or("");
    if !crate::doctor::FIXES.contains(&id) {
        return Err(RestError::bad_request("unknown fix"));
    }
    let detail = crate::doctor::fix(app, id)
        .await
        .map_err(|m| RestError::bad_request(&m))?;
    Ok(json!({"ok": true, "detail": detail}))
}

pub(super) async fn live_plan(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(who) => who.login,
        Err(e) => return e.into_response(),
    };
    done(Ok(json!(crate::live_check::plan(&app, Some(&login)).await)))
}

pub(super) async fn live_run(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(who) => who.login,
        Err(e) => return e.into_response(),
    };
    done(
        async {
            let body = body_object(req).await?;
            let id = body.get("id").and_then(Value::as_str).unwrap_or("");
            crate::live_check::run(&app, Some(&login), id)
                .await
                .map(|o| json!(o))
                .ok_or_else(|| RestError::bad_request("unknown try"))
        }
        .await,
    )
}
