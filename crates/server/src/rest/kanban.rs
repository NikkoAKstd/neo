//! `/api/plugins/kanban/*` : l'écran « Tâches » de hermes-conduit (`KanbanService.swift`,
//! `KanbanModels.swift`), avec les formes de `plugins/kanban/dashboard/plugin_api.py` de l'upstream.
//!
//! Les règles de vie d'une tâche (statuts, parents à terminer d'abord, promotion des enfants) sont dans
//! `neo_store::kanban`. Ici : le JSON, les codes d'erreur (404 inconnu, 409 transition refusée,
//! 400 valeur invalide) et le flux d'événements `/events` (WebSocket, ticket comme `/api/ws`).
//!
//! Écarts assumés (pas de `worker_pid`, de `/config`,
//! de chemins client pour les pièces jointes et l'export/import ; les projets sont ceux du profil `default`).

use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_extensions::skills::SkillSource;
use neo_store::{
    KanbanBoard, KanbanBoardPatch, KanbanEvent, KanbanTask, KanbanTaskEdit, NewKanbanBoard,
    NewKanbanTask, StatusChange, StoreError, KANBAN_DEFAULT_BOARD, KANBAN_STATUSES,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::cron::viewer;
use super::settings::effective_model;
use super::{Params, RestError};
use crate::app::{now_secs, AppState};
use crate::routes_auth::{authenticate, invalid_ticket};
use crate::task_owner::{Asker, Change, Held};

const MAX_BODY: usize = 256 * 1024;
const POLL: Duration = Duration::from_millis(700);
const MAX_BULK: usize = 500;
/// Close code of an unknown board or a refused upgrade (the app reads it as final).
const POLICY: u16 = 1008;

type Reply = Response;

async fn authed(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    authenticate(app, headers)
        .await
        .map(|_| ())
        .map_err(IntoResponse::into_response)
}

fn done(r: Result<Value, RestError>) -> Reply {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

fn kerr(e: StoreError) -> RestError {
    match e {
        StoreError::NotFound(m) => {
            RestError::Detail(StatusCode::NOT_FOUND, format!("{m} not found"))
        }
        StoreError::Conflict(m) => RestError::Detail(StatusCode::CONFLICT, m),
        StoreError::InvalidContent(m) => RestError::bad_request(&m),
        StoreError::TooLarge { .. } => {
            RestError::Detail(StatusCode::PAYLOAD_TOO_LARGE, "too large".into())
        }
        _ => RestError::internal(),
    }
}

fn bad(m: &str) -> RestError {
    RestError::bad_request(m)
}

async fn body_object(req: Request<Body>) -> Result<Map<String, Value>, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY).await.map_err(|_| {
        RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large".into(),
        )
    })?;
    if bytes.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(bad("the body must be a JSON object")),
    }
}

fn s(m: &Map<String, Value>, k: &str) -> Option<String> {
    m.get(k).and_then(Value::as_str).map(str::to_owned)
}
fn flag(m: &Map<String, Value>, k: &str) -> bool {
    m.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn int(m: &Map<String, Value>, k: &str) -> Option<i64> {
    m.get(k).and_then(Value::as_i64)
}
fn strings(m: &Map<String, Value>, k: &str) -> Vec<String> {
    m.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The board a request names (`?board=`), else the current one; refuses an unknown or archived board.
async fn board_of(app: &AppState, q: &Params) -> Result<String, RestError> {
    let slug = match q.get("board").map(str::trim).filter(|b| !b.is_empty()) {
        Some(b) => b.to_owned(),
        None => app.store.kanban_boards(false).await.map_err(kerr)?.1,
    };
    if !app.store.kanban_board_is_live(&slug).await.map_err(kerr)? {
        return Err(RestError::Detail(
            StatusCode::NOT_FOUND,
            format!("board {slug} not found"),
        ));
    }
    Ok(slug)
}

fn task_json(t: &KanbanTask) -> Value {
    let mut v = json!({
        "id": t.id,
        "title": t.title,
        "body": t.body,
        "status": t.status,
        "assignee": t.assignee,
        "priority": t.priority,
        "tenant": t.tenant,
        "created_at": t.created_at,
        "latest_summary": t.latest_summary,
        "comment_count": t.comment_count,
        "link_counts": {"parents": t.parents, "children": t.children},
        "warnings": {"count": 0, "highest_severity": null},
        "started_at": t.started_at,
        "worker_pid": null,
        "last_heartbeat_at": t.last_heartbeat_at,
        "result": t.result,
        "created_by": t.created_by,
        "model_override": t.model_override,
        "provider_override": t.provider_override,
        "reasoning_effort": t.reasoning_effort,
        "completed_at": t.completed_at,
        "last_failure_error": t.last_failure_error,
        "workspace_kind": t.workspace_kind,
        "workspace_path": t.workspace_path,
        "branch_name": t.branch_name,
        "consecutive_failures": t.consecutive_failures,
        "block_reason": t.block_reason,
    });
    if t.children > 0 {
        v["progress"] = json!({"done": t.children_done, "total": t.children});
    }
    v
}

/// Whether what this task produced is out of reach for this person (`enterprise` mode, results of its owner only).
fn hidden(app: &AppState, who: &Asker, t: &KanbanTask) -> bool {
    app.governance.enterprise() && !who.may_read_results(t.owner.as_deref(), &t.results)
}

async fn hidden_id(app: &AppState, who: &Asker, id: &str) -> Result<bool, RestError> {
    Ok(hidden(
        app,
        who,
        &app.store.kanban_get_task(id).await.map_err(kerr)?,
    ))
}

fn refused(r: crate::task_owner::Refused) -> RestError {
    RestError::Detail(StatusCode::FORBIDDEN, r.0)
}

fn not_theirs() -> RestError {
    RestError::Detail(
        StatusCode::FORBIDDEN,
        "only the owner of this task reads its results".into(),
    )
}

/// [`task_json`] with who the task works for, in `enterprise` mode; without what only its results say for those who
/// may not read them.
fn task_view(app: &AppState, who: &Asker, t: &KanbanTask) -> Value {
    let mut v = task_json(t);
    if !app.governance.enterprise() {
        return v;
    }
    let hide = hidden(app, who, t);
    v["owner"] = json!(t.owner);
    v["results"] = json!(t.results);
    v["pending_owner"] = json!(t.pending_owner);
    v["results_hidden"] = json!(hide);
    who.describe(t.owner.as_deref(), t.pending_owner.as_deref(), &mut v);
    if hide {
        for key in [
            "result",
            "latest_summary",
            "last_failure_error",
            "block_reason",
        ] {
            v[key] = Value::Null;
        }
    }
    v
}

fn event_json(e: &KanbanEvent) -> Value {
    json!({
        "id": e.id,
        "task_id": e.task_id,
        "kind": e.kind,
        "payload": e.payload,
        "created_at": e.created_at,
        "run_id": e.run_id,
    })
}

fn thresholds(app: &AppState) -> crate::kanban::diagnostics::Thresholds {
    crate::kanban::diagnostics::Thresholds {
        failures: i64::from(app.kanban.kanban().max_failures),
        stale_heartbeat_s: i64::try_from(app.kanban.kanban().stale_heartbeat_s).unwrap_or(i64::MAX),
    }
}

/// `{task_id: [diagnostic, ...]}` of the open tasks of a board (those with none are absent).
async fn board_diagnostics(
    app: &AppState,
    slug: &str,
) -> Result<std::collections::BTreeMap<String, Vec<Value>>, RestError> {
    let inputs = app.store.kanban_diag_inputs(slug).await.map_err(kerr)?;
    let (now, th) = (now_secs(), thresholds(app));
    Ok(inputs
        .iter()
        .filter_map(|i| {
            let d = crate::kanban::diagnostics::compute(i, now, th);
            (!d.is_empty()).then(|| (i.task.id.clone(), d))
        })
        .collect())
}

fn attach_diagnostics(task: &mut Value, diags: Option<&Vec<Value>>) {
    if let Some(d) = diags.filter(|d| !d.is_empty()) {
        task["warnings"] = crate::kanban::diagnostics::summary(d).unwrap_or(Value::Null);
        task["diagnostics"] = json!(d);
    }
}

fn attachment_json(a: &neo_store::KanbanAttachment) -> Value {
    json!({
        "id": a.id, "task_id": a.task_id, "filename": a.filename, "content_type": a.content_type,
        "size": a.size, "uploaded_by": a.uploaded_by, "created_at": a.created_at,
    })
}

fn board_json(b: &KanbanBoard, current: &str) -> Value {
    json!({
        "slug": b.slug,
        "name": b.name,
        "description": b.description,
        "icon": b.icon,
        "color": b.color,
        "archived": b.archived,
        "is_current": b.slug == current,
        "total": b.total,
        "default_workdir": b.default_workdir,
        "default_workspace_kind": b.default_workspace_kind,
        "project_id": b.project_id,
        "project_name": null,
        "created_at": b.created_at,
    })
}

// ----------------------------------------------------------------- boards

/// `GET /config`: the dashboard's display preferences (upstream reads them from `dashboard.kanban`).
/// hermex calls this first and reads a 404 as « the Kanban plugin is not enabled ». There is no
/// such section here: the defaults of upstream, the same for everyone.
pub(super) async fn config(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    Json(json!({
        "default_tenant": "",
        "lane_by_profile": true,
        "include_archived_by_default": false,
        "render_markdown": true,
    }))
    .into_response()
}

/// `GET /boards`
pub(super) async fn boards(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(async {
        let q = Params::parse(uri.query())?;
        let all = q.get("include_archived") == Some("true");
        let (boards, current) = app.store.kanban_boards(all).await.map_err(kerr)?;
        Ok(json!({"boards": boards.iter().map(|b| board_json(b, &current)).collect::<Vec<_>>(), "current": current}))
    }
    .await)
}

/// `POST /boards {slug, name?, description?, icon?, color?, default_workdir?, project_id?, switch?}`
pub(super) async fn create_board(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            let slug = s(&b, "slug").unwrap_or_default().trim().to_lowercase();
            let board = app
                .store
                .kanban_create_board(NewKanbanBoard {
                    slug: slug.clone(),
                    name: s(&b, "name"),
                    description: s(&b, "description"),
                    icon: s(&b, "icon"),
                    color: s(&b, "color"),
                    default_workdir: s(&b, "default_workdir"),
                    default_workspace_kind: s(&b, "default_workspace_kind"),
                    project_id: s(&b, "project_id"),
                })
                .await
                .map_err(kerr)?;
            if flag(&b, "switch") {
                app.store.kanban_switch_board(&slug).await.map_err(kerr)?;
            }
            let current = app.store.kanban_boards(false).await.map_err(kerr)?.1;
            Ok(json!({"board": board_json(&board, &current)}))
        }
        .await,
    )
}

