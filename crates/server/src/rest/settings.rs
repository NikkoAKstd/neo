//! `/api/config`, `/api/config/schema`, `/api/env` et `/api/model/{info,options,set,auxiliary}` :
//! les réglages d'un profil que l'app lit et écrit (`AppState+ProfileConfig.swift`,
//! `ProviderSettings.swift`, `HelperModelViews.swift`).
//!
//! `/api/config` est un document JSON PAR PROFIL, gardé tel quel (l'app le lit, le modifie et le
//! réécrit en entier) et fusionné clé par clé à l'écriture (`null` supprime une clé). Seule clé
//! calculée : `model`, la chaîne du modèle par défaut du profil, comme l'upstream « aplatit » ce
//! réglage.
//!
//! Écarts assumés : `/api/env` ne liste que les variables de secrets que `config.yaml` déclare (jamais
//! leur valeur) ; `PUT` / `DELETE` les écrivent dans le coffre chiffré, jamais un nom
//! non déclaré ; pas de `/api/env/reveal` ; le schéma de config est vide ; le modèle principal du profil
//! `default` se change dans `config.yaml`, pas ici ; `/api/model/info` donne une fenêtre de contexte
//! résolue (config, table, 128 000) ; les créneaux « auxiliaires » `compression` et `title_generation`
//! sont lus par le serveur, les autres enregistrés sans effet (voir `aux_model`). Lot Modèles :
//! `/api/model/options` ne liste que les modèles permis au profil (`models.allowed`),
//! `/api/model/auxiliary` ajoute le modèle effectif par créneau.

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::{StoreError, MAX_SETTINGS_BYTES};
use serde_json::{json, Map, Value};

use super::{session_profile, Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// Largest body accepted (the stored document is capped a little below).
const MAX_BODY: usize = MAX_SETTINGS_BYTES + 16 * 1024;
use crate::aux_model::{validate_slot, SlotInput, AUX_TASKS};

type Reply = Response;

pub(super) async fn authed(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    authenticate(app, headers)
        .await
        .map(|_| ())
        .map_err(IntoResponse::into_response)
}

pub(super) fn done(r: Result<Value, RestError>) -> Reply {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

fn store_failure(e: StoreError) -> RestError {
    match e {
        StoreError::TooLarge { .. } => RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "settings are too large".into(),
        ),
        StoreError::InvalidContent(m) => RestError::bad_request(&m),
        _ => RestError::internal(),
    }
}

/// The one profile a request names (`?profile=` or the body's); absent or `all`: `default`.
fn one_profile(app: &AppState, name: Option<&str>) -> Result<String, RestError> {
    Ok(session_profile(app, name)?.unwrap_or_else(|| DEFAULT_PROFILE.to_owned()))
}

pub(super) async fn body_object(req: Request<Body>) -> Result<Map<String, Value>, RestError> {
    let bytes = to_bytes(req.into_body(), MAX_BODY).await.map_err(|_| {
        RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large".into(),
        )
    })?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(RestError::bad_request("the body must be a JSON object")),
    }
}

/// Declared model id of the profile (its own default, else the server's).
pub(super) fn effective_model(app: &AppState, profile: &str) -> (String, String) {
    let own = app
        .sessions
        .profiles
        .get(profile)
        .ok()
        .and_then(|i| i.default_model);
    let allowed = app.sessions.allowed_for_profile(profile);
    let permitted = |m: &neo_store::config::ResolvedModel| {
        crate::aux_model::model_allowed(&app.models.config(), allowed.as_deref(), &m.name)
    };
    let r = own
        .as_deref()
        .and_then(|m| app.config.resolve_model(Some(m)).ok())
        .filter(permitted)
        .or_else(|| app.config.resolve_model(None).ok().filter(permitted))
        // `models.allowed`: nothing permitted above, the first model of the profile's list.
        .or_else(|| {
            allowed
                .as_deref()
                .and_then(|l| l.first())
                .and_then(|a| app.config.resolve_model(Some(a)).ok())
        });
    r.map_or_else(
        || (app.config.llm.model.clone(), "default".to_owned()),
        |m| (m.model_id, m.provider),
    )
}

// ---------------------------------------------------------------- /api/config

/// `GET /api/config[?profile=][&include_defaults=]`
pub(super) async fn get_config(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(get_config_inner(&app, uri.query()).await)
}

