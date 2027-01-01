//! The turn driver: runs one `Agent::run_turn_persisted` in a task owned by the server's
//! `TurnSupervisor` (the turn belongs to the session, not to the connection
//! that submitted it) and turns its events into wire frames, sent to every
//! connection attached to the session (`SessionRegistry::broadcast`; none
//! attached means the frame is dropped).
//!
//! Frame order for a turn (recorded order, stream.jsonl:8-25):
//! response to `prompt.submit` (awaited through `Ctx::response_sent`),
//! `session.info {running:true}`, `message.start`, `session.title` (first
//! turn of an untitled session), `reasoning.delta`/`message.delta`* and, per
//! tool call, `tool.generating`, `tool.start`, its card if any (`srq-…`
//! request, `request.cancel` once answered) and `tool.complete`, then
//! exactly ONE terminal (`message.complete` or `error`), `session.info
//! {running:false}`, `sessions.changed`.
//!
//! The terminal is sent after `run_turn` returned and after the session's
//! running state and the turn slot were released, so a client that reacts to
//! it by submitting again is never refused as busy. It comes from the event
//! stream when present and from the return value otherwise (see
//! [`resolve_terminal`]).
//!
//! A turn that runs past the layer's maximum duration is cancelled; the core
//! persists the partial reply as interrupted and the terminal is an `error`
//! with the fixed [`TURN_TIMEOUT_MESSAGE`].

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Instant;

use futures::future::BoxFuture;
use futures::FutureExt;
use neo_core::trace::{ActiveSpan, SpanKind, SpanStatus, TraceScope};
use neo_core::{AgentEvent, TurnInteraction, TurnOutcome};
use neo_store::{NewMessage, Role, SessionId};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::approvals;
use super::events::{
    error_cause, error_class, global_frame, resolve_terminal, tool_complete_payload, EventMapper,
    Mapped, Terminal, TurnEnd, TurnFacts, TURN_TIMEOUT_MESSAGE,
};
use super::inflight::Inflight;
use super::limiter::Priority;
use super::registry::{RunGuard, SessionRef};
use super::seat::Seat;
use super::SessionLayer;

/// Core events buffered between `run_turn` and the frame writer.
const EVENT_BUFFER: usize = 16;
/// Longest auto-generated session title, in characters.
pub const AUTO_TITLE_CHARS: usize = 50;

/// Everything a turn task owns. The guard (and the permit, once acquired
/// inside the task) are released when the task ends, whatever the exit path.
pub struct TurnSpec {
    pub layer: Arc<SessionLayer>,
    pub session: SessionRef,
    pub text: String,
    /// Global id of the user message, persisted by `prompt.submit` before the
    /// turn was spawned.
    pub user_row_id: i64,
    /// A `display_kind:"hidden"` prompt: it never titles the session.
    pub hidden: bool,
    /// Carries the turn's cancel token, id and in-flight state.
    pub guard: RunGuard,
    pub response_sent: BoxFuture<'static, ()>,
    /// A scheduled run's turn (`None`: an ordinary turn).
    pub background: Option<BackgroundTurn>,
    /// Why it starts, and what it goes on with (for its trace).
    pub why: crate::tracing::Why,
}

/// What a cron run's turn does differently: it waits for a
/// [`Priority::Background`] slot, which it takes in `seat`, asks through
/// `interaction`, and reports its terminal on `done`.
pub struct BackgroundTurn {
    pub interaction: Arc<dyn TurnInteraction>,
    pub seat: Arc<Seat>,
    pub done: oneshot::Sender<Terminal>,
    /// Longest the turn runs (`None`: the layer's maximum). A Kanban worker has its own bound.
    pub max_duration: Option<std::time::Duration>,
    /// Who reads the answer while it is written (the API).
    pub tap: Option<mpsc::UnboundedSender<Tap>>,
}

/// What a [`BackgroundTurn::tap`] receives. Closed when the turn ends.
#[derive(Debug, PartialEq, Eq)]
pub enum Tap {
    Text(String),
    /// A tool starts: what comes next is another piece of the answer.
    Tool,
}

/// Sends the session's events to the connections attached to it, stamped
/// with the session's `seq`.
struct Out {
    layer: Arc<SessionLayer>,
    session: SessionRef,
}

impl Out {
    fn event(&self, kind: &str, payload: Value) {
        // Through the handle the turn holds, never a registry lookup: the
        // entry may be evicted once the turn is idle. A sink whose queue is
        // full is detached (and its connection closed with 1013); the turn
        // itself goes on.
        self.session.broadcast(kind, payload);
    }

    /// A `message.delta`: recorded in the in-flight state and sent in one
    /// critical section (see [`SessionRef::broadcast_streamed`]).
    fn delta(&self, payload: Value, inflight: &Inflight, text: &str) {
        self.session
            .broadcast_streamed("message.delta", payload, inflight, text);
    }

    fn global(&self, kind: &str) {
        self.session.broadcast_frame(&global_frame(kind));
    }
}

