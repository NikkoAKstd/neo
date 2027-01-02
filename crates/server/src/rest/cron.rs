//! `/api/cron/*`: the scheduled-job routes the app uses (it
//! talks REST, there is no `cron.*` RPC). Shapes, status codes and error
//! texts are the recorded ones (`tests/contract/recorded/cron.jsonl`, see
//! « Contrat relevé : cron, sous-agents, `execute_code` » in `docs/fr/contributing/contract/tier1.md`):
//!
//! - `GET /api/cron/jobs` -> bare array of jobs (with `latest_execution` /
//!   `live_execution`); `POST` `{name, prompt, schedule, deliver[, model,
//!   provider, base_url]}` -> the job;
//! - `GET|PUT|DELETE /api/cron/jobs/{id}` (`PUT {"updates":{…}}`, `DELETE`
//!   -> `{"ok":true}`);
//! - `POST /api/cron/jobs/{id}/pause|resume|trigger` `{"profile"}` -> the
//!   job; `trigger` waits for its run (at most `cron::TRIGGER_WAIT`, under
//!   the app's 12 s timeout) and answers 409 while the job has a run queued
//!   or live;
//! - `GET /api/cron/jobs/{id}/runs?limit=20` -> `{"runs":[session rows], "limit"}`;
//! - `GET /api/cron/delivery-targets` -> `local`, `origin`, `new` (no messaging gateway).
//!
//! Fields this server has no equivalent for carry the recorded neutral
//! value (`skills: []`, `script: null`, `failure_streak: 0`, …). Times are
//! ISO 8601 in the job's time zone, like upstream. A completed one-shot is
//! never revived by `resume` (it stays `completed`, answered 200 as is);
//! `trigger` runs it once more and leaves it completed.

use axum::body::{to_bytes, Body};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Tz;
use neo_store::config::Role;
use neo_store::{
    CronJob, CronJobPatch, CronJobState, CronRun, CronRunState, MessageOrder, NewCronJob,
    SessionId, StoreError,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::{secs, session_profile, Params, RestError, Validator};
use crate::app::AppState;
use crate::cron::schedule::{parse_tz, Schedule, ScheduleError, WEBHOOK};
use crate::cron::{next_from_now, CronService, TriggerError};
use crate::methods::auto_title;
use crate::routes_auth::authenticate;
use crate::task_owner::{Asker, Change, Held};

/// Largest body accepted (a prompt is at most what a message may hold).
const MAX_BODY: usize = 256 * 1024;
/// Recorded default of `GET …/runs`.
const DEFAULT_RUNS_LIMIT: i64 = 20;
const MAX_RUNS_LIMIT: i64 = 100;
/// Recorded refusal of a job without anything to do.
const NO_PROMPT: &str = "agent cron jobs require a prompt, skill, or script";
/// Recorded refusal of a manual run while one is live (`web_routers/cron.py:699`).
const BUSY: &str = "Job is already running or was claimed by another scheduler";
/// Characters of the run preview (recorded: 60, then `...`).
const PREVIEW_CHARS: usize = 60;

type Reply = Response;

fn job_not_found() -> RestError {
    RestError::not_found("Job not found")
}

fn storage(e: StoreError) -> RestError {
    match e {
        StoreError::NotFound(_) => job_not_found(),
        StoreError::TooLarge { .. } | StoreError::InvalidContent(_) => {
            RestError::bad_request("invalid value")
        }
        _ => RestError::internal(),
    }
}

/// The signed-in person, as far as tasks go.
pub(super) async fn viewer(app: &AppState, headers: &HeaderMap) -> Result<Asker, Response> {
    let id = authenticate(app, headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let mut who = Asker::signed_in(&app.governance, &id.login).await;
    // The command run on the server itself has no identity, and an administrator's rights.
    if who.login.is_none() {
        who.role = Role::Admin;
    }
    Ok(who)
}

/// [`viewer`], refused to whoever may not use scheduled tasks (`enterprise.cron_access`). The Kanban board shares
/// `viewer` and is not concerned.
async fn person(app: &AppState, headers: &HeaderMap) -> Result<Asker, Response> {
    let who = viewer(app, headers).await?;
    closed(app, who.login.as_deref()).await?;
    Ok(who)
}

/// 403 when scheduled tasks are not open to `login`.
pub(super) async fn closed(app: &AppState, login: Option<&str>) -> Result<(), Response> {
    match login {
        Some(l) if !app.governance.may_use_cron(l).await => Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            crate::governance::CRON_CLOSED.into(),
        )
        .into_response()),
        _ => Ok(()),
    }
}

fn refused(r: crate::task_owner::Refused) -> RestError {
    RestError::Detail(StatusCode::FORBIDDEN, r.0)
}