async fn get_config_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let profile = one_profile(app, p.get("profile"))?;
    let mut doc = app
        .store
        .profile_settings(&profile)
        .await
        .map_err(store_failure)?;
    // Derived, never stored.
    doc.insert("model".into(), json!(effective_model(app, &profile).0));
    // What hermex's memory screen reads (which sections exist, how long they may be): the server's
    // memory settings, one for all profiles.
    let m = &app.config.memory;
    doc.insert(
        "memory".into(),
        json!({
            "memory_enabled": m.memory_enabled,
            "user_profile_enabled": m.user_profile_enabled,
            "memory_char_limit": m.memory_char_limit,
            "user_char_limit": m.user_char_limit,
        }),
    );
    Ok(Value::Object(doc))
}

/// `PUT /api/config {config: {...}, profile?}` : fusionne dans le document du profil.
pub(super) async fn put_config(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(put_config_inner(&app, uri.query(), req).await)
}

async fn put_config_inner(
    app: &AppState,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let qp = Params::parse(query)?;
    let body = body_object(req).await?;
    let named = body
        .get("profile")
        .and_then(Value::as_str)
        .or_else(|| qp.get("profile"));
    let profile = one_profile(app, named)?;
    let Some(Value::Object(config)) = body.get("config") else {
        return Err(RestError::bad_request("config must be an object"));
    };
    let mut patch = config.clone();
    // The model comes from the profile registry, not from this document; the memory settings are the
    // server's (`config.yaml`, protected from the app).
    patch.remove("model");
    patch.remove("memory");
    app.store
        .merge_profile_settings(&profile, patch)
        .await
        .map_err(store_failure)?;
    Ok(json!({"ok": true}))
}

/// `GET /api/config/schema` : aucun champ connu (l'app n'en cache aucun réglage).
pub(super) async fn config_schema(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    Json(json!({"fields": {}, "category_order": []})).into_response()
}

// ------------------------------------------------------------------ /api/env

/// What a set secret looks like in a listing: never a part of the value.
const SET_MARK: &str = "••••";

/// `GET /api/env` : les variables de secrets que `config.yaml` déclare, jamais leur valeur.
/// `is_set` : l'environnement du serveur OU le coffre la fournit ; `source` : `company`, `env` ou `vault`.
pub(super) async fn get_env(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(get_env_inner(&app, uri.query()))
}

fn get_env_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    one_profile(app, Params::parse(query)?.get("profile"))?;
    let mut rows = Map::new();
    for (var, d) in app.secrets.declared() {
        let found = neo_store::secrets::resolve_secret_source(&app.secrets.home, &var)
            .filter(|(v, _)| !v.trim().is_empty());
        if d.fallback && found.is_none() {
            continue;
        }
        let category = if d.category == "provider" {
            "provider"
        } else {
            "tool"
        };
        let mut row = json!({
            "is_set": found.is_some(),
            "source": found.as_ref().map(|(_, s)| s.as_str()),
            "redacted_value": found.as_ref().map(|_| SET_MARK),
            "description": d.description,
            "url": null,
            "category": category,
            "is_password": true,
            "tools": [],
            "advanced": false,
            "restart_required": d.restart_required,
        });
        if let Some(p) = d.provider {
            row["provider"] = json!(p);
            row["provider_label"] = json!(p);
            row["provider_primary"] = json!(true);
        }
        rows.insert(var, row);
    }
    Ok(Value::Object(rows))
}

fn env_key(app: &AppState, body: &Map<String, Value>) -> Result<(String, bool), RestError> {
    one_profile(app, body.get("profile").and_then(Value::as_str))?;
    let key = body
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| RestError::bad_request("`key` must be a string"))?;
    if !neo_store::secrets::valid_secret_name(key) {
        return Err(RestError::bad_request("`key` is not a valid variable name"));
    }
    if neo_store::secrets::reserved_secret_name(key) {
        return Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "this variable name is reserved and cannot be stored".into(),
        ));
    }
    // The relay of hermex's push notifications: the app writes it itself while pairing.
    if key == crate::push::RELAY_URL_ENV {
        return Ok((key.to_owned(), false));
    }
    let declared = app.secrets.declared();
    match declared.get(key) {
        Some(d) => Ok((key.to_owned(), d.restart_required)),
        None => Err(RestError::Detail(
            StatusCode::FORBIDDEN,
            "this variable is not declared by config.yaml (only the api_key_env / secret_env \
             variables it names can be stored)"
                .into(),
        )),
    }
}

pub(super) fn vault_failure(e: neo_store::secrets::VaultError) -> RestError {
    use neo_store::secrets::VaultError::*;
    match e {
        Unavailable(m) => RestError::Detail(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("the secret vault is unavailable: {m}"),
        ),
        InvalidName(_) | InvalidValue(_) | Full => RestError::bad_request(&e.to_string()),
        Io => RestError::internal(),
    }
}

