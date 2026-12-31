//! Corrections d'un tour et retouches de la conversation que hermex attend : `session.steer`,
//! `session.redirect`, `session.branch`, `session.undo`. Formes de `methods_session_interrupt.py`
//! (steer, redirect) et `methods_session.py` / `methods_session_branch.py` (undo, branch) de
//! hermes-agent ; aucune n'a été essayée avec l'app réelle.
//!
//! Écarts assumés :
//! - `session.steer` ajoute le texte comme message `user` avant le prochain appel au modèle
//!   (comme `subagent.steer`), au lieu de l'insérer dans le prochain résultat d'outil. Le texte
//!   que le tour n'a pas lu avant de finir joue comme prompt suivant (voir `turn.rs`).
//! - `session.redirect` arrête le tour puis joue le texte comme tour suivant (file `queued`) : il
//!   ne continue pas le même tour. La réponse partielle reste dans la conversation.
//! - `session.undo` supprime les lignes à partir du dernier message de l'utilisateur ; il ne
//!   rétablit pas les fichiers modifiés par les outils.
//! - `session.branch` ne prend pas `idempotency_key` : une relance crée une seconde branche.
//! - `session.branch {workspace: true}` donne en plus à la copie ses fichiers, tels qu'ils étaient
//!   au dernier message copié (`fork.rs`, `docs/fr/contributing/notes/session-forking.md`) ; sans `workspace`, la
//!   copie travaille dans le même espace que la session d'origine, comme avant.

use std::sync::Arc;

use neo_core::SteerError;
use neo_protocol::RpcError;
use neo_store::{Role, SessionId, StoreError};
use serde_json::{json, Value};

use super::events::emit_global;
use super::info::created_info;
use super::registry::BeginError;
use super::{
    handler, invalid_params, opt_string, params_object, session_not_found, store_error,
    validate_title, SessionLayer,
};
use crate::ws::Ctx;

/// `text` manquant ou vide (upstream : 4002, vérifié avant la session).
const TEXT_REQUIRED: i64 = 4002;
/// L'agent ne sait pas être orienté (upstream : 4010).
const UNSUPPORTED: i64 = 4010;
/// Session occupée par un tour (upstream : 4009).
const SESSION_BUSY: i64 = 4009;
/// Rien à brancher : la session n'a aucun message (upstream : 4008).
const NOTHING_TO_BRANCH: i64 = 4008;

/// Enregistre les méthodes de ce module.
pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("session.steer", handler(layer, steer));
    d.register("session.redirect", handler(layer, redirect));
    d.register("session.branch", handler(layer, branch));
    d.register("session.undo", handler(layer, undo));
}

fn correction_text(p: &serde_json::Map<String, Value>) -> Result<String, RpcError> {
    let text = match p.get("text") {
        Some(Value::String(t)) => t.trim().to_owned(),
        _ => String::new(),
    };
    if text.is_empty() {
        return Err(RpcError::new(TEXT_REQUIRED, "text is required"));
    }
    Ok(text)
}

/// `session.steer {session_id, text}` → `{status: "queued" | "rejected", text}`. `rejected` : aucun
/// tour ne tourne (ou il finit), l'app joue alors le texte comme un prompt ordinaire.
async fn steer(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let text = correction_text(&p)?;
    let s = layer.resolve(&p).await?;
    let rejected = || Ok(json!({"status": "rejected", "text": text}));
    if layer.registry.running_turn(&s.runtime_id).is_none() {
        return rejected();
    }
    let steering = layer
        .agent
        .steering()
        .ok_or_else(|| RpcError::new(UNSUPPORTED, "agent does not support steer"))?;
    match steering.push(&s.stored_id, text.clone()) {
        Ok(()) => Ok(json!({"status": "queued", "text": text})),
        // Le tour vient de finir, ou trop de messages attendent : l'app le rejouera.
        Err(SteerError::Closed | SteerError::Full) => rejected(),
        Err(SteerError::Empty | SteerError::TooLarge) => Err(invalid_params("invalid text")),
    }
}

/// `session.redirect {session_id, text}` → `{status: "redirected" | "rejected", text}`.
async fn redirect(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let text = correction_text(&p)?;
    let s = layer.resolve(&p).await?;
    if layer.registry.running_turn(&s.runtime_id).is_none() {
        return Ok(json!({"status": "rejected", "text": text}));
    }
    // Le texte attend AVANT l'arrêt : le tour suivant le joue dès que celui-ci a fini.
    if super::queue::enqueue(&layer, &s.stored_id, &text, false).is_err() {
        return Ok(json!({"status": "rejected", "text": text}));
    }
    layer.set_queued_actor(&s.stored_id, &ctx.identity.login);
    super::session::interrupt_turn(&layer, &s);
    Ok(json!({"status": "redirected", "text": text}))
}