/// Title derived from the first message: whitespace collapsed, cut to
/// [`AUTO_TITLE_CHARS`] characters on a character boundary. `None` if blank.
pub fn auto_title(text: &str) -> Option<String> {
    let collapsed = neo_extensions::commands::typed(text)
        .0
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = collapsed.chars().take(AUTO_TITLE_CHARS).collect();
    let cut = cut.trim_end().to_owned();
    (!cut.is_empty()).then_some(cut)
}

struct Collected {
    terminal: Option<Terminal>,
    streamed: String,
    /// Tool calls the turn completed (the skill review counts them).
    tool_calls: u32,
    /// Those that answered with an error (metrics).
    tool_errors: u32,
}

/// A `tool.start` not yet followed by its `tool.complete`.
struct OpenTool {
    tool_id: String,
    name: String,
    args: Value,
    since: Instant,
    /// Its span, when the harness that runs the tool records none itself.
    span: Option<ActiveSpan>,
}

/// Mapping state of the collector.
struct Collector<'a> {
    em: &'a Out,
    mapper: EventMapper,
    inflight: &'a Inflight,
    title: Option<String>,
    first_message: String,
    terminal: Option<Terminal>,
    open_tools: Vec<OpenTool>,
    /// `(tool_id, srq id, description)` of each approval card published.
    card_tools: Vec<(String, String, String)>,
    /// The turn's cancel token (an interrupted call says so).
    cancel: &'a CancellationToken,
    tool_calls: u32,
    tool_errors: u32,
    /// The trace of a turn an external harness runs: its tool calls are recorded from its events.
    trace: Option<TraceScope>,
    tap: Option<mpsc::UnboundedSender<Tap>>,
}

impl Collector<'_> {
    /// Hands `t` to who reads the answer live. Never waits: at worst the whole answer is in the queue.
    fn tapped(&self, t: Tap) {
        if let Some(tap) = &self.tap {
            let _ = tap.send(t);
        }
    }

    /// The last tool started and not finished; the tool a `tool_call` runs, not the bridge.
    fn show_tool(&self) {
        let name = self
            .open_tools
            .last()
            .map(|t| match t.args["name"].as_str() {
                Some(inner) if t.name == crate::agent_tools::TOOL_CALL => {
                    inner.trim().chars().take(128).collect()
                }
                _ => t.name.clone(),
            });
        self.inflight.set_tool(name);
    }

    async fn handle(&mut self, ev: AgentEvent) {
        if self.terminal.is_some() {
            return; // exactly one terminal: later events are dropped
        }
        match &ev {
            AgentEvent::ToolStart {
                tool_id,
                name,
                args,
            } => {
                if let Some(p) = self.em.layer.push.get() {
                    p.tool_started(&self.em.session.stored_id, name);
                }
                self.open_tools.push(OpenTool {
                    tool_id: tool_id.clone(),
                    name: name.clone(),
                    args: args.clone(),
                    since: Instant::now(),
                    span: self
                        .trace
                        .as_ref()
                        .map(|t| t.start(SpanKind::Tool, &format!("tool {name}"))),
                });
                self.show_tool();
                self.tapped(Tap::Tool);
            }
            AgentEvent::ToolComplete { tool_id, error, .. } => {
                self.tool_calls = self.tool_calls.saturating_add(1);
                self.tool_errors = self.tool_errors.saturating_add(u32::from(*error));
                if let Some(i) = self.open_tools.iter().position(|t| t.tool_id == *tool_id) {
                    if let Some(span) = self.open_tools.remove(i).span {
                        span.end(if *error {
                            SpanStatus::Error
                        } else {
                            SpanStatus::Ok
                        });
                    }
                }
                self.show_tool();
                if let Some(p) = self.em.layer.push.get() {
                    p.tool_finished(&self.em.session.stored_id);
                }
            }
            _ => {}
        }
        match self.mapper.map(&ev) {
            Some(Mapped::Event("message.delta", payload)) => {
                if let AgentEvent::MessageDelta(d) = &ev {
                    self.em.delta(payload, self.inflight, d);
                    self.tapped(Tap::Text(d.clone()));
                }
            }
            Some(Mapped::Event(kind, mut payload)) => {
                if kind == "tool.complete" {
                    self.add_approval(&mut payload);
                }
                self.em.event(kind, payload);
                if kind == "message.start" {
                    if let Some(t) = self.title.take() {
                        set_auto_title(
                            &self.em.layer,
                            &self.em.session,
                            t,
                            self.first_message.clone(),
                        )
                        .await;
                    }
                }
            }
            Some(Mapped::Terminal(t)) => self.terminal = Some(t),
            None => {}
        }
    }

    /// The recorded `approval` text of a call a card approved
    /// (`tool_turn.jsonl:22`, `interrupt_during_tool.jsonl:25`).
    fn add_approval(&self, payload: &mut Value) {
        let Some(tool_id) = payload["tool_id"].as_str() else {
            return;
        };
        let Some((_, srq, description)) =
            self.card_tools.iter().rev().find(|(t, _, _)| t == tool_id)
        else {
            return;
        };
        let result = &mut payload["result"];
        if !self.inflight.was_approved(srq) || !result.is_object() || result.get("status").is_some()
        {
            return; // not approved, or refused (blocked object)
        }
        let then = if self.cancel.is_cancelled() {
            ", then interrupted"
        } else {
            ""
        };
        result["approval"] = json!(format!(
            "Command required approval ({description}) and was approved by the user{then}."
        ));
    }

    /// A call the core left open (its `ToolComplete` is best effort when the
    /// turn stops) still gets its `tool.complete`, so no card spins forever.
    fn close_open_tools(&mut self) {
        for t in std::mem::take(&mut self.open_tools) {
            self.em.event(
                "tool.complete",
                tool_complete_payload(
                    &t.tool_id,
                    &t.name,
                    &t.args,
                    t.since.elapsed().as_secs_f64(),
                    INTERRUPTED_CALL,
                    true,
                ),
            );
        }
    }
}