/// Who the task works for, in `enterprise` mode; without what only its results say for those who may not read them.
fn shown(app: &AppState, who: &Asker, job: &CronJob, mut v: Value) -> Value {
    if !app.governance.enterprise() {
        return v;
    }
    let readable = who.may_read(job);
    who.describe(job.owner.as_deref(), job.pending_owner.as_deref(), &mut v);
    if let Some(o) = v.as_object_mut() {
        o.insert("owner".into(), json!(job.owner));
        o.insert("results".into(), json!(job.results));
        o.insert("pending_owner".into(), json!(job.pending_owner));
        o.insert("results_hidden".into(), json!(!readable));
        if !readable {
            o.insert("last_error".into(), Value::Null);
            o.insert("last_delivery_error".into(), Value::Null);
            for key in ["latest_execution", "live_execution"] {
                if let Some(run) = o.get_mut(key).and_then(Value::as_object_mut) {
                    run.insert("error".into(), Value::Null);
                }
            }
        }
    }
    v
}

async fn authed(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    person(app, headers).await.map(|_| ())
}

fn done(r: Result<Value, RestError>) -> Reply {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `timezone` of a body: an IANA name; absent, null or blank: none given.
fn zone_of(body: &Map<String, Value>) -> Result<Option<String>, RestError> {
    let Some(z) = string_field(body, "timezone")?
        .map(|z| z.trim().to_owned())
        .filter(|z| !z.is_empty())
    else {
        return Ok(None);
    };
    parse_tz(&z).map_err(|e| body_error("value_error", Some("timezone"), &e.to_string()))?;
    Ok(Some(z))
}

fn path_id(id: Result<Path<String>, PathRejection>) -> String {
    id.map(|Path(s)| s).unwrap_or_default()
}

// ------------------------------------------------------------ rendering

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn tz_of(job: &CronJob) -> Tz {
    parse_tz(&job.timezone).unwrap_or(chrono_tz::UTC)
}

/// ISO 8601 with the zone's offset and microseconds (recorded form).
fn iso(ms: i64, tz: Tz) -> String {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .with_timezone(&tz)
        .to_rfc3339_opts(SecondsFormat::Micros, false)
}

fn iso_opt(ms: Option<i64>, tz: Tz) -> Value {
    ms.map_or(Value::Null, |m| json!(iso(m, tz)))
}

fn hex_id(id: i64) -> String {
    format!("{:032x}", id.max(0))
}

fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn schedule_json(job: &CronJob) -> Value {
    match Schedule::parse(&job.schedule, &job.timezone, Utc::now()) {
        Ok(s) => s.to_json(),
        Err(_) => json!({"kind": "unknown", "display": job.schedule}),
    }
}

/// The recorded `status` of an execution.
fn execution_status(state: CronRunState) -> &'static str {
    match state {
        CronRunState::Succeeded => "completed",
        other => other.as_str(),
    }
}

/// `latest_execution` / `live_execution` of a listed job.
fn execution_json(run: &CronRun, tz: Tz) -> Value {
    json!({
        "id": hex_id(run.id),
        "job_id": run.job_id,
        "source": "builtin",
        "process_id": format!("{:032x}", std::process::id()),
        "pid": std::process::id(),
        "process_started_at": 0,
        "status": execution_status(run.state),
        "handoff_pending": 0,
        "handoff_started_at": null,
        "claimed_at": iso(run.started_at, tz),
        "started_at": iso(run.started_at, tz),
        "finished_at": iso_opt(run.finished_at, tz),
        "error": run.error,
        "delivery_outcome": "suppressed",
        "scheduled_instant": null,
        "progress_at": null,
    })
}

/// A job as the app receives it. `listed`: the list adds the latest and
/// live executions. A job that has run carries `fire_claim` and
/// `canonical_completions` (recorded from the first run on).
async fn job_json(svc: &CronService, job: &CronJob, listed: bool) -> Result<Value, RestError> {
    let tz = tz_of(job);
    let schedule = schedule_json(job);
    let display = schedule["display"].clone();
    let mut v = json!({
        "id": job.id,
        "name": job.name,
        "prompt": job.prompt,
        "skills": [],
        "skill": null,
        "model": job.model,
        "provider": job.provider,
        "base_url": job.base_url,
        "script": null,
        "no_agent": false,
        "monitor_script": null,
        "monitor_url": null,
        "monitor_state": null,
        "context_from": null,
        "schedule": schedule,
        "schedule_display": display,
        "repeat": {"times": null, "completed": 0},
        "enabled": job.enabled,
        "state": job.state.as_str(),
        "paused_at": iso_opt(job.paused_at, tz),
        "paused_reason": null,
        "created_at": iso(job.created_at, tz),
        "next_run_at": iso_opt(job.next_run_at, tz),
        "last_run_at": iso_opt(job.last_run_at, tz),
        "last_status": job.last_status,
        "last_error": job.last_error,
        "last_delivery_error": svc.store.cron_delivery_error(&job.id).await.ok().flatten(),
        "last_delivery_unverified": null,
        "last_failure": null,
        "failure_streak": 0,
        "deliver": job.deliver,
        "origin": job.origin_session.as_ref().map(|s| json!({"platform": "local", "chat_id": s})),
        "enabled_toolsets": null,
        "workdir": null,
    });
    let runs = if job.last_run_at.is_some() || listed {
        svc.store.runs_for(&job.id, 20).await.map_err(storage)?
    } else {
        Vec::new()
    };
    let finished = runs
        .iter()
        .find(|r| r.finished_at.is_some() && r.state != CronRunState::Skipped);
    let m = v.as_object_mut().expect("object");
    // Only a job that names a shared workspace carries the key (the app's recorded shape has none).
    if let Some(w) = svc
        .store
        .cron_options(&job.id)
        .await
        .ok()
        .and_then(|o| o.workspace)
    {
        m.insert("workspace".into(), json!(w));
    }
    if job.last_run_at.is_some() {
        m.insert("fire_claim".into(), Value::Null);
        let done: Vec<String> = finished.iter().map(|r| hex_id(r.id)).collect();
        m.insert("canonical_completions".into(), json!(done));
    }
    if listed {
        m.insert(
            "latest_execution".into(),
            finished.map_or(Value::Null, |r| execution_json(r, tz)),
        );
        let live = runs.iter().find(|r| r.state.is_live());
        m.insert(
            "live_execution".into(),
            live.map_or(Value::Null, |r| execution_json(r, tz)),
        );
    }
    m.insert("profile".into(), json!(job.profile));
    m.insert("profile_name".into(), json!(job.profile));
    m.insert("neo_home".into(), json!(svc.home));
    m.insert("is_default_profile".into(), json!(job.profile == "default"));
    m.insert(
        "scheduler_heartbeat_age_s".into(),
        json!(svc.heartbeat_age_s()),
    );
    Ok(v)
}

