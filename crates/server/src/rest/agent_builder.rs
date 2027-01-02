//! L'éditeur d'agent de la WebUI (canevas + vue source) : ce que l'éditeur lit et écrit en plus des
//! routes de profil existantes (`/soul`, `profiles.configure`).
//!
//! * `GET    /api/profiles/{name}/builder` : tout l'agent en une fois (persona, modèle, droits en
//!   YAML, sous-agents en Markdown, listes de choix) ;
//! * `PUT    /api/profiles/{name}/policy {yaml, dry_run?}` : la surcharge de droits (`config.yaml`),
//!   validée contre la config globale AVANT écriture ; `dry_run` ne fait que valider ;
//! * `POST   /api/profiles/{name}/builder/validate {subagent?: {name,text}}` : valide sans écrire ;
//! * `PUT    /api/profiles/{name}/subagents/{agent} {text}` et `DELETE` : un sous-agent propre au profil
//!   (`<profil>/agents/<nom>.md`, ou `<données>/agents` pour `default`).
//!
//! Toutes sont réservées aux administrateurs (préfixe `/api/profiles`, voir `roles.rs`) ; chaque
//! écriture est portée au journal d'audit. L'agent n'a aucun outil qui les atteigne.

use axum::body::{to_bytes, Body};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::profile_policy::ProfilePolicyDoc;
use serde_json::{json, Value};

use super::RestError;
use crate::app::AppState;
use crate::routes_auth::authenticate;
use crate::subagents::agents;

const MAX_BODY: usize = 64 * 1024;

fn done(r: Result<Value, RestError>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

fn canonical(app: &AppState, name: &str) -> Result<String, RestError> {
    match neo_store::profile::canonical_profile_name(name) {
        Ok(n) if app.sessions.profiles.exists(&n) => Ok(n),
        _ => Err(RestError::not_found("Profile does not exist.")),
    }
}

/// Le dossier qui porte `agents/` : la racine des données pour `default`, sinon le dossier du profil.
fn agents_dir(app: &AppState, profile: &str) -> std::path::PathBuf {
    if profile == neo_store::profile::DEFAULT_PROFILE {
        app.config.data_dir.clone()
    } else {
        app.sessions.profiles.dir(profile)
    }
}

async fn json_body(req: Request<Body>) -> Result<serde_json::Map<String, Value>, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY).await.map_err(|_| {
        RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large".into(),
        )
    })?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(RestError::bad_request("body must be a JSON object")),
    }
}