/// Text of a call closed by the server (same as the core's).
const INTERRUPTED_CALL: &str = "error: the tool call was interrupted";

/// Forwards the core events as frames until the channel closes, and
/// publishes the cards the interaction hands over (see `approvals`): before
/// a card goes out, every core event already queued is forwarded, so a card
/// always follows the `tool.start` of its call. Terminal events are kept,
/// not sent. Always drains, so the core never blocks on us.
#[allow(clippy::too_many_arguments)]
async fn collect(
    mut rx: mpsc::Receiver<AgentEvent>,
    em: &Out,
    mapper: EventMapper,
    inflight: &Inflight,
    title: Option<String>,
    first_message: String,
    cancel: &CancellationToken,
    trace: Option<TraceScope>,
    tap: Option<mpsc::UnboundedSender<Tap>>,
) -> Collected {
    let mut cards = inflight.take_publisher();
    let mut c = Collector {
        em,
        mapper,
        inflight,
        title,
        first_message,
        terminal: None,
        open_tools: Vec::new(),
        card_tools: Vec::new(),
        cancel,
        tool_calls: 0,
        tool_errors: 0,
        trace,
        tap,
    };
    loop {
        tokio::select! {
            biased;
            ev = rx.recv() => match ev {
                Some(ev) => c.handle(ev).await,
                None => break,
            },
            Some(card) = async {
                match cards.as_mut() {
                    Some(r) => r.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                while let Ok(ev) = rx.try_recv() {
                    c.handle(ev).await;
                }
                // A card is asked for the call that started last.
                if let (Some((srq, description)), Some(t)) = (card.approval(), c.open_tools.last()) {
                    c.card_tools.push((t.tool_id.clone(), srq, description));
                }
                if let (Some(p), Some(pc)) = (em.layer.push.get(), card.push_card()) {
                    p.card(&em.session.stored_id, pc);
                }
                approvals::publish(&em.session, inflight, card);
            }
        }
    }
    c.close_open_tools();
    Collected {
        terminal: c.terminal,
        streamed: c.mapper.text().to_owned(),
        tool_calls: c.tool_calls,
        tool_errors: c.tool_errors,
    }
}

/// Titles an untitled session from its first message and announces it.
pub(super) async fn set_auto_title(
    layer: &Arc<SessionLayer>,
    session: &SessionRef,
    title: String,
    first_message: String,
) {
    let id = SessionId(session.stored_id.clone());
    let untitled = layer
        .store
        .get_session(&id)
        .await
        .is_ok_and(|r| r.title.is_none());
    if !untitled || layer.store.set_title(&id, &title).await.is_err() {
        return;
    }
    session.broadcast(
        "session.title",
        json!({"session_id": session.stored_id, "title": title}),
    );
    // With a `title_generation` slot set, the model's title replaces the derived one.
    super::title::spawn_upgrade(layer.clone(), session.clone(), title, first_message);
}

/// The window in which a turn's session can be steered: open when the turn starts, closed by
/// [`SteerScope::finish`] or, on any other way out, when dropped.
struct SteerScope {
    steering: Option<Arc<neo_core::SessionSteering>>,
    stored: String,
}

impl SteerScope {
    fn open(layer: &SessionLayer, stored: &str) -> SteerScope {
        let steering = layer.agent.steering();
        if let Some(s) = &steering {
            s.open(stored);
        }
        SteerScope {
            steering,
            stored: stored.to_owned(),
        }
    }

    /// Closes the window; returns the text the loop never read.
    fn finish(mut self) -> Vec<String> {
        match self.steering.take() {
            Some(s) => s.close(&self.stored),
            None => Vec::new(),
        }
    }
}

impl Drop for SteerScope {
    fn drop(&mut self) {
        if let Some(s) = self.steering.take() {
            s.close(&self.stored);
        }
    }
}

/// History size (estimated tokens, 4 characters each) under which a resume is never worth a summary.
const SMART_RESUME_MIN_TOKENS: usize = 8_000;

/// `true` when a session left idle for `idle_ms` with `tokens` of history should be summarised before its next turn.
pub(super) fn should_smart_resume(minutes: u64, idle_ms: i64, tokens: usize) -> bool {
    minutes > 0
        && tokens >= SMART_RESUME_MIN_TOKENS
        && idle_ms >= (minutes as i64).saturating_mul(60_000)
}

/// Economical resume (`compression.resume_idle_minutes`, off by default): after a pause the provider's prompt cache is
/// gone, so a long history is sent again at full price; summarising it first (same path as `session.compress`) keeps
/// that cost down. Best effort: any failure leaves the history untouched and the turn goes on.
async fn smart_resume(layer: &SessionLayer, stored: &SessionId, user_row_id: i64) {
    let settings = layer.root_config.compression;
    if !settings.enabled || settings.resume_idle_minutes == 0 {
        return;
    }
    let Ok(rows) = layer.store.load_messages(stored).await else {
        return;
    };
    let Some(prev) = rows.iter().rev().find(|m| m.id < user_row_id) else {
        return;
    };
    let idle_ms = chrono::Utc::now().timestamp_millis() - prev.created_at;
    let tokens: usize = rows.iter().map(|m| m.content.len() / 4).sum();
    if !should_smart_resume(settings.resume_idle_minutes, idle_ms, tokens) {
        return;
    }
    let Ok(rec) = layer.store.get_session(stored).await else {
        return;
    };
    let aux = crate::aux_model::model_for_session(
        &layer.store,
        &layer.root_config,
        "compression",
        stored,
        &rec.profile,
        &rec.model,
    )
    .await;
    let params = neo_core::CompressParams {
        summary_model: &aux.model,
        focus: None,
        cut: neo_core::context::CutParams {
            protect_last_turns: settings.protect_last_turns,
            allow_split: false,
            tail_budget_tokens: 0,
        },
    };
    let _ = layer.agent.compress_session(&stored.0, params).await;
}

/// Runs the turn to its end. Never panics outward: a panic of `run_turn`
/// What a turn that waits for a slot says of its place. Never who the others are.
fn queued_text(ahead: usize, own_limit: bool) -> String {
    match ahead {
        _ if own_limit => {
            "You reached your own limit of answers at once: this one starts when one of yours ends."
                .into()
        }
        0 => "The server is busy: your message is next.".into(),
        1 => "The server is busy: 1 message before yours.".into(),
        n => format!("The server is busy: {n} messages before yours."),
    }
}

/// becomes an `error` terminal.
pub async fn run(spec: TurnSpec) {
    let TurnSpec {
        layer,
        session,
        text,
        user_row_id,
        hidden,
        guard,
        response_sent,
        background,
        why,
    } = spec;
    let (priority, seat, interaction, done, max_duration, tap) = match background {
        Some(b) => (
            Priority::Background,
            b.seat,
            Some(b.interaction),
            Some(b.done),
            b.max_duration,
            b.tap,
        ),
        None => (
            Priority::Interactive,
            Arc::new(Seat::new(layer.limiter.clone(), Priority::Resumed)),
            None,
            None,
            None,
            None,
        ),
    };
    let report = |t: &Terminal| {
        if let Some(done) = done {
            let _ = done.send(t.clone());
        }
    };
    let turn = guard.turn().clone();
    let cancel = turn.cancel.clone();
    // From now on (also while waiting for a slot) `session.steer` can push text that the loop
    // reads before each model call; closed on every way out of this function.
    let steer = SteerScope::open(&layer, &session.stored_id);

    // The response of `prompt.submit` goes first.
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {}
        _ = response_sent => {}
    }

    let em = Out {
        layer: layer.clone(),
        session: session.clone(),
    };
    let stored = SessionId(session.stored_id.clone());
    let started = Instant::now();

    // People take turns on the slots: the turn waits as its owner's.
    if let Ok(Some(owner)) = layer
        .store
        .session_owner(&SessionId(session.stored_id.clone()))
        .await
    {
        seat.for_person(&owner);
        if let Some(g) = layer.governance.get() {
            let tools = &layer.root_config.tools;
            let limit = g
                .group_turns(&owner)
                .await
                .map(|n| tools.turns_within_share(n, tools.max_concurrent_turns));
            layer.limiter.set_limit(&owner, limit);
        }
    }

    // At most N turns run process-wide: wait for a slot here (the response
    // already went out), observing cancellation. A turn cancelled while
    // waiting never reached the model: it ends with the one interrupt frame.
    let asked = Instant::now();
    let mut queued = false;
    let taken = seat
        .take_told(priority, &cancel, |ahead| {
            queued = true;
            // Theirs, not the server's: say so.
            let own = seat.at_own_limit();
            session.broadcast(
                "status.update",
                json!({"kind": "queued", "ahead": ahead, "own_limit": own, "text": queued_text(ahead, own)}),
            );
        })
        .await;
    if let Some(g) = layer.governance.get().filter(|_| taken) {
        g.metrics.waited(if queued {
            asked.elapsed().as_secs_f64()
        } else {
            0.0
        });
    }
    if queued && taken {
        session.broadcast("status.update", json!({"kind": "slot_taken", "text": ""}));
    }
    if !taken {
        drop(guard);
        let terminal = Terminal::Interrupted {
            text: String::new(),
        };
        report(&terminal);
        conclude(
            &em,
            &stored,
            &terminal,
            TurnFacts {
                model: &layer.model,
                user_row_id,
                assistant_row_id: None,
                rows: Vec::new(),
                usage: None,
                elapsed_s: 0.0,
            },
        )
        .await;
        return;
    }
    // Where its cards find it, to give it back while they wait.
    turn.inflight.set_seat(seat.clone());

    if let Ok(rec) = layer.store.get_session(&stored).await {
        // The permissions of the session (frozen with it) are in place before anything acts.
        layer.activate_policy(&rec).await;
        if let Some(p) = layer.push.get().filter(|p| p.listening()) {
            let audience = layer.push_audience(&session.stored_id).await;
            let bot_name = layer
                .profiles
                .get(&rec.profile)
                .ok()
                .map(|m| m.meta.display_name)
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| rec.profile.clone());
            p.turn_started(
                &session.stored_id,
                crate::push::SessionMeta {
                    profile: rec.profile.clone(),
                    bot_name,
                    automation: interaction.is_some() || hidden,
                    quick: false,
                    audience,
                },
            );
        }
        // The folder of the session (a host root, or a plain label).
        layer.roots.set_cwd(&session.stored_id, rec.cwd.as_deref());
        if let Some(client) = &layer.tools {
            layer.roots.refresh_if_stale(client).await;
        }
        let since = layer.registry.running_since(&session.runtime_id);
        em.event("session.info", layer.info(&rec, true, since).await);
    }

    // A hidden prompt never titles the session (the next visible one will).
    let title = if hidden { None } else { auto_title(&text) };
    let (tx, rx) = mpsc::channel(EVENT_BUFFER);
    let asker: &dyn TurnInteraction = match &interaction {
        Some(i) => &**i,
        None => &*layer.interaction,
    };
    // A model served by an external harness (provider `engine-*`) runs its turn instead of the native agent.
    let engine = match layer.store.get_session(&stored).await {
        Ok(rec) => {
            let cfg = layer.mcfg();
            cfg.effective_models().get(&rec.model).and_then(|m| {
                let p = cfg.effective_providers().remove(&m.provider)?;
                neo_store::config::is_engine_kind(&p.kind).then(|| {
                    (
                        m.provider.clone(),
                        p,
                        m.model.clone(),
                        rec.cwd.clone(),
                        cfg.data_dir.clone(),
                        cfg.engines.clone(),
                        cfg.tools.roots.clone(),
                    )
                })
            })
        }
        Err(_) => None,
    };
    // Smart resume: a long history left idle past the provider's prompt cache is summarised before the turn.
    if !hidden && interaction.is_none() && engine.is_none() {
        smart_resume(&layer, &stored, user_row_id).await;
    }
    // Written down before anything acts, so that a stop in the middle is known for what it is. An
    // external harness runs its own tool loop: nothing of it can be journaled.
    let journal = if engine.is_none() {
        layer.runs.get().cloned()
    } else {
        None
    };
    let mut run_id = None;
    if let Some(runs) = &journal {
        run_id = begin_run(
            &layer,
            runs,
            &session.stored_id,
            user_row_id,
            interaction.is_none(),
        )
        .await;
    }
    // The trace of the turn carries the id of its run.
    let root = match layer.tracing.get() {
        Some(t) => {
            t.begin_turn(&session.stored_id, run_id.as_deref(), &why)
                .await
        }
        None => None,
    };
    let engine_trace = root
        .as_ref()
        .filter(|_| engine.is_some())
        .map(|r| r.scope());
    // An external harness keeps its own tool loop and permissions, outside Neo's approvals and sandbox. Under
    // the server's uid it reads everything the server reads: only an administrator's session may run one (an
    // operator would otherwise reach, through it, what the REST API refuses him). Ownerless sessions are the
    // server's own. Run by the engine daemon (`engines.sandbox`, uid `neo-engine`) it reaches none of that,
    // and `engines.allow_operators` may open it to operators.
    let engine_refused = match (&engine, layer.governance.get()) {
        (Some((.., engines, _)), Some(g)) => match layer.store.session_owner(&stored).await {
            Ok(None) => false,
            Ok(Some(owner)) => {
                let role = g.role(&owner).await;
                role != neo_store::config::Role::Admin
                    && !(engines.sandbox
                        && engines.allow_operators
                        && role == neo_store::config::Role::Operator)
            }
            Err(_) => true,
        },
        _ => false,
    };
    let work = AssertUnwindSafe(async {
        // A code session works in a clone made before its first turn (or again after a pause).
        if let Some(m) = code_refusal(&layer, &session.stored_id, engine.is_some(), &cancel).await {
            let _ = tx.send(AgentEvent::Error(m.clone())).await;
            return Err(neo_core::AgentError::Blocked(m));
        }
        match &engine {
            Some(_) if engine_refused => {
                let m =
                    "refused: models served by an external harness are reserved to administrators";
                let _ = tx.send(AgentEvent::Error(m.to_owned())).await;
                Err(neo_core::AgentError::Blocked(m.to_owned()))
            }
            Some((name, provider, model, cwd, home, engines, roots)) => {
                let effort = layer
                    .store
                    .session_reasoning_effort(&stored)
                    .await
                    .unwrap_or_default();
                crate::engines::run_turn(
                    crate::engines::EngineRequest {
                        provider_name: name,
                        provider,
                        model,
                        effort: effort.as_deref(),
                        prompt: &text,
                        session: &session.stored_id,
                        home,
                        cwd: cwd.as_deref(),
                        sandbox: engines.sandbox.then_some(crate::engines::EngineSandbox {
                            socket: &engines.socket,
                            roots,
                        }),
                    },
                    &layer.store,
                    cancel.clone(),
                    tx,
                )
                .await
            }
            None => {
                layer
                    .agent
                    .run_turn_persisted(&session.stored_id, cancel.clone(), tx, asker)
                    .await
            }
        }
    })
    .catch_unwind();
    let mapper = EventMapper::with_turn_id(turn.turn_id.clone());
    let both = async {
        tokio::join!(
            work,
            collect(
                rx,
                &em,
                mapper,
                &turn.inflight,
                title,
                text.clone(),
                &cancel,
                engine_trace,
                tap,
            )
        )
    };
    tokio::pin!(both);
    // Past the maximum duration the turn is cancelled (the core persists the
    // partial reply as interrupted) and then awaited like any cancelled turn.
    // Time spent waiting for a person does not count.
    let max = max_duration.unwrap_or_else(|| layer.max_turn_duration());
    let begun = tokio::time::Instant::now();
    let deadline = tokio::time::sleep(max);
    tokio::pin!(deadline);
    let mut timed_out = false;
    let (returned, collected) = loop {
        tokio::select! {
            r = &mut both => break r,
            _ = &mut deadline, if !timed_out => {
                let due = begun + max + seat.waited();
                if tokio::time::Instant::now() < due {
                    deadline.as_mut().reset(due);
                } else {
                    timed_out = true;
                    cancel.cancel();
                }
            }
        }
    };

    // Steering text the loop never read (the turn ended first) runs as the next turn, unless the
    // turn was stopped: then it is dropped, like what was queued behind it.
    let unread = steer.finish();
    if !unread.is_empty() && !cancel.is_cancelled() {
        super::queue::enqueue_accepted(&layer, &session.stored_id, &unread.join("\n\n"));
    }

    let end = match returned {
        Ok(r) => TurnEnd::Returned(r),
        Err(_) => TurnEnd::Panicked,
    };
    let mut terminal = resolve_terminal(collected.terminal, &collected.streamed, &end);
    if timed_out && matches!(terminal, Terminal::Interrupted { .. }) {
        layer
            .log
            .warn(&format!("turn timed out session={}", session.runtime_id));
        terminal = Terminal::Error(TURN_TIMEOUT_MESSAGE.to_owned());
    } else if matches!(terminal, Terminal::Error(_)) {
        // Fixed texts and the runtime id only (see `crate::log`).
        let cause = error_cause(&end).map_or(String::new(), |c| format!(" cause={c}"));
        layer.log_failed_turn(&format!(
            "turn failed session={} class={}{cause}",
            session.runtime_id,
            error_class(&end)
        ));
    }

    // Still owner of the session: nothing else can append meanwhile.
    let mut rows = end.row_ids();
    if let Some(id) = close_interrupted_tool_turn(&layer, &stored, &end).await {
        rows.push(id);
    }

    if let Some(runs) = &journal {
        let how = match &terminal {
            Terminal::Complete { .. } => crate::runs::RunEnd::Completed,
            Terminal::Error(_) => crate::runs::RunEnd::Failed,
            // The server stopping is not the person giving up: such a run can be resumed.
            _ if layer.supervisor.turn_token().is_cancelled() => crate::runs::RunEnd::Interrupted,
            _ => crate::runs::RunEnd::Cancelled,
        };
        runs.end(&session.stored_id, how).await;
    }

    if matches!(terminal, Terminal::Error(_)) {
        layer.notify_webhook(
            "turn.failed",
            json!({"session_id": stored.0, "class": error_class(&end)}),
            None,
        );
    }
    // A finished ordinary turn is offered to the external memory provider (queue bounded, never
    // blocks; the provider itself sends nothing unless `memory.http.sync_turns`).
    if let (Terminal::Complete { text: reply, .. }, false, true) =
        (&terminal, hidden, interaction.is_none())
    {
        if let Some(m) = layer
            .extensions
            .as_ref()
            .and_then(|e| e.memory_manager())
            .filter(|m| m.has_external())
        {
            m.sync_all(&text, reply, &stored.0);
        }
    }

    // The skill review: every N tool calls of a conversation, a second look decides whether the
    // work is worth a skill (never for a scheduled run, a hidden prompt or a failed turn).
    if let (Terminal::Complete { .. }, false, true) = (&terminal, hidden, interaction.is_none()) {
        if let Some(r) = layer.skill_review.get() {
            r.note_turn(&stored.0, collected.tool_calls);
        }
        if let Some(r) = layer.memory_review.get() {
            r.note_turn(&stored.0, collected.tool_calls);
        }
    }

    if let Some(p) = layer.push.get() {
        let outcome = match &terminal {
            Terminal::Complete { text: reply, .. } => {
                crate::push::Outcome::Completed { user: &text, reply }
            }
            Terminal::Error(reason) => crate::push::Outcome::Failed { reason },
            _ => crate::push::Outcome::Interrupted,
        };
        p.turn_ended(&session.stored_id, outcome, &turn.turn_id);
    }

    if let Some(g) = layer.governance.get() {
        let (outcome, usage) = match &terminal {
            Terminal::Complete { usage, .. } => ("ok", *usage),
            Terminal::Error(_) => ("error", None),
            _ => ("interrupted", None),
        };
        g.metrics.turn(
            outcome,
            started.elapsed().as_secs_f64(),
            usage,
            collected.tool_calls as usize,
            collected.tool_errors as usize,
        );
    }

    if let Some(mut root) = root {
        let model = layer
            .store
            .get_session(&stored)
            .await
            .map_or_else(|_| layer.model.to_string(), |r| r.model);
        root.set("gen_ai.request.model", model.as_str());
        let status = match &terminal {
            Terminal::Complete { usage, .. } => {
                if let Some((input, output)) = usage {
                    root.set("gen_ai.usage.input_tokens", *input);
                    root.set("gen_ai.usage.output_tokens", *output);
                }
                root.set("neo.outcome", "ok");
                SpanStatus::Ok
            }
            Terminal::Error(_) => {
                root.set("neo.outcome", "error");
                SpanStatus::Error
            }
            _ => {
                let stopping = layer.supervisor.turn_token().is_cancelled();
                root.set(
                    "neo.outcome",
                    if stopping {
                        crate::tracing::STOPPING
                    } else {
                        "interrupted"
                    },
                );
                SpanStatus::Cancelled
            }
        };
        root.set("neo.tool_calls", collected.tool_calls);
        if let Some(t) = layer.tracing.get() {
            t.end_turn(&session.stored_id);
        }
        root.end(status);
    }

    // Idle again BEFORE the client learns the turn is over.
    drop(guard);
    seat.leave();
    report(&terminal);

    conclude(
        &em,
        &stored,
        &terminal,
        TurnFacts {
            model: &layer.model,
            user_row_id,
            assistant_row_id: end.assistant_row_id(),
            rows,
            usage: end.usage(),
            elapsed_s: started.elapsed().as_secs_f64(),
        },
    )
    .await;
}