/// A run, as the session row upstream lists for it (`cron.jsonl:18`);
/// `None` when its session is gone.
async fn run_json(app: &AppState, job: &CronJob, run: &CronRun) -> Option<Value> {
    let sid = SessionId(run.session_id.clone()?);
    let rec = app.store.get_session(&sid).await.ok()?;
    let count = app.store.message_count(&sid).await.unwrap_or(0);
    let first = app
        .store
        .messages_page(&sid, 1, 0, MessageOrder::Oldest)
        .await
        .ok()
        .and_then(|p| p.rows.into_iter().next())
        .map(|m| m.content)
        .unwrap_or_default();
    let preview = if first.chars().count() > PREVIEW_CHARS {
        format!(
            "{}...",
            first.chars().take(PREVIEW_CHARS).collect::<String>()
        )
    } else {
        first
    };
    let id = &rec.id.0;
    let origin = json!({
        "chat_id": id, "chat_name": null, "chat_topic": null, "chat_type": "dm",
        "platform": "local", "thread_id": null, "user_id": "cron-owner", "user_name": null,
    });
    let mut row = json!({
        "id": id,
        "runtime_revision": 1,
        "runtime_generation": 1,
        "source": "cron",
        "created_source": "cron",
        "user_id": "cron-owner",
        "session_key": format!("agent:main:local:dm:{id}"),
        "chat_id": id,
        "chat_type": "dm",
        "thread_id": null,
        "display_name": null,
        "origin_json": origin.to_string(),
        "expiry_finalized": 0,
        "model": rec.model,
        "model_config": "{}",
        "system_prompt": rec.system_prompt,
        "system_prompt_hash": sha256_hex(&rec.system_prompt),
        "parent_session_id": null,
        "started_at": secs(run.started_at),
        "ended_at": run.finished_at.map(secs),
        "end_reason": run.finished_at.map(|_| "cron_complete"),
        "message_count": count,
        "tool_call_count": 0,
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_read_tokens": 0,
        "cache_write_tokens": 0,
        "reasoning_tokens": 0,
        "cwd": rec.cwd,
        "git_branch": null,
        "git_repo_root": null,
        "git_metadata_generation": 0,
    });
    let tail = json!({
        "billing_provider": "custom",
        "billing_base_url": app.config.llm.base_url,
        "billing_mode": null,
        "estimated_cost_usd": 0.0,
        "actual_cost_usd": null,
        "cost_status": "unknown",
        "cost_source": "none",
        "pricing_version": null,
        "title": rec.title,
        "title_source": "user",
        "last_activity_at": secs(rec.updated_at),
        "last_activity_description": "",
        "last_activity_provenance": "unknown",
        "api_call_count": 0,
        "handoff_state": null,
        "handoff_platform": null,
        "handoff_error": null,
        "compression_failure_cooldown_until": null,
        "compression_failure_error": null,
        "compression_fallback_streak": 0,
        "compression_ineffective_count": 0,
        "compression_recovery_deadline": null,
        "compression_overload_streak": 0,
    });
    let end = json!({
        "profile_name": job.profile,
        "transport_profile": null,
        "rewind_count": 0,
        "archived": rec.archived,
        "auto_archived": 0,
        "pinned": i32::from(rec.pinned),
        "hidden": i32::from(rec.hidden),
        "last_read_at": null,
        "tool_names": sha256_hex(&rec.tools_json),
        "transcript_revision": 0,
        "cron_execution_id": hex_id(run.id),
        "last_active": secs(rec.updated_at),
        "preview": preview,
        "cron_job_id": job.id,
        "is_active": run.state.is_live(),
        "scheduler_owned": false,
        "profile": job.profile,
    });
    for part in [tail, end] {
        if let (Some(row), Value::Object(part)) = (row.as_object_mut(), part) {
            row.extend(part);
        }
    }
    super::sessions::apply_usage(&app.store, &sid, &mut row).await;
    Some(row)
}