/// `PATCH /boards/{slug}`
pub(super) async fn update_board(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            let board = app
                .store
                .kanban_update_board(
                    &slug,
                    KanbanBoardPatch {
                        name: s(&b, "name"),
                        description: s(&b, "description"),
                        icon: s(&b, "icon"),
                        color: s(&b, "color"),
                        default_workdir: s(&b, "default_workdir"),
                        default_workspace_kind: s(&b, "default_workspace_kind"),
                        project_id: s(&b, "project_id"),
                    },
                )
                .await
                .map_err(kerr)?;
            let current = app.store.kanban_boards(false).await.map_err(kerr)?.1;
            Ok(json!({"board": board_json(&board, &current)}))
        }
        .await,
    )
}

/// `DELETE /boards/{slug}` : archive (the tasks stay).
pub(super) async fn archive_board(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            app.store.kanban_archive_board(&slug).await.map_err(kerr)?;
            Ok(json!({"action": "archived", "slug": slug, "new_path": null}))
        }
        .await,
    )
}

/// `POST /boards/{slug}/switch`
pub(super) async fn switch_board(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            app.store.kanban_switch_board(&slug).await.map_err(kerr)?;
            Ok(json!({"ok": true, "current": slug}))
        }
        .await,
    )
}

/// `GET /board?board=&include_archived=&tenant=` : the columns of a board.
pub(super) async fn board(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(async {
        let q = Params::parse(uri.query())?;
        let slug = board_of(&app, &q).await?;
        let include_archived = q.get("include_archived") == Some("true");
        let tenant = q.get("tenant").filter(|t| !t.is_empty());
        let tasks = app.store.kanban_list_tasks(&slug, include_archived, tenant).await.map_err(kerr)?;
        let (mut assignees, tenants) = app.store.kanban_facets(&slug).await.map_err(kerr)?;
        let closed = match who.login.as_deref() {
            Some(me) => app.governance.closed_agents(me).await,
            None => Vec::new(),
        };
        assignees.retain(|a| !closed.contains(a));
        let latest = app.store.kanban_latest_event(&slug).await.map_err(kerr)?;
        let diags = board_diagnostics(&app, &slug).await?;
        let metas = app.store.kanban_meta(&slug).await.map_err(kerr)?;
        let columns: Vec<Value> = KANBAN_STATUSES
            .iter()
            .filter(|st| include_archived || **st != "archived")
            .map(|st| {
                let rows: Vec<Value> = tasks
                    .iter()
                    .filter(|t| t.status == *st)
                    .map(|t| {
                        let mut v = task_view(&app, &who, t);
                        if t.assignee.as_ref().is_some_and(|a| closed.contains(a)) {
                            v["assignee"] = Value::Null;
                        }
                        put_meta(&mut v, metas.get(&t.id));
                        attach_diagnostics(&mut v, diags.get(&t.id).filter(|_| !hidden(&app, &who, t)));
                        v
                    })
                    .collect();
                json!({"name": st, "tasks": rows})
            })
            .collect();
        Ok(json!({"columns": columns, "tenants": tenants, "assignees": assignees, "latest_event_id": latest, "board": slug}))
    }
    .await)
}

// ------------------------------------------------------------------ tasks

/// `GET /tasks/{id}`
pub(super) async fn task(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(async {
        let d = app.store.kanban_detail(&id).await.map_err(kerr)?;
        let attachments = app.store.kanban_attachments(&id).await.map_err(kerr)?;
        let hide = hidden(&app, &who, &d.task);
        let mut task = task_view(&app, &who, &d.task);
        put_meta(&mut task, Some(&app.store.kanban_meta_one(&id).await.map_err(kerr)?));
        let input = app.store.kanban_diag_input(&id).await.map_err(kerr)?;
        let diags = crate::kanban::diagnostics::compute(&input, now_secs(), thresholds(&app));
        attach_diagnostics(&mut task, Some(&diags).filter(|_| !hide));
        // What a child task produced follows its own choice.
        let mut children = Vec::with_capacity(d.child_tasks.len());
        for c in &d.child_tasks {
            let mine = !hidden(&app, &who, c);
            children.push(json!({
                "id": c.id, "title": c.title, "status": c.status,
                "latest_summary": c.latest_summary.as_ref().filter(|_| mine),
                "result": c.result.as_ref().filter(|_| mine),
            }));
        }
        let mut out = json!({
            "task": task,
            "comments": d.comments.iter().map(|c| json!({
                "id": c.id, "task_id": c.task_id, "author": c.author, "body": c.body, "created_at": c.created_at,
            })).collect::<Vec<_>>(),
            "events": d.events.iter().map(event_json).collect::<Vec<_>>(),
            "attachments": attachments.iter().map(attachment_json).collect::<Vec<_>>(),
            "links": {"parents": d.parents, "children": d.children},
            "child_results": children,
            "runs": d.runs.iter().map(|r| json!({
                "id": r.id, "task_id": r.task_id, "profile": r.profile, "step_key": null, "status": r.status,
                "outcome": r.outcome, "summary": r.summary, "error": r.error, "metadata": r.metadata,
                "worker_pid": null, "started_at": r.started_at, "ended_at": r.ended_at,
            })).collect::<Vec<_>>(),
        });
        if hide {
            // Comments of the worker, what its runs said and the files it made are results.
            for key in ["attachments", "runs"] {
                out[key] = json!([]);
            }
            out["events"] = json!(d.events.iter().map(|e| {
                let mut e = event_json(e);
                e["payload"] = Value::Null;
                e
            }).collect::<Vec<_>>());
            if let Some(list) = out["comments"].as_array_mut() {
                list.retain(|c| !c["author"].as_str().is_some_and(|a| a.starts_with("worker:")));
            }
        }
        Ok(out)
    }
    .await)
}

