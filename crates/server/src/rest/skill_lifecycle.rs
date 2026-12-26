//! `/api/skills/lifecycle*`: the trust lifecycle of the skills the agent writes. Reading is open;
//! deciding, evaluating and rolling back are for administrators (see `crate::roles`).

use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::extract::{Path, State as AxumState};
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_extensions::skills::lifecycle::{Check, State};
use neo_store::config::Role;
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::{SkillEvent, SkillRecord};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{Params, RestError};
use crate::app::AppState;
use crate::extensions::Extensions;
use crate::routes_auth::authenticate;
use crate::skill_lifecycle::{run_fixtures, LifecycleError};

const MAX_BODY: usize = 16 * 1024;
const MAX_REASON: usize = 300;

fn extensions(app: &AppState) -> Result<&Arc<Extensions>, RestError> {
    app.sessions
        .extensions
        .as_ref()
        .ok_or_else(|| RestError::not_found("skills are off"))
}

fn failed(e: LifecycleError) -> RestError {
    let status = match e {
        LifecycleError::Unknown => StatusCode::NOT_FOUND,
        LifecycleError::Stale | LifecycleError::NotAllowed(_) => StatusCode::CONFLICT,
        LifecycleError::Storage => return RestError::internal(),
    };
    RestError::Detail(status, e.to_string())
}

fn parsed(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or(Value::Null)
}

fn record_view(r: &SkillRecord) -> Value {
    json!({
        "name": r.name,
        "state": r.state,
        "version": r.version,
        "hash": r.hash,
        "creator": r.creator,
        "profile": r.profile,
        "source_session": r.source_session,
        "source_run": r.source_run,
        "model": r.model,
        "checks": parsed(&r.checks),
        "updated_at": r.updated_at,
    })
}

fn event_view(e: &SkillEvent) -> Value {
    json!({
        "version": e.version,
        "hash": e.hash,
        "from": e.from_state,
        "to": e.to_state,
        "actor": e.actor,
        "reason": e.reason,
        "details": parsed(&e.details),
        "at": e.at,
    })
}