// ------------------------------------------------------------ bodies

/// FastAPI's body-validation error (`loc` `["body", field?]`); the input
/// is never echoed (an empty object stands for it).
fn body_error(kind: &str, field: Option<&str>, msg: &str) -> RestError {
    let mut loc = vec![json!("body")];
    loc.extend(field.map(|f| json!(f)));
    RestError::Validation(vec![json!({
        "type": kind,
        "loc": loc,
        "msg": msg,
        "input": {},
    })])
}

fn too_large() -> RestError {
    RestError::Detail(
        StatusCode::PAYLOAD_TOO_LARGE,
        "request body too large".into(),
    )
}

/// The JSON object of the body; `None` when the body is empty.
async fn read_body(req: Request<Body>) -> Result<Option<Map<String, Value>>, RestError> {
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > MAX_BODY) {
        return Err(too_large());
    }
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| too_large())?;
    if bytes.is_empty() {
        return Ok(None);
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(Some(m)),
        Ok(_) => Err(body_error(
            "model_attributes_type",
            None,
            "Input should be a valid dictionary or object to extract fields from",
        )),
        Err(_) => Err(body_error("json_invalid", None, "JSON decode error")),
    }
}

/// An optional string field (`null` = absent); another type is a 422.
fn string_field(m: &Map<String, Value>, name: &str) -> Result<Option<String>, RestError> {
    match m.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(body_error(
            "string_type",
            Some(name),
            "Input should be a valid string",
        )),
    }
}

/// `Some(None)` when the field is `null` (clears it), `None` when absent.
fn clearable(m: &Map<String, Value>, name: &str) -> Result<Option<Option<String>>, RestError> {
    match m.get(name) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.trim().to_owned()))),
        Some(_) => Err(body_error(
            "string_type",
            Some(name),
            "Input should be a valid string",
        )),
    }
}

/// A schedule string parsed for a job of zone `tz`, and its first run
/// after now. The refusal is upstream's text (`cron.jsonl:8`).
fn parse_schedule(input: &str, tz: &str) -> Result<(String, Option<i64>), RestError> {
    let now = Utc::now();
    let invalid = || RestError::bad_request(&ScheduleError::Invalid(input.to_owned()).to_string());
    let s = Schedule::parse(input, tz, now).map_err(|_| invalid())?;
    if s == Schedule::Webhook {
        return Ok((s.normalized(), None));
    }
    let next = s
        .next_after(parse_tz(tz).map_err(|_| invalid())?, now)
        .map_err(|_| invalid())?;
    Ok((s.normalized(), Some(next.timestamp_millis())))
}

fn prompt_of(raw: Option<String>) -> Result<String, RestError> {
    match raw {
        Some(p) if !p.trim().is_empty() => Ok(p),
        _ => Err(RestError::bad_request(NO_PROMPT)),
    }
}

/// The `profile` of an action body (absent: any profile): a name must exist.
fn body_profile(app: &AppState, body: &Option<Map<String, Value>>) -> Result<(), RestError> {
    let name = match body {
        Some(m) => string_field(m, "profile")?,
        None => None,
    };
    session_profile(app, name.as_deref()).map(|_| ())
}

/// The `profile` of a cron route (`?profile=`): absent or `all` is every profile, a name is that
/// profile when it exists, else a 404. Jobs have globally unique ids, so a per-job route accepts
/// any existing profile; only the list narrows by it.
fn route_profile(app: &AppState, p: &Params) -> Result<Option<String>, RestError> {
    session_profile(app, p.get("profile"))
}

// ------------------------------------------------------------ handlers

/// `GET /api/cron/jobs`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let params = Params::parse(uri.query())?;
            let wanted = route_profile(&app, &params)?;
            // `details=1` adds what our own screens need and the recorded contract does not carry: the
            // zone the schedule is read in, and whether the scheduler runs at all.
            let details = params.get("details") == Some("1");
            let mut jobs = app.store.list_jobs().await.map_err(storage)?;
            // A named profile lists its own jobs; none, `all` and `default` keep the whole list (what
            // the app asks for: it groups the rows by their own `profile`).
            if let Some(w) = wanted.as_deref().filter(|w| *w != "default") {
                jobs.retain(|j| j.profile == w);
            }
            // The name of a closed agent is not given away by the team's tasks. One's own stays, to remove it.
            let closed = match who.login.as_deref() {
                Some(me) => app.governance.closed_agents(me).await,
                None => Vec::new(),
            };
            jobs.retain(|j| {
                !closed.contains(&j.profile)
                    || j.owner
                        .as_deref()
                        .zip(who.login.as_deref())
                        .is_some_and(|(o, me)| o.eq_ignore_ascii_case(me))
            });
            let hooks = if details {
                app.store.cron_hooks().await.map_err(storage)?
            } else {
                Vec::new()
            };
            let mut out = Vec::with_capacity(jobs.len());
            for j in &jobs {
                let mut row = job_json(&app.cron, j, true).await?;
                if details {
                    row["timezone"] = json!(j.timezone);
                    row["scheduler_enabled"] = json!(app.cron.enabled());
                    row["webhook"] = json!(hooks.iter().any(|h| h.job_id == j.id));
                }
                out.push(shown(&app, &who, j, row));
            }
            Ok(Value::Array(out))
        }
        .await,
    )
}

