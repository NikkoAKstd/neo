//! `/api/chat/setup`: connecting Slack and Teams from the web interface (administrators only, see `roles`).
//!
//! - `GET` → what is set, what is missing and why it does not work; the names of the secrets, never a value;
//! - `PUT /api/chat/setup/{slack|teams}` `{public_url, language, agent, channels, …}` with the tokens that change: the
//!   platform is asked first. `{ok: false, field, reason}`: it refused, and nothing was written;
//! - `DELETE /api/chat/setup/{slack|teams}`: off at the next start; the rest is kept;
//! - `GET /api/chat/setup/teams/package?app_id=…&public_url=…`: the app to upload to Teams.

use std::path::Path as FsPath;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, Request};
use axum::response::{IntoResponse, Response};
use neo_store::chat_config::{is_guid, ChatSettings};
use neo_store::config::Config;
use neo_store::config_edit::{set_as_owner, transact, EditError, EditOp};
use neo_store::secrets::{resolve_secret_source, SecretSource};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::settings::{authed, body_object, done, vault_failure};
use super::RestError;
use crate::app::AppState;
use crate::chat::setup::{self, rejected, Rejected};
use crate::routes_auth::authenticate;

fn home(app: &AppState) -> &FsPath {
    app.db_path.parent().unwrap_or_else(|| FsPath::new("."))
}

/// `chat.*` as the file says now.
fn now(app: &AppState) -> Result<ChatSettings, RestError> {
    let cfg = Config::load(home(app)).map_err(|_| RestError::internal())?;
    Ok(cfg.chat)
}

fn plain(v: &impl serde::Serialize) -> Value {
    serde_json::to_value(v).unwrap_or_default()
}

pub(super) async fn get(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(now(&app).map(|c| state(&app, &c)))
}

fn state(app: &AppState, c: &ChatSettings) -> Value {
    let running = &app.config.chat;
    // What both platforms read; the file differs from what the server loaded when it started.
    let common = |c: &ChatSettings| (c.public_url.clone(), c.language.clone());
    let shared = common(c) != common(running);
    let secret = |field: &str, name: &str| {
        let found = resolve_secret_source(home(app), name).filter(|(v, _)| !v.trim().is_empty());
        json!({
            "field": field, "name": name, "set": found.is_some(),
            "from_env": found.is_some_and(|(_, s)| s == SecretSource::Env),
        })
    };
    let [slack, teams] = app.chat.status();
    let part = |now: Value, was: Value, (name, open, connected): (&str, bool, bool)| {
        let on = now["enabled"] == true;
        let differs = now != was || app.chat.renewed(name) || shared;
        let mut v = now;
        v["running"] = json!(open);
        v["connected"] = json!(connected);
        v["pending"] = json!((on || open) && differs);
        v
    };
    let mut s = part(plain(&c.slack), plain(&running.slack), slack);
    s["problem"] = json!(app.chat.slack_problem());
    s["manifest"] = json!(setup::slack_app());
    s["secrets"] = json!([
        secret("app_token", &c.slack.app_token_env),
        secret("bot_token", &c.slack.bot_token_env),
    ]);
    let mut t = part(plain(&c.teams), plain(&running.teams), teams);
    t["heard_at"] = json!(app.chat.teams_heard());
    let mut teams_secret = secret("secret", &c.teams.secret_env);
    // The pod's identity stands for the secret: nothing is missing.
    if teams_secret["set"] == false && crate::chat::teams::identity_file().is_some() {
        teams_secret["set"] = json!(true);
        teams_secret["from_env"] = json!(true);
    }
    t["secrets"] = json!([teams_secret]);
    json!({
        "vault": app.secrets.vault.is_available(), "public_url": c.public_url, "language": c.language,
        "slack": s, "teams": t,
    })
}

pub(super) async fn put(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(platform): Path<String>,
    req: Request<Body>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    done(save(&app, &login, &platform, req).await)
}

/// The settings a person may change here, for each platform: the others of the body are ignored.
fn fields(platform: &str) -> Result<&'static [&'static str], RestError> {
    match platform {
        "slack" => Ok(&["agent", "channels"]),
        "teams" => Ok(&["agent", "channels", "app_id", "tenant_id"]),
        _ => Err(RestError::not_found("no such platform")),
    }
}