/// `session.branch {session_id, name?, count?}` : copie les `count` premiers messages (tous par
/// défaut) dans une nouvelle session. Réponse comme `session.create`, plus `parent`, `title` et
/// les messages copiés.
async fn branch(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let name = match opt_string(&p, "name")?.filter(|n| !n.trim().is_empty()) {
        Some(n) => Some(validate_title(&n)?),
        None => None,
    };
    let count = match p.get("count") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| invalid_params("count must be a positive integer"))?,
        ),
    };
    let with_files = super::opt_bool(&p, "workspace")?;
    let s = layer.resolve(&p).await?;
    let out = branch_stored(&layer, &s.stored_id, name, count, with_files).await?;
    emit_global(&ctx, "sessions.changed");
    Ok(out)
}

/// Copies a stored session (its first `count` messages; all of them by default) into a new one.
pub(super) async fn branch_stored(
    layer: &Arc<SessionLayer>,
    parent: &str,
    name: Option<String>,
    count: Option<u64>,
    with_files: bool,
) -> Result<Value, RpcError> {
    let parent = SessionId(parent.to_owned());
    let kept: Vec<_> = layer
        .store
        .load_messages(&parent)
        .await
        .map_err(store_error)?
        .into_iter()
        .filter(|m| m.role != Role::System)
        .collect();
    if kept.is_empty() {
        return Err(RpcError::new(
            NOTHING_TO_BRANCH,
            "nothing to branch \u{2014} send a message first",
        ));
    }
    // `count` messages from the start; zero or more than there are: all of them.
    let through = match count {
        Some(n) if n > 0 && (n as usize) < kept.len() => Some(kept[n as usize - 1].id),
        _ => None,
    };
    // The instant of the last message copied: the files are put back as they were then.
    let cut_ms = match through {
        Some(id) => kept.iter().find(|m| m.id == id).map(|m| m.created_at),
        None => None,
    };
    let rec = layer
        .store
        .branch_session(&parent, through, name)
        .await
        .map_err(store_error)?;
    if let Some(code) = layer.code.get() {
        code.fork(&parent.0, &rec.id.0).await;
    }
    let workspace = if with_files {
        Some(super::fork::fork_workspace(layer, &parent.0, &rec, cut_ms).await)
    } else {
        None
    };
    layer.roots.set_cwd(&rec.id.0, rec.cwd.as_deref());
    let runtime = layer
        .registry
        .ensure(&rec.id.0)
        .map_err(|_| RpcError::new(neo_protocol::codes::OVERLOADED, "too many active sessions"))?;
    let copied = layer
        .store
        .load_messages(&rec.id)
        .await
        .map_err(store_error)?;
    let count = copied.iter().filter(|m| m.role != Role::System).count();
    let mut info = created_info(&layer.effective(&rec));
    layer.add_workspace_info(&rec, &mut info).await;
    layer.memory_switch(&rec.id.0, "branch");
    Ok(json!({
        "session_id": runtime.runtime_id,
        "stored_session_id": rec.id.0,
        "title": rec.title.clone().unwrap_or_default(),
        "parent": parent.0,
        "message_count": count,
        "messages": super::session::resume_rows(copied),
        "info": info,
        "workspace": workspace,
    }))
}

/// `session.undo {session_id}` → `{removed}` : supprime le dernier tour (à partir du dernier
/// message de l'utilisateur, les messages cachés exceptés). 4009 pendant un tour.
async fn undo(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let removed = undo_stored(&layer, &s.stored_id).await?;
    if removed > 0 {
        emit_global(&ctx, "sessions.changed");
    }
    Ok(json!({"removed": removed}))
}

/// Removes the last turn of a stored session; how many rows went.
pub(super) async fn undo_stored(layer: &SessionLayer, stored: &str) -> Result<i64, RpcError> {
    // Garde les tours à distance pendant que les lignes disparaissent (lâchée en fin de fonction).
    let _guard = match layer.registry.begin_delete(stored) {
        Ok(g) => g,
        Err(BeginError::Busy) => return Err(RpcError::new(SESSION_BUSY, "session busy")),
        Err(BeginError::Unknown) => return Err(session_not_found()),
    };
    let id = SessionId(stored.to_owned());
    let rows = layer.store.load_messages(&id).await.map_err(store_error)?;
    let last_user = rows
        .iter()
        .rev()
        .find(|m| m.role == Role::User && m.display_kind.as_deref() != Some("hidden"));
    let Some(last_user) = last_user else {
        return Ok(0);
    };
    match layer.store.truncate_from_rank(&id, last_user.rank).await {
        Ok(n) => Ok(n),
        Err(StoreError::NotFound(_)) => Err(session_not_found()),
        Err(e) => Err(store_error(e)),
    }
}