/// `POST /api/cron/jobs`
pub(super) async fn create(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let params = Params::parse(uri.query())?;
            let body = read_body(req)
                .await?
                .ok_or_else(|| body_error("missing", None, "Field required"))?;
            // The profile the job's runs open in: `profile` of the body, else of the query; absent or
            // `all`: the default profile. A name that does not exist is a 404.
            let profile = session_profile(
                &app,
                string_field(&body, "profile")?
                    .as_deref()
                    .or(params.get("profile")),
            )?;
            let Some(schedule) = string_field(&body, "schedule")? else {
                return Err(body_error("missing", Some("schedule"), "Field required"));
            };
            // The zone the schedule is read in: the caller's (« 08:30 » means 08:30 where the person is),
            // else the server's.
            let tz = zone_of(&body)?.unwrap_or_else(|| app.cron.timezone().to_owned());
            let (schedule, next) = parse_schedule(&schedule, &tz)?;
            let prompt = prompt_of(string_field(&body, "prompt")?)?;
            let name = string_field(&body, "name")?
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .or_else(|| auto_title(&prompt))
                .unwrap_or_else(|| "cron job".to_owned());
            let origin_session = string_field(&body, "origin_session_id")?
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let deliver = deliver_of(string_field(&body, "deliver")?, origin_session.is_some())?;
            check_room_target(&app, &deliver).await?;
            // The shared workspace the runs work in (empty / absent: the profile's own space).
            let workspace = string_field(&body, "workspace")?
                .map(|w| w.trim().to_owned())
                .filter(|w| !w.is_empty());
            if let Some(w) = &workspace {
                crate::cron::check_workspace(
                    &app.store,
                    profile
                        .as_deref()
                        .unwrap_or(neo_store::profile::DEFAULT_PROFILE),
                    w,
                )
                .await
                .map_err(|m| body_error("value_error", Some("workspace"), &m))?;
            }
            let opt = |name| -> Result<Option<String>, RestError> {
                Ok(clearable(&body, name)?.flatten())
            };
            // The owner comes from the sign-in: the body only says « for the team ».
            let asked = string_field(&body, "owner")?;
            let owner = crate::task_owner::owner_of_new(
                app.governance.enterprise(),
                who.login.as_deref(),
                who.role,
                asked.as_deref(),
            )
            .map_err(refused)?;
            let results = crate::task_owner::results_of(string_field(&body, "results")?.as_deref())
                .map_err(refused)?;
            check_chat_target(&app, &deliver, owner.as_deref(), results.as_deref()).await?;
            let job = app
                .store
                .create_job_with(
                    NewCronJob {
                        name,
                        prompt,
                        schedule,
                        timezone: tz,
                        deliver,
                        model: opt("model")?,
                        provider: opt("provider")?,
                        base_url: opt("base_url")?,
                        next_run_at: next,
                    },
                    neo_store::JobOrigin {
                        profile,
                        origin_session,
                        owner,
                        results,
                        ..Default::default()
                    },
                )
                .await
                .map_err(storage)?;
            if workspace.is_some() {
                let mut o = app.store.cron_options(&job.id).await.map_err(storage)?;
                o.workspace = workspace;
                app.store
                    .set_cron_options(&job.id, o)
                    .await
                    .map_err(storage)?;
            }
            app.cron.wake();
            let row = job_json(&app.cron, &job, false).await?;
            Ok(shown(&app, &who, &job, row))
        }
        .await,
    )
}

/// `GET /api/cron/jobs/{id}`
pub(super) async fn get_one(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            route_profile(&app, &Params::parse(uri.query())?)?;
            let job = app.store.get_job(&id).await.map_err(storage)?;
            let row = job_json(&app.cron, &job, false).await?;
            Ok(shown(&app, &who, &job, row))
        }
        .await,
    )
}