fn policy_yaml(doc: Option<&ProfilePolicyDoc>) -> String {
    match doc {
        Some(d) if !d.is_empty() => {
            serde_saphyr::to_string(&Value::Object(d.to_config_entries())).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// `GET /api/profiles/{name}/builder`
pub(super) async fn get(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    let name = name.map(|Path(s)| s).unwrap_or_default();
    done(get_inner(&app, &login, &name).await)
}

async fn get_inner(app: &AppState, login: &str, name: &str) -> Result<Value, RestError> {
    let name = canonical(app, name)?;
    let registry = app.sessions.profiles.clone();
    let dir = agents_dir(app, &name);
    let dir_of_tests = dir.join(TESTS_FILE);
    let n = name.clone();
    let (info, soul, policy, subs) = tokio::task::spawn_blocking(move || {
        let info = registry.get(&n);
        let soul = registry.soul(&n).unwrap_or_default();
        let policy = registry.policy_doc(&n);
        let loaded = agents::load(&dir);
        let mut subs: Vec<Value> = loaded
            .agents
            .iter()
            .map(|a| {
                json!({
                    "name": a.name,
                    "description": a.description,
                    "tools": a.toolsets,
                    "model": a.model,
                    "text": agents::read_text(&dir, &a.name).unwrap_or_default(),
                })
            })
            .collect();
        subs.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        (info, soul, policy, (subs, loaded.problems))
    })
    .await
    .map_err(|_| RestError::internal())?;
    let info = info.map_err(|_| RestError::not_found("Profile does not exist."))?;
    let (subs, problems) = subs;
    let (policy_text, policy_json, policy_error) = match policy {
        Ok(doc) => (
            policy_yaml(doc.as_ref()),
            doc.map_or(json!({}), |d| Value::Object(d.to_config_entries())),
            Value::Null,
        ),
        Err(e) => (String::new(), json!({}), json!(e.to_string())),
    };
    let toolsets: Vec<Value> = crate::rest::toolsets::groups()
        .into_iter()
        .map(|(n, label, tools)| json!({"name": n, "label": label, "tools": tools}))
        .collect();
    let skills: Vec<Value> = match app.sessions.extensions.as_ref() {
        Some(ext) => ext
            .skill_rows(Some(&name))
            .await
            .into_iter()
            .map(|r| json!({"name": r.name, "description": r.description, "enabled": r.enabled}))
            .collect(),
        None => Vec::new(),
    };
    let own_mcp = app.sessions.profiles.mcp_servers(&name);
    // The MCP tools still on globally (cached by a test, not switched off), and the administrator's
    // list for this agent: the most it may pick from (`tools.mcp_tools` only narrows it further).
    let (catalog, ceiling) = {
        let home = app
            .db_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let cfg = neo_store::config::Config::load(home).ok();
        let mut catalog = Vec::new();
        if let (Some(cfg), Some(svc)) = (&cfg, app.mcp_service()) {
            for (server, e) in &cfg.mcp_servers {
                let (inc, exc) = (&e.tools.include, &e.tools.exclude);
                let tools: Vec<String> = svc
                    .cached_tools(server)
                    .await
                    .into_iter()
                    .map(|t| t.name)
                    .filter(|t| (inc.is_empty() || inc.contains(t)) && !exc.contains(t))
                    .collect();
                catalog.push(json!({"server": server, "tools": tools}));
            }
        }
        let ceiling = cfg.and_then(|c| c.mcp.agent_tools.get(&name).cloned());
        (catalog, ceiling)
    };
    let mcp = json!({
        "catalog": catalog,
        "ceiling": ceiling,
        "global": fresh_mcp(app).keys().collect::<Vec<_>>(),
        "own": match &own_mcp { Ok(Some(m)) => json!(m.keys().collect::<Vec<_>>()), _ => Value::Null },
        "error": own_mcp.err(),
    });
    let memory = memory_view(app, login, &name).await;
    let http_tools = {
        let reg = app.sessions.profiles.clone();
        let n = name.clone();
        tokio::task::spawn_blocking(move || reg.http_tools(&n))
            .await
            .unwrap_or_default()
    };
    let global = agents::load(&app.config.data_dir);
    let models: Vec<String> = app.models.config().effective_models().into_keys().collect();
    Ok(json!({
        "name": name,
        "is_default": info.is_default,
        "display_name": info.meta.display_name,
        "description": info.meta.description,
        "model": info.default_model,
        "soul": soul,
        "tests": std::fs::read_to_string(dir_of_tests).unwrap_or_default(),
        "policy_yaml": policy_text,
        "policy": policy_json,
        "policy_error": policy_error,
        "toolsets": toolsets,
        "skills": skills,
        "mcp": mcp,
        "memory": memory,
        "http_tools": http_tools,
        "subagents": subs,
        "subagent_problems": problems,
        "global_subagents": global.agents.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
        "global_roots": app.config.tools.roots.iter().map(|r| json!({"name": r.name, "mode": r.mode})).collect::<Vec<_>>(),
        "global_policy": {
            "approvals_mode": app.config.approvals.mode,
            "network": app.config.tools.network.mode,
            "packages": app.config.tools.packages,
        },
        "choices": {
            "models": models,
            "toolsets": ["file", "terminal", "web", "search"],
            "max_rounds": neo_core::MAX_TOOL_ROUNDS,
        },
    }))
}

/// What a person reads when the file they edited is no longer the one on the server.
const CHANGED: &str =
    "This agent was changed in the meantime: look at what is there before saving.";

/// Refuses a write when the caller says what it started from (`base`) and the agent holds something else
/// (#163): the last to save no longer wins in silence. Without `base`, nothing is checked.
pub(super) fn unchanged(
    body: &serde_json::Map<String, Value>,
    current: Value,
) -> Result<(), RestError> {
    match body.get("base") {
        Some(base) if *base != current => {
            Err(RestError::Detail(StatusCode::CONFLICT, CHANGED.into()))
        }
        _ => Ok(()),
    }
}

/// `PUT /api/profiles/{name}/policy {yaml, dry_run?, base?}`
pub(super) async fn put_policy(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let name = name.map(|Path(s)| s).unwrap_or_default();
    done(put_policy_inner(&app, &who.login, &name, req).await)
}

async fn put_policy_inner(
    app: &AppState,
    actor: &str,
    name: &str,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let name = canonical(app, name)?;
    let body = json_body(req).await?;
    let dry = body
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let doc = match (body.get("yaml").and_then(Value::as_str), body.get("policy")) {
        (Some(yaml), _) => ProfilePolicyDoc::from_yaml(yaml),
        (None, Some(v)) => ProfilePolicyDoc::from_json(v),
        _ => {
            return Err(RestError::bad_request(
                "yaml (string) or policy (object) is required",
            ))
        }
    }
    .map_err(|e| RestError::bad_request(&e.to_string()))?;
    let cfg = app.config.clone();
    let reg = app.sessions.profiles.clone();
    let n = name.clone();
    let before = policy_yaml(reg.policy_doc(&n).ok().flatten().as_ref());
    unchanged(&body, json!(before))?;
    let normalized = policy_yaml(Some(&doc));
    let confirmed = body
        .get("confirm_widen")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // Élargissement : ce que le profil pourra faire de PLUS qu'avant (effectif, global compris).
    let widens = {
        let cfg = app.config.clone();
        let old = reg.policy_doc(&n).ok().flatten().unwrap_or_default();
        let new = doc.clone();
        tokio::task::spawn_blocking(move || {
            let a = neo_store::profile_policy::resolve(&cfg, &old).ok()?;
            let b = neo_store::profile_policy::resolve(&cfg, &new).ok()?;
            Some(widenings(&a, &b))
        })
        .await
        .map_err(|_| RestError::internal())?
        .unwrap_or_default()
    };
    if !dry && !widens.is_empty() && !confirmed {
        return Err(RestError::bad_request(&format!(
            "this change widens the agent's rights ({}); confirm it (confirm_widen: true)",
            widens.join("; ")
        )));
    }
    let write = !dry;
    tokio::task::spawn_blocking(move || {
        if write {
            reg.set_policy(&n, Some(&doc), &cfg)
                .map_err(|e| e.to_string())
        } else {
            // Même contrôle que l'écriture, sans écrire.
            neo_store::profile_policy::resolve(&cfg, &doc)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
    })
    .await
    .map_err(|_| RestError::internal())?
    .map_err(|e| RestError::bad_request(&e))?;
    if !dry {
        app.governance.audit(
            actor,
            "agent.policy.update",
            &name,
            "ok",
            json!({"changed": before != normalized}),
        );
        if !widens.is_empty() {
            app.governance.audit(
                actor,
                "agent.rights.widen",
                &name,
                "ok",
                json!({"widens": widens}),
            );
        }
    }
    Ok(json!({"ok": true, "dry_run": dry, "before": before, "after": normalized, "widens": widens}))
}

/// `POST /api/profiles/{name}/builder/validate {subagent: {name, text}}`
pub(super) async fn validate(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    let name = name.map(|Path(s)| s).unwrap_or_default();
    let r = async {
        canonical(&app, &name)?;
        let body = json_body(req).await?;
        let mut out = json!({"ok": true});
        if let Some(Value::Object(s)) = body.get("subagent") {
            let n = s.get("name").and_then(Value::as_str).unwrap_or_default();
            let t = s.get("text").and_then(Value::as_str).unwrap_or_default();
            match agents::validate(n, t) {
                Ok(_) => out["subagent"] = json!({"ok": true}),
                Err(e) => {
                    out["ok"] = json!(false);
                    out["subagent"] = json!({"ok": false, "error": e});
                }
            }
        }
        Ok::<Value, RestError>(out)
    }
    .await;
    done(r)
}

/// The file of the test cases of an agent, as `neo eval` reads them.
const TESTS_FILE: &str = "tests.yaml";

/// Why `text` is not a file of test cases.
fn check_tests(text: &str) -> Result<(), String> {
    if crate::backup::looks_secret(text) {
        return Err("this holds what looks like a secret".into());
    }
    let value: Value = serde_saphyr::from_str(text).map_err(|e| format!("not valid YAML: {e}"))?;
    match value.get("cases").and_then(Value::as_array) {
        Some(cases) if !cases.is_empty() => Ok(()),
        _ => Err("`cases` must be a list with at least one case".into()),
    }
}

/// `PUT /api/profiles/{name}/tests {text}`: keeps the test cases with the agent; an empty text removes them.
pub(super) async fn put_tests(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let name = name.map(|Path(s)| s).unwrap_or_default();
    let r = async {
        let name = canonical(&app, &name)?;
        let body = json_body(req).await?;
        let text = body
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| RestError::bad_request("text must be a string"))?
            .to_owned();
        let path = agents_dir(&app, &name).join(TESTS_FILE);
        unchanged(
            &body,
            json!(std::fs::read_to_string(&path).unwrap_or_default()),
        )?;
        if text.trim().is_empty() {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(RestError::internal())
                }
                _ => {}
            }
        } else {
            check_tests(&text).map_err(|e| RestError::bad_request(&e))?;
            // Beside it first, then renamed: a reader never sees half a file.
            let tmp = path.with_extension("yaml.tmp");
            std::fs::write(&tmp, &text)
                .and_then(|()| std::fs::rename(&tmp, &path))
                .map_err(|_| RestError::internal())?;
        }
        app.governance
            .audit(&who.login, "agent.tests.save", &name, "ok", json!({}));
        Ok::<Value, RestError>(json!({"ok": true}))
    }
    .await;
    done(r)
}

/// `PUT /api/profiles/{name}/subagents/{agent} {text}`
pub(super) async fn put_subagent(
    State(app): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(String, String)>, PathRejection>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let (name, agent) = path.map(|Path(p)| p).unwrap_or_default();
    let r = async {
        let name = canonical(&app, &name)?;
        let body = json_body(req).await?;
        let text = body
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| RestError::bad_request("text must be a string"))?
            .to_owned();
        if let Some(why) = crate::backup::secret_in(&text) {
            return Err(RestError::bad_request(&why));
        }
        let dir = agents_dir(&app, &name);
        unchanged(
            &body,
            json!(agents::read_text(&dir, &agent).unwrap_or_default()),
        )?;
        let a = agent.clone();
        tokio::task::spawn_blocking(move || agents::save(&dir, &a, &text))
            .await
            .map_err(|_| RestError::internal())?
            .map_err(|e| RestError::bad_request(&e))?;
        app.governance.audit(
            &who.login,
            "agent.subagent.save",
            &format!("{name}/{agent}"),
            "ok",
            json!({}),
        );
        Ok::<Value, RestError>(json!({"ok": true, "name": agent}))
    }
    .await;
    done(r)
}