/// `GET /tasks/{id}/log?tail=` : the transcript of the task's worker sessions (see `kanban::worklog`).
/// `tail` caps the answer to its last bytes (`truncated`); `size_bytes` is the whole transcript.
pub(super) async fn task_log(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let q = Params::parse(uri.query())?;
            let tail = match q.get("tail") {
                None | Some("") => None,
                Some(n) => Some(
                    n.parse::<usize>()
                        .ok()
                        .filter(|n| (1..=2_000_000).contains(n))
                        .ok_or_else(|| bad("tail must be an integer in 1..=2000000"))?,
                ),
            };
            let d = app.store.kanban_detail(&id).await.map_err(kerr)?;
            if hidden(&app, &who, &d.task) {
                return Err(not_theirs());
            }
            let Some(text) = crate::kanban::worklog::transcript(&app.store, &d.runs).await else {
                return Ok(
                    json!({"exists": false, "size_bytes": 0, "content": "", "truncated": false}),
                );
            };
            let (content, truncated) = crate::kanban::worklog::tail_of(&text, tail);
            Ok(json!({
                "exists": true, "size_bytes": text.len(),
                "content": content, "truncated": truncated,
            }))
        }
        .await,
    )
}

/// `POST /tasks`
pub(super) async fn create_task(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(async {
        let q = Params::parse(uri.query())?;
        let slug = board_of(&app, &q).await?;
        let b = body_object(req).await?;
        let board = app.store.kanban_board(&slug).await.map_err(kerr)?;
        let settings = app.store.kanban_settings().await.map_err(kerr)?;
        let assignee = s(&b, "assignee").filter(|a| !a.trim().is_empty()).or_else(|| {
            Some(settings.default_assignee.clone()).filter(|a| !a.is_empty())
        });
        check_model_override(
            &app,
            assignee.as_deref(),
            s(&b, "model_override").as_deref(),
            s(&b, "provider_override").as_deref(),
        )?;
        // The owner comes from the sign-in: the body only says « for the team ».
        let owner = crate::task_owner::owner_of_new(
            app.governance.enterprise(),
            who.login.as_deref(),
            who.role,
            s(&b, "owner").as_deref(),
        )
        .map_err(refused)?;
        let results = crate::task_owner::results_of(s(&b, "results").as_deref()).map_err(refused)?;
        let task = app
            .store
            .kanban_create_task(NewKanbanTask {
                owner,
                results,
                board: slug,
                title: s(&b, "title").unwrap_or_default(),
                body: s(&b, "body"),
                assignee,
                tenant: s(&b, "tenant"),
                priority: int(&b, "priority").unwrap_or(0),
                workspace_kind: s(&b, "workspace_kind"),
                workspace_path: s(&b, "workspace_path").filter(|p| !p.is_empty()).or(board.default_workdir),
                parents: strings(&b, "parents"),
                triage: flag(&b, "triage"),
                hold: flag(&b, "hold"),
                idempotency_key: s(&b, "idempotency_key"),
                max_runtime_seconds: int(&b, "max_runtime_seconds"),
                model_override: s(&b, "model_override"),
                provider_override: s(&b, "provider_override"),
                reasoning_effort: s(&b, "reasoning_effort"),
                created_by: Some(if s(&b, "created_by").as_deref() == Some("mcp") { "mcp" } else { "dashboard" }.into()),
            })
            .await
            .map_err(kerr)?;
        apply_meta(&app, &task.id, &b).await?;
        let mut tj = task_view(&app, &who, &task);
        put_meta(&mut tj, Some(&app.store.kanban_meta_one(&task.id).await.map_err(kerr)?));
        let mut out = json!({"task": tj});
        if task.status == "ready" {
            app.kanban_nudge();
        }
        if task.status == "ready" && task.assignee.is_some() && !app.kanban_dispatching() {
            out["warning"] = json!("No dispatcher is running on this server: a ready task is not started on its own.");
        }
        Ok(out)
    }
    .await)
}

/// Adds `due` (Unix seconds or null) and `labels` to a task's JSON.
fn put_meta(v: &mut Value, m: Option<&neo_store::KanbanMeta>) {
    v["due"] = m.and_then(|m| m.due).map_or(Value::Null, |d| json!(d));
    v["labels"] = json!(m.map(|m| m.labels.clone()).unwrap_or_default());
}

/// Stores the `due` / `labels` fields of a body, if any (`"due": null` clears the due date).
async fn apply_meta(app: &AppState, id: &str, b: &Map<String, Value>) -> Result<(), RestError> {
    let due = match b.get("due") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            Some(Some(v.as_i64().filter(|d| *d > 0).ok_or_else(|| {
                bad("due must be a Unix time in seconds or null")
            })?))
        }
    };
    let labels = match b.get("labels") {
        None => None,
        Some(Value::Array(a)) => Some(
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect(),
        ),
        Some(_) => return Err(bad("labels must be a list of strings")),
    };
    app.store
        .kanban_set_meta(id, due, labels)
        .await
        .map_err(kerr)
}

fn edit_from(b: &Map<String, Value>) -> KanbanTaskEdit {
    let clearing = |clear: &str, val: &str| -> Option<String> {
        if flag(b, clear) {
            Some(String::new())
        } else {
            s(b, val)
        }
    };
    KanbanTaskEdit {
        title: s(b, "title"),
        body: s(b, "body"),
        priority: int(b, "priority"),
        assignee: s(b, "assignee"),
        model_override: clearing("clear_model_override", "model_override"),
        provider_override: if flag(b, "clear_model_override") {
            Some(String::new())
        } else {
            s(b, "provider_override")
        },
        reasoning_effort: clearing("clear_reasoning_effort", "reasoning_effort"),
    }
}

fn change_from(b: &Map<String, Value>) -> StatusChange {
    StatusChange {
        result: s(b, "result"),
        summary: s(b, "summary"),
        reason: s(b, "block_reason"),
    }
}

/// Applies the fields of a PATCH (or one bulk entry) to a task, in the upstream's order. A running
/// task taken away from its worker (any status change, a reclaim) has the worker's turn interrupted.
/// A task's `model_override` must be a model the assignee's profile may use (`models.allowed`):
/// refused at once instead of failing the run later. Without such a list nothing changes (an
/// undeclared name is still refused when the worker starts).
fn check_model_override(
    app: &AppState,
    assignee: Option<&str>,
    model: Option<&str>,
    provider: Option<&str>,
) -> Result<(), RestError> {
    let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    let profile = assignee
        .map(str::trim)
        .filter(|a| !a.is_empty() && app.sessions.profiles.exists(a))
        .unwrap_or(neo_store::profile::DEFAULT_PROFILE);
    let alias =
        crate::aux_model::declared_alias(&app.models.config(), model, provider.map(str::trim));
    if let Some(a) = &alias {
        app.models
            .config()
            .require_background(a)
            .map_err(|m| RestError::bad_request(&m))?;
    }
    let Some(list) = app.sessions.allowed_for_profile(profile) else {
        return Ok(());
    };
    match alias {
        Some(a) if crate::aux_model::model_allowed(&app.models.config(), Some(&list), &a) => Ok(()),
        _ => Err(RestError::bad_request(
            "the model is not allowed for the assignee's profile (models.allowed)",
        )),
    }
}