/// `PUT /api/cron/jobs/{id}` `{"updates": {…}}`
pub(super) async fn update(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            route_profile(&app, &Params::parse(uri.query())?)?;
            let body = read_body(req)
                .await?
                .ok_or_else(|| body_error("missing", None, "Field required"))?;
            let updates = match body.get("updates") {
                None | Some(Value::Null) => {
                    return Err(body_error("missing", Some("updates"), "Field required"))
                }
                Some(Value::Object(u)) => u.clone(),
                Some(_) => {
                    return Err(body_error(
                        "dict_type",
                        Some("updates"),
                        "Input should be a valid dictionary",
                    ))
                }
            };
            let job = app.store.get_job(&id).await.map_err(storage)?;
            if updates.get("enabled") == Some(&Value::Bool(true)) {
                who.may_start(&job)
                    .map_err(|m| RestError::Detail(StatusCode::FORBIDDEN, m))?;
            }
            // What the job does: a change of it by someone else takes the job over.
            let rewritten = [
                "prompt",
                "model",
                "provider",
                "base_url",
                "deliver",
                "workspace",
            ]
            .iter()
            .any(|k| updates.contains_key(*k));
            let taken = rewritten.then(|| who.takes(&job)).flatten();
            let mut patch = CronJobPatch::default();
            let zone = zone_of(&updates)?;
            let schedule = string_field(&updates, "schedule")?;
            if schedule.is_some() || zone.is_some() {
                let tz = zone.clone().unwrap_or_else(|| job.timezone.clone());
                let (normalized, next) =
                    parse_schedule(schedule.as_deref().unwrap_or(&job.schedule), &tz)?;
                patch.schedule = Some(normalized);
                patch.next_run_at = Some(next);
                patch.timezone = zone;
            }
            if updates.contains_key("prompt") {
                patch.prompt = Some(prompt_of(string_field(&updates, "prompt")?)?);
            }
            patch.name = string_field(&updates, "name")?
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty());
            patch.deliver = match string_field(&updates, "deliver")?
                .filter(|d| !d.trim().is_empty())
            {
                Some(d) => {
                    let d = deliver_of(Some(d), job.origin_session.is_some())?;
                    check_room_target(&app, &d).await?;
                    check_chat_target(&app, &d, job.owner.as_deref(), Some(&job.results)).await?;
                    Some(d)
                }
                None => None,
            };
            if updates.contains_key("workspace") {
                let w = string_field(&updates, "workspace")?
                    .map(|w| w.trim().to_owned())
                    .filter(|w| !w.is_empty());
                if let Some(w) = &w {
                    crate::cron::check_workspace(&app.store, &job.profile, w)
                        .await
                        .map_err(|m| body_error("value_error", Some("workspace"), &m))?;
                }
                let mut o = app.store.cron_options(&id).await.map_err(storage)?;
                o.workspace = w;
                app.store.set_cron_options(&id, o).await.map_err(storage)?;
            }
            patch.model = clearable(&updates, "model")?;
            patch.provider = clearable(&updates, "provider")?;
            patch.base_url = clearable(&updates, "base_url")?;
            let mut job = app.store.update_job(&id, patch).await.map_err(storage)?;
            if let Some(owner) = taken {
                app.governance
                    .audit(&owner, "task.owner", &id, "ok", json!({"by": "edit"}));
                job = app
                    .store
                    .set_job_owner(&id, Some(owner), None)
                    .await
                    .map_err(storage)?;
            }
            match updates.get("enabled") {
                Some(Value::Bool(true)) => job = resume_job(&app, job).await?,
                Some(Value::Bool(false)) => {
                    job = app
                        .store
                        .set_enabled(&id, false, now_ms())
                        .await
                        .map_err(storage)?
                }
                _ => {}
            }
            app.cron.wake();
            let row = job_json(&app.cron, &job, false).await?;
            Ok(shown(&app, &who, &job, row))
        }
        .await,
    )
}

/// `DELETE /api/cron/jobs/{id}`: the job and its run history go; the
/// sessions of past runs stay. A live run finishes its turn but is no
/// longer recorded.
pub(super) async fn delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let id = path_id(id);
    done(
        async {
            route_profile(&app, &Params::parse(uri.query())?)?;
            app.store.delete_job(&id).await.map_err(storage)?;
            app.cron.wake();
            Ok(json!({"ok": true}))
        }
        .await,
    )
}

/// Resumes `job` (recorded: `enabled:true`, `state:"scheduled"`,
/// `paused_at:null`, next run from now). A completed one-shot stays
/// completed: nothing is left to run.
async fn resume_job(app: &AppState, job: CronJob) -> Result<CronJob, RestError> {
    if job.state == CronJobState::Completed {
        return Ok(job);
    }
    let next = next_from_now(&job);
    if next.is_none() && job.schedule != WEBHOOK {
        return Err(RestError::bad_request("the job's schedule has no next run"));
    }
    app.store.resume_job(&job.id, next).await.map_err(storage)
}

#[derive(Clone, Copy)]
enum Action {
    Pause,
    Resume,
    Trigger,
}

