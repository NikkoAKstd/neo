//! Tâches « à côté » du tour principal que hermex attend : `prompt.btw` (question en passant),
//! `prompt.background` (tour complet en arrière-plan) et `session.control(.read)` (objectif, boucle,
//! battement de cœur d'une session). Formes de `methods_prompt.py` (`_spawn_side_agent`) et de
//! `methods_session_control.py` de hermes-agent ; aucune n'a été essayée avec l'app réelle.
//!
//! `prompt.btw` et `prompt.background` répondent `{task_id}` aussitôt ; le résultat arrive plus
//! tard par l'événement `btw.complete {task_id, question, text}` ou `background.complete
//! {task_id, text}` de la session parente (`text` vaut `error: …` en cas d'échec).
//!
//! Écarts assumés :
//! - `prompt.btw` est UN appel au modèle de la session sur un instantané de la conversation
//!   (messages `user` et `assistant` seulement), sans outil : l'historique n'est pas touché.
//! - `prompt.background` crée une session du même profil et du même modèle, y joue le texte
//!   comme tour complet, SANS humain (les approbations se décident comme pour un run cron) et sans
//!   file de créneaux interactifs. Son `task_id` est l'identifiant de cette session : l'app en
//!   relit les messages. Elle reste dans la liste des sessions (titre `background · …`).
//! - Au plus [`SIDE_TASKS`] tâches de ce genre à la fois, par personne et pour le serveur.
//! - Ce serveur n'a ni objectif, ni boucle, ni battement de cœur : `session.control.read` renvoie
//!   un instantané vide (ce qui masque ces commandes dans l'app) et `session.control` refuse
//!   toute action avec 4004.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::LazyLock;

use neo_core::llm::ChatMessage;
use neo_core::TurnInteraction;
use neo_protocol::{codes, RpcError};
use neo_store::{Role, SessionId, MAX_MESSAGE_BYTES};
use serde_json::{json, Map, Value};
use tokio::sync::oneshot;

use super::limiter::Priority;
use super::prompt::{start_cron_turn, Background};
use super::seat::Seat;
use super::turn::BackgroundTurn;
use super::{handler, params_object, store_error, SessionLayer, Terminal};
use crate::limits::{Full, Limit, Slot, Slots};
use crate::ws::Ctx;

/// Tâches « à côté » simultanées : par personne, et pour tout le serveur.
pub const SIDE_TASKS: Limit = Limit {
    what: "side tasks at once",
    per_person: 8,
    server: 32,
};
/// Longueur des extraits mis dans un titre.
const TITLE_CHARS: usize = 60;
/// `text` manquant (upstream : 4012).
const TEXT_REQUIRED: i64 = 4012;
/// Action de `session.control` absente, inconnue ou interdite (upstream : 4004).
const BAD_ACTION: i64 = 4004;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// The places of [`SIDE_TASKS`] on this server.
static SLOTS: LazyLock<Slots> = LazyLock::new(|| Slots::new(SIDE_TASKS));

/// Une place pour `who`, rendue à la fin de la tâche.
pub(super) fn side_slot(layer: &SessionLayer, who: &str) -> Result<Slot, RpcError> {
    let (slot, near) = SLOTS.acquire(who).map_err(too_many)?;
    layer.warn_limit(near);
    Ok(slot)
}

pub(super) fn too_many(full: Full) -> RpcError {
    RpcError::new(
        codes::OVERLOADED,
        full.message("wait for one of them to finish"),
    )
}

/// Enregistre les méthodes de ce module.
pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("prompt.btw", handler(layer, btw));
    d.register("prompt.background", handler(layer, background));
    d.register("session.control.read", handler(layer, control_read));
    d.register("session.control", handler(layer, control));
}

fn side_text(p: &Map<String, Value>) -> Result<String, RpcError> {
    match p.get("text") {
        Some(Value::String(t))
            if !t.trim().is_empty() && t.len() <= MAX_MESSAGE_BYTES && !t.contains('\0') =>
        {
            Ok(t.clone())
        }
        _ => Err(RpcError::new(TEXT_REQUIRED, "text required")),
    }
}