/// `DELETE /api/profiles/{name}/subagents/{agent}`
pub(super) async fn delete_subagent(
    State(app): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let (name, agent) = path.map(|Path(p)| p).unwrap_or_default();
    let r = async {
        let name = canonical(&app, &name)?;
        let dir = agents_dir(&app, &name);
        let a = agent.clone();
        let existed = tokio::task::spawn_blocking(move || agents::remove(&dir, &a))
            .await
            .map_err(|_| RestError::internal())?
            .map_err(|e| RestError::bad_request(&e))?;
        if !existed {
            return Err(RestError::not_found("Sub-agent does not exist."));
        }
        app.governance.audit(
            &who.login,
            "agent.subagent.delete",
            &format!("{name}/{agent}"),
            "ok",
            json!({}),
        );
        Ok::<Value, RestError>(json!({"ok": true}))
    }
    .await;
    done(r)
}

/// `PUT /api/profiles/{name}/builder {description?, model?}` : la description et le modèle par
/// défaut (`model: ""` : retour au modèle global).
pub(super) async fn put_meta(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let name = name.map(|Path(s)| s).unwrap_or_default();
    let r = async {
        let name = canonical(&app, &name)?;
        let body = json_body(req).await?;
        let description = body
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let model = body
            .get("model")
            .and_then(Value::as_str)
            .map(|m| m.trim().to_owned());
        let known: Vec<String> = app.models.config().effective_models().into_keys().collect();
        let reg = app.sessions.profiles.clone();
        let info = reg
            .get(&name)
            .map_err(|_| RestError::not_found("Profile does not exist."))?;
        unchanged(
            &body,
            json!({"description": info.meta.description, "model": info.default_model}),
        )?;
        let n = name.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(d) = description {
                reg.set_description(&n, &d).map_err(|e| e.to_string())?;
            }
            if let Some(m) = model {
                let m = (!m.is_empty()).then_some(m);
                reg.set_default_model(&n, m.as_deref(), &known)
                    .map_err(|e| e.to_string())?;
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|_| RestError::internal())?
        .map_err(|e| RestError::bad_request(&e))?;
        app.governance
            .audit(&who.login, "agent.meta.update", &name, "ok", json!({}));
        Ok::<Value, RestError>(json!({"ok": true}))
    }
    .await;
    done(r)
}