async fn action(
    app: AppState,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
    req: Request<Body>,
    what: Action,
) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            route_profile(&app, &Params::parse(uri.query())?)?;
            body_profile(&app, &read_body(req).await?)?;
            if !matches!(what, Action::Pause) {
                let job = app.store.get_job(&id).await.map_err(storage)?;
                who.may_start(&job)
                    .map_err(|m| RestError::Detail(StatusCode::FORBIDDEN, m))?;
            }
            let job = match what {
                Action::Pause => {
                    app.store.get_job(&id).await.map_err(storage)?;
                    app.store
                        .set_enabled(&id, false, now_ms())
                        .await
                        .map_err(storage)?
                }
                Action::Resume => {
                    let job = app.store.get_job(&id).await.map_err(storage)?;
                    resume_job(&app, job).await?
                }
                Action::Trigger => app.cron.trigger(&id).await.map_err(|e| match e {
                    TriggerError::NotFound => job_not_found(),
                    TriggerError::Busy => RestError::Detail(StatusCode::CONFLICT, BUSY.into()),
                    TriggerError::Unavailable => RestError::Detail(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "scheduler unavailable".into(),
                    ),
                    TriggerError::Storage => RestError::internal(),
                })?,
            };
            app.cron.wake();
            let row = job_json(&app.cron, &job, false).await?;
            Ok(shown(&app, &who, &job, row))
        }
        .await,
    )
}

/// `POST /api/cron/jobs/{id}/owner` `{"owner"?: "me"|"team"|login, "results"?: "owner"|"team"}`: takes the job, gives it
/// to the team, offers it to someone (who accepts it), or chooses who reads its results.
pub(super) async fn set_owner(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Reply {
    ownership(app, headers, path_id(id), req, false).await
}

/// `POST /api/cron/jobs/{id}/owner/accept` `{"accept": bool}`: the person offered a job takes it, or the offer ends.
pub(super) async fn accept_owner(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Reply {
    ownership(app, headers, path_id(id), req, true).await
}

async fn ownership(
    app: AppState,
    headers: HeaderMap,
    id: String,
    req: Request<Body>,
    answering: bool,
) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let body = read_body(req)
                .await?
                .ok_or_else(|| body_error("missing", None, "Field required"))?;
            let job = app.store.get_job(&id).await.map_err(storage)?;
            let held = Held {
                owner: job.owner.as_deref(),
                pending: job.pending_owner.as_deref(),
            };
            let change = app
                .governance
                .change_of_owner(who.login.as_deref(), who.role, held, &body, answering)
                .await
                .map_err(refused)?;
            let job = match change {
                Change::Assign { owner, results } => app.store.set_job_owner(&id, owner, results).await,
                Change::Offer(to) => app.store.offer_job(&id, Some(to)).await,
                Change::Withdraw => app.store.offer_job(&id, None).await,
            }
            .map_err(storage)?;
            app.governance.audit(
                who.login.as_deref().unwrap_or("local"),
                "task.owner",
                &id,
                "ok",
                json!({"owner": job.owner, "offered_to": job.pending_owner, "results": job.results}),
            );
            app.cron.wake();
            let row = job_json(&app.cron, &job, false).await?;
            Ok(shown(&app, &who, &job, row))
        }
        .await,
    )
}

/// `POST /api/cron/jobs/{id}/pause`
pub(super) async fn pause(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    action(app, headers, id, uri, req, Action::Pause).await
}

/// `POST /api/cron/jobs/{id}/resume`
pub(super) async fn resume(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    action(app, headers, id, uri, req, Action::Resume).await
}

/// `POST /api/cron/jobs/{id}/trigger`
pub(super) async fn trigger(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    action(app, headers, id, uri, req, Action::Trigger).await
}

/// `POST /api/cron/jobs/{id}/cancel` -> `{"ok":true,"cancelled":bool}`: stops the live run of the
/// job (`neo cron cancel`); `cancelled: false` when no run is live.
pub(super) async fn cancel(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let id = path_id(id);
    done(
        async {
            route_profile(&app, &Params::parse(uri.query())?)?;
            body_profile(&app, &read_body(req).await?)?;
            let cancelled = app.cron.cancel(&id).await.map_err(|e| match e {
                TriggerError::NotFound => job_not_found(),
                _ => RestError::internal(),
            })?;
            Ok(json!({"ok": true, "cancelled": cancelled}))
        }
        .await,
    )
}

/// `GET /api/cron/jobs/{id}/runs?limit=20`: newest first, runs that have a
/// session (skipped occurrences have none).
pub(super) async fn runs(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            let p = Params::parse(uri.query())?;
            let mut v = Validator::default();
            let limit = v
                .int(&p, "limit", 1, Some(MAX_RUNS_LIMIT))
                .unwrap_or(DEFAULT_RUNS_LIMIT);
            v.finish()?;
            route_profile(&app, &p)?;
            let job = app.store.get_job(&id).await.map_err(storage)?;
            let runs = app
                .store
                .runs_for(&id, neo_store::MAX_CRON_LIST_LIMIT)
                .await
                .map_err(storage)?;
            let mut out = Vec::new();
            for r in runs.iter().filter(|r| r.session_id.is_some()) {
                if out.len() as i64 >= limit {
                    break;
                }
                if !opens(&app, &who, r).await {
                    continue;
                }
                if let Some(row) = run_json(&app, &job, r).await {
                    out.push(row);
                }
            }
            Ok(json!({"runs": out, "limit": limit}))
        }
        .await,
    )
}

/// Whether this person may open the conversation of `run`, as it was when it ran.
async fn opens(app: &AppState, who: &Asker, run: &CronRun) -> bool {
    match &run.session_id {
        Some(sid) => {
            app.governance
                .can_read_session(who.login.as_deref().unwrap_or(""), who.role, sid)
                .await
        }
        None => true,
    }
}

