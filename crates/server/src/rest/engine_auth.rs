//! Connexion des harnais externes à leur compte, depuis l'interface (administrateur) :
//!
//! - `GET /api/engine/auth` -> `{"engines": [{provider, kind, state, method, can_login, sso, accepts_token,
//!   has_token, login_running}]}` : l'état de chaque fournisseur `engine-*` ;
//! - `POST /api/engine/login {provider, mode?}` -> `{url, device_code?, accepts_code}` : lance la connexion
//!   (`mode` : `claudeai`, `console`, `sso`) ;
//! - `POST /api/engine/login/code {provider, code}` -> l'état : donne le code affiché par la page d'autorisation ;
//! - `POST /api/engine/login/cancel {provider}` ;
//! - `POST /api/engine/install {provider}` : installe ou met à jour la CLI (npm ; Kimi depuis GitHub) ;
//! - `PUT /api/engine/limits {provider, memory_mb?, nice?, timeout_secs?}` : les ressources du processus ;
//! - `POST /api/engine/logout {provider}` ;
//! - `PUT|DELETE /api/engine/token {provider, token}` : le jeton d'abonnement longue durée (`claude setup-token`)
//!   dans le coffre chiffré ; jamais relu.

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request};
use axum::response::Response;
use neo_store::config::{EngineLimits, ProviderEntry, PROVIDER_KIND_ENGINE_CLAUDE};
use serde_json::{json, Value};

use super::settings::{authed, body_object, done};
use super::{providers, RestError};
use crate::app::AppState;
use crate::engines::{auth, install};

fn home(app: &AppState) -> std::path::PathBuf {
    app.db_path
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf()
}

fn engine(
    app: &AppState,
    body: &serde_json::Map<String, Value>,
) -> Result<(String, ProviderEntry), RestError> {
    let name = body.get("provider").and_then(Value::as_str).unwrap_or("");
    let cfg = app.models.config();
    match cfg.providers.get(name) {
        Some(p) if neo_store::config::is_engine_kind(&p.kind) => Ok((name.to_owned(), p.clone())),
        _ => Err(RestError::bad_request("unknown harness provider")),
    }
}

fn has_token(app: &AppState, name: &str) -> bool {
    neo_store::config::read_secret(&app.secrets.home, &crate::engines::token_secret(name))
        .is_some_and(|t| !t.trim().is_empty())
}

async fn one(app: &AppState, name: &str, p: &ProviderEntry) -> Value {
    let h = home(app);
    let st = auth::status(&h, name, p).await;
    let mut v = auth::view(name, p, &st, has_token(app, name));
    v["installed"] = json!(install::installed(&h, &p.kind, &p.command));
    v["install_source"] = json!(install::source(&p.kind));
    v["install_package"] = json!(install::npm_package(&p.kind));
    v["limits"] = json!({
        "memory_mb": p.limits.memory(),
        "nice": p.limits.niceness(),
        "timeout_secs": p.limits.timeout_secs,
    });
    v
}

/// `POST /api/engine/install {provider}` : installe ou met à jour la CLI (npm, ou GitHub pour Kimi) dans le
/// dossier du serveur. Un seul harnais ou installation à la fois.
pub(super) async fn install_cli(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, p) = engine(&app, &body)?;
            let _slot = crate::engines::slot()
                .acquire()
                .await
                .map_err(|_| RestError::internal())?;
            install::install(&home(&app), &p.kind)
                .await
                .map_err(|m| RestError::bad_request(&m))?;
            Ok(one(&app, &name, &p).await)
        }
        .await,
    )
}