/// Opens the run of a turn (see `crate::runs`).
async fn begin_run(
    layer: &SessionLayer,
    runs: &crate::runs::Runs,
    session: &str,
    user_row_id: i64,
    resumable: bool,
) -> Option<String> {
    let stored = SessionId(session.to_owned());
    let rec = layer.store.get_session(&stored).await.ok()?;
    let context = crate::runs::RunContext {
        owner: layer.store.session_owner(&stored).await.ok().flatten(),
        profile: rec.profile,
        model: rec.model,
        plan_mode: layer.plan_modes.is_on(session),
        process: None,
    };
    runs.begin(session, user_row_id, resumable, &context).await
}

/// Content of the closing row of a tool turn interrupted after a `tool` row
/// (upstream `_INTERRUPTED_PLACEHOLDER`, `agent_runtime_helpers_placeholders.py:16`).
pub const INTERRUPTED_PLACEHOLDER: &str = "[interrupt: no assistant output for this turn]";

/// A turn interrupted right after a `tool` row would leave the history as
/// `… tool → user`, which strict providers reject or misread; like upstream
/// (`turn_finalizer.py`, recorded 4 rows in `interrupt_during_tool.jsonl:26`)
/// a hidden assistant row closes it. Returns its id. A storage error only
/// skips it (the core repairs dangling calls when it reads the history).
async fn close_interrupted_tool_turn(
    layer: &SessionLayer,
    stored: &SessionId,
    end: &TurnEnd,
) -> Option<i64> {
    let TurnEnd::Returned(Ok(o @ TurnOutcome::Interrupted { .. })) = end else {
        return None;
    };
    let last = *o.row_ids().last()?;
    // The last row is a `tool` row exactly when it is not the assistant row
    // the core reports (the partial reply, or the row with the calls).
    if o.assistant_row_id() == Some(last) {
        return None;
    }
    layer
        .store
        .append_message(
            stored,
            NewMessage {
                role: Role::Assistant,
                content: INTERRUPTED_PLACEHOLDER.to_owned(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: true,
                display_kind: Some("hidden".to_owned()),
            },
        )
        .await
        .ok()
        .map(|r| r.id)
}

/// Sends the single terminal, the idle `session.info` and `sessions.changed`
/// to every sink attached now. The session's running state must already be
/// released.
async fn conclude(em: &Out, stored: &SessionId, terminal: &Terminal, facts: TurnFacts<'_>) {
    em.layer.run_before_conclude();
    // Journal d'usage des skills : les chargements du tour reçoivent son résultat (une
    // interruption n'est pas un échec).
    if let Some(ext) = &em.layer.extensions {
        ext.resolve_usage(&stored.0, !matches!(terminal, Terminal::Error(_)))
            .await;
    }
    let rec = em.layer.store.get_session(stored).await.ok();
    let model = rec.as_ref().map_or(facts.model, |r| r.model.as_str());
    let (kind, mut payload) =
        super::events::terminal_event(terminal, &TurnFacts { model, ..facts });
    // Recorded: the children still running when the turn ends
    // (`subagent_delegate.jsonl:41`, `usage.active_subagents:1`).
    if let (Some(sub), Some(u)) = (&em.layer.subagents, payload.get_mut("usage")) {
        u["active_subagents"] = serde_json::json!(sub.list(&stored.0).len());
    }
    // The model's context window (config, table, default) and the compressions of the session.
    if let Some(u) = payload.get_mut("usage").filter(|u| u.is_object()) {
        let meta = em.layer.model_meta(model);
        if u.get("context_used").is_some() {
            let used = u["context_used"].as_u64().unwrap_or(0);
            u["context_max"] = serde_json::json!(meta.context_window);
            u["context_percent"] =
                serde_json::json!(super::info::context_percent(used, meta.context_window));
        }
        if let Ok(su) = em.layer.store.session_usage(stored).await {
            u["compressions"] = serde_json::json!(su.compressions);
        }
    }
    em.event(kind, payload);
    if let Some(rec) = &rec {
        em.event("session.info", em.layer.info(rec, false, None).await);
    }
    em.global("sessions.changed");
}

/// Why the turn of a code session cannot start: its folder could not be made. `None`: it can (always,
/// for any other session).
async fn code_refusal(
    layer: &SessionLayer,
    session: &str,
    engine: bool,
    cancel: &CancellationToken,
) -> Option<String> {
    let code = layer.code.get()?;
    // Taken off the list since the session was opened: its folder is not worked in any more.
    if matches!(layer.store.code_session(session).await, Ok(Some(_))) {
        if let (Some(g), Some(login)) = (layer.governance.get(), layer.acting_login(session).await)
        {
            if !g.may_use_code(&login).await {
                return Some(crate::governance::CODE_CLOSED.into());
            }
        }
    }
    if engine && matches!(layer.store.code_session(session).await, Ok(Some(_))) {
        return Some(
            "a model served by an external harness works in its own folder: choose another model for a code session"
                .into(),
        );
    }
    tokio::select! {
        r = code.clone().ensure_whole(session) => r.err().map(|e| format!("the working folder could not be made: {e}")),
        // The turn itself sees that it was stopped, and ends as such.
        _ = cancel.cancelled() => None,
    }
}

#[cfg(test)]
mod title_tests {
    use super::auto_title;

    #[test]
    fn what_is_attached_to_a_message_is_not_in_its_title() {
        let title = |t: &str| auto_title(t).unwrap();
        assert_eq!(
            title("Résume @a.md\n\n[file: a.md]\nun texte"),
            "Résume @a.md"
        );
        assert_eq!(title("/ship now\n\n[command: ship]\nShip it."), "/ship now");
        assert_eq!(title("why?\n\n[Commands I ran myself in /x before"), "why?");
        assert_eq!(
            title("un [file: a] dans\nla phrase"),
            "un [file: a] dans la phrase"
        );
        assert_eq!(title("\n[file: a.md]"), "[file: a.md]");
    }
}

#[cfg(test)]
mod smart_resume_tests {
    use super::should_smart_resume;

    #[test]
    fn only_a_long_history_left_idle_long_enough_is_summarised() {
        let min = 60_000;
        assert!(!should_smart_resume(0, 10 * 3_600_000, 50_000), "off");
        assert!(
            !should_smart_resume(30, 29 * min, 50_000),
            "not idle long enough"
        );
        assert!(
            !should_smart_resume(30, 31 * min, 1_000),
            "history too short"
        );
        assert!(should_smart_resume(30, 30 * min, 8_000));
    }
}