/// Where the agent's memory lives and how full it is (sizes only, never the text).
async fn memory_view(app: &AppState, login: &str, profile: &str) -> Value {
    let m = &app.config.memory;
    let store = app
        .sessions
        .extensions
        .as_ref()
        .and_then(|e| e.memory_of(profile, Some(login)));
    let sizes = tokio::task::spawn_blocking(move || {
        use neo_extensions::memory::MemoryTarget;
        store.map(|s| {
            let n = |t| s.read_text(t).map(|x| x.chars().count()).unwrap_or(0);
            (n(MemoryTarget::Memory), n(MemoryTarget::User))
        })
    })
    .await
    .ok()
    .flatten();
    json!({
        "per_profile": m.per_profile || profile == neo_store::profile::DEFAULT_PROFILE,
        "memory_enabled": m.memory_enabled,
        "user_enabled": m.user_profile_enabled,
        "memory_chars": sizes.map(|s| s.0),
        "user_chars": sizes.map(|s| s.1),
        "memory_limit": m.memory_char_limit,
        "user_limit": m.user_char_limit,
        "review_interval": m.review_interval,
    })
}

/// `PUT /api/profiles/{name}/skills {disabled: [names]}` : the skills this agent does NOT use.
pub(super) async fn put_skills(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let name = name.map(|Path(s)| s).unwrap_or_default();
    let r = async {
        let name = canonical(&app, &name)?;
        let body = json_body(req).await?;
        let disabled: Vec<String> = body
            .get("disabled")
            .and_then(Value::as_array)
            .ok_or_else(|| RestError::bad_request("disabled must be a list of names"))?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_lowercase))
            .collect();
        let ext = app
            .sessions
            .extensions
            .as_ref()
            .ok_or_else(|| RestError::bad_request("skills are not available"))?;
        let rows = ext.skill_rows(Some(&name)).await;
        let mut off: Vec<&str> = rows
            .iter()
            .filter(|r| !r.enabled)
            .map(|r| r.name.as_str())
            .collect();
        off.sort_unstable();
        unchanged(&body, json!(off))?;
        let mut changed = 0;
        for row in rows {
            let want = !disabled.contains(&row.name.to_lowercase());
            if want != row.enabled {
                ext.set_skill_enabled(&row.name, want, Some(&name))
                    .await
                    .map_err(|_| RestError::internal())?;
                changed += 1;
            }
        }
        app.governance.audit(
            &who.login,
            "agent.skills.update",
            &name,
            "ok",
            json!({"changed": changed}),
        );
        Ok::<Value, RestError>(json!({"ok": true, "changed": changed}))
    }
    .await;
    done(r)
}