/// Someone who changes what a task asks (its text, its agent, its model) takes it over: it never runs with the
/// accounts of the person whose instructions they rewrote.
async fn take_if_rewritten(
    app: &AppState,
    who: &Asker,
    id: &str,
    b: &Map<String, Value>,
) -> Result<(), RestError> {
    let rewrites = [
        "title",
        "body",
        "assignee",
        "model_override",
        "provider_override",
        "clear_model_override",
    ];
    if !rewrites
        .iter()
        .any(|k| b.get(*k).is_some_and(|v| !v.is_null()))
    {
        return Ok(());
    }
    take(app, who, id).await
}

async fn take(app: &AppState, who: &Asker, id: &str) -> Result<(), RestError> {
    let task = match app.store.kanban_get_task(id).await {
        Ok(task) => task,
        // What follows says that there is no such task.
        Err(neo_store::StoreError::NotFound(_)) => return Ok(()),
        Err(e) => return Err(kerr(e)),
    };
    let Some(owner) = who.takes_task(task.owner.as_deref()) else {
        return Ok(());
    };
    app.governance
        .audit(&owner, "task.owner", id, "ok", json!({"by": "edit"}));
    app.store
        .kanban_set_owner(id, Some(owner), None)
        .await
        .map_err(kerr)?;
    Ok(())
}

async fn apply_patch(
    app: &AppState,
    id: &str,
    b: &Map<String, Value>,
) -> Result<KanbanTask, RestError> {
    let was_running = app
        .store
        .kanban_get_task(id)
        .await
        .is_ok_and(|t| t.status == "running");
    let r = apply_patch_inner(app, id, b).await;
    if r.as_ref().is_ok_and(|t| t.status == "ready") {
        app.kanban_nudge();
    }
    if was_running
        && app
            .store
            .kanban_get_task(id)
            .await
            .is_ok_and(|t| t.status != "running")
    {
        app.kanban.interrupt_task(id);
    }
    r
}

async fn apply_patch_inner(
    app: &AppState,
    id: &str,
    b: &Map<String, Value>,
) -> Result<KanbanTask, RestError> {
    let current = app.store.kanban_get_task(id).await.map_err(kerr)?;
    if s(b, "model_override").is_some_and(|m| !m.trim().is_empty()) {
        let assignee = s(b, "assignee").or_else(|| current.assignee.clone());
        check_model_override(
            app,
            assignee.as_deref(),
            s(b, "model_override").as_deref(),
            s(b, "provider_override")
                .or_else(|| current.provider_override.clone())
                .as_deref(),
        )?;
    }
    if flag(b, "reclaim_first") && current.status == "running" {
        app.store.kanban_reclaim(id, None).await.map_err(kerr)?;
    }
    let edit = edit_from(b);
    // The assignee first (a review keeps its implementer), then status, then the other fields.
    let assignee_only = KanbanTaskEdit {
        assignee: edit.assignee.clone(),
        ..Default::default()
    };
    if assignee_only.assignee.is_some() {
        app.store
            .kanban_edit_task(id, assignee_only)
            .await
            .map_err(kerr)?;
    }
    if let Some(st) = s(b, "status") {
        app.store
            .kanban_set_status(id, &st, change_from(b))
            .await
            .map_err(kerr)?;
    }
    let rest = KanbanTaskEdit {
        assignee: None,
        ..edit
    };
    if rest.title.is_some()
        || rest.body.is_some()
        || rest.priority.is_some()
        || rest.model_override.is_some()
        || rest.provider_override.is_some()
        || rest.reasoning_effort.is_some()
    {
        app.store.kanban_edit_task(id, rest).await.map_err(kerr)?;
    }
    app.store.kanban_get_task(id).await.map_err(kerr)
}

/// `PATCH /tasks/{id}`
pub(super) async fn update_task(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            take_if_rewritten(&app, &who, &id, &b).await?;
            let t = apply_patch(&app, &id, &b).await?;
            apply_meta(&app, &id, &b).await?;
            let mut v = task_view(&app, &who, &t);
            put_meta(
                &mut v,
                Some(&app.store.kanban_meta_one(&id).await.map_err(kerr)?),
            );
            Ok(json!({"task": v}))
        }
        .await,
    )
}

/// `DELETE /tasks/{id}`
pub(super) async fn delete_task(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            app.store.kanban_delete_task(&id).await.map_err(kerr)?;
            crate::kanban::attachments::remove_dir(&app.config.data_dir, &id);
            Ok(json!({"ok": true, "deleted": true, "task_id": id}))
        }
        .await,
    )
}

/// `POST /tasks/bulk {ids, status?, assignee?, priority?, archive?, reclaim_first?}`
pub(super) async fn bulk(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            let ids = strings(&b, "ids");
            if ids.is_empty() {
                return Err(bad("ids is required"));
            }
            if ids.len() > MAX_BULK {
                return Err(bad("too many ids"));
            }
            let mut patch = b.clone();
            if flag(&b, "archive") {
                patch.insert("status".into(), json!("archived"));
            }
            let mut results = Vec::new();
            for id in ids {
                let r = match app.store.kanban_get_task(&id).await {
                    Err(StoreError::NotFound(_)) => Err("not found".to_owned()),
                    Err(e) => Err(e.to_string()),
                    Ok(_) => async {
                        take_if_rewritten(&app, &who, &id, &patch).await?;
                        apply_patch(&app, &id, &patch).await
                    }
                    .await
                    .map(|_| ())
                    .map_err(|e| match e {
                        RestError::Detail(_, m) => m,
                        _ => "failed".to_owned(),
                    }),
                };
                results.push(match r {
                    Ok(()) => json!({"id": id, "ok": true}),
                    Err(m) => json!({"id": id, "ok": false, "error": m}),
                });
            }
            Ok(json!({"results": results}))
        }
        .await,
    )
}

/// `POST /tasks/{id}/comments {author?, body}`
pub(super) async fn comment(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(async {
        let b = body_object(req).await?;
        // In `enterprise` mode a comment is signed with the sign-in, never with what the request says.
        let author = match who.login.as_deref().filter(|_| app.governance.enterprise()) {
            Some(login) => login.to_owned(),
            None => s(&b, "author").unwrap_or_default(),
        };
        let c = app
            .store
            .kanban_add_comment(&id, &author, &s(&b, "body").unwrap_or_default())
            .await
            .map_err(kerr)?;
        Ok(json!({"ok": true, "comment": {"id": c.id, "task_id": c.task_id, "author": c.author, "body": c.body, "created_at": c.created_at}}))
    }
    .await)
}

/// `POST /tasks/{id}/reclaim {reason?}`
pub(super) async fn reclaim(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            let t = app
                .store
                .kanban_reclaim(&id, s(&b, "reason").as_deref())
                .await
                .map_err(kerr)?;
            app.kanban.interrupt_task(&id);
            app.kanban_nudge();
            Ok(json!({"ok": true, "task": task_view(&app, &who, &t)}))
        }
        .await,
    )
}

/// `POST /tasks/{id}/reassign {profile, reclaim_first?, reason?}`
pub(super) async fn reassign(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            let profile = s(&b, "profile").unwrap_or_default().trim().to_owned();
            if !profile.is_empty() && !app.sessions.profiles.exists(&profile) {
                return Err(bad(&format!("profile '{profile}' does not exist")));
            }
            take(&app, &who, &id).await?;
            let t = app.store.kanban_get_task(&id).await.map_err(kerr)?;
            if t.status == "running" {
                if b.get("reclaim_first")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
                {
                    app.store
                        .kanban_reclaim(&id, s(&b, "reason").as_deref())
                        .await
                        .map_err(kerr)?;
                    app.kanban.interrupt_task(&id);
                } else {
                    return Err(RestError::Detail(
                        StatusCode::CONFLICT,
                        "the task is running; reclaim it first".into(),
                    ));
                }
            }
            let t = app
                .store
                .kanban_edit_task(
                    &id,
                    KanbanTaskEdit {
                        assignee: Some(profile),
                        ..Default::default()
                    },
                )
                .await
                .map_err(kerr)?;
            Ok(json!({"ok": true, "task": task_view(&app, &who, &t)}))
        }
        .await,
    )
}