async fn save(
    app: &AppState,
    login: &str,
    platform: &str,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let fields = fields(platform)?;
    let body = body_object(req).await?;
    let before = now(app)?;
    let mut doc = plain(&before);
    for k in ["public_url", "language"] {
        if let Some(v) = body.get(k) {
            doc[k] = v.clone();
        }
    }
    for k in fields {
        if let Some(v) = body.get(*k) {
            doc[platform][*k] = v.clone();
        }
    }
    doc[platform]["enabled"] = json!(true);
    let wanted: ChatSettings =
        serde_json::from_value(doc.clone()).map_err(|e| RestError::bad_request(&e.to_string()))?;
    let checked = async {
        known_agents(app, platform, &wanted)?;
        check(app, platform, &wanted, &body).await
    };
    let (found, secrets) = match checked.await {
        Ok(x) => x,
        Err(Rejected { field, reason }) => {
            return Ok(json!({"ok": false, "field": field, "reason": reason}))
        }
    };
    let wrote = write(app, &plain(&before), &doc).await?;
    for (name, value) in &secrets {
        app.secrets.vault.set(name, value).map_err(vault_failure)?;
    }
    if !secrets.is_empty() {
        app.secrets.invalidate();
        app.chat.renew(platform);
    }
    app.governance.audit(
        login,
        "chat.setup",
        platform,
        "ok",
        json!({"secrets": secrets.iter().map(|(n, _)| n).collect::<Vec<_>>()}),
    );
    let (workspace, missing) = found.map_or((None, vec![]), |w| (Some(w.name), w.missing));
    Ok(json!({
        "ok": true, "workspace": workspace, "missing": missing,
        "restart_required": wrote || !secrets.is_empty(),
    }))
}

fn known_agents(app: &AppState, platform: &str, c: &ChatSettings) -> Result<(), Rejected> {
    let (agent, channels) = match platform {
        "slack" => (&c.slack.agent, &c.slack.channels),
        _ => (&c.teams.agent, &c.teams.channels),
    };
    let known = |a: &str| {
        neo_store::profile::canonical_profile_name(a)
            .is_ok_and(|n| app.sessions.profiles.exists(&n))
    };
    if !known(agent) {
        return Err(rejected("agent", "unknown_agent"));
    }
    if !channels.iter().all(|c| known(&c.agent)) {
        return Err(rejected("channels", "unknown_agent"));
    }
    Ok(())
}

type Secrets = Vec<(String, String)>;

/// Asks the platform; gives the secrets to keep.
async fn check(
    app: &AppState,
    platform: &str,
    c: &ChatSettings,
    body: &Map<String, Value>,
) -> Result<(Option<setup::Workspace>, Secrets), Rejected> {
    let mut keep = Vec::new();
    // What was typed, or what the server already has.
    let mut take = |field: &'static str, name: &str| {
        let typed = body.get(field).and_then(Value::as_str).unwrap_or("").trim();
        let had = resolve_secret_source(home(app), name).filter(|(v, _)| !v.trim().is_empty());
        match had {
            Some((v, _)) if typed.is_empty() || typed == v => Ok(v),
            None if typed.is_empty() => Err(rejected(field, "needed")),
            // The environment comes first: what the vault would hold would never be read.
            Some((_, SecretSource::Env)) => Err(rejected(field, "in_env")),
            _ if app.secrets.vault.ready().is_err() => Err(rejected(field, "vault")),
            _ => {
                keep.push((name.to_owned(), typed.to_owned()));
                Ok(typed.to_owned())
            }
        }
    };
    if platform == "slack" {
        let mut cfg = c.slack.clone();
        cfg.api_url = app.config.chat.slack.api_url.clone();
        let app_token = take("app_token", &cfg.app_token_env)?;
        let bot_token = take("bot_token", &cfg.bot_token_env)?;
        let found = setup::check_slack(&cfg, home(app), &app_token, &bot_token).await?;
        return Ok((Some(found), keep));
    }
    let mut cfg = c.teams.clone();
    cfg.keys_url = app.config.chat.teams.keys_url.clone();
    cfg.login_url = app.config.chat.teams.login_url.clone();
    for (field, id) in [("app_id", &cfg.app_id), ("tenant_id", &cfg.tenant_id)] {
        if !is_guid(id) {
            return Err(rejected(field, "guid"));
        }
    }
    // Without a secret, typed or kept, the pod's identity is what is checked.
    let kept = resolve_secret_source(home(app), &cfg.secret_env)
        .is_some_and(|(v, _)| !v.trim().is_empty());
    let identity = crate::chat::teams::identity_file().is_some();
    let typed = body.get("secret").and_then(Value::as_str).unwrap_or("");
    let secret = if !kept && typed.trim().is_empty() && identity {
        String::new()
    } else {
        take("secret", &cfg.secret_env)?
    };
    setup::check_teams(&cfg, home(app), &secret).await?;
    Ok((None, keep))
}

