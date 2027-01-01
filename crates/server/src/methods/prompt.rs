//! `prompt.submit` -> `{status:"streaming", user_row_id}` (recorded:
//! `session_create_prompt_stream.jsonl:8`), then the turn streams events.
//!
//! Observable behaviour under load: the response is immediate. When two
//! turns already run process-wide, the new turn's task waits for a slot
//! before its first event (`session.info`, `message.start`); it is
//! cancelled by `session.interrupt` or by server shutdown (NOT by the
//! submitting connection closing: the turn belongs to the session), and then
//! ends with a single interrupt frame. The session counts as busy while it
//! waits. The submitting connection becomes the first sink of the session.
//!
//! Order of steps: refuse unsupported params -> `begin_turn` (guard held) ->
//! phantom check against the store -> `reserve` room for the turn (`tools.max_waiting_turns`) -> persist the
//! user row -> attach the submitter -> `send` through the reserved permit.

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use neo_store::{NewMessage, Role, SessionId, MAX_MESSAGE_BYTES};
use serde_json::{json, Value};

use super::limiter::Priority;
use super::registry::BeginError;
use super::turn::{self, TurnSpec};
use super::{invalid_params, params_object, session_not_found, store_error, SessionLayer};
use crate::stats::OVERLOADED_MESSAGE;
use crate::tracing::Why;
use crate::ws::{Ctx, SpawnError};

/// Said when `tools.max_waiting_turns` is reached; nothing is written.
const OWN_WAITING: &str =
    "you already have as many messages waiting for an answer as one person may: send this one once one is answered";
const TOO_MANY_WAITING: &str =
    "the server is busy: too many messages already wait for an answer, send yours again in a moment";

fn validate_text(p: &serde_json::Map<String, Value>) -> Result<String, RpcError> {
    let text = match p.get("text") {
        Some(Value::String(t)) => t,
        _ => return Err(invalid_params("invalid text")),
    };
    if text.trim().is_empty() || text.len() > MAX_MESSAGE_BYTES || text.contains('\0') {
        return Err(invalid_params("invalid text"));
    }
    Ok(text.clone())
}

/// `prompt.submit` keys this server cannot honour (`queued` is honoured: see [`super::queue`]). Refused up front, before
/// anything is reserved or written, in the shape the app recognises
/// (`RpcError.refusesUnknownParam`, HermesClient.swift:206-209: code 4000 and
/// a message holding "invalid params" and the key; text of
/// tui_gateway/contracts/registry.py:148-150). Shape taken from the app
/// (static), not recorded. `queued` is refused only when `true`; the
/// truncation keys (`_TRUNCATION_PARAMS`, methods_prompt.py:710) when present
/// and not `null`.
///
/// Every OTHER key is accepted and ignored: `surface`, `title_preview`,
/// `voice_turn`, `voice_context`, `prompt_id`, `submission_id`, `profile`,
/// `hidden`, `attachments`, `interrupted`, `rebind_survivor_row_ids`, and any
/// unknown one. `display_kind` is honoured only as the exact string `"hidden"`.
const REFUSED_WHEN_PRESENT: [&str; 3] = [
    "truncate_before_user_ordinal",
    "truncate_before_row_id",
    "truncate_before_message_id",
];

fn refuse_unsupported(p: &serde_json::Map<String, Value>) -> Result<(), RpcError> {
    let key = REFUSED_WHEN_PRESENT
        .iter()
        .find(|k| p.get(**k).is_some_and(|v| !v.is_null()));
    match key {
        // Only our own fixed key name is ever echoed.
        Some(k) => Err(RpcError::new(
            codes::CONTRACT_REFUSAL,
            format!(
                "invalid params for prompt.submit: {k}: Extra inputs are not permitted \u{2014} the client and the Neo backend are out of sync (different versions); run `neo update` and restart both"
            ),
        )),
        None => Ok(()),
    }
}

