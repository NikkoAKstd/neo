//! Cycle de vie des sessions que hermex attend en plus de `session.create|resume|list` :
//! `session.delete|most_recent|active_list|close|cwd.set|events.since`, `approval.pending` et
//! `request.answer`. Formes de `tui_gateway/methods_session.py` et `methods_prompt.py`
//! (hermes-agent) ; rien n'est enregistré ici, aucune n'a été essayée avec l'app réelle.
//!
//! Écarts assumés :
//! - `session.events.since` n'a pas de tampon de rejeu : il répond `events: []` et `truncated`
//!   dès que des événements ont été manqués (`last_seen` < `latest_seq`), ce qui renvoie l'app
//!   vers un `session.resume` (elle relit l'état complet, y compris le tour en cours).
//! - `session.active_list` ne liste que les sessions dont un tour tourne : les autres sont
//!   `idle`, et l'app ne distingue pas une session absente d'une session au repos.
//! - `session.close` ne sait pas détruire un runtime en cours de tour : il l'interrompt.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use neo_protocol::{RpcError, RpcId};
use neo_store::{ArchivedFilter, SessionId, SessionOrder, SessionQuery, SourceFilter, StoreError};
use serde_json::{json, Value};

use super::approvals;
use super::events::emit_global;
use super::registry::BeginError;
use super::{
    handler, invalid_params, opt_string, params_object, session_not_found, store_error,
    SessionLayer,
};
use crate::clock::ms_to_secs as secs;
use crate::ws::Ctx;

/// Code de `session.delete` refusé parce que la session est active (upstream : 4023).
const ACTIVE_SESSION: i64 = 4023;
/// Code de `session.cwd.set` sans `cwd` (upstream : 4016) ou sur une session occupée (4009).
const CWD_REQUIRED: i64 = 4016;
const SESSION_BUSY: i64 = 4009;
/// Sessions lues pour trouver la plus récente « humaine » (les exécutions planifiées sont sautées).
const MOST_RECENT_SCAN: u32 = 50;

/// Enregistre les méthodes de ce module.
pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("session.delete", handler(layer, delete));
    d.register("session.most_recent", handler(layer, most_recent));
    d.register("session.active_list", handler(layer, active_list));
    d.register("session.close", handler(layer, close));
    d.register("session.cwd.set", handler(layer, cwd_set));
    d.register("session.events.since", handler(layer, events_since));
    d.register("approval.pending", handler(layer, approval_pending));
    d.register("request.answer", handler(layer, request_answer));
}

/// `session.delete {session_id (clé stockée), profile?}` → `{deleted}`.
pub(super) async fn delete(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = opt_string(&p, "session_id")?
        .filter(|s| !s.is_empty() && s.len() <= super::MAX_ID_BYTES)
        .ok_or_else(|| invalid_params("session_id required"))?;
    match delete_stored_session(&layer, &id).await {
        Ok(()) => {
            emit_global(&ctx, "sessions.changed");
            Ok(json!({ "deleted": id }))
        }
        Err(DeleteFailure::Busy) => Err(RpcError::new(
            ACTIVE_SESSION,
            "cannot delete an active session",
        )),
        Err(DeleteFailure::Held) => Err(RpcError::new(ACTIVE_SESSION, crate::governance::HELD)),
        Err(DeleteFailure::NotFound) => Err(session_not_found()),
        Err(DeleteFailure::Storage(e)) => Err(store_error(e)),
    }
}

/// Pourquoi une session ne se supprime pas.
pub(super) enum DeleteFailure {
    /// The owner is under a hold.
    Held,
    /// Un tour (ou une autre suppression) la possède.
    Busy,
    NotFound,
    Storage(StoreError),
}

/// Supprime une session (id stocké) et ses lignes. Un tour en cours (ou une suppression en cours)
/// possède la session : refusé. La garde empêche aussi un tour de démarrer pendant que les lignes
/// disparaissent.
pub(super) async fn delete_stored_session(
    layer: &SessionLayer,
    id: &str,
) -> Result<(), DeleteFailure> {
    if let Some(g) = layer.governance.get() {
        if g.held_session(id).await {
            return Err(DeleteFailure::Held);
        }
    }
    let guard = match layer.registry.begin_delete(id) {
        Ok(g) => g,
        Err(BeginError::Busy | BeginError::Unknown) => return Err(DeleteFailure::Busy),
    };
    layer.prompt_queue.clear(id);
    layer.compares.forget(id);
    let sid = SessionId(id.to_owned());
    let rec = match layer.store.get_session(&sid).await {
        Ok(rec) => rec,
        Err(StoreError::NotFound(_)) => return Err(DeleteFailure::NotFound),
        Err(e) => return Err(DeleteFailure::Storage(e)),
    };
    let had_tools =
        serde_json::from_str::<Vec<String>>(&rec.tools_json).map_or(true, |v| !v.is_empty());
    match layer.store.delete_session(&sid).await {
        Ok(()) => {
            guard.commit();
            layer.agent.forget_session(id);
            layer.drop_deleted_workspace(id, had_tools).await;
            Ok(())
        }
        Err(StoreError::NotFound(_)) => Err(DeleteFailure::NotFound),
        Err(e) => Err(DeleteFailure::Storage(e)),
    }
}