/// Writes what differs, at once or not at all: a default stays a default.
async fn write(app: &AppState, before: &Value, after: &Value) -> Result<bool, RestError> {
    let (home, before, after) = (home(app).to_path_buf(), before.clone(), after.clone());
    let edit = move || {
        transact(&home, |doc| {
            let chat = child(doc, "chat")?;
            differences(&before, &after, chat)
        })
    };
    let out = tokio::task::spawn_blocking(edit)
        .await
        .map_err(|_| RestError::internal())?;
    out.map(|o| o.wrote).map_err(failure)
}

fn failure(e: EditError) -> RestError {
    match e {
        EditError::Conflict => {
            RestError::bad_request("config.yaml changed meanwhile: reload and retry")
        }
        EditError::Invalid(m) | EditError::Unknown(m) | EditError::Refused(m) => {
            RestError::bad_request(&m)
        }
        _ => RestError::internal(),
    }
}

/// The table `key` of a table, made when it is not there.
fn child<'a>(of: &'a mut Value, key: &str) -> Result<&'a mut Value, String> {
    if of.is_null() {
        *of = json!({});
    }
    let table = of.as_object_mut().ok_or("config.yaml: not a table")?;
    let v = table.entry(key).or_insert_with(|| json!({}));
    if v.is_null() {
        *v = json!({});
    }
    Ok(v)
}

fn differences(before: &Value, after: &Value, into: &mut Value) -> Result<(), String> {
    for (k, v) in after.as_object().into_iter().flatten() {
        if before[k] == *v {
            continue;
        }
        if v.is_object() {
            differences(&before[k], v, child(into, k)?)?;
        } else {
            *child(into, k)? = v.clone();
        }
    }
    Ok(())
}

pub(super) async fn close(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(platform): Path<String>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(i) => i.login,
        Err(e) => return e.into_response(),
    };
    let closed = async {
        fields(&platform)?;
        let (home, key) = (home(&app).to_path_buf(), format!("chat.{platform}.enabled"));
        let off = move || set_as_owner(&home, &key, &EditOp::Set(json!(false)));
        let out = tokio::task::spawn_blocking(off)
            .await
            .map_err(|_| RestError::internal())?
            .map_err(failure)?;
        app.governance
            .audit(&login, "chat.close", &platform, "ok", json!({}));
        Ok(json!({"ok": true, "restart_required": out.wrote}))
    };
    done(closed.await)
}

#[derive(Deserialize)]
pub(super) struct Package {
    app_id: String,
    public_url: String,
}

pub(super) async fn package(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<Package>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let url = q.public_url.trim();
    if !is_guid(&q.app_id) {
        return RestError::bad_request("app_id must be an id").into_response();
    }
    if !url.starts_with("https://") || url.len() > 2048 || url::Url::parse(url).is_err() {
        return RestError::bad_request("public_url must be an https address").into_response();
    }
    match setup::teams_app(&q.app_id, url, crate::app::now_secs()) {
        Ok(zip) => (
            [
                (header::CONTENT_TYPE, "application/zip"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"neo-teams.zip\"",
                ),
                (header::CACHE_CONTROL, "no-store"),
            ],
            zip,
        )
            .into_response(),
        Err(_) => RestError::internal().into_response(),
    }
}
