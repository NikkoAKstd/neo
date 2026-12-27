//! `GET /api/provider/list`, `POST /api/provider/save|delete|test` : ajouter un provider de modèles depuis l'app.
//!
//! Réservé à la session humaine (jamais l'outil `config` de l'agent, dont le plancher protège
//! `base_url`, `oauth`, `headers`, `query`). La config est relue sur disque, validée par `Config`, sauvegardée en
//! `.bak`, réécrite atomiquement. Aucun secret ne passe ici : `api_key_env` et `client_secret_env` nomment une
//! variable que l'on renseigne par `/api/env`. `test` lit la config du disque (donc un provider tout juste
//! enregistré), obtient le jeton puis lit `<base_url>/models`, et ne rend jamais le corps de la réponse.

use std::path::Path;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request};
use axum::response::Response;
use neo_store::config::{Config, ProviderEntry, CONFIG_FILE, PROVIDER_KIND_ANTHROPIC_VERTEX};
use serde_json::{json, Value};

use super::model_catalog::fetch_models_doc;
use super::settings::{authed, body_object, done};
use super::RestError;
use crate::app::AppState;

fn home(app: &AppState) -> &Path {
    app.db_path.parent().unwrap_or_else(|| Path::new("."))
}

pub(super) fn load(home: &Path) -> Result<Config, RestError> {
    Config::load(home).map_err(|_| RestError::internal())
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n != "default"
        && n.as_bytes()[0].is_ascii_alphanumeric()
        && n.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

fn row(cfg: &Config, home: &Path, name: &str, p: &ProviderEntry) -> Value {
    let auth = match &p.oauth {
        Some(o) => format!("oauth:{}", o.grant),
        None if p.api_key_env.is_empty() => "none".to_owned(),
        None => "api_key".to_owned(),
    };
    json!({
        "name": name,
        "kind": p.kind,
        "base_url": p.base_url,
        "auth": auth,
        "api_key_env": p.api_key_env,
        "api_key_envs": p.api_key_envs,
        "client_secret_env": p.oauth.as_ref().map(|o| o.client_secret_env.clone()),
        "headers": p.headers.keys().collect::<Vec<_>>(),
        "query": p.query.keys().collect::<Vec<_>>(),
        "timeout_s": p.timeout_s,
        "credentials_set": cfg.provider_credentials_set(home, name),
        "builtin": name == "default",
        "is_default": match cfg.default_provider_name() {
            Some(d) => d == name,
            None => name == "default",
        },
        "command": p.command,
        "args": p.args,
        "env": p.env.keys().collect::<Vec<_>>(),
    })
}

/// `GET /api/provider/list`.
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let home = home(&app).to_path_buf();
    done((|| {
        let cfg = load(&home)?;
        let rows: Vec<Value> = cfg
            .effective_providers()
            .iter()
            // Avec `default_provider`, `default` n'est plus qu'un ancien nom : on montre le vrai provider.
            .filter(|(n, _)| {
                n.as_str() != "default"
                    || cfg.default_provider_name().is_none()
                    || cfg.providers.contains_key("default")
            })
            .map(|(n, p)| row(&cfg, &home, n, p))
            .collect();
        Ok(json!({"providers": rows}))
    })())
}

/// Écrit `cfg` : validé avant, ancien fichier conservé en `.bak`.
pub(super) fn write(home: &Path, cfg: &Config) -> Result<(), RestError> {
    let path = home.join(CONFIG_FILE);
    if path.exists() {
        std::fs::copy(&path, home.join(format!("{CONFIG_FILE}.bak")))
            .map_err(|_| RestError::internal())?;
    }
    cfg.save_atomic(home).map_err(|e| match e {
        neo_store::config::ConfigError::Invalid(m) => RestError::bad_request(&m),
        _ => RestError::internal(),
    })
}

/// `POST /api/provider/save {name, provider: {kind, base_url, api_key_env?, headers?, query?, oauth?}}`.
pub(super) async fn save(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(save_inner(&app, req).await)
}

async fn save_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if !valid_name(&name) {
        return Err(RestError::bad_request(
            "invalid name (a-z, 0-9, - and _; `default` is reserved)",
        ));
    }
    let mut entry: ProviderEntry =
        serde_json::from_value(body.get("provider").cloned().unwrap_or(Value::Null))
            .map_err(|e| RestError::bad_request(&format!("invalid provider: {e}")))?;
    let home = home(app).to_path_buf();
    let n = name.clone();
    tokio::task::spawn_blocking(move || {
        let mut cfg = load(&home)?;
        // The form does not know this key: saving it again must not lose the value of config.yaml.
        if entry.timeout_s.is_none() && !neo_store::config::is_engine_kind(&entry.kind) {
            entry.timeout_s = cfg.providers.get(&n).and_then(|p| p.timeout_s);
        }
        cfg.providers.insert(n, entry);
        write(&home, &cfg)
    })
    .await
    .map_err(|_| RestError::internal())??;
    let reloaded = app.models.reload().is_ok();
    Ok(json!({"ok": true, "name": name, "restart_required": !reloaded, "reloaded": reloaded}))
}