/// `POST /tasks/{id}/specify {author?}` : the model writes the spec of a triage task. Not ok is not
/// an HTTP error: `{ok: false, reason}`, shown by the app as is.
pub(super) async fn specify(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            // The model rewrites the task at this person's request.
            take(&app, &who, &id).await?;
            let o = app.kanban.specify_task(&id, s(&b, "author").as_deref()).await;
            Ok(json!({"ok": o.ok, "task_id": o.task_id, "reason": o.reason, "new_title": o.new_title}))
        }
        .await,
    )
}

/// `POST /tasks/{id}/decompose {author?}` : the model splits a triage task into a graph of tasks.
pub(super) async fn decompose(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            take(&app, &who, &id).await?;
            let o = app
                .kanban
                .decompose_task(&id, s(&b, "author").as_deref())
                .await;
            Ok(json!({
                "ok": o.ok, "task_id": o.task_id, "reason": o.reason, "fanout": o.fanout,
                "child_ids": o.child_ids, "new_title": o.new_title,
            }))
        }
        .await,
    )
}

/// `POST /profiles/{name}/describe-auto {overwrite?}`
pub(super) async fn describe_auto(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            let (ok, reason, description) = app
                .kanban
                .describe_profile(&name, flag(&b, "overwrite"))
                .await;
            Ok(json!({"ok": ok, "profile": name, "reason": reason, "description": description}))
        }
        .await,
    )
}

/// `POST /estimate {title, body?}` : a rough token and complexity estimate, before a task exists.
pub(super) async fn estimate_text(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            Ok(app
                .kanban
                .estimate(
                    &s(&b, "title").unwrap_or_default(),
                    s(&b, "body").as_deref(),
                )
                .await)
        }
        .await,
    )
}

/// `POST /tasks/{id}/estimate`
pub(super) async fn estimate_task(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let t = app.store.kanban_get_task(&id).await.map_err(kerr)?;
            Ok(app.kanban.estimate(&t.title, t.body.as_deref()).await)
        }
        .await,
    )
}

/// `POST /dispatch` : wakes the dispatcher.
pub(super) async fn dispatch(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    app.kanban_nudge();
    Json(json!({
        "ok": true,
        "dispatching": app.kanban_dispatching(),
        "running": app.kanban.running_workers(),
    }))
    .into_response()
}

// ------------------------------------------------------------------ links

/// `POST /links {parent_id, child_id}` : `{ok, gated}` (`gated`: the child now waits for an open parent).
pub(super) async fn add_link(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            let (parent, child) = (
                s(&b, "parent_id").unwrap_or_default(),
                s(&b, "child_id").unwrap_or_default(),
            );
            if parent.is_empty() || child.is_empty() {
                return Err(bad("parent_id and child_id are required"));
            }
            app.store
                .kanban_link(&parent, &child)
                .await
                .map_err(|e| match e {
                    // A cycle is a bad request (upstream: ValueError -> 400), not a state conflict.
                    StoreError::Conflict(m) if m.contains("cycle") => bad(&m),
                    other => kerr(other),
                })?;
            let mut gated = false;
            for p in app.store.kanban_detail(&child).await.map_err(kerr)?.parents {
                let t = app.store.kanban_get_task(&p).await.map_err(kerr)?;
                gated |= !matches!(t.status.as_str(), "done" | "archived");
            }
            Ok(json!({"ok": true, "gated": gated}))
        }
        .await,
    )
}

/// `DELETE /links?parent_id=&child_id=`
pub(super) async fn delete_link(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let q = Params::parse(uri.query())?;
            let (Some(p), Some(c)) = (q.get("parent_id"), q.get("child_id")) else {
                return Err(bad("parent_id and child_id are required"));
            };
            let removed = app.store.kanban_unlink(p, c).await.map_err(kerr)?;
            Ok(json!({"ok": removed}))
        }
        .await,
    )
}

// ------------------------------------------------------------ attachments

/// `GET /tasks/{id}/attachments`
pub(super) async fn list_attachments(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            if hidden_id(&app, &who, &id).await? {
                return Err(not_theirs());
            }
            let list = app.store.kanban_attachments(&id).await.map_err(kerr)?;
            Ok(json!({"attachments": list.iter().map(attachment_json).collect::<Vec<_>>()}))
        }
        .await,
    )
}

/// A content type kept as sent only when it is plain `type/subtype[; params]` text.
fn clean_content_type(ct: Option<&str>) -> Option<String> {
    let ct = ct?.trim();
    (!ct.is_empty()
        && ct.len() <= 150
        && ct.contains('/')
        && ct
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" /+.;=_-".contains(&b)))
    .then(|| ct.to_owned())
}

/// `POST /tasks/{id}/attachments` : `multipart/form-data` (`file`, `uploaded_by?`) like upstream, or the
/// raw file as the body with `?filename=` and its `Content-Type`. The name given is only a label: the
/// file is stored under a name the server chooses, in the server's own directory.
pub(super) async fn upload_attachment(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let q = Params::parse(uri.query())?;
            let max = app.kanban.kanban().attachment_max_bytes as usize;
            let task = app.store.kanban_get_task(&id).await.map_err(kerr)?;
            if app.store.kanban_attachments(&id).await.map_err(kerr)?.len()
                >= crate::kanban::attachments::MAX_PER_TASK
            {
                return Err(RestError::Detail(
                    StatusCode::CONFLICT,
                    "too many attachments on this task".into(),
                ));
            }
            let ctype_header = req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
                .unwrap_or_default();
            let too_big = || {
                RestError::Detail(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("attachment exceeds {} limit", human_bytes(max)),
                )
            };
            let bytes = to_bytes(req.into_body(), max + 64 * 1024)
                .await
                .map_err(|_| too_big())?;
            let (filename, ctype, data, by) = if ctype_header
                .to_ascii_lowercase()
                .starts_with("multipart/form-data")
            {
                crate::kanban::attachments::parse_multipart(&ctype_header, &bytes)
                    .ok_or_else(|| bad("malformed multipart body: a `file` part is required"))?
            } else {
                (
                    q.get("filename").map(str::to_owned),
                    Some(ctype_header).filter(|c| !c.is_empty()),
                    bytes.to_vec(),
                    q.get("uploaded_by").map(str::to_owned),
                )
            };
            if data.len() > max {
                return Err(too_big());
            }
            let display = crate::kanban::attachments::safe_name(filename.as_deref().unwrap_or(""))
                .ok_or_else(|| bad("invalid attachment filename"))?;
            let taken: Vec<String> = app
                .store
                .kanban_attachments(&id)
                .await
                .map_err(kerr)?
                .into_iter()
                .map(|a| a.filename)
                .collect();
            let display = crate::kanban::attachments::unique_name(&display, &taken);
            let stored = crate::kanban::attachments::stored_name(&display)
                .ok_or_else(RestError::internal)?;
            let dir = crate::kanban::attachments::task_dir(&app.config.data_dir, &task.id)
                .ok_or_else(RestError::internal)?;
            let (d2, n2) = (dir.clone(), stored.clone());
            let size = data.len();
            tokio::task::spawn_blocking(move || {
                crate::kanban::attachments::write_file(&d2, &n2, &data)
            })
            .await
            .map_err(|_| RestError::internal())?
            .map_err(|_| {
                RestError::Detail(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "failed to store attachment".into(),
                )
            })?;
            let ctype = clean_content_type(ctype.as_deref());
            let uploaded_by = by
                .filter(|b| !b.trim().is_empty())
                .unwrap_or_else(|| "dashboard".into());
            match app
                .store
                .kanban_add_attachment(
                    &id,
                    &display,
                    &stored,
                    ctype.as_deref(),
                    size as i64,
                    &uploaded_by,
                )
                .await
            {
                Ok(a) => Ok(json!({"attachment": attachment_json(&a)})),
                Err(e) => {
                    crate::kanban::attachments::remove_file(&dir, &stored);
                    Err(kerr(e))
                }
            }
        }
        .await,
    )
}

