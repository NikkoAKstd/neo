//! Routes de gouvernance :
//!
//! * `GET /metrics` : texte Prometheus (actif selon `metrics.enabled` et le mode) ; jeton `metrics.token_env`
//!   en `Authorization: Bearer`, ou session d'un administrateur ;
//! * `GET /api/deployment` : le mode et ce qu'il active (tout login) ;
//! * `GET /api/audit`, `/api/audit/verify`, `/api/audit/export` : le journal (administrateur) ;
//! * `GET /api/users`, `POST /api/users/{login}/disable|enable|transfer`, `GET /api/users/{login}/export`,
//!   `DELETE /api/users/{login}` : l'annuaire, la désactivation, l'export et l'effacement des données d'un
//!   login (administrateur) ;
//! * `GET|POST /api/db-backup` : les copies de la base (administrateur).
//!
//! Les routes administrateur sont aussi dans `roles::ADMIN_ALL` : refusées à l'opérateur et au lecteur avant
//! d'arriver ici.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::config::Role;
use neo_store::AuditQuery;
use serde::Deserialize;
use serde_json::{json, Value};

use super::RestError;
use crate::app::AppState;
use crate::code::forge::Forge;
use crate::code::CodeMode;
use crate::routes_auth::authenticate;

async fn admin(app: &AppState, headers: &HeaderMap) -> Result<String, Response> {
    let id = authenticate(app, headers)
        .await
        .map_err(IntoResponse::into_response)?;
    if app.governance.role(&id.login).await != Role::Admin {
        return Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "your role does not allow this".into(),
        )
        .into_response());
    }
    Ok(id.login)
}

fn valid_login(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_graphic())
}