/// `POST /api/server/restart {now?, wait_s?}` : redémarrage planifié. neo laisse les réponses en cours
/// finir (au plus `wait_s`, par défaut `server.restart_wait_s` ; une réponse qui attend une personne ne
/// le retient pas), garde les nouveaux messages, puis sort avec le code 75 : un superviseur qui relance
/// sur échec (l'unité systemd, `Restart=on-failure`) le remet en route avec `config.yaml` relue. Sans
/// superviseur, le serveur reste arrêté. `now` : tout de suite.
pub(super) async fn restart(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let now = body["now"] == true;
    let wait = body["wait_s"]
        .as_u64()
        .unwrap_or_else(|| u64::from(app.models.config().server.restart_wait_s))
        .min(3600);
    let wait = std::time::Duration::from_secs(if now { 0 } else { wait });
    let Some(m) = app.sessions.maintenance.get().cloned() else {
        return RestError::internal().into_response();
    };
    // One waiter: a second request only moves the end of the wait.
    let first = !m.draining();
    m.start(wait);
    if first {
        let (app, m) = (app.clone(), m.clone());
        tokio::spawn(async move {
            // Le temps de rendre la réponse au client.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            if m.wait(&app.sessions.registry).await {
                crate::app::request_restart(&app.shutdown);
            }
        });
    }
    Json(json!({"ok": true, "restarting": true})).into_response()
}

/// `DELETE /api/server/restart` : le redémarrage attendu est annulé, les messages gardés sont traités.
pub(super) async fn cancel_restart(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    if let Some(m) = app.sessions.maintenance.get() {
        let held = m.cancel();
        app.sessions.replay_held(held);
    }
    Json(json!({"ok": true})).into_response()
}

/// `PUT /api/server/message {text, hours}` : le message de l'administrateur à tout le monde ; un texte
/// vide l'efface.
pub(super) async fn put_message(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let text = body["text"].as_str().unwrap_or("").trim().to_owned();
    if text.chars().count() > 500 {
        return RestError::bad_request("the message holds 500 characters at most").into_response();
    }
    let hours = body["hours"].as_i64().unwrap_or(24).clamp(1, 168);
    let notice = (!text.is_empty()).then(|| crate::maintenance::Notice {
        text: text.clone(),
        until_ms: chrono::Utc::now().timestamp_millis() + hours * 3_600_000,
        by: login.clone(),
    });
    let Some(m) = app.sessions.maintenance.get() else {
        return RestError::internal().into_response();
    };
    if m.set_notice(notice).is_err() {
        return RestError::internal().into_response();
    }
    app.governance.audit(
        &login,
        "maintenance.message",
        "",
        "ok",
        json!({"text": text, "hours": hours}),
    );
    Json(json!({"ok": true})).into_response()
}

/// `GET /api/maintenance` : ce que chacun voit (redémarrage attendu, message) ; les nombres sont pour
/// les administrateurs.
pub(super) async fn maintenance(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    let m = app.sessions.maintenance.get();
    let draining = m
        .and_then(|m| m.drain())
        .map(|d| json!({"since_ms": d.since_ms, "deadline_ms": d.deadline_ms}));
    let notice = m
        .and_then(|m| m.notice())
        .map(|n| json!({"text": n.text, "until_ms": n.until_ms}));
    let mut out = json!({"draining": draining, "message": notice});
    // The caller's own budgets, for the warning before a limit and "My usage".
    let budgets: Vec<_> = crate::governance::person_budget(&app.store, &app.config, &login)
        .await
        .into_iter()
        .map(|b| {
            json!({
                "period": b.period.name(),
                "percent": b.percent(),
                "used_tokens": b.used_tokens,
                "used_usd": b.used_usd,
                "max_tokens": b.max_tokens.max,
                "max_usd": b.max_usd.max,
                "group": b.max_usd.group.or(b.max_tokens.group),
            })
        })
        .collect();
    if !budgets.is_empty() {
        out["budgets"] = json!(budgets);
    }
    // The caller's own conversations the retention rule is about to delete, for "My usage".
    let owner = app.governance.isolation().then_some(login.as_str());
    if let Some(due) = app
        .governance
        .retention_due(7, owner)
        .await
        .filter(|n| *n > 0)
    {
        out["retention_due_week"] = json!(due);
    }
    if app.config.retention.hold_told && app.governance.held(&login) {
        out["retention_held"] = json!(true);
    }
    let admin = !app.governance.enterprise()
        || app.governance.role(&login).await == neo_store::config::Role::Admin;
    if admin {
        let turns = app.sessions.registry.running_turns();
        let mut people = std::collections::BTreeSet::new();
        for (s, _) in &turns {
            let id = neo_store::SessionId(s.stored_id.clone());
            if let Ok(Some(owner)) = app.store.session_owner(&id).await {
                people.insert(owner.to_ascii_lowercase());
            }
        }
        let now = crate::app::now_secs() as f64;
        out["answers"] = json!(turns.len());
        out["holding"] = json!(crate::maintenance::busy(&app.sessions.registry));
        out["people"] = json!(people.len());
        out["oldest_s"] = json!(turns
            .iter()
            .map(|(_, t)| (now - t.started_at).max(0.0) as u64)
            .max());
    }
    Json(out).into_response()
}