/// `PUT /api/engine/limits {provider, memory_mb?, nice?, timeout_secs?}` : les ressources allouées au harnais.
pub(super) async fn put_limits(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, _) = engine(&app, &body)?;
            let num = |k: &str| -> Result<Option<u32>, RestError> {
                match body.get(k) {
                    None | Some(Value::Null) => Ok(None),
                    Some(v) => v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .map(Some)
                        .ok_or_else(|| RestError::bad_request(&format!("{k}: a whole number"))),
                }
            };
            let limits = EngineLimits {
                memory_mb: num("memory_mb")?.unwrap_or(0),
                nice: num("nice")?.map(|n| n.min(255) as u8),
                timeout_secs: num("timeout_secs")?.unwrap_or(0),
            };
            limits.check().map_err(|m| RestError::bad_request(&m))?;
            let h = home(&app);
            let n = name.clone();
            tokio::task::spawn_blocking(move || {
                let mut cfg = providers::load(&h)?;
                match cfg.providers.get_mut(&n) {
                    Some(p) => p.limits = limits,
                    None => return Err(RestError::bad_request("unknown harness provider")),
                }
                providers::write(&h, &cfg)
            })
            .await
            .map_err(|_| RestError::internal())??;
            let reloaded = app.models.reload().is_ok();
            let p = app.models.config().providers.get(&name).cloned();
            Ok(match p {
                Some(p) => {
                    let mut v = one(&app, &name, &p).await;
                    v["reloaded"] = json!(reloaded);
                    v
                }
                None => json!({"ok": true, "reloaded": reloaded}),
            })
        }
        .await,
    )
}

pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let engines: Vec<(String, ProviderEntry)> = app
        .models
        .config()
        .providers
        .iter()
        .filter(|(_, p)| neo_store::config::is_engine_kind(&p.kind))
        .map(|(n, p)| (n.clone(), p.clone()))
        .collect();
    let mut set = tokio::task::JoinSet::new();
    for (i, (n, p)) in engines.into_iter().enumerate() {
        let app = app.clone();
        set.spawn(async move { (i, one(&app, &n, &p).await) });
    }
    let mut rows = Vec::new();
    while let Some(Ok(r)) = set.join_next().await {
        rows.push(r);
    }
    rows.sort_by_key(|(i, _)| *i);
    done(Ok(
        json!({"engines": rows.into_iter().map(|(_, v)| v).collect::<Vec<_>>()}),
    ))
}

pub(super) async fn login(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, p) = engine(&app, &body)?;
            let mode = body
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("claudeai");
            let s = auth::login_start(&home(&app), &name, &p, mode)
                .await
                .map_err(|m| RestError::bad_request(&m))?;
            Ok(json!({"url": s.url, "device_code": s.device_code, "accepts_code": s.accepts_code}))
        }
        .await,
    )
}

pub(super) async fn login_code(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, p) = engine(&app, &body)?;
            let code = body.get("code").and_then(Value::as_str).unwrap_or("");
            auth::login_code(&name, code)
                .await
                .map_err(|m| RestError::bad_request(&m))?;
            Ok(one(&app, &name, &p).await)
        }
        .await,
    )
}

pub(super) async fn login_cancel(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, _) = engine(&app, &body)?;
            auth::login_cancel(&name);
            Ok(json!({"ok": true}))
        }
        .await,
    )
}

pub(super) async fn logout(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, p) = engine(&app, &body)?;
            auth::logout(&home(&app), &name, &p)
                .await
                .map_err(|m| RestError::bad_request(&m))?;
            Ok(one(&app, &name, &p).await)
        }
        .await,
    )
}

pub(super) async fn put_token(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, p) = engine(&app, &body)?;
            if p.kind != PROVIDER_KIND_ENGINE_CLAUDE {
                return Err(RestError::bad_request(
                    "only Claude Code takes a subscription token",
                ));
            }
            let t = body
                .get("token")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if t.len() < 20
                || t.len() > 4096
                || t.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(RestError::bad_request(
                    "the token looks invalid (the output of `claude setup-token`)",
                ));
            }
            app.secrets
                .vault
                .set(&crate::engines::token_secret(&name), t)
                .map_err(super::settings::vault_failure)?;
            app.secrets.invalidate();
            Ok(one(&app, &name, &p).await)
        }
        .await,
    )
}

pub(super) async fn delete_token(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let body = body_object(req).await?;
            let (name, p) = engine(&app, &body)?;
            app.secrets
                .vault
                .remove(&crate::engines::token_secret(&name))
                .map_err(super::settings::vault_failure)?;
            app.secrets.invalidate();
            Ok(one(&app, &name, &p).await)
        }
        .await,
    )
}
