//! `/api/skills/hub/*`, `/api/actions/{nom}/status`, `/api/skills/usage`, et les routes du curateur
//! (`/api/skills/curator`, `/api/skills/proposals*`). Toutes authentifient d'abord.
//!
//! Hub fermé (`skills.hub.enabled: false`, le défaut) : chaque route du hub répond comme s'il
//! n'existait pas (404 vide, `official` vide). Aucune réponse ne contient de chemin d'hôte ni de texte
//! d'erreur réseau brut (messages fixes ou nettoyés par la bibliothèque).

use axum::body::{to_bytes, Body};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::skills::authed;
use super::{Params, RestError};
use crate::app::AppState;
use crate::extensions::Extensions;
use crate::skills_hub::{HubClient, HubError};

const MAX_BODY: usize = 64 * 1024;

fn extensions(app: &AppState) -> Option<&std::sync::Arc<Extensions>> {
    app.sessions.extensions.as_ref()
}

fn absent() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

fn detail(status: StatusCode, msg: impl Into<String>) -> Response {
    RestError::Detail(status, msg.into()).into_response()
}

fn hub_error(e: &HubError) -> Response {
    let status = match e {
        HubError::Disabled(_) => StatusCode::FORBIDDEN,
        HubError::NotFound(_) => StatusCode::NOT_FOUND,
        HubError::Invalid(_) => StatusCode::BAD_REQUEST,
        HubError::Conflict(_) => StatusCode::CONFLICT,
        HubError::Blocked { .. } => StatusCode::FORBIDDEN,
        HubError::Network(_) => StatusCode::BAD_GATEWAY,
    };
    detail(status, e.message())
}

/// L'extension et le client du hub ; `None` : le hub est fermé (la route n'existe pas).
fn hub(app: &AppState) -> Option<(std::sync::Arc<Extensions>, std::sync::Arc<HubClient>)> {
    let ext = extensions(app)?.clone();
    let client = ext.hub()?;
    Some((ext, client))
}

async fn body_json(req: Request<Body>) -> Result<Value, Response> {
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"))?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| detail(StatusCode::UNPROCESSABLE_ENTITY, "invalid JSON body"))
}

fn installed_map(ext: &Extensions) -> Value {
    let lock = ext.hub_lock_snapshot();
    Value::Object(
        lock.installed
            .iter()
            .map(|(id, e)| (id.clone(), json!({"name": e.name})))
            .collect(),
    )
}

/// `GET /api/skills/hub/official` : les skills des sources de confiance ; vide si le hub est fermé.
pub(super) async fn official(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((ext, client)) = hub(&app) else {
        return Json(json!({"skills": []})).into_response();
    };
    let installed = ext.hub_lock_snapshot();
    let mut rows = Vec::new();
    for s in client.settings().sources.iter().filter(|s| s.trusted) {
        if let Ok(found) = client.search("", Some(&s.id), 50).await {
            for h in found.results {
                let is_in = installed.installed.contains_key(&h.identifier);
                rows.push(json!({
                    "name": h.name, "identifier": h.identifier, "description": h.description,
                    "category": if h.category.is_empty() { "general".to_owned() } else { h.category },
                    "tags": h.tags, "installed": is_in,
                }));
            }
        }
    }
    Json(json!({"skills": rows})).into_response()
}

/// `GET /api/skills/hub/sources`
pub(super) async fn sources(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((ext, client)) = hub(&app) else {
        return absent();
    };
    let srcs: Vec<Value> = client
        .settings()
        .sources
        .iter()
        .map(|s| json!({"id": s.id, "label": s.id, "searchable": true, "rate_limited": false}))
        .collect();
    let mut featured = Vec::new();
    for s in client.settings().sources.iter().filter(|s| s.trusted) {
        if let Ok(f) = client.search("", Some(&s.id), 12).await {
            featured.extend(f.results.iter().map(|h| h.json()));
        }
    }
    featured.truncate(12);
    Json(json!({
        "sources": srcs,
        "index_available": !srcs.is_empty(),
        "featured": featured,
        "installed": installed_map(&ext),
    }))
    .into_response()
}

/// `GET /api/skills/hub/search?q=&limit=&source=`
pub(super) async fn search(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((ext, client)) = hub(&app) else {
        return absent();
    };
    let p = match Params::parse(uri.query()) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let q: String = p.get("q").unwrap_or("").chars().take(100).collect();
    let limit = p.get("limit").and_then(|l| l.parse().ok()).unwrap_or(20);
    match client.search(&q, p.get("source"), limit).await {
        Ok(r) => Json(json!({
            "results": r.results.iter().map(|h| h.json()).collect::<Vec<_>>(),
            "timed_out": r.timed_out,
            "installed": installed_map(&ext),
        }))
        .into_response(),
        Err(e) => hub_error(&e),
    }
}