/// `GET /api/skills/lifecycle`
pub(super) async fn list(AxumState(app): AxumState<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let r: Result<Value, RestError> = async {
        let records = extensions(&app)?
            .lifecycle()
            .records()
            .await
            .map_err(failed)?;
        Ok(Value::Array(records.iter().map(record_view).collect()))
    }
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /api/skills/lifecycle/detail?name=`
pub(super) async fn detail(
    AxumState(app): AxumState<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let r: Result<Value, RestError> = async {
        let params = Params::parse(uri.query())?;
        let name = params
            .get("name")
            .ok_or_else(|| RestError::bad_request("name is required"))?;
        let lifecycle = extensions(&app)?.lifecycle();
        let record = lifecycle
            .record(name)
            .await
            .map_err(failed)?
            .ok_or_else(|| failed(LifecycleError::Unknown))?;
        let history = lifecycle.history(name).await.map_err(failed)?;
        let fixtures = match lifecycle.fixtures(name).await {
            Ok(Some(f)) => json!({ "cases": f.cases.len() }),
            Ok(None) => Value::Null,
            Err(why) => json!({ "error": why }),
        };
        Ok(json!({
            "record": record_view(&record),
            "history": history.iter().map(event_view).collect::<Vec<_>>(),
            "fixtures": fixtures,
        }))
    }
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Act {
    name: String,
    /// The version the person looked at.
    #[serde(default)]
    hash: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    reason: String,
}

/// `POST /api/skills/lifecycle/{decide|evaluate|rollback}`
pub(super) async fn act(
    AxumState(app): AxumState<AppState>,
    headers: HeaderMap,
    Path(action): Path<String>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let r: Result<Value, RestError> = async {
        let bytes = to_bytes(req.into_body(), MAX_BODY)
            .await
            .map_err(|_| super::skills::too_large())?;
        let body: Act = serde_json::from_slice(&bytes)
            .map_err(|_| RestError::bad_request("a JSON body with `name` is required"))?;
        let ext = extensions(&app)?;
        let out = run_action(&app, ext, &who.login, &action, &body).await;
        app.governance.audit(
            &who.login,
            &format!("skill.lifecycle.{action}"),
            &body.name,
            if out.is_ok() { "ok" } else { "refused" },
            json!({ "to": body.to, "version": body.hash }),
        );
        let record = out?;
        ext.refresh_overrides().await;
        Ok(record_view(&record))
    }
    .await;
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn run_action(
    app: &AppState,
    ext: &Arc<Extensions>,
    login: &str,
    action: &str,
    body: &Act,
) -> Result<SkillRecord, RestError> {
    let lifecycle = ext.lifecycle();
    let catalog = ext.catalog();
    let reason: String = body.reason.chars().take(MAX_REASON).collect();
    match action {
        "decide" => {
            let to = State::parse(&body.to)
                .ok_or_else(|| RestError::bad_request("`to` is not a lifecycle state"))?;
            lifecycle
                .decide(&body.name, to, &body.hash, login, &reason, &catalog)
                .await
                .map_err(failed)
        }
        "rollback" => lifecycle
            .rollback(&body.name, login, &catalog)
            .await
            .map_err(failed),
        "evaluate" => {
            let fixtures = lifecycle
                .fixtures(&body.name)
                .await
                .map_err(|e| RestError::bad_request(&e))?
                .ok_or_else(|| {
                    RestError::bad_request(&format!(
                        "no fixtures: write {}",
                        lifecycle.fixtures_path(&body.name).display()
                    ))
                })?;
            let skill_md = ext
                .skill_content(&body.name)
                .await
                .ok_or_else(|| failed(LifecycleError::Unknown))?
                .0;
            let agent = app
                .sessions
                .skill_agent
                .get()
                .ok_or_else(RestError::internal)?;
            let model = app
                .sessions
                .model_for_work("skills", DEFAULT_PROFILE, None, true)
                .await
                .ok()
                .map(|c| c.model)
                .or_else(|| app.config.default_model.clone())
                .ok_or_else(|| RestError::bad_request("no model is configured"))?;
            let (passed, results) = run_fixtures(agent, &model, &skill_md, &fixtures)
                .await
                .map_err(|e| RestError::Detail(StatusCode::BAD_GATEWAY, e))?;
            lifecycle
                .evaluated(&body.name, &body.hash, login, passed, results, &catalog)
                .await
                .map_err(failed)
        }
        _ => Err(RestError::not_found("no such action")),
    }
}

/// Switching a held skill on in Settings accepts its current version, when the checks found
/// nothing: with findings, the version has to be decided on after reading them.
pub(super) async fn accept_by_switch(
    app: &AppState,
    ext: &Arc<Extensions>,
    name: &str,
    login: &str,
) -> Result<(), RestError> {
    if app.governance.role(login).await != Role::Admin {
        return Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "only an administrator accepts a held skill".into(),
        ));
    }
    let lifecycle = ext.lifecycle();
    let record = lifecycle
        .record(name)
        .await
        .map_err(failed)?
        .ok_or_else(|| failed(LifecycleError::Unknown))?;
    let checks: Vec<Check> = serde_json::from_str(&record.checks).unwrap_or_default();
    if checks.iter().any(|c| c.blocking) {
        return Err(RestError::Detail(
            StatusCode::CONFLICT,
            "this skill is held for review: read what the checks found, then activate it".into(),
        ));
    }
    let out = lifecycle
        .decide(
            name,
            State::Active,
            &record.hash,
            login,
            "switched on in Settings",
            &ext.catalog(),
        )
        .await;
    app.governance.audit(
        login,
        "skill.lifecycle.decide",
        name,
        if out.is_ok() { "ok" } else { "refused" },
        json!({ "to": "active", "version": record.hash }),
    );
    out.map(|_| ()).map_err(failed)
}