fn human_bytes(n: usize) -> String {
    if n >= 1024 * 1024 {
        format!("{} MB", n / (1024 * 1024))
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}

/// `GET /attachments/{id}` : the bytes, always as a download (never rendered by a browser).
pub(super) async fn download_attachment(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    let not_found =
        |m: &str| RestError::Detail(StatusCode::NOT_FOUND, m.to_owned()).into_response();
    let Ok(a) = app.store.kanban_attachment(id).await else {
        return not_found("attachment not found");
    };
    if hidden_id(&app, &who, &a.task_id).await.unwrap_or(true) {
        return not_theirs().into_response();
    }
    let Some(dir) = crate::kanban::attachments::task_dir(&app.config.data_dir, &a.task_id) else {
        return not_found("attachment file unavailable");
    };
    let name = a.stored_name.clone();
    let data =
        tokio::task::spawn_blocking(move || crate::kanban::attachments::read_file(&dir, &name))
            .await
            .ok()
            .flatten();
    let Some(data) = data else {
        return not_found("attachment file missing on disk");
    };
    let ctype = clean_content_type(a.content_type.as_deref())
        .unwrap_or_else(|| "application/octet-stream".into());
    let mut resp = Response::new(Body::from(data));
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&ctype) {
        h.insert(header::CONTENT_TYPE, v);
    }
    let disp = format!(
        "attachment; filename=\"{}\"",
        crate::kanban::attachments::header_name(&a.filename)
    );
    if let Ok(v) = HeaderValue::from_str(&disp) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    resp
}

/// `DELETE /attachments/{id}`
pub(super) async fn remove_attachment(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let a = app.store.kanban_delete_attachment(id).await.map_err(kerr)?;
            if let Some(dir) =
                crate::kanban::attachments::task_dir(&app.config.data_dir, &a.task_id)
            {
                crate::kanban::attachments::remove_file(&dir, &a.stored_name);
            }
            Ok(json!({"ok": true, "id": id}))
        }
        .await,
    )
}

// ------------------------------------------------ diagnostics, stats, workers

/// `GET /diagnostics?board=&severity=` : the tasks with an active diagnostic, most severe first.
pub(super) async fn diagnostics(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let q = Params::parse(uri.query())?;
            let slug = board_of(&app, &q).await?;
            let min = q.get("severity").filter(|s| !s.is_empty());
            if let Some(m) = min {
                if !crate::kanban::diagnostics::SEVERITIES.contains(&m) {
                    return Err(bad("severity must be warning, error or critical"));
                }
            }
            let (now, th) = (now_secs(), thresholds(&app));
            let mut rows: Vec<Value> = Vec::new();
            for i in app.store.kanban_diag_inputs(&slug).await.map_err(kerr)? {
                let mut d = crate::kanban::diagnostics::compute(&i, now, th);
                if let Some(m) = min {
                    d.retain(|x| crate::kanban::diagnostics::at_or_above(x["severity"].as_str().unwrap_or(""), m));
                }
                if !d.is_empty() && !hidden(&app, &who, &i.task) {
                    rows.push(json!({
                        "task_id": i.task.id, "task_title": i.task.title, "task_status": i.task.status,
                        "task_assignee": i.task.assignee, "diagnostics": d,
                    }));
                }
            }
            let key = |r: &Value| {
                let first = &r["diagnostics"][0];
                (
                    crate::kanban::diagnostics::SEVERITIES
                        .iter()
                        .position(|s| Some(*s) == first["severity"].as_str())
                        .unwrap_or(0),
                    first["last_seen_at"].as_i64().unwrap_or(0),
                )
            };
            rows.sort_by_key(|r| std::cmp::Reverse(key(r)));
            let count: usize = rows.iter().map(|r| r["diagnostics"].as_array().map_or(0, Vec::len)).sum();
            Ok(json!({"diagnostics": rows, "count": count}))
        }
        .await,
    )
}

/// `GET /stats?board=`
pub(super) async fn stats(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let q = Params::parse(uri.query())?;
            let slug = board_of(&app, &q).await?;
            let st = app.store.kanban_stats(&slug).await.map_err(kerr)?;
            let by_status: Map<String, Value> = st
                .by_status
                .iter()
                .map(|(k, n)| (k.clone(), json!(n)))
                .collect();
            let by_assignee: Map<String, Value> = st
                .by_assignee
                .iter()
                .map(|(a, v)| {
                    (
                        a.clone(),
                        Value::Object(v.iter().map(|(k, n)| (k.clone(), json!(n))).collect()),
                    )
                })
                .collect();
            Ok(json!({
                "by_status": by_status, "by_assignee": by_assignee,
                "oldest_ready_age_seconds": st.oldest_ready_age_seconds, "now": st.now,
            }))
        }
        .await,
    )
}

/// `GET /assignees?board=` : the profiles on disk and the assignees used on the board.
pub(super) async fn assignees(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let q = Params::parse(uri.query())?;
            let slug = board_of(&app, &q).await?;
            let st = app.store.kanban_stats(&slug).await.map_err(kerr)?;
            let mut names: std::collections::BTreeSet<String> = app
                .sessions
                .profiles
                .list()
                .into_iter()
                .map(|p| p.name)
                .collect();
            let on_disk = names.clone();
            names.extend(st.by_assignee.iter().map(|(a, _)| a.clone()));
            let rows: Vec<Value> = names
                .into_iter()
                .map(|n| {
                    let counts: Map<String, Value> = st
                        .by_assignee
                        .iter()
                        .find(|(a, _)| *a == n)
                        .map(|(_, v)| v.iter().map(|(k, c)| (k.clone(), json!(c))).collect())
                        .unwrap_or_default();
                    json!({"name": n, "on_disk": on_disk.contains(&n), "counts": counts})
                })
                .collect();
            Ok(json!({"assignees": rows}))
        }
        .await,
    )
}

/// `GET /workflow` : the board's columns and the manual moves (every board uses the default one).
pub(super) async fn workflow(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let col = |key: &str, label: &str, icon: &str, drag: bool| json!({"key": key, "label": label, "icon": icon, "drag_target": drag});
    Json(json!({
        "columns": [
            col("triage", "Triage", "\u{25c7}", true), col("todo", "Todo", "\u{25fb}", true),
            col("scheduled", "Scheduled", "\u{23f1}", false), col("ready", "Ready", "\u{25b6}", true),
            col("running", "Running", "\u{25cf}", false), col("blocked", "Blocked", "\u{2298}", true),
            col("review", "Review", "\u{25ce}", false), col("done", "Done", "\u{2713}", true),
        ],
        "manual": {
            "triage": ["ready", "todo"],
            "todo": ["ready", "scheduled", "triage"],
            "scheduled": ["ready", "todo", "triage"],
            "ready": ["blocked", "done", "review", "scheduled", "todo", "triage"],
            "running": ["blocked", "done", "ready", "review", "scheduled", "todo", "triage"],
            "blocked": ["done", "ready", "scheduled", "todo", "triage"],
            "review": ["done", "ready", "todo", "triage"],
            "done": ["ready", "todo", "triage"],
            "archived": ["ready", "todo", "triage"],
        },
        "archived": "archived",
    }))
    .into_response()
}

fn run_json(r: &neo_store::KanbanRun) -> Value {
    json!({
        "id": r.id, "task_id": r.task_id, "profile": r.profile, "step_key": null, "status": r.status,
        "outcome": r.outcome, "summary": r.summary, "error": r.error, "metadata": r.metadata,
        "worker_pid": null, "started_at": r.started_at, "ended_at": r.ended_at,
        "last_heartbeat_at": r.last_heartbeat_at, "session_id": r.session_id,
    })
}