/// The MCP pool reads the secrets of its servers when it loads them: reload it when one changes, so a secret replaced
/// or removed stops being used at once.
async fn reload_mcp_client(app: &AppState, key: &str) {
    let used = neo_store::config::Config::load(&app.secrets.home).is_ok_and(|c| {
        let named = format!("${{{key}}}");
        c.mcp_servers.values().any(|e| {
            let given = e.env.values().chain(e.headers.values()).chain(&e.args);
            given.into_iter().any(|v| v.contains(&named))
                || e.oauth
                    .as_ref()
                    .is_some_and(|o| o.client_secret_env.as_deref() == Some(key))
        })
    });
    if let (true, Some(mcp)) = (used, app.mcp_service()) {
        if let Err(e) = mcp.reload().await {
            eprintln!("neo-server: MCP reload after a change of secret failed: {e}");
        }
    }
}

/// `PUT /api/env {key, value, profile?}` : enregistre dans le coffre chiffré. Seul un nom que la
/// config déclare est accepté ; jamais une valeur dans la réponse.
pub(super) async fn put_env(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(put_env_inner(&app, req).await)
}

async fn put_env_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let (key, restart_required) = env_key(app, &body)?;
    let value = body
        .get("value")
        .and_then(Value::as_str)
        .ok_or_else(|| RestError::bad_request("`value` must be a string"))?
        .trim();
    // What a listing shows is never a value: refuse it if it comes back (a stale preview).
    if value.starts_with(SET_MARK) || value.starts_with("[REDACTED") {
        return Err(RestError::bad_request(
            "this looks like a masked preview, not a secret value",
        ));
    }
    if key == crate::push::RELAY_URL_ENV && !crate::push::relay::allowed_relay_url(value) {
        return Err(RestError::bad_request(
            "the relay address must be an https URL without credentials, query or fragment",
        ));
    }
    app.secrets.vault.set(&key, value).map_err(vault_failure)?;
    app.secrets.invalidate();
    reload_mcp_client(app, &key).await;
    if let Some(p) = app.sessions.push.get() {
        p.relay_changed();
    }
    let by_env = neo_store::secrets::resolve_secret_source(&app.secrets.home, &key)
        .is_some_and(|(v, s)| s != neo_store::secrets::SecretSource::Vault && !v.trim().is_empty());
    Ok(json!({
        "ok": true,
        "key": key,
        "source": "vault",
        // The environment (or `.env`) is searched first: it keeps winning while it provides the name.
        "shadowed_by_env": by_env,
        "restart_required": restart_required,
    }))
}

/// `DELETE /api/env {key, profile?}` : retire du coffre.
pub(super) async fn delete_env(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(delete_env_inner(&app, req).await)
}

async fn delete_env_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let (key, restart_required) = env_key(app, &body)?;
    let removed = app.secrets.vault.remove(&key).map_err(vault_failure)?;
    app.secrets.invalidate();
    reload_mcp_client(app, &key).await;
    if let Some(p) = app.sessions.push.get() {
        p.relay_changed();
    }
    let still = neo_store::secrets::resolve_secret_source(&app.secrets.home, &key)
        .is_some_and(|(v, _)| !v.trim().is_empty());
    Ok(json!({
        "ok": true,
        "key": key,
        "removed": removed,
        "still_set": still,
        "restart_required": restart_required,
    }))
}

// ---------------------------------------------------------------- /api/model

