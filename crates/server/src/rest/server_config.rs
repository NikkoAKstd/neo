//! `GET|PUT /api/server-config` : l'éditeur guidé de `config.yaml` (administrateur seulement, voir `roles`).
//!
//! `GET` rend chaque réglage (valeur du fichier, défaut, valeur en cours d'exécution, rechargement à chaud ou
//! redémarrage ; `pending` : le fichier diffère de ce que le serveur a chargé au démarrage) ; `PUT {key, value}`
//! ou `{key, unset: true}` change UNE clé : elle doit exister au schéma, le fichier relu doit valider, l'écriture est
//! atomique et l'ancien fichier reste en `config.yaml.bak`. Aucun secret n'est dans la config (elle ne nomme que des
//! variables). Le plancher de config protège contre l'agent, pas contre l'administrateur : cette route n'est jamais
//! offerte à un outil.

use std::path::Path;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request};
use axum::response::Response;
use neo_store::config::Config;
use neo_store::config_edit::{flatten, reload_class, set_as_owner, EditError, EditOp, Reload};
use serde_json::{json, Map, Value};

use super::settings::{authed, body_object, done};
use super::RestError;
use crate::app::AppState;

/// Sections gérées ailleurs (providers, modèles, serveurs MCP ont leur écran).
const ELSEWHERE: &[&str] = &["providers", "models", "mcp_servers"];

/// La clé, ou une clé sous elle, est d'une section gérée ailleurs (`providers` quand la table est vide).
fn elsewhere(k: &str) -> bool {
    k == "data_dir"
        || ELSEWHERE
            .iter()
            .any(|p| k == *p || k.strip_prefix(p).is_some_and(|r| r.starts_with('.')))
}

fn home(app: &AppState) -> &Path {
    app.db_path.parent().unwrap_or_else(|| Path::new("."))
}

pub(super) async fn get(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let home = home(&app).to_path_buf();
    done((|| {
        let cfg = Config::load(&home).map_err(|_| RestError::internal())?;
        let now = flatten(&serde_json::to_value(&cfg).map_err(|_| RestError::internal())?);
        let def = flatten(
            &serde_json::to_value(Config::default_for(&home)).map_err(|_| RestError::internal())?,
        );
        // Ce que le serveur fait tourner : la config chargée au démarrage (ne bouge pas avant un redémarrage).
        let running =
            flatten(&serde_json::to_value(&*app.config).map_err(|_| RestError::internal())?);
        let mut out = Map::new();
        for (k, v) in now {
            if elsewhere(&k) {
                continue;
            }
            let hot = reload_class(&k) == Reload::Hot;
            // Un réglage à chaud s'applique tout de suite : jamais « en attente ».
            let pending = !hot && running.get(&k) != Some(&v);
            out.insert(
                k.clone(),
                json!({"value": v, "default": def.get(&k), "running": running.get(&k), "hot": hot, "pending": pending}),
            );
        }
        Ok(json!({"settings": out}))
    })())
}

pub(super) async fn put(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(put_inner(&app, req).await)
}

async fn put_inner(app: &AppState, req: Request<Body>) -> Result<Value, RestError> {
    let body = body_object(req).await?;
    let key = body
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if elsewhere(&key) {
        return Err(RestError::bad_request("this setting is edited elsewhere"));
    }
    let op = if body.get("unset").and_then(Value::as_bool) == Some(true) {
        EditOp::Unset
    } else {
        EditOp::Set(
            body.get("value")
                .cloned()
                .ok_or_else(|| RestError::bad_request("value is required"))?,
        )
    };
    let home = home(app).to_path_buf();
    let k = key.clone();
    let out = tokio::task::spawn_blocking(move || set_as_owner(&home, &k, &op))
        .await
        .map_err(|_| RestError::internal())?
        .map_err(|e| match e {
            EditError::Conflict => {
                RestError::bad_request("config.yaml changed meanwhile: reload and retry")
            }
            EditError::Invalid(m) | EditError::Unknown(m) | EditError::Refused(m) => {
                RestError::bad_request(&m)
            }
            _ => RestError::internal(),
        })?;
    Ok(json!({
        "ok": true,
        "key": key,
        "wrote": out.wrote,
        "restart_required": out.wrote && reload_class(&key) == Reload::Restart,
    }))
}

#[cfg(test)]
mod tests {
    use super::elsewhere;

    #[test]
    fn sections_with_their_own_screen_are_left_out_even_when_empty() {
        // Une table vide se range sous la clé nue (`providers`), pas sous `providers.x`.
        for k in [
            "providers",
            "providers.fast.base_url",
            "models",
            "mcp_servers",
            "mcp_servers.git.command",
            "data_dir",
        ] {
            assert!(elsewhere(k), "{k}");
        }
        // Un préfixe de nom n'est pas une section : `mcp.*` et `models_foo` restent éditables ici.
        for k in [
            "mcp.enabled",
            "models_foo",
            "routing.default",
            "default_model",
        ] {
            assert!(!elsewhere(k), "{k}");
        }
    }
}