/// `btw_` suivi de 8 chiffres hexadécimaux, unique pendant la vie du processus.
fn btw_id() -> String {
    let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("btw_{:08x}", (u64::from(t) ^ (n << 20)) as u32)
}

pub(super) fn plain(role: &str, content: String) -> ChatMessage {
    ChatMessage {
        role: role.into(),
        content,
        tool_calls: None,
        tool_call_id: None,
    }
}

/// `prompt.btw {session_id, text}` → `{task_id}` ; réponse par `btw.complete`.
async fn btw(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let question = side_text(&p)?;
    let s = layer.resolve(&p).await?;
    let slot = side_slot(&layer, &ctx.identity.login)?;
    let (model, messages) = side_messages(&layer, &s.stored_id, &question).await?;

    let task_id = btw_id();
    let shutdown = layer.supervisor.turn_token();
    let task = task_id.clone();
    tokio::spawn(async move {
        let _slot = slot;
        let answer = tokio::select! {
            r = layer.agent.complete_text(&model, messages) => r,
            _ = shutdown.cancelled() => Err("shutting down".to_owned()),
        };
        let text = match answer {
            Ok(t) => t,
            Err(_) => "error: the question could not be answered".to_owned(),
        };
        s.broadcast(
            "btw.complete",
            json!({"task_id": task, "question": question, "text": text}),
        );
    });
    Ok(json!({ "task_id": task_id }))
}

/// The model of a stored session, and what a side question sends it.
pub(super) async fn side_messages(
    layer: &SessionLayer,
    stored: &str,
    question: &str,
) -> Result<(String, Vec<ChatMessage>), RpcError> {
    let (rec, mut messages, _) = snapshot(layer, stored).await?;
    messages.push(plain(
        "user",
        format!(
            "Side question, answer it briefly from the conversation above and do not use tools:\n\n{question}"
        ),
    ));
    let allowed = crate::aux_model::session_allowed(
        &layer.store,
        &layer.mcfg(),
        &layer.profiles,
        &rec.id,
        &rec.profile,
    )
    .await;
    if !crate::aux_model::model_allowed(&layer.mcfg(), allowed.as_deref(), &rec.model) {
        return Err(RpcError::new(
            codes::INVALID_PARAMS,
            "the model of this conversation is not allowed for its data",
        ));
    }
    Ok((rec.model, messages))
}

/// A stored session as plain text: its record, the system prompt and the visible exchanges, and the
/// id of its last message.
pub(super) async fn snapshot(
    layer: &SessionLayer,
    stored: &str,
) -> Result<(neo_store::SessionRecord, Vec<ChatMessage>, Option<i64>), RpcError> {
    let id = SessionId(stored.to_owned());
    let rec = layer.store.get_session(&id).await.map_err(store_error)?;
    let rows = layer.store.load_messages(&id).await.map_err(store_error)?;
    let last = rows.last().map(|m| m.id);
    let mut messages = Vec::with_capacity(rows.len() + 2);
    if !rec.system_prompt.trim().is_empty() {
        messages.push(plain("system", rec.system_prompt.clone()));
    }
    for m in rows {
        let role = match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System | Role::Tool => continue,
        };
        if !m.content.trim().is_empty() {
            messages.push(plain(role, m.content));
        }
    }
    Ok((rec, messages, last))
}