#[allow(clippy::result_large_err)]
fn identifier_param(uri: &Uri) -> Result<String, Response> {
    let p = Params::parse(uri.query()).map_err(IntoResponse::into_response)?;
    p.get("identifier")
        .map(str::to_owned)
        .ok_or_else(|| detail(StatusCode::UNPROCESSABLE_ENTITY, "identifier is required"))
}

/// `GET /api/skills/hub/preview?identifier=` : `SKILL.md` seul, rien n'est installé.
pub(super) async fn preview(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((_ext, client)) = hub(&app) else {
        return absent();
    };
    let id = match identifier_param(&uri) {
        Ok(i) => i,
        Err(r) => return r,
    };
    match client.preview(&id).await {
        Ok(md) => Json(json!({"identifier": id, "skill_md": md})).into_response(),
        Err(e) => hub_error(&e),
    }
}

/// `GET /api/skills/hub/scan?identifier=` : le scan statique de ce qui serait installé.
pub(super) async fn scan(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((_ext, client)) = hub(&app) else {
        return absent();
    };
    let id = match identifier_param(&uri) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let fetched = match client.fetch(&id).await {
        Ok(f) => f,
        Err(e) => return hub_error(&e),
    };
    let v = HubClient::scan(&fetched);
    let findings: Vec<Value> = v
        .report
        .findings
        .iter()
        .map(|f| {
            json!({
                "severity": f.severity.as_str(), "category": f.category,
                "file": f.file, "line": if f.line == 0 { Value::Null } else { json!(f.line) },
                "description": f.description,
            })
        })
        .collect();
    Json(json!({
        "verdict": v.report.verdict.as_str(),
        "summary": v.report.summary,
        "policy": v.policy.as_str(),
        "policy_reason": format!("{} source, {} verdict", v.trust.as_str(), v.report.verdict.as_str()),
        "findings": findings,
    }))
    .into_response()
}

/// `POST /api/skills/hub/install {identifier}` -> `{name: <action>}` ; l'app interroge ensuite
/// `/api/actions/<action>/status`. Le skill arrive DÉSACTIVÉ.
pub(super) async fn install(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((ext, _)) = hub(&app) else {
        return absent();
    };
    let body = match body_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(id) = body.get("identifier").and_then(Value::as_str) else {
        return detail(StatusCode::UNPROCESSABLE_ENTITY, "identifier is required");
    };
    match ext.spawn_install(id) {
        Ok(name) => Json(json!({"name": name, "ok": true})).into_response(),
        Err(e) => hub_error(&e),
    }
}

/// `POST /api/skills/hub/uninstall {name}`
pub(super) async fn uninstall(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((ext, _)) = hub(&app) else {
        return absent();
    };
    let body = match body_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(name) = body.get("name").and_then(Value::as_str) else {
        return detail(StatusCode::UNPROCESSABLE_ENTITY, "name is required");
    };
    match ext.spawn_uninstall(name) {
        Ok(a) => Json(json!({"name": a, "ok": true})).into_response(),
        Err(e) => hub_error(&e),
    }
}

/// `POST /api/skills/hub/update` : met à jour les skills du hub dont l'index annonce une version
/// plus récente (copie modifiée localement : jamais écrasée).
pub(super) async fn update(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((ext, _)) = hub(&app) else {
        return absent();
    };
    match ext.spawn_update() {
        Ok(a) => Json(json!({"name": a, "ok": true})).into_response(),
        Err(e) => hub_error(&e),
    }
}

/// `GET /api/skills/hub/updates` -> `{updates:[{name, identifier, source}]}`
pub(super) async fn updates(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some((ext, client)) = hub(&app) else {
        return absent();
    };
    match client.updates(ext.skills_root_path()).await {
        Ok(rows) => Json(json!({
            "updates": rows.iter().map(|r| json!({"name": r.name, "identifier": r.identifier, "source": r.source})).collect::<Vec<_>>()
        }))
        .into_response(),
        Err(e) => hub_error(&e),
    }
}

