//! Commandes slash personnalisées et des skills : `commands.catalog`, `slash.exec`, `command.dispatch`.
//!
//! Le minimum pour que les commandes de skills marchent dans l'app (voir
//! `AppState+SlashCommands.swift`) : le catalogue liste les skills ACTIVÉS du profil de la session
//! (`pairs: [["/nom", description]]`) ; `slash.exec` refuse une commande de skill en renvoyant
//! l'erreur que l'app lit pour se rabattre sur `command.dispatch` ; `command.dispatch` renvoie
//! `{type:"skill", message, name}` : le message est le contenu du skill et l'instruction, que
//! l'app soumet ensuite comme un tour ordinaire. Les commandes natives ne passent pas par ici
//! (l'app les gère, ou le serveur répond « inconnue »).

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::SessionId;
use serde_json::{json, Value};

use super::{invalid_params, opt_string, params_object, SessionLayer};
use crate::ws::Ctx;

/// `(profil, id de session stocké)` ; sans `session_id`, le profil par défaut.
async fn context(
    layer: &SessionLayer,
    p: &serde_json::Map<String, Value>,
) -> Result<(String, String), RpcError> {
    if p.get("session_id").is_none_or(Value::is_null) {
        return Ok((DEFAULT_PROFILE.to_owned(), String::new()));
    }
    let s = layer.resolve(p).await?;
    let profile = layer
        .store
        .get_session(&SessionId(s.stored_id.clone()))
        .await
        .map_or_else(|_| DEFAULT_PROFILE.to_owned(), |r| r.profile);
    Ok((profile, s.stored_id))
}

/// `commands.catalog {session_id?}` -> `{pairs, canon:{}, commands:{}, skills, sub:{}, categories:[],
/// skill_count, warning}`. Les commandes de skills n'y sont que des skills : `skills` (`/nom` ->
/// `{usage}`) nourrit les suggestions du menu « / » de l'app, `pairs` en donne les descriptions ;
/// `canon` reste vide pour ne masquer aucun nom (le serveur n'a pas de commande native à lister).
pub(super) async fn catalog(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let (profile, _) = context(&layer, &p).await?;
    let cmds = match &layer.extensions {
        Some(e) => e.slash_commands(&profile).await,
        None => Vec::new(),
    };
    let pairs: Vec<Value> = cmds
        .iter()
        .map(|c| json!([format!("/{}", c.slug), c.description]))
        .collect();
    // Les commandes personnalisées, avec les arguments qu'elles attendent.
    let custom: serde_json::Map<String, Value> = match &layer.extensions {
        Some(e) => e.custom_commands().await.0,
        None => Vec::new(),
    }
    .into_iter()
    .map(|c| (format!("/{}", c.name), json!(c.hint)))
    .collect();
    let skills: serde_json::Map<String, Value> = cmds
        .iter()
        .map(|c| (format!("/{}", c.slug), json!({"usage": 0})))
        .collect();
    Ok(json!({
        "pairs": pairs,
        "canon": {},
        "commands": {},
        "skills": skills,
        "custom": custom,
        "sub": {},
        "categories": [],
        "skill_count": cmds.len(),
        "warning": "",
    }))
}

/// `/nom-de-skill …` en tête d'un message : le texte du tour (contenu du skill + instruction),
/// `None` si ce n'est pas une commande de skill activée ou si le résultat serait trop gros.
pub async fn expand_message(layer: &SessionLayer, stored_id: &str, text: &str) -> Option<String> {
    let ext = layer.extensions.as_ref()?;
    if !text.trim_start().starts_with('/') {
        return None;
    }
    let profile = layer
        .store
        .get_session(&SessionId(stored_id.to_owned()))
        .await
        .map_or_else(|_| DEFAULT_PROFILE.to_owned(), |r| r.profile);
    let x = ext.expand_slash(&profile, stored_id, text).await?;
    (x.message.len() <= neo_store::MAX_MESSAGE_BYTES).then_some(x.message)
}

fn split(command: &str) -> (&str, &str) {
    let c = command.trim().trim_start_matches('/');
    match c.find(char::is_whitespace) {
        Some(i) => (&c[..i], c[i..].trim()),
        None => (c, ""),
    }
}

/// `slash.exec {session_id, command}` : une commande de skill n'est pas exécutée ici.
pub(super) async fn exec(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let command =
        opt_string(&p, "command")?.ok_or_else(|| invalid_params("command is required"))?;
    let (profile, _) = context(&layer, &p).await?;
    let (name, _) = split(&command);
    let is_skill = match &layer.extensions {
        Some(e) => e
            .slash_commands(&profile)
            .await
            .iter()
            .any(|c| c.slug == name.replace('_', "-").to_lowercase()),
        None => false,
    };
    if is_skill {
        Err(RpcError::new(
            codes::INVALID_PARAMS,
            "skill command: use command.dispatch for /<name>",
        ))
    } else {
        Err(RpcError::new(codes::INVALID_PARAMS, "unknown command"))
    }
}

/// `command.dispatch {session_id, name, arg}` -> `{type:"skill", name, message}`.
pub(super) async fn dispatch(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let name = opt_string(&p, "name")?.ok_or_else(|| invalid_params("name is required"))?;
    let arg = opt_string(&p, "arg")?.unwrap_or_default();
    let (profile, sid) = context(&layer, &p).await?;
    let ext = layer
        .extensions
        .as_ref()
        .ok_or_else(|| RpcError::new(codes::INVALID_PARAMS, "not a quick/plugin/skill command"))?;
    let text = format!("/{} {}", name.trim_start_matches('/'), arg);
    match ext.expand_slash(&profile, &sid, &text).await {
        Some(x) => Ok(
            json!({"type": "skill", "name": x.loaded.first().map_or(name.trim_start_matches('/'), String::as_str), "skills": x.loaded, "message": x.message}),
        ),
        None => Err(RpcError::new(
            codes::INVALID_PARAMS,
            "not a quick/plugin/skill command",
        )),
    }
}