/// `prompt.background {session_id, text}` → `{task_id}` ; réponse par `background.complete`.
async fn background(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let text = side_text(&p)?;
    let s = layer.resolve(&p).await?;
    let slot = side_slot(&layer, &ctx.identity.login)?;
    let rec = layer
        .store
        .get_session(&SessionId(s.stored_id.clone()))
        .await
        .map_err(store_error)?;

    // Une session à part, de la même personne, du même profil et du même modèle, dans le même dossier.
    let owner = layer
        .store
        .session_owner(&rec.id)
        .await
        .map_err(store_error)?;
    let child = layer
        .new_session_for(
            owner.as_deref(),
            Some(&rec.profile),
            Some(rec.model.clone()),
            rec.cwd.clone(),
        )
        .await?;
    let task_id = child.id.0.clone();
    let excerpt: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let title: String = format!("background \u{b7} {excerpt}")
        .chars()
        .take(TITLE_CHARS)
        .collect();
    let _ = layer.store.set_title(&child.id, title.trim()).await;
    layer.roots.set_cwd(&task_id, child.cwd.as_deref());

    // Personne ne répond aux approbations : elles se décident comme pour un run cron.
    let unattended = layer.interaction.mark_unattended(&task_id);
    let (done, ended) = oneshot::channel();
    let interaction: Arc<dyn TurnInteraction> = layer.interaction.clone();
    let turn = BackgroundTurn {
        interaction,
        seat: Arc::new(Seat::new(layer.limiter.clone(), Priority::Background)),
        done,
        max_duration: None,
        tap: None,
    };
    match start_cron_turn(
        &layer,
        &task_id,
        &text,
        turn,
        crate::tracing::Why::of("side"),
    )
    .await
    {
        Background::Started => {}
        Background::Busy | Background::Gone => {
            return Err(RpcError::new(
                codes::OVERLOADED,
                "the server cannot start this task now: try again",
            ))
        }
    }

    let shutdown = layer.supervisor.turn_token();
    let task = task_id.clone();
    tokio::spawn(async move {
        let (_slot, _unattended) = (slot, unattended);
        let terminal = tokio::select! {
            r = ended => r.ok(),
            _ = shutdown.cancelled() => None,
        };
        let text = match terminal {
            Some(Terminal::Complete { text, .. }) => text,
            Some(Terminal::Interrupted { .. }) | None => "error: the task was interrupted".into(),
            Some(Terminal::Error(_)) => "error: the task failed".into(),
        };
        s.broadcast(
            "background.complete",
            json!({"task_id": task, "text": text}),
        );
    });
    Ok(json!({ "task_id": task_id }))
}

/// Instantané de contrôle : rien n'est actif (`revision` vide, comme upstream sans état).
fn empty_control() -> Value {
    json!({
        "goal": null,
        "loop": null,
        "heartbeat": null,
        "revision": "",
        "updated_at": null,
    })
}

/// `session.control.read {session_id}` → `{control}`.
async fn control_read(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    layer.resolve(&p).await?;
    Ok(json!({ "control": empty_control() }))
}

/// Actions que `session.control` connaît (upstream : `_VALID_ACTIONS`).
const ACTIONS: [&str; 13] = [
    "goal.pause",
    "goal.resume",
    "goal.clear",
    "goal.unwait",
    "loop.pause",
    "loop.resume",
    "loop.stop",
    "subgoal.add",
    "subgoal.remove",
    "subgoal.clear",
    "heartbeat.pause",
    "heartbeat.resume",
    "heartbeat.clear",
];

/// `session.control {session_id, action, args?}` : les contrôles de contrôle sont validés comme
/// upstream (4004), mais il n'y a rien à piloter : toute action valide est refusée.
async fn control(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let action = match p.get("action") {
        Some(Value::String(a)) if !a.trim().is_empty() => a.trim().to_owned(),
        _ => return Err(RpcError::new(BAD_ACTION, "action is required")),
    };
    if action.starts_with("goal.gate") {
        return Err(RpcError::new(
            BAD_ACTION,
            "gate actions are not allowed through session.control",
        ));
    }
    if !ACTIONS.contains(&action.as_str()) {
        return Err(RpcError::new(
            BAD_ACTION,
            format!("unknown action: {action}"),
        ));
    }
    if p.get("args").is_some_and(|a| !a.is_object()) {
        return Err(RpcError::new(BAD_ACTION, "args must be an object"));
    }
    layer.resolve(&p).await?;
    Err(RpcError::new(
        BAD_ACTION,
        "goals, loops and heartbeats are not available on this server",
    ))
}