/// `GET /api/actions/{nom}/status?lines=` -> `{name, running, exit_code, lines}`
pub(super) async fn action_status(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let n: usize = Params::parse(uri.query())
        .ok()
        .and_then(|p| p.get("lines").and_then(|l| l.parse().ok()))
        .unwrap_or(200);
    let st = extensions(&app).and_then(|e| e.actions().status(&name));
    match st {
        Some(a) => {
            let skip = a.lines.len().saturating_sub(n.min(200));
            Json(json!({
                "name": name, "running": a.running, "exit_code": a.exit_code,
                "lines": a.lines[skip..],
            }))
            .into_response()
        }
        None => detail(StatusCode::NOT_FOUND, "no such action"),
    }
}

/// `GET /api/skills/usage?profile=` -> `{skills:{nom:{loaded,used,successes,failures,last_used_at}}}`
pub(super) async fn usage(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let p = match Params::parse(uri.query()) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let scope = match super::session_profile(&app, p.get("profile")) {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    let Some(ext) = extensions(&app) else {
        return Json(json!({"skills": {}})).into_response();
    };
    let totals = ext.usage_totals(scope.as_deref()).await;
    let skills: serde_json::Map<String, Value> = totals
        .into_iter()
        .map(|(n, t)| {
            (
                n,
                json!({"loaded": t.loaded, "used": t.used, "successes": t.success,
                       "failures": t.failure, "last_used_at": t.last_at}),
            )
        })
        .collect();
    Json(json!({"skills": skills})).into_response()
}

// ------------------------------------------------------------------ curateur

fn proposal_json(p: &neo_store::SkillProposal, with_diff: bool) -> Value {
    let mut v = json!({
        "id": p.id, "created_at": p.created_at, "kind": p.kind, "skill": p.skill,
        "other_skills": p.other_skills, "title": p.title, "rationale": p.rationale,
        "status": p.status, "decided_at": p.decided_at, "restorable": p.status == "applied" && p.backup_id.is_some(),
        "note": p.note,
    });
    if with_diff {
        v["diff"] = json!(p.diff);
    }
    v
}

/// `GET /api/skills/curator` -> état du curateur et nombre de propositions en attente.
pub(super) async fn curator_status(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let pending = app
        .store
        .proposals_list(Some("pending"), 200)
        .await
        .map_or(0, |v| v.len());
    let last = app.store.curator_last_run().await.ok().flatten();
    Json(json!({
        "enabled": app.curator.as_ref().is_some_and(|c| c.enabled()),
        "pending": pending,
        "last_run": last.map(|r| json!({
            "started_at": r.started_at, "finished_at": r.finished_at, "status": r.status,
            "reviewed": r.reviewed, "proposed": r.proposed, "error": r.error,
        })),
    }))
    .into_response()
}

/// `POST /api/skills/curator/run` : lance un cycle maintenant (en fond) ; 409 s'il est éteint.
pub(super) async fn curator_run(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(c) = app.curator.clone().filter(|c| c.enabled()) else {
        return detail(
            StatusCode::CONFLICT,
            "the curator is off (skills.curator.enabled)",
        );
    };
    tokio::spawn(async move {
        let _ = c.run_cycle().await;
    });
    Json(json!({"started": true})).into_response()
}

/// `GET /api/skills/proposals?status=` : les propositions avec leur diff complet.
pub(super) async fn proposals(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let p = match Params::parse(uri.query()) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let status = p.get("status").filter(|s| {
        matches!(
            *s,
            "pending" | "applied" | "rejected" | "expired" | "failed"
        )
    });
    match app.store.proposals_list(status, 100).await {
        Ok(rows) => Json(
            json!({"proposals": rows.iter().map(|r| proposal_json(r, true)).collect::<Vec<_>>()}),
        )
        .into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}

/// `POST /api/skills/proposals/{id}/{approve|reject|restore}`
pub(super) async fn proposal_action(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((id, action)): Path<(String, String)>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let Some(c) = app.curator.clone() else {
        return absent();
    };
    if id.len() > 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return detail(StatusCode::NOT_FOUND, "no such proposal");
    }
    let res = match action.as_str() {
        "approve" => c.approve(&id).await.map(|p| proposal_json(&p, false)),
        "reject" => c
            .reject(&id)
            .await
            .map(|()| json!({"id": id, "status": "rejected"})),
        "restore" => c
            .restore(&id)
            .await
            .map(|()| json!({"id": id, "restored": true})),
        _ => return absent(),
    };
    match res {
        Ok(v) => Json(v).into_response(),
        Err(m) => detail(StatusCode::CONFLICT, m),
    }
}