/// `PUT /api/profiles/{name}/mcp {servers: [names] | null}` : the MCP servers of this agent, picked
/// among the global ones (`null`: it uses the global list). A server is never invented here: its
/// program, arguments and keys are an administrator's declaration in `config.yaml`.
pub(super) async fn put_mcp(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let name = name.map(|Path(s)| s).unwrap_or_default();
    let r = async {
        let name = canonical(&app, &name)?;
        let body = json_body(req).await?;
        let global = fresh_mcp(&app);
        let picked: Option<std::collections::BTreeMap<_, _>> = match body.get("servers") {
            Some(Value::Null) | None => None,
            Some(Value::Array(list)) => {
                let mut map = std::collections::BTreeMap::new();
                for v in list {
                    let n = v.as_str().unwrap_or_default();
                    let entry = global.get(n).ok_or_else(|| {
                        RestError::bad_request("an MCP server must be one of the global ones")
                    })?;
                    map.insert(n.to_owned(), entry.clone());
                }
                Some(map)
            }
            _ => return Err(RestError::bad_request("servers must be a list or null")),
        };
        let reg = app.sessions.profiles.clone();
        let own = reg.mcp_servers(&name).ok().flatten();
        unchanged(&body, json!(own.map(|m| m.into_keys().collect::<Vec<_>>())))?;
        let (n, p) = (name.clone(), picked.clone());
        tokio::task::spawn_blocking(move || reg.set_mcp_servers(&n, p.as_ref()))
            .await
            .map_err(|_| RestError::internal())?
            .map_err(|e| RestError::bad_request(&e.to_string()))?;
        app.governance.audit(
            &who.login,
            "agent.mcp.update",
            &name,
            "ok",
            json!({"servers": picked.as_ref().map(|m| m.len())}),
        );
        Ok::<Value, RestError>(json!({"ok": true}))
    }
    .await;
    done(r)
}