/// `GET /workers/active?board=` : the workers running now. A worker is a turn of this process:
/// `worker_pid` and the claim fields are always null.
pub(super) async fn active_workers(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let q = Params::parse(uri.query())?;
            let slug = board_of(&app, &q).await?;
            let rows = app.store.kanban_active_runs(Some(&slug)).await.map_err(kerr)?;
            let workers: Vec<Value> = rows
                .iter()
                .map(|(r, t)| {
                    json!({
                        "run_id": r.id, "task_id": t.id, "task_title": t.title, "task_status": t.status,
                        "task_assignee": t.assignee, "profile": r.profile, "worker_pid": null,
                        "started_at": r.started_at, "claim_lock": null, "claim_expires": null,
                        "last_heartbeat_at": r.last_heartbeat_at.or(t.last_heartbeat_at),
                        "max_runtime_seconds": t.max_runtime_seconds, "session_id": r.session_id,
                        "run_status": r.status,
                    })
                })
                .collect();
            Ok(json!({"workers": workers, "count": workers.len(), "checked_at": now_secs()}))
        }
        .await,
    )
}

/// `GET /runs/{id}`
pub(super) async fn get_run(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let run = app.store.kanban_run(id).await.map_err(kerr)?;
            if hidden_id(&app, &who, &run.task_id).await? {
                return Err(not_theirs());
            }
            Ok(json!({"run": run_json(&run)}))
        }
        .await,
    )
}

/// `GET /runs/{id}/inspect` : liveness of the worker (no OS process to measure: in-process turn).
pub(super) async fn inspect_run(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let r = app.store.kanban_run(id).await.map_err(kerr)?;
            if r.ended_at.is_some() {
                return Ok(json!({"run_id": id, "alive": false, "reason": "run already ended"}));
            }
            let alive = app.kanban.task_of_run(id).is_some();
            Ok(json!({
                "run_id": id, "alive": alive, "status": r.status, "session_id": r.session_id,
                "last_heartbeat_at": r.last_heartbeat_at,
                "reason": if alive { Value::Null } else { json!("no worker of this server carries the run") },
            }))
        }
        .await,
    )
}

/// `POST /runs/{id}/terminate {reason?}` : reclaims the run's task and stops the worker's turn.
pub(super) async fn terminate_run(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            let r = app.store.kanban_run(id).await.map_err(kerr)?;
            if r.ended_at.is_some() {
                return Err(RestError::Detail(StatusCode::CONFLICT, format!("run {id} already ended")));
            }
            app.store
                .kanban_reclaim(&r.task_id, s(&b, "reason").as_deref())
                .await
                .map_err(|_| {
                    RestError::Detail(
                        StatusCode::CONFLICT,
                        format!("cannot terminate run {id}: task {} is no longer in a reclaimable state", r.task_id),
                    )
                })?;
            app.kanban.interrupt_task(&r.task_id);
            app.kanban_nudge();
            Ok(json!({"ok": true, "run_id": id, "task_id": r.task_id}))
        }
        .await,
    )
}

/// `POST /tasks/{id}/owner {owner?, results?}` : like `/api/cron/jobs/{id}/owner`.
pub(super) async fn set_owner(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    ownership(app, headers, id, req, false).await
}

/// `POST /tasks/{id}/owner/accept {accept}`
pub(super) async fn accept_owner(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    req: Request<Body>,
) -> Reply {
    ownership(app, headers, id, req, true).await
}

async fn ownership(
    app: AppState,
    headers: HeaderMap,
    id: String,
    req: Request<Body>,
    answering: bool,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            let task = app.store.kanban_get_task(&id).await.map_err(kerr)?;
            let held = Held {
                owner: task.owner.as_deref(),
                pending: task.pending_owner.as_deref(),
            };
            let change = app
                .governance
                .change_of_owner(who.login.as_deref(), who.role, held, &b, answering)
                .await
                .map_err(refused)?;
            let task = match change {
                Change::Assign { owner, results } => {
                    app.store.kanban_set_owner(&id, owner, results).await
                }
                Change::Offer(to) => app.store.kanban_offer_task(&id, Some(to)).await,
                Change::Withdraw => app.store.kanban_offer_task(&id, None).await,
            }
            .map_err(kerr)?;
            app.governance.audit(
                who.login.as_deref().unwrap_or("local"),
                "task.owner",
                &id,
                "ok",
                json!({"owner": task.owner, "offered_to": task.pending_owner, "results": task.results}),
            );
            Ok(json!({"task": task_view(&app, &who, &task)}))
        }
        .await,
    )
}

// ----------------------------------------------------------- export, import

/// Largest archive written or read.
const MAX_ARCHIVE: usize = 32 * 1024 * 1024;

fn exports_dir(app: &AppState) -> std::path::PathBuf {
    app.config.data_dir.join("kanban").join("board-exports")
}

/// A file name of the exports directory: no separator, no leading dot.
fn valid_archive_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 120
        && !n.starts_with('.')
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// `POST /boards/{slug}/export {inline?}` : the board as a JSON archive, written to the server's export
/// directory (`archive` is the file name there, never a path chosen by the client; `output` is ignored).
/// With `inline: true` the archive is also returned as `data`, to be imported on another server.
/// Attachments (bytes) and worker logs are not part of the archive.
pub(super) async fn export_board(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    req: Request<Body>,
) -> Reply {
    let who = match viewer(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let b = body_object(req).await?;
            let mut data = app.store.kanban_export_board(&slug).await.map_err(kerr)?;
            let tasks = app
                .store
                .kanban_list_tasks(&slug, true, None)
                .await
                .map_err(kerr)?;
            let private: std::collections::HashSet<&str> = tasks
                .iter()
                .filter(|t| hidden(&app, &who, t))
                .map(|t| t.id.as_str())
                .collect();
            crate::kanban::redact_archive(&mut data, &private);
            let bytes = serde_json::to_vec_pretty(&data).map_err(|_| RestError::internal())?;
            if bytes.len() > MAX_ARCHIVE {
                return Err(RestError::Detail(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "the board is too large to export".into(),
                ));
            }
            let name = format!("{slug}-{}.json", chrono::Utc::now().format("%Y%m%d-%H%M%S"));
            let (dir, n2, size) = (exports_dir(&app), name.clone(), bytes.len());
            tokio::task::spawn_blocking(move || {
                crate::kanban::attachments::write_file(&dir, &n2, &bytes)
            })
            .await
            .map_err(|_| RestError::internal())?
            .map_err(|_| {
                RestError::Detail(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not write the export".into(),
                )
            })?;
            let mut out = json!({
                "board": slug, "archive": name, "size": size, "counts": data["counts"],
                "includes": {"attachments": false, "logs": false},
            });
            if flag(&b, "inline") {
                out["data"] = data;
            }
            Ok(out)
        }
        .await,
    )
}

/// `POST /boards/import {archive?, data?, slug?, switch?}` : imports a board archive as a NEW board.
/// `archive` is a file name in the export directory; `data` is the archive itself (inline). A path
/// is never read.
pub(super) async fn import_board(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let bytes = to_bytes(req.into_body(), MAX_ARCHIVE + 4096)
                .await
                .map_err(|_| {
                    RestError::Detail(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "request body too large".into(),
                    )
                })?;
            let b = match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Object(m)) => m,
                _ => return Err(bad("the body must be a JSON object")),
            };
            let archive = match (b.get("data"), s(&b, "archive")) {
                (Some(d @ Value::Object(_)), _) => d.clone(),
                (_, Some(name)) => {
                    if !valid_archive_name(&name) {
                        return Err(bad(
                            "archive must be the name of a file in the export directory",
                        ));
                    }
                    let path = exports_dir(&app).join(&name);
                    let raw = tokio::task::spawn_blocking(move || {
                        let meta = std::fs::symlink_metadata(&path).ok()?;
                        (meta.is_file() && meta.len() as usize <= MAX_ARCHIVE)
                            .then(|| std::fs::read(&path).ok())?
                    })
                    .await
                    .map_err(|_| RestError::internal())?
                    .ok_or_else(|| {
                        RestError::Detail(StatusCode::NOT_FOUND, "archive not found".into())
                    })?;
                    serde_json::from_slice(&raw)
                        .map_err(|_| bad("the archive is not valid JSON"))?
                }
                _ => {
                    return Err(bad(
                        "archive (a file name) or data (the archive) is required",
                    ))
                }
            };
            let requested = archive["board"]["slug"]
                .as_str()
                .unwrap_or("imported")
                .to_owned();
            let want = s(&b, "slug")
                .map(|x| x.trim().to_lowercase())
                .filter(|x| !x.is_empty());
            let (target, tasks, parked) = app
                .store
                .kanban_import_board(archive.clone(), want.clone())
                .await
                .map_err(kerr)?;
            if flag(&b, "switch") {
                app.store.kanban_switch_board(&target).await.map_err(kerr)?;
            }
            let board = app.store.kanban_board(&target).await.map_err(kerr)?;
            let current = app.store.kanban_boards(false).await.map_err(kerr)?.1;
            let requested = want.unwrap_or(requested);
            Ok(json!({
                "board": target, "requested_board": requested, "renamed": target != requested,
                "name": board.name, "counts": {"tasks": tasks}, "tasks_parked": parked,
                "attachments_restored": 0, "warnings": [], "activated": flag(&b, "switch"),
                "current": current,
            }))
        }
        .await,
    )
}