/// A readable name for a provider known only by its endpoint: `https://openrouter.ai/api/v1` gives
/// `openrouter`, `https://api.openai.com/v1` gives `openai`; a bare address stays as it is.
pub(crate) fn provider_label(base_url: &str) -> String {
    let rest = base_url.split_once("://").map_or(base_url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let bare = host.split(':').next().unwrap_or(host);
    let is_addr =
        bare.parse::<std::net::Ipv4Addr>().is_ok() || bare == "localhost" || host.starts_with('[');
    if bare.is_empty() {
        return "default".to_owned();
    }
    if is_addr {
        // A model served on this machine (Ollama, vLLM…): its port changes, so it is not part of the name.
        let local = bare == "localhost" || bare.starts_with("127.") || host.starts_with("[::1]");
        return if local {
            "local".to_owned()
        } else {
            bare.to_owned()
        };
    }
    let parts: Vec<&str> = bare.split('.').collect();
    let name = if parts.len() >= 2 {
        parts[parts.len() - 2]
    } else {
        bare
    };
    name.to_owned()
}

fn capabilities(m: &neo_core::model_meta::ModelMeta) -> Value {
    json!({
        "supports_tools": m.supports_tools,
        "supports_vision": m.supports_vision,
        "supports_reasoning": m.supports_reasoning,
        "context_window": m.context_window,
        "max_output_tokens": m.max_output_tokens.unwrap_or(4096),
    })
}

/// `GET /api/model/info[?profile=]`
pub(super) async fn model_info(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done((|| {
        let profile = one_profile(&app, Params::parse(uri.query())?.get("profile"))?;
        let (model, provider) = effective_model(&app, &profile);
        // The declared entry of the profile's model (by id on its provider), if any.
        let models = app.models.config().effective_models();
        let entry = models
            .values()
            .find(|m| m.model == model && m.provider == provider);
        let explicit = entry.map(|e| e.explicit_meta()).unwrap_or_default();
        let meta = neo_core::model_meta::resolve_meta(&model, &explicit);
        let auto = neo_core::model_meta::table_lookup(&model)
            .unwrap_or(neo_core::model_meta::DEFAULT_CONTEXT_WINDOW);
        Ok(json!({
            "model": model,
            "provider": provider,
            "auto_context_length": auto,
            "config_context_length": explicit.context_window.unwrap_or(0),
            "effective_context_length": meta.context_window,
            "context_source": meta.context_source.as_str(),
            "capabilities": capabilities(&meta),
        }))
    })())
}

/// `GET /api/model/options[?profile=][&explicit_only=]` : un fournisseur par provider déclaré, avec
/// les modèles déclarés qu'il sert.
pub(super) async fn model_options(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let scales: std::collections::BTreeMap<_, _> =
        futures::future::join_all(app.models.config().effective_models().into_keys().map(
            |alias| {
                let models = app.models.clone();
                async move {
                    let scale = models.effort_scale(&alias).await;
                    (alias, scale)
                }
            },
        ))
        .await
        .into_iter()
        .collect();
    done((|| {
        let profile = one_profile(&app, Params::parse(uri.query())?.get("profile"))?;
        let (current, current_provider) = effective_model(&app, &profile);
        let home = app
            .db_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        crate::model_ranking::refresh_if_stale(&app.models.config(), home);
        // Only the models the profile may use (`models.allowed`); a provider left with none is hidden.
        let allowed = app.sessions.allowed_for_profile(&profile);
        // With `default_provider` the old names (`default` provider and model) are only aliases kept for
        // older references: the screen shows the real provider and model, once.
        let default_name = app
            .models
            .config()
            .default_provider_name()
            .map(str::to_owned);
        let legacy_hidden = |declared: bool| default_name.is_some() && !declared;
        let models: std::collections::BTreeMap<_, _> = app
            .models
            .config()
            .effective_models()
            .into_iter()
            .filter(|(alias, _)| {
                !(alias == neo_store::config::LEGACY_NAME
                    && legacy_hidden(app.models.config().models.contains_key(alias)))
            })
            .filter(|(alias, _)| {
                crate::aux_model::model_allowed(&app.models.config(), allowed.as_deref(), alias)
            })
            .collect();
        let providers: Vec<Value> = app
            .models
            .config()
            .effective_providers()
            .into_iter()
            .filter(|(slug, _)| {
                !(slug == neo_store::config::LEGACY_NAME
                    && legacy_hidden(app.models.config().providers.contains_key(slug)))
            })
            .filter(|(slug, _)| allowed.is_none() || models.values().any(|m| m.provider == *slug))
            .map(|(slug, p)| {
                let served: Vec<String> = models
                    .values()
                    .filter(|m| m.provider == slug)
                    .map(|m| m.model.clone())
                    .collect();
                let caps: Map<String, Value> = served
                    .iter()
                    .map(|m| (m.clone(), json!({"fast": false, "reasoning": true})))
                    .collect();
                let details: Vec<Value> = models
                    .iter()
                    .filter(|(_, m)| m.provider == slug)
                    .map(|(alias, m)| {
                        let meta = neo_core::model_meta::resolve_meta(&m.model, &m.explicit_meta());
                        // L'alias virtuel de `routing.auto` copie la fiche du routeur : l'écran doit le
                        // dire, sinon il passe pour un second modèle.
                        let router = {
                            let config = app.models.config();
                            config
                                .auto_routing_for(alias)
                                .filter(|_| !config.models.contains_key(alias))
                                .map(|a| a.router.clone())
                        };
                        let output = {
                            // Un alias que le routage dédie à l'image, la vidéo ou la voix n'est pas un
                            // modèle de conversation, quel que soit son nom.
                            let config = app.models.config();
                            let r = &config.routing;
                            let by_route = [
                                (&r.image, "image"),
                                (&r.video, "video"),
                                (&r.voice, "transcription"),
                                (&r.speech, "speech"),
                            ]
                            .into_iter()
                            .find(|(a, _)| a.as_deref() == Some(alias.as_str()))
                            .map(|(_, k)| k);
                            by_route
                                .or_else(|| super::model_catalog::kind_by_name(&m.model))
                                .or_else(|| super::model_catalog::kind_by_name(alias))
                                .unwrap_or("chat")
                        };
                        json!({
                            "alias": alias,
                            "auto_router": router,
                            "label": m.label,
                            "id": m.model,
                            "context_window": meta.context_window,
                            "max_output_tokens": meta.max_output_tokens,
                            "supports_vision": meta.supports_vision,
                            "supports_tools": meta.supports_tools,
                            "supports_reasoning": meta.supports_reasoning,
                            "reasoning_levels": m.reasoning_levels,
                            // Ce que le modèle accepte vraiment (déclaré, sinon publié par le provider), du
                            // plus bas au plus haut ; `null` : inconnu, `[]` : il ne raisonne pas.
                            "effort_levels": scales.get(alias).and_then(|s| s.levels.clone()),
                            "effort_auto": scales.get(alias).and_then(|s| s.auto.clone()),
                            "fast": m.fast_tier.is_some(),
                            "price_input": m.price_input,
                            "price_cache_read": app.models.config().model_price(alias).and_then(|p| p.cache_read),
                            "price_output": m.price_output,
                            "input_modalities": m.input_modalities,
                            // Ce que le nom du modèle dit de sa sortie (image, speech…) : l'écran de routage s'en sert
                            // pour proposer d'abord les modèles qui conviennent à l'usage.
                            "output": output,
                            "score": crate::model_ranking::score(home, &m.model),
                            "matrix": app.models.config().model_capabilities(alias),
                        })
                    })
                    .collect();
                json!({
                    "slug": slug,
                    // The implicit provider (`llm:`) is called `default` in the file; the screen says what
                    // it really is (openrouter, openai…) and flags it as the default one.
                    "name": if slug == neo_store::config::LEGACY_NAME {
                        provider_label(&p.base_url)
                    } else {
                        slug.clone()
                    },
                    "is_default": match &default_name {
                        Some(n) => *n == slug,
                        None => slug == neo_store::config::LEGACY_NAME,
                    },
                    "model_details": details,
                    "is_current": slug == current_provider,
                    "is_user_defined": true,
                    "total_models": served.len(),
                    "models": served,
                    "source": "model-config",
                    "api_url": p.base_url,
                    "native_catalog_empty": false,
                    "authenticated": app.models.config().provider_credentials_set(home, &slug),
                    "capabilities": caps,
                    "featured_models": [],
                    "aliases": {},
                })
            })
            .collect();
        let (ranking, ranked_at) = crate::model_ranking::source(home);
        Ok(json!({
            "providers": providers,
            "model": current,
            "provider": current_provider,
            "ranking": {"source": ranking, "fetched_at": ranked_at},
            "model_data": neo_core::model_catalog::current().map(|c| json!({"fetched_at": c.fetched_at, "models": c.models})),
            // The fan-out (`neo_core::fan_out`); null: switched off.
            "fan_out": app.sessions.fan_out().map(|f| json!({
                "concurrency": f.settings().concurrency,
                "max_agents": f.settings().max_agents,
            })),
        }))
    })())
}

/// `POST /api/model/ranking/refresh` : lit le classement d'Artificial Analysis avec la clé enregistrée, pour dire
/// tout de suite si elle marche. La configuration est relue : le nom du secret a pu changer depuis le démarrage.
pub(super) async fn model_ranking_refresh(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let home = &app.secrets.home;
    let config = neo_store::config::Config::load(home)
        .unwrap_or_else(|_| app.models.config().as_ref().clone());
    Json(
        match crate::model_ranking::refresh_now(&config, home).await {
            Ok(models) => json!({"ok": true, "models": models}),
            Err(detail) => json!({"ok": false, "detail": detail}),
        },
    )
    .into_response()
}

/// `POST /api/model/data/refresh` : télécharge les fiches de models.dev (niveaux d'effort, prix, fenêtres, vision),
/// parce que quelqu'un l'a demandé ; Neo ne le fait jamais de lui-même.
pub(super) async fn model_data_refresh(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    use neo_core::model_catalog::{download, CATALOG_URL};
    let read = download(CATALOG_URL, crate::model_ranking::now()).await;
    Json(match read.and_then(|c| c.save(&app.secrets.home)) {
        Ok(c) => json!({"ok": true, "models": c.models, "fetched_at": c.fetched_at}),
        Err(detail) => json!({"ok": false, "detail": detail}),
    })
    .into_response()
}

/// The usage of `routing` an auxiliary task belongs to.
fn usage_of_task(task: &str) -> Option<&'static str> {
    Some(match task {
        "title_generation" => "title",
        "compression" => "compression",
        "vision" => "vision",
        "session_search" => "session_search",
        "skills_hub" => "skills",
        "mcp" => "mcp",
        "approval" => "approval",
        "voice_chat" => "voice",
        _ => return None,
    })
}