/// `PUT /api/profiles/{name}/http-tools {tools: {name: entry}, dry_run?}` : the HTTP tools of this
/// agent (the whole set; `{}` removes them). Validated before anything is written; the secrets in
/// headers are `${NAME}` references to the shared `.env`, never values.
pub(super) async fn put_http_tools(
    State(app): State<AppState>,
    headers: HeaderMap,
    name: Result<Path<String>, PathRejection>,
    req: Request<Body>,
) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(id) => id,
        Err(e) => return e.into_response(),
    };
    let name = name.map(|Path(s)| s).unwrap_or_default();
    let r = async {
        let name = canonical(&app, &name)?;
        let body = json_body(req).await?;
        let dry = body
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let tools: std::collections::BTreeMap<String, neo_store::http_tools::HttpToolEntry> =
            serde_json::from_value(body.get("tools").cloned().unwrap_or(json!({})))
                .map_err(|e| RestError::bad_request(&format!("tools: {e}")))?;
        neo_store::http_tools::validate_all(&tools).map_err(|e| RestError::bad_request(&e))?;
        unchanged(&body, json!(app.sessions.profiles.http_tools(&name)))?;
        if !dry {
            let reg = app.sessions.profiles.clone();
            let (n, t) = (name.clone(), tools.clone());
            tokio::task::spawn_blocking(move || reg.set_http_tools(&n, Some(&t)))
                .await
                .map_err(|_| RestError::internal())?
                .map_err(|e| RestError::bad_request(&e.to_string()))?;
            app.governance.audit(
                &who.login,
                "agent.http_tools.update",
                &name,
                "ok",
                json!({"tools": tools.keys().collect::<Vec<_>>()}),
            );
        }
        Ok::<Value, RestError>(json!({"ok": true, "dry_run": dry}))
    }
    .await;
    done(r)
}