/// `POST /api/provider/delete {name}` : refusé tant qu'un modèle l'utilise.
pub(super) async fn delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(delete_inner(&app, req).await)
}

async fn delete_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let home = home(app).to_path_buf();
    let n = name.clone();
    let h = home.clone();
    // The kind of the removed provider, and whether another provider of that kind remains.
    let (kind, kind_left) = tokio::task::spawn_blocking(move || {
        let mut cfg = load(&h)?;
        let Some(removed) = cfg.providers.remove(&n) else {
            return Err(RestError::bad_request("unknown provider"));
        };
        if cfg.default_provider.as_deref() == Some(n.as_str()) {
            return Err(RestError::bad_request(
                "this is the default provider: choose another default provider first",
            ));
        }
        if cfg.effective_models().values().any(|m| m.provider == n) {
            return Err(RestError::bad_request(
                "models still use this provider: remove them first",
            ));
        }
        write(&h, &cfg)?;
        let left = cfg
            .effective_providers()
            .values()
            .any(|p| p.kind == removed.kind);
        Ok((removed.kind, left))
    })
    .await
    .map_err(|_| RestError::internal())??;
    let reloaded = app.models.reload().is_ok();
    // An external harness: its token leaves the vault, and its local install (`<home>/engines/<kind>/`) goes
    // with the last harness of that kind. The provider is already gone: a failure here is reported, not undone.
    let (mut token_removed, mut uninstalled) = (false, false);
    if neo_store::config::is_engine_kind(&kind) {
        match app
            .secrets
            .vault
            .remove(&crate::engines::token_secret(&name))
        {
            Ok(had) => {
                token_removed = had;
                if had {
                    app.secrets.invalidate();
                }
            }
            Err(_) => app.sessions.log.warn(&format!(
                "provider {name}: its harness token could not be removed"
            )),
        }
        if !kind_left {
            let k = kind.clone();
            match tokio::task::spawn_blocking(move || crate::engines::install::uninstall(&home, &k))
                .await
            {
                Ok(Ok(done)) => uninstalled = done,
                _ => app.sessions.log.warn(&format!(
                    "provider {name}: engines/{kind} could not be removed"
                )),
            }
        }
    }
    Ok(json!({
        "ok": true,
        "name": name,
        "restart_required": !reloaded,
        "reloaded": reloaded,
        "token_removed": token_removed,
        "uninstalled": uninstalled,
    }))
}

/// `POST /api/provider/test {name}` : jeton (OAuth) puis liste des modèles.
pub(super) async fn test(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(test_inner(&app, req).await)
}

async fn test_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let home = home(app).to_path_buf();
    let cfg = load(&home)?;
    let Some(p) = cfg.effective_providers().remove(&name) else {
        return Err(RestError::bad_request("unknown provider"));
    };
    if neo_store::config::is_engine_kind(&p.kind) {
        // An external harness has no model list: the command must exist and answer `--version`.
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::process::Command::new(&p.command)
                .arg("--version")
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", std::env::var_os("HOME").unwrap_or_default())
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await;
        return match out {
            Ok(Ok(o)) if o.status.success() => {
                let v = String::from_utf8_lossy(&o.stdout);
                let v: String = v.lines().next().unwrap_or("").chars().take(120).collect();
                Ok(json!({"ok": true, "detail": format!("command found ({v})")}))
            }
            _ => Err(RestError::bad_request(
                "the command cannot be run (not installed, not on PATH, or no answer to --version)",
            )),
        };
    }
    if p.kind == PROVIDER_KIND_ANTHROPIC_VERTEX {
        // No model list on Vertex: getting the access token is the whole check.
        return match cfg.provider_bearer(&home, &name).await {
            Ok(Some(_)) => Ok(json!({"ok": true, "detail": "access token obtained"})),
            _ => Err(RestError::bad_request(
                "the access token cannot be obtained (check the oauth settings and secrets)",
            )),
        };
    }
    let (_, doc) = fetch_models_doc(&cfg, &home, &name, false).await?;
    let n = super::model_catalog::normalize_catalog(&doc).len();
    Ok(json!({"ok": true, "detail": format!("{n} model(s) listed"), "models": n}))
}

/// `POST /api/server/reload-models` : relit `config.yaml` et applique ses providers et modèles sans redémarrer
/// (utile après une édition à la main). Un fichier invalide ne change rien et le dit.
pub(super) async fn reload(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(match app.models.reload() {
        Ok(()) => Ok(json!({"ok": true})),
        Err(m) => Err(RestError::bad_request(&format!(
            "config.yaml not applied: {m}"
        ))),
    })
}