fn source_word(s: crate::aux_model::ModelSource) -> &'static str {
    use crate::aux_model::ModelSource::*;
    match s {
        Explicit => "explicit",
        Slot => "slot",
        Routing => "routing",
        RoutingDefault => "routing_default",
        Object => "object",
        ProfileDefault => "profile_default",
        GlobalDefault => "default",
        AllowedFirst => "allowed_first",
    }
}

fn aux_row(task: &str, stored: Option<&Value>) -> Value {
    let field = |k: &str| {
        stored
            .and_then(|s| s.get(k))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let provider = field("provider");
    json!({
        "task": task,
        "label": task.replace('_', " "),
        "provider": if provider.is_empty() { "auto".to_owned() } else { provider },
        "model": field("model"),
        "base_url": field("base_url"),
        "reasoning_effort": field("reasoning_effort"),
    })
}

/// `GET /api/model/auxiliary[?profile=]` : les modèles « auxiliaires » (réglages enregistrés).
pub(super) async fn model_auxiliary(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(model_auxiliary_inner(&app, uri.query()).await)
}

async fn model_auxiliary_inner(app: &AppState, query: Option<&str>) -> Result<Value, RestError> {
    let profile = one_profile(app, Params::parse(query)?.get("profile"))?;
    let doc = app
        .store
        .profile_settings(&profile)
        .await
        .map_err(store_failure)?;
    let stored = doc.get("auxiliary").and_then(Value::as_object);
    let mut tasks: Vec<String> = AUX_TASKS.iter().map(|t| (*t).to_owned()).collect();
    if let Some(s) = stored {
        for k in s.keys() {
            if !tasks.contains(k) {
                tasks.push(k.clone());
            }
        }
    }
    let mut rows: Vec<Value> = Vec::new();
    for t in &tasks {
        let mut row = aux_row(t, stored.and_then(|s| s.get(t)));
        // The model that actually serves the task: slot, `routing.<usage>`, then the profile's
        // model (see `aux_model::resolve_model_for`). Extra keys the app ignores.
        if let Some(usage) = usage_of_task(t) {
            let allowed = app.sessions.allowed_for_profile(&profile);
            let q = crate::aux_model::ModelQuery {
                usage,
                profile: &profile,
                allowed: allowed.as_deref(),
                ..Default::default()
            };
            if let Ok(c) = crate::aux_model::resolve_model_for(
                &app.store,
                &app.models.config(),
                &app.sessions.profiles,
                &q,
            )
            .await
            {
                let entry = app.models.config().effective_models().remove(&c.model);
                row["effective"] = json!({
                    "model": entry.as_ref().map_or(c.model.as_str(), |e| e.model.as_str()),
                    "alias": c.model,
                    "provider": entry.map(|e| e.provider),
                    "source": source_word(c.source),
                });
            }
        }
        rows.push(row);
    }
    let (model, provider) = effective_model(app, &profile);
    let routing: Map<String, Value> = neo_store::config::ROUTING_USAGES
        .iter()
        .filter_map(|u| {
            app.config
                .routing
                .get(u)
                .map(|a| ((*u).to_owned(), json!(a)))
        })
        .collect();
    Ok(json!({
        "tasks": rows,
        "main": {"provider": provider, "model": model},
        "routing": routing,
    }))
}

fn text(m: &Map<String, Value>, key: &str) -> String {
    m.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// `POST /api/model/set {model, provider, scope: main|auxiliary, task?, reasoning_effort?,
/// base_url?, profile?}`
pub(super) async fn model_set(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(model_set_inner(&app, uri.query(), req).await)
}

async fn model_set_inner(
    app: &AppState,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let qp = Params::parse(query)?;
    let body = body_object(req).await?;
    let named = body
        .get("profile")
        .and_then(Value::as_str)
        .or_else(|| qp.get("profile"));
    let profile = one_profile(app, named)?;
    let model = text(&body, "model");
    let provider = text(&body, "provider");
    match text(&body, "scope").as_str() {
        "" | "main" => {
            let declared = app.models.config().effective_models();
            let pick = declared
                .iter()
                .find(|(_, m)| m.model == model && (provider.is_empty() || m.provider == provider))
                .or_else(|| declared.iter().find(|(_, m)| m.model == model));
            let Some((alias, entry)) = pick else {
                return Err(RestError::bad_request("unknown model"));
            };
            let allowed = app.sessions.allowed_for_profile(&profile);
            if !crate::aux_model::model_allowed(&app.models.config(), allowed.as_deref(), alias) {
                return Err(RestError::bad_request(
                    "the model is not allowed for this profile (models.allowed)",
                ));
            }
            if profile == DEFAULT_PROFILE {
                // Not writable at run time: only a no-op is accepted.
                if effective_model(app, &profile).0 != entry.model {
                    return Err(RestError::bad_request(
                        "the built-in profile's model is set in config.yaml",
                    ));
                }
            } else {
                let known: Vec<String> = declared.keys().cloned().collect();
                app.sessions
                    .profiles
                    .set_default_model(&profile, Some(alias), &known)
                    .map_err(|e| RestError::bad_request(&e.to_string()))?;
            }
            Ok(json!({
                "ok": true,
                "scope": "main",
                "model": entry.model,
                "provider": entry.provider,
                "confirm_required": false,
            }))
        }
        "auxiliary" => {
            let task = text(&body, "task");
            if task.is_empty()
                || task.len() > 64
                || !task
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err(RestError::bad_request("invalid task"));
            }
            let text_of = |k: &str| {
                body.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned()
            };
            let effort = text_of("reasoning_effort");
            let base = text_of("base_url");
            // Only a declared model, and the endpoint declared for its provider (never a URL of
            // the caller's): see `aux_model`.
            validate_slot(
                &app.models.config(),
                &SlotInput {
                    provider: &provider,
                    model: &model,
                    base_url: &base,
                    reasoning_effort: &effort,
                },
            )
            .map_err(RestError::bad_request)?;
            let allowed = app.sessions.allowed_for_profile(&profile);
            let slot_in = SlotInput {
                provider: &provider,
                model: &model,
                base_url: &base,
                reasoning_effort: &effort,
            };
            if !crate::aux_model::slot_permitted(&app.models.config(), &slot_in, allowed.as_deref())
            {
                return Err(RestError::bad_request(
                    "the model is not allowed for this profile (models.allowed)",
                ));
            }
            let mut slot = Map::new();
            slot.insert("provider".into(), json!(provider));
            slot.insert("model".into(), json!(model));
            for key in ["reasoning_effort", "base_url"] {
                // An explicit null clears the field; an absent one leaves it.
                match body.get(key) {
                    Some(Value::Null) => {
                        slot.insert(key.into(), Value::Null);
                    }
                    Some(Value::String(s)) => {
                        slot.insert(key.into(), json!(s.trim()));
                    }
                    _ => {}
                }
            }
            let patch = json!({"auxiliary": {task.clone(): Value::Object(slot)}});
            let Value::Object(patch) = patch else {
                unreachable!()
            };
            app.store
                .merge_profile_settings(&profile, patch)
                .await
                .map_err(store_failure)?;
            Ok(json!({
                "ok": true,
                "scope": "auxiliary",
                "task": task,
                "model": model,
                "provider": provider,
                "confirm_required": false,
            }))
        }
        _ => Err(RestError::bad_request("scope must be main or auxiliary")),
    }
}

#[cfg(test)]
mod provider_label_tests {
    use super::provider_label;

    #[test]
    fn an_endpoint_is_named_after_its_service() {
        for (url, want) in [
            ("https://openrouter.ai/api/v1", "openrouter"),
            ("https://api.openai.com/v1", "openai"),
            ("https://api.anthropic.com/v1/", "anthropic"),
            ("https://user:pw@api.groq.com/openai/v1", "groq"),
            ("http://127.0.0.1:42803/v1", "local"),
            ("http://localhost:11434/v1", "local"),
            ("http://10.0.0.5:8000/v1", "10.0.0.5"),
            ("https://gateway/v1", "gateway"),
            ("", "default"),
        ] {
            assert_eq!(provider_label(url), want, "{url}");
        }
    }
}