pub(super) async fn submit(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    // `submission_id`, `attachments` and the other authority fields are ignored.
    let p = params_object(&params)?;
    refuse_unsupported(&p)?;
    let text = validate_text(&p)?;
    let hidden = p.get("display_kind") == Some(&Value::String("hidden".into()));

    // Memory watchdog: above the limit, drop the idle caches and refuse.
    if layer.watchdog.over_limit() {
        layer.log_watchdog_refusal();
        if let Some(g) = layer.governance.get() {
            g.metrics.refused(true);
        }
        layer.registry.evict_idle();
        return Err(RpcError::new(codes::OVERLOADED, OVERLOADED_MESSAGE));
    }
    let session = layer.resolve(&p).await?;
    // `/nom-de-skill [instruction]` : le tour reçoit le contenu du skill (commandes slash de skills).
    let text = super::slash::expand_message(&layer, &session.stored_id, &text)
        .await
        .unwrap_or(text);

    // A restart waits: the message is kept on disk and handled after it.
    if let Some(m) = layer.maintenance.get().filter(|m| m.draining()) {
        let kept = m.hold(crate::maintenance::Held {
            session: session.stored_id.clone(),
            text,
            hidden,
            login: ctx.identity.login.clone(),
        });
        if !kept {
            return Err(RpcError::new(
                codes::OVERLOADED,
                "neo is about to restart: send your message again in a moment",
            ));
        }
        session.sinks.attach(ctx.emitter());
        return Ok(json!({"status": "held"}));
    }

    // One turn per session: refused at once, never interleaved. The turn's
    // token descends from the server shutdown token, not from the connection.
    // `queued: true` (the client's own queue drain): behind a running turn, or behind a message
    // already waiting (order is kept), the text waits in the session's slot and runs after it.
    let queued = p.get("queued") == Some(&Value::Bool(true));
    if queued && layer.prompt_queue.pending(&session.stored_id).is_some() {
        return enqueue_prompt(&layer, &ctx, &session, &text, hidden);
    }
    let guard = match layer.registry.begin_turn(
        &session.runtime_id,
        layer.supervisor.turn_token(),
        text.clone(),
    ) {
        Ok(g) => g,
        Err(BeginError::Busy) if queued => {
            return enqueue_prompt(&layer, &ctx, &session, &text, hidden);
        }
        Err(BeginError::Busy) => return Err(RpcError::new(codes::SESSION_BUSY, "session busy")),
        Err(BeginError::Unknown) => return Err(session_not_found()),
    };

    // A runtime id registered before its session was deleted (REST DELETE)
    // is a ghost: end cleanly with the lost-session error, running state
    // released and the entry forgotten, instead of failing inside the turn.
    let stored = SessionId(session.stored_id.clone());
    if matches!(
        layer.store.get_session(&stored).await,
        Err(neo_store::StoreError::NotFound(_))
    ) {
        drop(guard);
        layer.registry.forget_idle(&session.stored_id);
        return Err(session_not_found());
    }

    // One person's waiting messages may have their own bound (`tools.max_waiting_per_person`).
    let most = layer.root_config.tools.max_waiting_per_person;
    if most > 0 {
        if let Ok(Some(owner)) = layer.store.session_owner(&stored).await {
            if layer.limiter.waiting_of(&owner) >= most {
                if let Some(g) = layer.governance.get() {
                    g.metrics.refused(false);
                }
                return Err(RpcError::new(codes::OVERLOADED, OWN_WAITING));
            }
        }
    }

    // Room for the turn is reserved BEFORE anything is written: a refused
    // spawn (queue full, loop not driven) leaves no orphan user row. The
    // permit is dropped (capacity returned) on every early return below.
    let permit = layer
        .supervisor
        .reserve(Priority::Interactive)
        .map_err(|e| match e {
            SpawnError::Full => {
                if let Some(g) = layer.governance.get() {
                    g.metrics.refused(false);
                }
                RpcError::new(codes::OVERLOADED, TOO_MANY_WAITING)
            }
            SpawnError::Closed => RpcError::new(codes::INTERNAL, "server shutting down"),
        })?;

    // The user message is persisted HERE, before the turn exists, so its
    // global id is known for the response (the guard keeps the session to
    // this turn, nothing else can append meanwhile). A persistence error
    // releases the guard (dropped on return) and starts no turn.
    let user_row_id = match layer
        .store
        .append_message(
            &stored,
            NewMessage {
                role: Role::User,
                content: text.clone(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: hidden.then(|| "hidden".to_owned()),
            },
        )
        .await
    {
        Ok(row) => row.id,
        Err(neo_store::StoreError::NotFound(_)) => {
            // Deleted between the check above and now: same as a ghost.
            drop(guard);
            layer.registry.forget_idle(&session.stored_id);
            return Err(session_not_found());
        }
        Err(e) => return Err(store_error(e)),
    };

    // The submitting connection is the first sink of the session.
    session.sinks.attach(ctx.emitter());
    layer.set_turn_actor(&session.stored_id, Some(&ctx.identity.login));

    let spec = TurnSpec {
        layer: layer.clone(),
        session,
        text,
        user_row_id,
        hidden,
        guard,
        response_sent: Box::pin(ctx.response_sent()),
        background: None,
        why: Why::default(),
    };
    // Owned by the server's supervisor: survives the connection. Infallible:
    // the slot was reserved above.
    permit.send(Box::pin(turn::run(spec)));
    Ok(json!({"status": "streaming", "user_row_id": user_row_id}))
}

/// Queues `text` behind the running turn; the submitting connection is attached so that it sees the
/// turn that plays it.
fn enqueue_prompt(
    layer: &Arc<SessionLayer>,
    ctx: &Ctx,
    session: &super::registry::SessionRef,
    text: &str,
    hidden: bool,
) -> Result<Value, RpcError> {
    super::queue::enqueue(layer, &session.stored_id, text, hidden).map_err(|_| {
        RpcError::new(
            codes::OVERLOADED,
            "too much text already waits in this conversation: send it once the current answer ends",
        )
    })?;
    session.sinks.attach(ctx.emitter());
    layer.set_queued_actor(&session.stored_id, &ctx.identity.login);
    Ok(json!({"status": "queued"}))
}

/// How starting a turn without a client went.
pub(crate) enum Background {
    Started,
    /// A turn runs for the session, or the server is full or short of memory for a moment: try again.
    Busy,
    /// The session is gone, or the server is stopping: give up.
    Gone,
}

/// Starts a turn of `stored` whose prompt is `text`, persisted as a HIDDEN
/// `user` row (the user did not type it), the way `prompt.submit` does
/// (same guard, same supervisor, same frames to the attached connections;
/// no response to wait for).
async fn start_hidden_turn(
    layer: &Arc<SessionLayer>,
    stored: &str,
    text: &str,
    why: Why,
) -> Background {
    start_turn_without_client(layer, stored, text, true, None, why).await
}

/// Starts the turn of a cron run: like a hidden turn, but its prompt row is
/// visible (recorded: the wrapped prompt is the session's first `user`
/// message) and the turn runs as `background` says.
pub(crate) async fn start_cron_turn(
    layer: &Arc<SessionLayer>,
    stored: &str,
    text: &str,
    background: super::turn::BackgroundTurn,
    why: Why,
) -> Background {
    start_turn_without_client(layer, stored, text, false, Some(background), why).await
}

/// Starts a turn of `stored` whose prompt row is VISIBLE (Oracle's reports, brief and night pass): no
/// client, the layer's own interaction.
pub(crate) async fn start_visible_turn(
    layer: &Arc<SessionLayer>,
    stored: &str,
    text: &str,
) -> Background {
    start_turn_without_client(layer, stored, text, false, None, Why::of("follow_up")).await
}

pub(super) async fn start_turn_without_client(
    layer: &Arc<SessionLayer>,
    stored: &str,
    text: &str,
    hidden: bool,
    background: Option<super::turn::BackgroundTurn>,
    why: Why,
) -> Background {
    let now = Box::pin(async {});
    start_turn(layer, stored, text, hidden, background, why, now).await
}

/// [`start_turn_without_client`], the turn waiting for `response_sent` before its first event.
pub(super) async fn start_turn(
    layer: &Arc<SessionLayer>,
    stored: &str,
    text: &str,
    hidden: bool,
    background: Option<super::turn::BackgroundTurn>,
    why: Why,
    response_sent: futures::future::BoxFuture<'static, ()>,
) -> Background {
    if layer.watchdog.over_limit() {
        layer.log_watchdog_refusal();
        return Background::Busy;
    }
    let Ok(session) = layer.registry.ensure(stored) else {
        return Background::Busy;
    };
    let guard = match layer.registry.begin_turn(
        &session.runtime_id,
        layer.supervisor.turn_token(),
        text.to_owned(),
    ) {
        Ok(g) => g,
        Err(BeginError::Busy) => return Background::Busy,
        Err(BeginError::Unknown) => return Background::Busy,
    };
    let id = SessionId(stored.to_owned());
    let class = match background {
        Some(_) => Priority::Background,
        None => Priority::Interactive,
    };
    let permit = match layer.supervisor.reserve(class) {
        Ok(p) => p,
        Err(SpawnError::Full) => return Background::Busy,
        Err(SpawnError::Closed) => return Background::Gone,
    };
    let user_row_id = match layer
        .store
        .append_message(
            &id,
            NewMessage {
                role: Role::User,
                content: text.to_owned(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: hidden.then(|| "hidden".to_owned()),
            },
        )
        .await
    {
        Ok(row) => row.id,
        Err(_) => {
            drop(guard);
            layer.registry.forget_idle(stored);
            return Background::Gone;
        }
    };
    let spec = TurnSpec {
        layer: layer.clone(),
        session,
        text: text.to_owned(),
        user_row_id,
        hidden,
        guard,
        response_sent,
        background,
        why,
    };
    permit.send(Box::pin(turn::run(spec)));
    Background::Started
}

/// Delivers `text` to the parent session `stored` as a new turn (the
/// results of its sub-agents, see `crate::subagents`): waits until the
/// session is idle (at most `wait`; server shutdown gives up), then starts
/// the turn. Gives up when the session is gone, and when `cancel` fires
/// (`session.interrupt` of the parent), checked right before each start.
/// `false`: the text is still to be delivered (server shutdown, session busy or gone).
pub async fn deliver_to_parent(
    layer: Arc<SessionLayer>,
    stored: String,
    text: String,
    why: Why,
    wait: std::time::Duration,
    cancel: tokio_util::sync::CancellationToken,
) -> bool {
    let idle = layer.registry.idle_signal();
    let shutdown = layer.supervisor.turn_token();
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let notified = idle.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if cancel.is_cancelled() {
            return true;
        }
        if shutdown.is_cancelled() {
            return false;
        }
        // Neither loses the results: a server that starts, or that is short of memory for a moment.
        let ready = layer.supervisor.is_running() && !layer.watchdog.over_limit();
        let started = match ready {
            true => start_hidden_turn(&layer, &stored, &text, why.clone()).await,
            false => Background::Busy,
        };
        match started {
            Background::Started => return true,
            Background::Gone => {
                layer.log.warn(&format!(
                    "subagent results not delivered session={stored} (session gone)"
                ));
                return false;
            }
            Background::Busy => {}
        }
        tokio::select! {
            _ = &mut notified => {}
            // A missed wake-up (eviction, a delete) is retried anyway.
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
            _ = shutdown.cancelled() => return false,
            _ = cancel.cancelled() => return true,
            _ = tokio::time::sleep_until(deadline) => {
                layer.log.warn(&format!(
                    "subagent results not delivered session={stored} (session busy)"
                ));
                return false;
            }
        }
    }
}