// ----------------------------------------------- profiles, projects, settings

/// `GET /profiles`
pub(super) async fn profiles(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let rows: Vec<Value> = app
        .sessions
        .profiles
        .list()
        .into_iter()
        .map(|p| {
            let (model, provider) = effective_model(&app, &p.name);
            json!({
                "name": p.name,
                "is_default": p.is_default,
                "description": p.meta.description,
                "description_auto": p.meta.description_auto,
                "model": model,
                "provider": provider,
                "skill_count": app.sessions.extensions.as_ref().map_or(0, |e| e.enabled_catalog(&p.name).skills().len()),
            })
        })
        .collect();
    Json(json!({"profiles": rows})).into_response()
}

/// `PATCH /profiles/{name} {description}`
pub(super) async fn set_profile_description(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            if !app.sessions.profiles.exists(&name) {
                return Err(RestError::Detail(
                    StatusCode::NOT_FOUND,
                    format!("profile '{name}' not found"),
                ));
            }
            let text = s(&b, "description").unwrap_or_default();
            app.sessions
                .profiles
                .set_description(&name, text.trim())
                .map_err(|e| bad(&e.to_string()))?;
            Ok(json!({"ok": true, "profile": name}))
        }
        .await,
    )
}

/// `GET /projects`
pub(super) async fn projects(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(async {
        let list = app.store.list_projects("default").await.map_err(kerr)?;
        Ok(json!({"projects": list.iter().map(|p| json!({
            "id": p.id, "slug": p.id, "name": p.name, "primary_path": p.primary_path, "icon": p.icon, "color": p.color,
        })).collect::<Vec<_>>()}))
    }
    .await)
}

fn orchestration_json(app: &AppState, st: &neo_store::KanbanSettings) -> Value {
    let resolve = |name: &str| {
        if !name.is_empty() && app.sessions.profiles.exists(name) {
            name.to_owned()
        } else {
            "default".to_owned()
        }
    };
    json!({
        "orchestrator_profile": st.orchestrator_profile,
        "default_assignee": st.default_assignee,
        "auto_decompose": st.auto_decompose,
        "auto_promote_children": st.auto_promote_children,
        "resolved_orchestrator_profile": resolve(&st.orchestrator_profile),
        "resolved_default_assignee": resolve(&st.default_assignee),
        "active_profile": "default",
    })
}

/// `GET /orchestration`
pub(super) async fn orchestration(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let st = app.store.kanban_settings().await.map_err(kerr)?;
            Ok(orchestration_json(&app, &st))
        }
        .await,
    )
}

/// `PUT /orchestration {orchestrator_profile?, default_assignee?, auto_decompose?, auto_promote_children?}`
pub(super) async fn update_orchestration(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(req).await?;
            for k in ["orchestrator_profile", "default_assignee"] {
                if let Some(name) = s(&b, k)
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty())
                {
                    if !app.sessions.profiles.exists(&name) {
                        return Err(bad(&format!("profile '{name}' does not exist")));
                    }
                }
            }
            let flag_opt = |k: &str| b.get(k).and_then(Value::as_bool);
            let st = app
                .store
                .kanban_update_settings(
                    s(&b, "orchestrator_profile"),
                    s(&b, "default_assignee"),
                    flag_opt("auto_decompose"),
                    flag_opt("auto_promote_children"),
                )
                .await
                .map_err(kerr)?;
            Ok(orchestration_json(&app, &st))
        }
        .await,
    )
}

/// `GET /model-options` : the providers and models declared in `config.yaml`.
pub(super) async fn model_options(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let models = app.models.config().effective_models();
    let providers: Vec<Value> = app
        .models
        .config()
        .effective_providers()
        .into_keys()
        .map(|slug| {
            let served: Vec<String> = models
                .values()
                .filter(|m| m.provider == slug)
                .map(|m| m.model.clone())
                .collect();
            json!({"slug": slug, "label": slug, "models": served})
        })
        .collect();
    Json(json!({"providers": providers})).into_response()
}

// ------------------------------------------------------------ live events

#[derive(Deserialize)]
pub(super) struct EventsQuery {
    ticket: Option<String>,
    board: Option<String>,
    since: Option<i64>,
}

/// `GET /events?ticket=&board=&since=` : `{"events": [...], "cursor": N}` frames as events land.
pub(super) async fn events(
    State(app): State<AppState>,
    Query(q): Query<EventsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(ticket) = q.ticket.clone() else {
        return invalid_ticket().into_response();
    };
    // The ticket says who listens: the payloads of another person's private task are left out.
    let Ok(login) = app.auth.tokens.consume_ticket(&ticket, now_secs()) else {
        return invalid_ticket().into_response();
    };
    let slug = match q.board.filter(|b| !b.is_empty()) {
        Some(b) => b,
        None => match app.store.kanban_boards(false).await {
            Ok((_, current)) => current,
            Err(_) => KANBAN_DEFAULT_BOARD.to_owned(),
        },
    };
    // Read before the client hears that it is connected: what happens from then on is after this cursor.
    let cursor = match q.since {
        Some(n) => n,
        None => app.store.kanban_latest_event(&slug).await.unwrap_or(0),
    };
    let who = Asker::signed_in(&app.governance, &login.login).await;
    ws.on_upgrade(move |socket| stream_events(socket, app, who, slug, cursor))
}

async fn stream_events(
    mut socket: WebSocket,
    app: AppState,
    who: Asker,
    slug: String,
    mut cursor: i64,
) {
    // An unknown or archived board never streams (the app reads 1008 as final).
    if !app.store.kanban_board_is_live(&slug).await.unwrap_or(false) {
        let _ = socket
            .send(Message::Close(Some(CloseFrame {
                code: POLICY,
                reason: "unknown board".into(),
            })))
            .await;
        return;
    }
    let mut tick = tokio::time::interval(POLL);
    loop {
        tokio::select! {
            _ = app.shutdown.cancelled() => return,
            msg = socket.recv() => match msg {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => continue,
            },
            _ = tick.tick() => {}
        }
        let Ok(events) = app.store.kanban_events_since(&slug, cursor).await else {
            return;
        };
        if let Some(last) = events.last() {
            cursor = last.id;
            let mut shown = Vec::with_capacity(events.len());
            for e in &events {
                let mut v = event_json(e);
                if let Some(id) = &e.task_id {
                    // A task that is gone, or a board that cannot be read: nothing of it is told.
                    if app.governance.enterprise()
                        && hidden_id(&app, &who, id).await.unwrap_or(true)
                    {
                        v["payload"] = Value::Null;
                    }
                }
                shown.push(v);
            }
            let frame = json!({"events": shown, "cursor": cursor});
            if socket
                .send(Message::Text(frame.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}