/// `session.most_recent {profile?}` → `{session_id, title, started_at, source}` ou
/// `{session_id: null}`. Les sessions planifiées (`cron`) ne comptent pas.
pub(super) async fn most_recent(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = match opt_string(&p, "profile")?.as_deref().map(str::trim) {
        None | Some("") | Some("all") => None,
        Some(name) => Some(layer.choose_profile(Some(name))?.name),
    };
    let rows = layer
        .store
        .session_page_for_profile(
            SessionQuery {
                limit: MOST_RECENT_SCAN,
                offset: 0,
                min_messages: 0,
                archived: ArchivedFilter::Exclude,
                order: SessionOrder::Recent,
            },
            &SourceFilter::default(),
            profile.as_deref(),
        )
        .await
        .map_err(store_error)?
        .rows;
    Ok(match rows.into_iter().find(|s| s.source != "cron") {
        Some(s) => json!({
            "session_id": s.id.0,
            "title": s.title.unwrap_or_default(),
            "started_at": secs(s.created_at),
            "source": s.source,
        }),
        None => json!({ "session_id": null }),
    })
}

/// `session.active_list {profile?}` → `{sessions: [...]}` : les sessions dont un tour tourne.
///
/// `status` : `running`, ou `waiting` quand une carte attend une réponse ; `waiting_for` dit alors laquelle
/// (`approval`, `clarify`). `profile`, `tool` (l'outil en cours, ou `null`) et `helpers` (ses sous-agents au
/// travail) servent au bureau de la WebUI. Avec le cloisonnement (entreprise), un login ne voit que les siennes.
pub(super) async fn active_list(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let current = opt_string(&p, "current_session_id")?.unwrap_or_default();
    let mut rows = Vec::new();
    let helpers: std::collections::HashMap<String, usize> = layer
        .subagents
        .as_ref()
        .map(|s| s.running_by_parent().into_iter().collect())
        .unwrap_or_default();
    for (session, turn) in layer.registry.running_turns() {
        if let Some(g) = layer.governance.get() {
            let login = &ctx.identity.login;
            if !g
                .can_access_session(login, ctx.state.role(), &session.stored_id)
                .await
            {
                continue;
            }
        }
        let snap = turn.inflight.snapshot();
        let rec = layer
            .store
            .get_session(&SessionId(session.stored_id.clone()))
            .await
            .ok();
        let source = layer
            .store
            .session_source(&SessionId(session.stored_id.clone()))
            .await
            .ok();
        let preview: String = snap
            .assistant
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(160)
            .collect();
        let title = rec
            .as_ref()
            .and_then(|r| r.title.clone())
            .unwrap_or_default();
        // A room member works in a hidden session: name the room, the only place where its card is answered.
        let room = match title.strip_prefix("Group: ") {
            Some(id) => layer.store.get_room(id, false).await.ok(),
            None => None,
        };
        let mut row = json!({
            "current": session.runtime_id == current,
            "id": session.runtime_id,
            "last_active": turn.started_at,
            "helpers": helpers.get(&session.stored_id).copied().unwrap_or(0),
            "message_count": 0,
            "profile": rec.as_ref().map(|r| r.profile.clone()),
            "tool": turn.inflight.tool(),
            "model": rec.as_ref().map(|r| r.model.clone()).unwrap_or_default(),
            "preview": preview,
            "session_key": session.stored_id,
            // Oracle' own conversation (`oracle`) is not opened in the chat.
            "source": source,
            "started_at": turn.started_at,
            "waiting_for": snap.cards.first().map(|c| c.method),
            "status": if snap.cards.is_empty() { "running" } else { "waiting" },
            "title": title,
        });
        if let Some(r) = room {
            row["room"] = json!({"id": r.room_id, "name": r.name});
        }
        rows.push(row);
    }
    Ok(json!({ "sessions": rows }))
}