/// `GET /metrics`
pub(crate) async fn metrics(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let g = &app.governance;
    if !g.metrics_enabled() {
        return RestError::not_found("metrics are disabled (metrics.enabled)").into_response();
    }
    let by_token = app.config.metrics.token_env.as_deref().and_then(|name| {
        let want = app.secrets.resolve(name)?;
        let got = headers
            .get(http::header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")?;
        use subtle::ConstantTimeEq;
        Some(bool::from(got.as_bytes().ct_eq(want.as_bytes())))
    });
    if by_token != Some(true) {
        if let Err(r) = admin(&app, &headers).await {
            return r;
        }
    }
    let running = app.sessions.registry.running_count();
    let config = app.models.config();
    let full = config
        .backup
        .full
        .enabled
        .then(|| crate::fullbackup::State::read(&config.data_dir));
    let body = g.metrics.render(
        g.mode(),
        app.connections.count(),
        running,
        app.sessions.limiter.waiting(),
        full.as_ref(),
    );
    (
        [(
            http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
        .into_response()
}

/// `GET /api/deployment`
/// `POST /api/welcome`: the person has closed their welcome.
pub(super) async fn welcomed(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let id = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    match app.store.mark_welcome_seen(&id.login).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(super) async fn deployment(State(app): State<AppState>, headers: HeaderMap) -> Response {
    match authenticate(&app, &headers).await {
        Ok(id) => {
            let mut d = app.governance.describe();
            let role = app.governance.role(&id.login).await;
            d["role"] = json!(role.as_str());
            // Counts everybody's conversations: for an administrator only.
            if role == Role::Admin {
                if let Some(due) = app.governance.retention_due(7, None).await {
                    d["retention_due_week"] = json!(due);
                }
                // The names of the agents may be closed to others: for an administrator only.
                let (agents, held) = app.governance.retention_rules();
                d["retention_agents"] = json!(agents);
                d["retention_holds"] = json!(held);
                d["retention_deleted_month"] = json!(app.governance.retention_deleted(30).await);
                d["feature_access"] = app.governance.feature_access();
            }
            if let Ok(seen) = app.store.welcome_seen(&id.login).await {
                d["welcome_seen"] = json!(seen);
            }
            d["login"] = json!(id.login);
            Json(d).into_response()
        }
        Err(e) => e.into_response(),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct AuditParams {
    actor: Option<String>,
    action: Option<String>,
    since_ms: Option<i64>,
    before_id: Option<i64>,
    limit: Option<u32>,
}

/// `GET /api/audit`
pub(super) async fn audit(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<AuditParams>,
) -> Response {
    if let Err(r) = admin(&app, &headers).await {
        return r;
    }
    let q = AuditQuery {
        actor: p.actor.filter(|a| valid_login(a)),
        action: p.action.filter(|a| a.len() <= 128),
        since_ms: p.since_ms,
        before_id: p.before_id,
        limit: p.limit.unwrap_or(100),
    };
    match app.store.audit_list(q).await {
        Ok(rows) => Json(json!({
            "entries": rows,
            "enabled": app.config.audit.active(app.governance.mode()),
        }))
        .into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}

/// `GET /api/audit/verify`
pub(super) async fn audit_verify(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin(&app, &headers).await {
        return r;
    }
    match app.store.audit_verify().await {
        Ok(c) => Json(json!(c)).into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}

/// `GET /api/audit/export` : tout le journal en JSON Lines, du plus ancien au plus récent.
pub(super) async fn audit_export(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match admin(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let mut all = Vec::new();
    let mut before = None;
    loop {
        let page = match app
            .store
            .audit_list(AuditQuery {
                before_id: before,
                limit: 1000,
                ..Default::default()
            })
            .await
        {
            Ok(p) => p,
            Err(_) => return RestError::internal().into_response(),
        };
        let Some(last) = page.last() else { break };
        before = Some(last.id);
        let n = page.len();
        all.extend(page);
        if n < 1000 || all.len() >= 1_000_000 {
            break;
        }
    }
    all.reverse();
    let mut body = String::new();
    for e in &all {
        if let Ok(l) = serde_json::to_string(e) {
            body.push_str(&l);
            body.push('\n');
        }
    }
    app.governance.audit(
        &login,
        "audit.export",
        "",
        "ok",
        json!({"entries": all.len()}),
    );
    (
        [
            (http::header::CONTENT_TYPE, "application/x-ndjson"),
            (
                http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"neo-audit.jsonl\"",
            ),
        ],
        body,
    )
        .into_response()
}

/// `GET /api/users` : les logins vus, leur rôle effectif et leurs jetons des 30 derniers jours.
pub(super) async fn users(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin(&app, &headers).await {
        return r;
    }
    let (Ok(rows), Ok(totals)) = (
        app.store.users_list().await,
        app.store.user_ledger_totals(30).await,
    ) else {
        return RestError::internal().into_response();
    };
    let mut out = Vec::with_capacity(rows.len());
    for u in rows {
        let role = app.governance.role(&u.login).await;
        let (input, output) = totals
            .iter()
            .find(|(l, _, _)| l.eq_ignore_ascii_case(&u.login))
            .map_or((0, 0), |(_, i, o)| (*i, *o));
        let sessions = app
            .store
            .sessions_owned_by(&u.login)
            .await
            .map_or(0, |v| v.len());
        let mut groups = u.groups.clone();
        let mut provisioned = false;
        if app.governance.scim_enabled() {
            if let Ok((p, g)) = app.store.scim_login_state(&u.login).await {
                provisioned = p;
                groups.extend(g.into_iter().filter(|g| !u.groups.contains(g)));
            }
        }
        out.push(json!({
            "login": u.login,
            "groups": groups,
            "provisioned": provisioned,
            "role": role.as_str(),
            "first_seen": u.first_seen,
            "last_seen": u.last_seen,
            "disabled": u.disabled,
            "sessions": sessions,
            "tokens_30d": {"input": input, "output": output},
        }));
    }
    Json(json!({"users": out, "mode": app.governance.mode().as_str()})).into_response()
}

/// `GET /api/users/{login}/access`: the agents this person may use and those closed to them.
pub(super) async fn access(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(login): Path<String>,
) -> Response {
    if let Err(r) = admin(&app, &headers).await {
        return r;
    }
    if !valid_login(&login) {
        return RestError::bad_request("invalid login").into_response();
    }
    let registry = app.sessions.profiles.clone();
    let Ok(profiles) = tokio::task::spawn_blocking(move || registry.list()).await else {
        return RestError::internal().into_response();
    };
    let (mut agents, mut closed) = (Vec::new(), Vec::new());
    for p in profiles {
        if app.governance.may_use_agent(&login, &p.name).await {
            agents.push(p.name);
        } else {
            closed.push(p.name);
        }
    }
    Json(json!({"agents": agents, "closed": closed})).into_response()
}

/// `GET /api/users/{login}/departure`: what they have, before deciding what becomes of it. Numbers and names of
/// services only, never the content of their work.
pub(super) async fn departure(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(login): Path<String>,
) -> Response {
    if let Err(r) = admin(&app, &headers).await {
        return r;
    }
    if !valid_login(&login) {
        return RestError::bad_request("invalid login").into_response();
    }
    let Ok(held) = app.store.holdings(&login).await else {
        return RestError::internal().into_response();
    };
    let mut sign_ins: Vec<String> = [Forge::GitHub, Forge::GitLab]
        .into_iter()
        .filter(|f| CodeMode::has_sign_in(&app.secrets, &login, *f))
        .map(|f| f.label().to_owned())
        .collect();
    if let Some(m) = app.mcp_service() {
        let connected = m.connections(&login).into_iter().filter(|c| c.1);
        sign_ins.extend(connected.map(|c| c.0));
    }
    let mut out = json!(held);
    out["sign_ins"] = json!(sign_ins);
    Json(out).into_response()
}

/// `POST /api/users/{login}/disable` et `/enable`.
pub(super) async fn set_disabled(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path((login, action)): Path<(String, String)>,
) -> Response {
    let me = match admin(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    if !valid_login(&login) {
        return RestError::bad_request("invalid login").into_response();
    }
    let disabled = match action.as_str() {
        "disable" => true,
        "enable" => false,
        _ => return RestError::not_found("unknown action").into_response(),
    };
    if disabled && login.eq_ignore_ascii_case(&me) {
        return RestError::bad_request("you cannot disable your own login").into_response();
    }
    if app.governance.set_disabled(&login, disabled).await.is_err() {
        return RestError::internal().into_response();
    }
    app.governance
        .audit(&me, &format!("user.{action}"), &login, "ok", json!({}));
    // The account is cut off whatever happens next; a failure here is said, and disabling again retries.
    let mut out = json!({"login": login, "disabled": disabled});
    if disabled {
        match app.close_access(&me, &login).await {
            Ok(signed_out) => out["signed_out"] = json!(signed_out),
            Err(_) => return RestError::internal().into_response(),
        }
    }
    Json(out).into_response()
}

#[derive(Deserialize)]
pub(super) struct TransferParams {
    to: String,
    only: Option<neo_store::Work>,
}

/// `POST /api/users/{login}/transfer?to=<login>[&only=conversations|artifacts]` : les sessions, artefacts et dossiers
/// de `login` passent à `to`, ou une des deux parts.
pub(super) async fn transfer(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(login): Path<String>,
    Query(p): Query<TransferParams>,
) -> Response {
    let me = match admin(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    if !valid_login(&login) || !valid_login(&p.to) {
        return RestError::bad_request("invalid login").into_response();
    }
    match app.store.work_transfer(&login, &p.to, p.only).await {
        Ok((n, artifacts)) => {
            app.governance.sessions_moved(&login);
            // The person who takes over is told, on the devices where they allowed notifications.
            if let (Some(note), Some(push)) =
                (handover_note(&login, n, artifacts), app.sessions.push.get())
            {
                push.announce(
                    "",
                    neo_store::profile::DEFAULT_PROFILE,
                    crate::push::web::Audience::Person(p.to.clone()),
                    &note,
                );
            }
            app.governance.audit(
                &me,
                "user.transfer",
                &login,
                "ok",
                json!({"to": p.to, "sessions": n, "artifacts": artifacts, "only": p.only.map(|w| format!("{w:?}").to_lowercase())}),
            );
            Json(json!({"transferred": n, "artifacts": artifacts})).into_response()
        }
        Err(_) => RestError::internal().into_response(),
    }
}

/// What the person taking over reads: where the work comes from, and how much of it. `None`: nothing moved.
fn handover_note(from: &str, conversations: u64, artifacts: u64) -> Option<String> {
    (conversations + artifacts > 0).then(|| {
        format!(
            "The work of {from} was handed to you: {conversations} conversation(s), {artifacts} artifact(s)."
        )
    })
}

/// `GET /api/users/{login}/export` : ses sessions et leurs messages (droit d'accès, RGPD art. 15 et 20).
pub(super) async fn export_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(login): Path<String>,
) -> Response {
    let me = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    // Chacun peut exporter ses propres données ; un administrateur, celles de tous.
    if !login.eq_ignore_ascii_case(&me) && app.governance.role(&me).await != Role::Admin {
        return RestError::Detail(
            StatusCode::FORBIDDEN,
            "your role does not allow this".into(),
        )
        .into_response();
    }
    if !valid_login(&login) {
        return RestError::bad_request("invalid login").into_response();
    }
    match app.store.export_user(&login).await {
        Ok(mut v) => {
            if let Some(ext) = &app.sessions.extensions {
                // An export that leaves something out must not look complete.
                match ext.person_memory(&login) {
                    Ok(m) => v["memory"] = json!(m),
                    Err(_) => return RestError::internal().into_response(),
                }
            }
            app.governance
                .audit(&me, "user.export", &login, "ok", json!({}));
            (
                [(
                    http::header::CONTENT_DISPOSITION,
                    "attachment; filename=\"neo-export.json\"",
                )],
                Json(v),
            )
                .into_response()
        }
        Err(_) => RestError::internal().into_response(),
    }
}

/// `DELETE /api/users/{login}` : efface ses sessions, sa consommation, sa fiche et ce que les agents retiennent à son sujet (droit à
/// l'effacement).
/// Le journal d'audit est gardé.
pub(super) async fn purge_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(login): Path<String>,
) -> Response {
    let me = match admin(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    if !valid_login(&login) {
        return RestError::bad_request("invalid login").into_response();
    }
    if app.governance.erasure_held(&login).await {
        app.governance
            .audit(&me, "user.purge", &login, "refused", json!({"hold": true}));
        return RestError::Detail(StatusCode::CONFLICT, crate::governance::HELD.into())
            .into_response();
    }
    // First what the agents remember about them: a failure leaves the login in the list, to try again.
    if let Some(ext) = app.sessions.extensions.clone() {
        let who = login.clone();
        let gone = tokio::task::spawn_blocking(move || ext.forget_person(&who)).await;
        if !matches!(gone, Ok(Ok(()))) {
            return RestError::internal().into_response();
        }
    }
    // Their shared links and sign-ins: before the sessions go, so that links others made to them go too.
    let Ok(signed_out) = app.close_access(&me, &login).await else {
        return RestError::internal().into_response();
    };
    // Their model keys (#167).
    if let Some(vault) = neo_store::secrets::vault_for(&app.config.data_dir) {
        if crate::model_keys::forget(&vault, &login).is_err() {
            return RestError::internal().into_response();
        }
    }
    // Their phones: nothing more is sent to them.
    if let Some(p) = app.sessions.push.get() {
        if p.web().forget_person(&login).is_err() {
            return RestError::internal().into_response();
        }
    }
    match app.store.purge_user(&login).await {
        Ok(n) => {
            app.governance.forget(&login);
            app.governance.sessions_moved(&login);
            app.governance
                .audit(&me, "user.purge", &login, "ok", json!({"sessions": n}));
            Json(json!({"deleted_sessions": n, "signed_out": signed_out})).into_response()
        }
        Err(_) => RestError::internal().into_response(),
    }
}

/// `GET /api/db-backup` : les copies présentes.
pub(super) async fn db_backups(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = admin(&app, &headers).await {
        return r;
    }
    let dir = app.governance.backup_dir();
    let mut copies: Vec<Value> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if !((name.starts_with("neo-") || name.starts_with("hermes-"))
                        && name.ends_with(".db"))
                    {
                        return None;
                    }
                    let size = e.metadata().ok()?.len();
                    Some(json!({"name": name, "bytes": size}))
                })
                .collect()
        })
        .unwrap_or_default();
    copies.sort_by(|a, b| b["name"].as_str().cmp(&a["name"].as_str()));
    let c = &app.config.db_backup;
    Json(json!({
        "enabled": c.enabled,
        "interval_h": c.interval_h,
        "keep": c.keep,
        "dir": dir.display().to_string(),
        "copies": copies,
    }))
    .into_response()
}

/// `POST /api/db-backup` : une copie maintenant.
pub(super) async fn db_backup_now(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let me = match admin(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    if app.store.is_postgres() {
        return (
            StatusCode::CONFLICT,
            Json(json!({"detail": "the database is PostgreSQL: back it up with pg_dump or your provider's snapshots"})),
        )
            .into_response();
    }
    match app.governance.backup_now(&app.db_path).await {
        Ok(p) => {
            app.governance
                .audit(&me, "db_backup.manual", "", "ok", json!({}));
            Json(json!({"written": p.file_name().map(|n| n.to_string_lossy().into_owned())}))
                .into_response()
        }
        Err(e) => {
            crate::log::Logger::stderr().warn(&format!("db_backup: {e}"));
            RestError::internal().into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::handover_note;

    #[test]
    fn a_handover_says_where_the_work_comes_from() {
        assert_eq!(handover_note("ann", 0, 0), None);
        let note = handover_note("ann", 2, 1).unwrap();
        assert!(note.contains("ann") && note.contains("2 conversation(s)"));
    }
}