/// The `deliver` of a job. Lenient, as the app's recorded flow requires: `origin` and `new` act
/// when the job has a conversation to report to, any other value behaves as `local`.
fn deliver_of(d: Option<String>, _has_origin: bool) -> Result<String, RestError> {
    Ok(match d.map(|d| d.trim().to_owned()) {
        Some(d) if !d.is_empty() => d,
        _ => "local".to_owned(),
    })
}

/// A `room:<id>` target must name an existing room (a missing room would drop every reply).
async fn check_room_target(app: &AppState, deliver: &str) -> Result<(), RestError> {
    let Some(room) = deliver.strip_prefix(crate::cron::delivery::DELIVER_ROOM_PREFIX) else {
        return Ok(());
    };
    match app.store.get_room(room, false).await {
        Ok(r) if r.disbanded_at.is_none() => Ok(()),
        _ => Err(body_error(
            "value_error",
            Some("deliver"),
            "this room does not exist",
        )),
    }
}

/// A Slack target is chosen by a person, and only one the task may send to (#176).
async fn check_chat_target(
    app: &AppState,
    deliver: &str,
    owner: Option<&str>,
    results: Option<&str>,
) -> Result<(), RestError> {
    if !crate::chat::out::is_chat(deliver) {
        return Ok(());
    }
    let private = owner.is_some() && results != Some(neo_store::RESULTS_TEAM);
    let checked = match app.sessions.chat_out.get() {
        Some(out) => out.check(deliver, owner, private).await,
        None => Err("Slack is not connected on this server"),
    };
    checked.map_err(|why| body_error("value_error", Some("deliver"), why))
}

/// `GET /api/cron/delivery-targets`: `local` (the run's session keeps the reply), `origin`
/// (the conversation that created the job) and `new` (a new conversation, same folder).
pub(super) async fn targets(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            route_profile(&app, &Params::parse(uri.query())?)?;
            let mut targets = vec![
                json!({"id": "local", "name": "Local (save only)",
                 "home_target_set": true, "home_env_var": null}),
                json!({"id": "origin", "name": "Origin conversation",
                 "home_target_set": true, "home_env_var": null}),
                json!({"id": "new", "name": "New conversation (same folder)",
                 "home_target_set": true, "home_env_var": null}),
            ];
            if let Some(out) = app.sessions.chat_out.get().filter(|o| o.enabled()) {
                targets.push(json!({"id": crate::chat::out::TO_OWNER, "name": "Slack: private message",
                    "home_target_set": true, "home_env_var": null}));
                for c in out.channels() {
                    let label = out.channel_label(&c).await;
                    targets.push(json!({
                        "id": format!("{}{c}", crate::chat::out::TO_CHANNEL),
                        "name": format!("Slack: channel {label} (all its members read it)"),
                        "home_target_set": true, "home_env_var": null,
                    }));
                }
            }
            // Every active Group Chat room is a target: the reply is posted there and starts a discussion.
            if app.sessions.rooms.limits().enabled {
                for r in app.store.list_rooms(false, 256, 0).await.unwrap_or_default() {
                    targets.push(json!({
                        "id": format!("{}{}", crate::cron::delivery::DELIVER_ROOM_PREFIX, r.room_id),
                        "name": format!("Salon : {}", r.name),
                        "home_target_set": true, "home_env_var": null,
                    }));
                }
            }
            Ok(json!({"targets": targets}))
        }
        .await,
    )
}

/// `GET /api/cron/inbox` -> `{"unread":n,"items":[…]}`: the finished runs, newest first.
pub(super) async fn inbox(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    let who = match person(&app, &headers).await {
        Ok(who) => who,
        Err(r) => return r,
    };
    done(
        async {
            let all = app.store.cron_inbox(50).await.map_err(storage)?;
            let mut unread = app.store.cron_unread().await.map_err(storage)?;
            let mut items = Vec::with_capacity(all.len());
            for i in all {
                if opens(&app, &who, &i.run).await {
                    items.push(i);
                } else if i.unread {
                    unread = unread.saturating_sub(1);
                }
            }
            let items: Vec<Value> = items
                .iter()
                .map(|i| {
                    json!({
                        "id": i.run.id,
                        "job_id": i.run.job_id,
                        "job_name": i.job_name,
                        "state": i.run.state.as_str(),
                        "finished_at": i.run.finished_at.map(secs),
                        "session_id": i.run.session_id,
                        "text": i.text,
                        "error": i.run.error,
                        "unread": i.unread,
                    })
                })
                .collect();
            Ok(json!({"unread": unread, "items": items}))
        }
        .await,
    )
}

/// `POST /api/cron/inbox/read` `{"id": n}` marks one run as read; `{}` marks them all.
pub(super) async fn inbox_read(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            app.store
                .cron_mark_seen(v.get("id").and_then(Value::as_i64))
                .await
                .map_err(storage)?;
            Ok(json!({"ok": true}))
        }
        .await,
    )
}