/// Ce que `after` permet de plus que `before` (messages courts, sans chemin ni secret).
fn widenings(
    before: &neo_core::profile_policy::EffectivePolicy,
    after: &neo_core::profile_policy::EffectivePolicy,
) -> Vec<String> {
    use neo_core::roots::RootMode;
    let rank = |s: String, order: &[&str]| order.iter().position(|o| *o == s).unwrap_or(0);
    let mut out = Vec::new();
    let (a, b) = (&before.approvals, &after.approvals);
    if rank(format!("{:?}", b.mode), &["Manual", "Smart", "Off"])
        > rank(format!("{:?}", a.mode), &["Manual", "Smart", "Off"])
    {
        out.push(format!("approvals: {:?} -> {:?}", a.mode, b.mode));
    }
    if a.deny.iter().any(|d| !b.deny.contains(d)) {
        out.push("approvals.deny: entries removed".into());
    }
    if b.allow.iter().any(|d| !a.allow.contains(d)) {
        out.push("approvals.allow: entries added".into());
    }
    if rank(format!("{:?}", b.cron_mode), &["Deny", "Card", "Approve"])
        > rank(format!("{:?}", a.cron_mode), &["Deny", "Card", "Approve"])
    {
        out.push(format!(
            "approvals.cron_mode: {:?} -> {:?}",
            a.cron_mode, b.cron_mode
        ));
    }
    if rank(format!("{:?}", b.packages), &["Deny", "Approve"])
        > rank(format!("{:?}", a.packages), &["Deny", "Approve"])
    {
        out.push("tools.packages: installs allowed".into());
    }
    let (na, nb) = (&before.network, &after.network);
    if rank(format!("{:?}", nb.mode), &["Deny", "Allowlist", "Open"])
        > rank(format!("{:?}", na.mode), &["Deny", "Allowlist", "Open"])
    {
        out.push(format!("tools.network: {:?} -> {:?}", na.mode, nb.mode));
    } else if nb.allow.iter().any(|h| !na.allow.contains(h)) {
        out.push("tools.network: hosts added".into());
    }
    for r in &after.roots {
        match before.roots.iter().find(|o| o.name == r.name) {
            None => out.push(format!("tools.roots: `{}` added", r.name)),
            Some(o) if o.mode == RootMode::Ro && r.mode == RootMode::Rw => {
                out.push(format!("tools.roots: `{}` ro -> rw", r.name));
            }
            _ => {}
        }
    }
    if let Some(c) = &after.credentials {
        let old = before.credentials.as_ref();
        if c.iter()
            .any(|k| old.is_none_or(|o| !o.iter().any(|x| x.name == k.name)))
        {
            out.push("tools.credentials: commands added".into());
        }
    }
    out
}

/// The global `mcp_servers` as the file holds them NOW (the WebUI adds servers while the server runs).
fn fresh_mcp(
    app: &AppState,
) -> std::collections::BTreeMap<String, neo_store::config::McpServerEntry> {
    let home = app
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    neo_store::config::Config::load(home)
        .map(|c| c.mcp_servers)
        .unwrap_or_else(|_| app.config.mcp_servers.clone())
}

#[cfg(test)]
mod tests_file {
    use super::check_tests;

    #[test]
    fn a_file_of_test_cases_has_cases_and_no_secret() {
        assert!(check_tests("cases:\n  - name: a\n    message: hi\n").is_ok());
        assert!(check_tests("cases: []\n").is_err());
        assert!(check_tests("just text").is_err());
        let token = format!("cases:\n  - message: ghp_{}\n", "a1B2".repeat(9));
        assert!(check_tests(&token).unwrap_err().contains("secret"));
    }
}