/// `session.close {session_id (runtime)}` → `{closed, messages: []}`.
pub(super) async fn close(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = opt_string(&p, "session_id")?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid_params("invalid session_id"))?;
    let Some(s) = layer.registry.get_runtime(&id) else {
        return Ok(json!({ "closed": false, "messages": [] }));
    };
    layer.prompt_queue.clear(&s.stored_id);
    // Un tour en cours est interrompu (les cartes ouvertes retirées d'abord, comme
    // `session.interrupt`) ; l'entrée du registre part dès que la session est au repos.
    if let Some(turn) = layer.registry.running_turn(&s.runtime_id) {
        approvals::withdraw_all(&s, &turn.inflight, "interrupted");
        layer.registry.interrupt(&s.runtime_id);
    } else {
        layer.registry.forget_idle(&s.stored_id);
    }
    Ok(json!({ "closed": true, "messages": [] }))
}

/// `session.cwd.set {session_id, cwd}` → `{cwd}`. Refusé pendant un tour.
pub(super) async fn cwd_set(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let cwd = opt_string(&p, "cwd")?
        .map(|c| c.trim().to_owned())
        .filter(|c| !c.is_empty())
        .ok_or_else(|| RpcError::new(CWD_REQUIRED, "cwd required"))?;
    let s = layer.resolve(&p).await?;
    if layer.registry.running_turn(&s.runtime_id).is_some() {
        return Err(RpcError::new(SESSION_BUSY, "session busy"));
    }
    let stored = SessionId(s.stored_id);
    layer
        .store
        .set_session_cwd(&stored, Some(&cwd))
        .await
        .map_err(store_error)?;
    let moved = layer
        .store
        .get_session(&stored)
        .await
        .map_err(store_error)?
        .cwd
        .unwrap_or(cwd);
    layer.roots.set_cwd(&stored.0, Some(&moved));
    emit_global(&ctx, "sessions.changed");
    Ok(json!({ "cwd": moved }))
}

/// `session.events.since {session_id (runtime), last_seen}`. Sans tampon de rejeu : voir l'en-tête.
pub(super) async fn events_since(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let last_seen = match p.get("last_seen") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| invalid_params("last_seen must be an integer"))?,
    };
    let s = layer.resolve(&p).await?;
    let latest = s.seq.load(Ordering::SeqCst);
    let open: Vec<Value> = open_cards(&layer, &s.runtime_id)
        .iter()
        .map(|c| json!({"id": c.id, "method": c.method, "params": c.params}))
        .collect();
    Ok(json!({
        "events": [],
        "latest_seq": latest,
        "truncated": last_seen < latest,
        "count": 0,
        "epoch": &*ctx.replay_epoch(),
        "open_requests": open,
    }))
}

/// Cartes ouvertes d'une session : celles du tour en cours, puis celles des sous-agents.
pub(super) fn open_cards(layer: &SessionLayer, runtime_id: &str) -> Vec<approvals::OpenCard> {
    let mut cards = layer
        .registry
        .running_turn(runtime_id)
        .map(|t| t.inflight.snapshot().cards)
        .unwrap_or_default();
    if let Some(bg) = layer.registry.background(runtime_id) {
        for c in bg.snapshot().cards {
            if !cards.iter().any(|k| k.id == c.id) {
                cards.push(c);
            }
        }
    }
    cards
}

/// `approval.pending {session_id (runtime)}` → `{approvals: [...]}` : les approbations en attente.
pub(super) async fn approval_pending(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let approvals: Vec<Value> = open_cards(&layer, &s.runtime_id)
        .into_iter()
        .filter(|c| c.method == "approval")
        .map(|c| {
            let mut v = c.params;
            if let Some(m) = v.as_object_mut() {
                m.remove("session_id");
            }
            v
        })
        .collect();
    Ok(json!({ "approvals": approvals }))
}

/// `request.answer {id (srq-…), result}` → `{status: "ok" | "expired"}` : répond à une carte du
/// serveur par une requête plutôt que par une trame de réponse.
pub(super) async fn request_answer(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let id = opt_string(&p, "id")?.filter(|s| !s.is_empty());
    let result = p.get("result").filter(|r| r.is_object());
    let (Some(id), Some(result)) = (id, result) else {
        return Err(RpcError::new(4002, "id and an object result required"));
    };
    let answered = approvals::answer_request(&layer, &ctx, &RpcId::Str(id), result).await;
    Ok(json!({ "status": if answered { "ok" } else { "expired" } }))
}
