//! `session.create`, `session.list`, `session.resume`, `session.title`,
//! `session.interrupt`. Shapes: `session_create_prompt_stream.jsonl:6`,
//! `session_list_resume_title.jsonl:25-35`, `session_interrupt.jsonl:17-18`.

use std::collections::HashMap;
use std::sync::Arc;

use neo_store::{
    ArchivedFilter, MessageOrder, MessageRecord, NewMessage, NewSession, Role, SessionId,
    SessionOrder, SessionPatch, SessionQuery, SourceFilter, PAGE_BYTE_BUDGET,
};
use serde_json::{json, Value};

use super::approvals;
use super::events::{emit_global, tool_context};
use super::info::created_info;
use super::{
    opt_bool, opt_string, opt_u32, params_object, store_error, validate_title, SessionLayer,
};
use crate::ws::Ctx;
use neo_protocol::{codes, RpcError};

/// `limit` of `session.list` when absent / its maximum.
const DEFAULT_LIST_LIMIT: u32 = 50;
const MAX_LIST_LIMIT: u32 = 200;
/// Most recent messages `session.resume` returns without `omit_messages`.
pub const RESUME_MESSAGE_LIMIT: u32 = 500;
/// Messages a branch may copy through `session.create`.
const MAX_BRANCH_MESSAGES: usize = 2000;

use crate::clock::ms_to_secs as secs;

impl SessionLayer {
    /// Creates a stored session the way `session.create` does: profile, permissions frozen with
    /// it, system prompt and tool names frozen at this moment. `model` (a declared model name,
    /// already validated by the caller) replaces the profile's default one. Shared with the
    /// terminal front end (`neo`), which has no connection.
    pub async fn new_session(
        &self,
        profile: Option<&str>,
        model: Option<String>,
        cwd: Option<String>,
    ) -> Result<neo_store::SessionRecord, RpcError> {
        self.new_session_of(profile, model, cwd, None, None, Tweak::default())
            .await
    }

    /// A session of a benchmark (`neo eval`): the usual one, with `instructions` added to its system
    /// prompt and the tools of `without` taken away. A comparison can only narrow what a session may do.
    pub async fn new_benchmark_session(
        &self,
        model: Option<String>,
        cwd: Option<String>,
        instructions: Option<&str>,
        without: &[String],
    ) -> Result<neo_store::SessionRecord, RpcError> {
        let tweak = Tweak {
            instructions,
            without,
            api: false,
        };
        self.new_session_of(None, model, cwd, None, None, tweak)
            .await
    }

    /// [`Self::new_session`], owned by `login`.
    pub async fn new_session_for(
        &self,
        login: Option<&str>,
        profile: Option<&str>,
        model: Option<String>,
        cwd: Option<String>,
    ) -> Result<neo_store::SessionRecord, RpcError> {
        self.new_session_of(profile, model, cwd, None, login, Tweak::default())
            .await
    }

    /// A session a program opens through the API (see `crate::openai_api`), owned by the login of its key.
    /// `instructions` come after the agent's own. It gets no tool that waits for a person in front of neo, that
    /// goes on after the answer, or that changes neo itself; `memory`: it may write to the agent's memory.
    /// Its permissions refuse, or ask for a card, where `approvals.cron_mode: approve` would let a run go.
    pub async fn new_api_session(
        &self,
        login: &str,
        profile: &str,
        instructions: &str,
        memory: bool,
    ) -> Result<neo_store::SessionRecord, RpcError> {
        let mut without: Vec<String> = API_WITHOUT.iter().map(|t| (*t).to_owned()).collect();
        if !memory {
            without.push(crate::extensions::MEMORY_TOOL.to_owned());
        }
        let tweak = Tweak {
            instructions: Some(instructions),
            without: &without,
            api: true,
        };
        self.new_session_of(Some(profile), None, None, None, Some(login), tweak)
            .await
    }

    /// A session opened from Slack or Teams (see `crate::chat`), owned by `login`. It gets no tool that goes on after
    /// the answer or that changes neo itself; `private`: a conversation with one person, else a channel, where the
    /// agent neither writes its memory nor searches the person's other conversations.
    pub async fn new_chat_session(
        &self,
        login: &str,
        profile: &str,
        instructions: &str,
        private: bool,
    ) -> Result<neo_store::SessionRecord, RpcError> {
        let mut without: Vec<String> = API_WITHOUT.iter().map(|t| (*t).to_owned()).collect();
        if !private {
            without.push(crate::extensions::MEMORY_TOOL.to_owned());
            without.push(SEARCH_TOOL.to_owned());
        }
        let tweak = Tweak {
            instructions: Some(instructions),
            without: &without,
            api: false,
        };
        self.new_session_of(Some(profile), None, None, None, Some(login), tweak)
            .await
    }

    /// A code session (see `crate::code`), its folder being made. `login`: who opens it.
    pub async fn new_code_session(
        &self,
        profile: Option<&str>,
        model: Option<String>,
        login: Option<&str>,
        start: &crate::code::Start,
    ) -> Result<neo_store::SessionRecord, RpcError> {
        let rec = self
            .new_session_of(profile, model, None, Some(start), login, Tweak::default())
            .await?;
        // A review is called as what it reads.
        let title = start.review.as_ref().map(|r| validate_title(&r.title));
        if let Some(Ok(t)) = title {
            let _ = self.store.set_title(&rec.id, &t).await;
        }
        if let Some(code) = self.code.get() {
            code.open(&rec.id.0, &rec.profile, start)
                .await
                .map_err(|e| RpcError::new(codes::INTERNAL, e))?;
        }
        Ok(rec)
    }

    async fn new_session_of(
        &self,
        profile: Option<&str>,
        model: Option<String>,
        cwd: Option<String>,
        code: Option<&crate::code::Start>,
        login: Option<&str>,
        tweak: Tweak<'_>,
    ) -> Result<neo_store::SessionRecord, RpcError> {
        let choice = self.choose_profile(profile)?;
        if let (Some(g), Some(l)) = (self.governance.get(), login) {
            if !g.may_use_agent(l, &choice.name).await {
                // As an agent that does not exist.
                return Err(crate::methods::invalid_params("Profile does not exist."));
            }
        }
        // The permissions of the profile, resolved now and frozen with the session. A refused
        // override (it would loosen the global policy) means no session.
        if let (Some(g), Some(l), Some(_)) = (self.governance.get(), login, code) {
            if !g.may_use_code(l).await {
                return Err(crate::methods::invalid_params(
                    crate::governance::CODE_CLOSED,
                ));
            }
        }
        let policy = self.resolve_policy(&choice.name)?;
        let (mut system_prompt, mut tool_names) = self.frozen_for(false, &choice.name, login).await;
        if let Some(start) = code {
            system_prompt = format!("{system_prompt}\n\n{}", crate::code::prompt_note(start));
            let given = crate::code::tool::names(start.review.is_some());
            tool_names.extend(given.map(str::to_owned));
        }
        if let Some(more) = tweak.instructions.filter(|i| !i.trim().is_empty()) {
            system_prompt = format!("{system_prompt}\n\n{more}");
        }
        tool_names.retain(|n| !tweak.without.contains(n));
        let mcp_tools_json = self.frozen_mcp_tools_json(&choice.name).await;
        let rec = self
            .store
            .create_session_in_profile(
                NewSession {
                    model: model.unwrap_or_else(|| choice.model.clone()),
                    system_prompt: choice.system_prompt(system_prompt),
                    tools_json: serde_json::to_string(&tool_names)
                        .unwrap_or_else(|_| "[]".to_owned()),
                    mcp_tools_json,
                    cwd,
                },
                &choice.name,
            )
            .await
            .map_err(store_error)?;
        // The login that created the session owns it (per-login spending, and in `enterprise` mode the isolation
        // of sessions and of what is remembered about a person).
        if let Some(l) = login {
            self.store
                .session_claim(&rec.id, l)
                .await
                .map_err(store_error)?;
        }
        let policy = if tweak.api {
            Some(self.background_policy(policy))
        } else {
            policy
        };
        self.freeze_policy(&rec.id, policy.as_ref()).await?;
        Ok(rec)
    }

    /// The permissions of a turn that text from outside starts (an inbound webhook, the API): what needs a card is
    /// at least put on one, even where `cron_mode: approve` accepts it for the other runs.
    pub(crate) fn background_policy(
        &self,
        policy: Option<neo_core::profile_policy::EffectivePolicy>,
    ) -> neo_core::profile_policy::EffectivePolicy {
        let mut p = policy.unwrap_or_else(|| (*self.interaction.policies().global()).clone());
        p.approvals.cron_mode = p
            .approvals
            .cron_mode
            .stricter(neo_core::approval::CronMode::Card);
        p
    }
}

/// What a session of a benchmark changes to the usual one.
#[derive(Default)]
struct Tweak<'a> {
    instructions: Option<&'a str>,
    without: &'a [String],
    /// Opened by a program: see [`SessionLayer::new_api_session`].
    api: bool,
}

/// Reads the other conversations of the person.
const SEARCH_TOOL: &str = "session_search";

/// What a session of the API, or of a chat platform, does not get, whatever the agent has.
const API_WITHOUT: [&str; 14] = [
    crate::config_tool::TOOL_NAME,
    crate::profile_tool::TOOL_NAME,
    crate::profile_tool::UPDATE_TOOL_NAME,
    crate::project_tool::TOOL_NAME,
    crate::interview::TOOL_NAME,
    crate::agent_tools::CRONJOB_MANAGE,
    crate::agent_tools::PLUGIN_INSTALL,
    crate::agent_tools::SEND_MESSAGE,
    crate::agent_tools::EXIT_PLAN_MODE,
    crate::workflow::TOOL,
    "delegate_task",
    "fan_out",
    "skill_create",
    "skill_manage",
];

impl SessionLayer {
    /// A session of `profile` under the id `id`, filled with `messages` (`POST /api/sessions/import`).
    /// Like [`SessionLayer::new_session`] it takes the profile's model, system prompt, tools and
    /// permissions as they are NOW: an import brings a transcript, never what the session may do.
    /// `Ok(None)` when the id already exists.
    #[allow(clippy::too_many_arguments)]
    pub async fn import_session(
        &self,
        login: Option<&str>,
        profile: Option<&str>,
        id: &str,
        title: Option<String>,
        created_at: Option<i64>,
        cwd: Option<String>,
        messages: Vec<neo_store::ImportedMessage>,
    ) -> Result<Option<neo_store::SessionRecord>, RpcError> {
        let choice = self.choose_profile(profile)?;
        let policy = self.resolve_policy(&choice.name)?;
        let (system_prompt, tool_names) = self.frozen_for(false, &choice.name, login).await;
        let mcp_tools_json = self.frozen_mcp_tools_json(&choice.name).await;
        let rec = self
            .store
            .import_session(
                id,
                NewSession {
                    model: choice.model.clone(),
                    system_prompt: choice.system_prompt(system_prompt),
                    tools_json: serde_json::to_string(&tool_names)
                        .unwrap_or_else(|_| "[]".to_owned()),
                    mcp_tools_json,
                    cwd,
                },
                &choice.name,
                title,
                created_at,
                messages,
            )
            .await
            .map_err(store_error)?;
        if let Some(rec) = &rec {
            if let Some(l) = login {
                self.store
                    .session_claim(&rec.id, l)
                    .await
                    .map_err(store_error)?;
            }
            self.freeze_policy(&rec.id, policy.as_ref()).await?;
        }
        Ok(rec)
    }
}

pub(super) async fn create(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    // `follow_profile_config`, `cols`, `source` are accepted and ignored (`hidden` is honoured).
    let p = params_object(&params)?;
    let cwd = opt_string(&p, "cwd")?;
    let title = opt_string(&p, "title")?
        .filter(|t| !t.trim().is_empty())
        .map(|t| validate_title(&t))
        .transpose()?;
    let mut profile = opt_string(&p, "profile")?;
    // Nothing picked: the agent of the person's group, when one is set and still exists.
    if profile.as_deref().is_none_or(|n| n.trim().is_empty()) {
        if let Some(g) = layer.governance.get() {
            profile = g
                .group_agent(&ctx.identity.login)
                .await
                .filter(|agent| layer.profiles.exists(agent));
        }
    }
    let login = Some(ctx.identity.login.as_str());
    let rec = match p.get("code") {
        None | Some(Value::Null) => {
            layer
                .new_session_for(login, profile.as_deref(), None, cwd)
                .await?
        }
        Some(choice) => {
            let start = layer
                .code_start_from(&ctx, profile.as_deref(), choice)
                .await?;
            layer
                .new_code_session(profile.as_deref(), None, login, &start)
                .await?
        }
    };
    if let Some(t) = &title {
        layer
            .store
            .set_title(&rec.id, t)
            .await
            .map_err(store_error)?;
    }
    // A historical fork (`parent_session_id` + the kept `messages`, as the app sends it): the
    // messages are copied into the new session, which then continues from the last one.
    let mut copied = 0usize;
    if let Some(Value::Array(msgs)) = p.get("messages") {
        if opt_string(&p, "parent_session_id")?.is_some() {
            if msgs.len() > MAX_BRANCH_MESSAGES {
                return Err(super::invalid_params("too many messages"));
            }
            for m in msgs {
                let role = match m.get("role").and_then(Value::as_str) {
                    Some("user") => Role::User,
                    Some("assistant") => Role::Assistant,
                    _ => return Err(super::invalid_params("invalid message role")),
                };
                let content = m
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or_else(|| super::invalid_params("invalid message content"))?;
                layer
                    .store
                    .append_message(
                        &rec.id,
                        NewMessage {
                            role,
                            content: content.to_owned(),
                            tool_calls_json: None,
                            tool_call_id: None,
                            interrupted: false,
                            display_kind: None,
                        },
                    )
                    .await
                    .map_err(store_error)?;
                copied += 1;
            }
        }
    }
    // `hidden: true` (hermex's « Bot Chat »): out of the session list, still reachable by id.
    if opt_bool(&p, "hidden")? {
        layer
            .store
            .update_session_flags(
                &rec.id,
                SessionPatch {
                    hidden: Some(true),
                    ..Default::default()
                },
            )
            .await
            .map_err(store_error)?;
    }
    // A `cwd` that designates a declared host root becomes the folder the tools work in; any
    // other `cwd` stays a plain label, as before.
    layer.roots.set_cwd(&rec.id.0, rec.cwd.as_deref());
    let s = layer
        .registry
        .ensure(&rec.id.0)
        .map_err(|_| RpcError::new(codes::OVERLOADED, "too many active sessions"))?;
    let mut info = created_info(&layer.effective(&rec));
    layer.add_workspace_info(&rec, &mut info).await;
    layer.memory_switch(&rec.id.0, if copied > 0 { "branch" } else { "new" });
    Ok(json!({
        "session_id": s.runtime_id,
        "stored_session_id": rec.id.0,
        "message_count": copied,
        "messages": [],
        "info": info,
    }))
}

pub(super) async fn list(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    // A `title`: the lookup of a chat by name (hermex's « Bot Chat »), not the list.
    if let Some(title) = opt_string(&p, "title")?
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
    {
        return titled(&layer, &p, &title).await;
    }
    let limit = opt_u32(&p, "limit")?
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);
    let offset = opt_u32(&p, "offset")?.unwrap_or(0);
    // Absent or `all`: every profile (as before profiles); a name: that profile's sessions.
    let profile = match opt_string(&p, "profile")?.as_deref().map(str::trim) {
        None | Some("") | Some("all") => None,
        Some(name) => Some(layer.choose_profile(Some(name))?.name),
    };
    let mut sources = SourceFilter::default();
    if let Some(g) = layer.governance.get() {
        let login = &ctx.identity.login;
        sources.owner = g.hidden_owner_filter(login, ctx.state.role()).await;
    }
    let rows = layer
        .store
        .session_page_for_profile(
            SessionQuery {
                limit,
                offset,
                min_messages: 0,
                archived: ArchivedFilter::Include,
                order: SessionOrder::Recent,
            },
            &sources,
            profile.as_deref(),
        )
        .await
        .map_err(store_error)?
        .rows;
    let sessions: Vec<Value> = rows
        .into_iter()
        .map(|s| {
            json!({
                "id": s.id.0,
                "title": s.title.unwrap_or_default(),
                "preview": s.preview,
                "started_at": secs(s.created_at),
                "message_count": s.message_count,
                // `desktop`, or `cron` for a scheduled run.
                "source": s.source,
                "_lineage_root_id": null,
            })
        })
        .collect();
    Ok(json!({ "sessions": sessions }))
}

/// The title of the hidden chat hermex keeps for each bot.
const BOT_CHAT_TITLE: &str = "Bot Chat";
/// Serialises the creation of a bot's chat: two lookups at once make one chat, not two.
static BOT_CHAT_CREATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn titled_row(s: &neo_store::SessionSummary) -> Value {
    json!({
        "id": s.id.0,
        // The id of the session that carries the conversation now: ours never rotate.
        "resolved_id": s.id.0,
        "title": s.title.clone().unwrap_or_default(),
        "preview": s.preview,
        "started_at": secs(s.created_at),
        "message_count": s.message_count,
        "source": s.source,
        "_lineage_root_id": null,
    })
}

/// `session.list {title, profile?, include_hidden?}`: the most recent session with exactly that title.
/// A bot's « Bot Chat » that does not exist yet is created (hidden): upstream tells the user to open
/// it in its desktop app, which this server does not have.
async fn titled(
    layer: &Arc<SessionLayer>,
    p: &serde_json::Map<String, Value>,
    title: &str,
) -> Result<Value, RpcError> {
    let profile = match opt_string(p, "profile")?.as_deref().map(str::trim) {
        None | Some("") | Some("all") => None,
        Some(name) => Some(layer.choose_profile(Some(name))?.name),
    };
    let include_hidden = opt_bool(p, "include_hidden")?;
    let find = || {
        layer
            .store
            .sessions_titled(profile.as_deref(), title, include_hidden, 1)
    };
    let mut rows = find().await.map_err(store_error)?;
    if rows.is_empty() && title == BOT_CHAT_TITLE && include_hidden {
        if let Some(profile) = &profile {
            let _one_at_a_time = BOT_CHAT_CREATION.lock().await;
            rows = find().await.map_err(store_error)?;
            if rows.is_empty() {
                let rec = layer.new_session(Some(profile), None, None).await?;
                layer
                    .store
                    .update_session_flags(
                        &rec.id,
                        SessionPatch {
                            title: Some(Some(title.to_owned())),
                            hidden: Some(true),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(store_error)?;
                rows = find().await.map_err(store_error)?;
            }
        }
    }
    Ok(json!({ "sessions": rows.iter().map(titled_row).collect::<Vec<_>>() }))
}

/// `session.resume` with the LIVE (runtime) id: the recorded server expects
/// the stored id and answers this (`resume_pending_approval.jsonl:29`).
const RESUME_LIVE_ID: i64 = 4007;

pub(super) async fn resume(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    if let Some(Value::String(id)) = p.get("session_id") {
        if layer.registry.get_runtime(id).is_some() {
            return Err(RpcError::new(RESUME_LIVE_ID, "session not found"));
        }
    }
    let s = layer.resolve(&p).await?;
    let omit = opt_bool(&p, "omit_messages")?;
    // Asked by the web page only: what the recorded replies do not carry (the results of the tools, how long
    // a card has been open). Without it the reply keeps the recorded shape.
    let details = opt_bool(&p, "details")?;
    // Re-attach this connection FIRST, then read the store. Idle at attach
    // means the turn persisted its reply before releasing the session, so
    // the reads below include it; running means this connection is attached
    // and will receive the terminal. The running state and the in-flight
    // text come from the same instant as the attachment (no gap, no
    // duplicate), never from a per-connection flag.
    let (running_turn, since, background) = layer
        .registry
        .attach(&s.runtime_id, ctx.emitter())
        .map(|a| (a.running, a.started_at, a.background))
        .unwrap_or_default();
    layer.run_resume_hook();
    let id = SessionId(s.stored_id.clone());
    let rec = layer.store.get_session(&id).await.map_err(store_error)?;
    // Without `omit_messages`: the last RESUME_MESSAGE_LIMIT messages, and no
    // more than PAGE_BYTE_BUDGET bytes of them (at least one is kept).
    let (count, rows) = if omit {
        (
            layer.store.message_count(&id).await.map_err(store_error)?,
            Vec::new(),
        )
    } else {
        let page = layer
            .store
            .messages_page_budgeted(
                &id,
                RESUME_MESSAGE_LIMIT,
                0,
                MessageOrder::Latest,
                PAGE_BYTE_BUDGET,
            )
            .await
            .map_err(store_error)?;
        (page.total, page.rows)
    };
    // `count` is the UNFILTERED row count of the session (system rows are
    // counted in `message_count` too), so `omitted` is derived from the same
    // unfiltered figure, before any row is dropped from the listing.
    let omitted = count - rows.len() as i64;
    let messages = if details {
        resume_rows_detailed(rows)
    } else {
        resume_rows(rows)
    };
    let running = running_turn.is_some();
    // The turn's cards, then the sub-agents' (recorded: a child's pending
    // card is reported the same way, `subagent_resume_approval.jsonl:31`).
    let mut cards = running_turn
        .as_ref()
        .map(|t| t.cards.clone())
        .unwrap_or_default();
    for b in background {
        if !cards.iter().any(|c| c.id == b.id) {
            cards.push(b);
        }
    }
    let status = if !cards.is_empty() {
        "waiting"
    } else if running {
        "running"
    } else {
        "idle"
    };
    // The session's permissions are in place before its `info` says what they are.
    layer.activate_policy(&rec).await;
    layer.memory_switch(&rec.id.0, "resume");
    let mut out = json!({
        "info": layer.info(&rec, running, since).await,
        "message_count": count,
        "messages": messages,
        // Boolean as recorded (true when some messages are not returned);
        // the count is `message_count` minus the rows returned.
        "messages_omitted": omit || omitted > 0,
        "running": running,
        "turn_started_at": since,
        "session_id": s.runtime_id,
        "session_key": rec.id.0,
        "started_at": secs(rec.created_at),
        "status": status,
        "resumed": rec.id.0,
    });
    if details {
        let from = layer.store.session_handed_from(&rec.id.0).await;
        if let Some(from) = from.map_err(store_error)? {
            out["handed_from"] = json!(from);
        }
    }
    // A turn a previous stop cut short, for a client that offers to go on with it.
    if !running {
        if let Some(cut) = super::runs::waiting(layer.as_ref(), &rec.id.0).await {
            out["interrupted_run"] = cut;
        }
    }
    if let Some(text) = layer.prompt_queue.pending(&rec.id.0) {
        // The accepted next-turn prompt, for a client that reconnects while it still waits.
        out["queued"] = json!({ "user": text });
    }
    if let Some(t) = running_turn {
        // Keys read by the app's runtime snapshot; the app seeds its live
        // bubble from `assistant` and drops the buffered deltas it already
        // contains.
        out["inflight"] = json!({
            "assistant": t.assistant,
            "streaming": true,
            "user": t.user,
        });
    }
    // Open cards (recorded: resume_pending_approval.jsonl:23): in the result
    // only, never re-sent as frames; absent when there is none.
    if let Some(card) = cards.iter().find(|c| c.method == "approval") {
        let mut pending = card.params.clone();
        if let Some(m) = pending.as_object_mut() {
            m.remove("session_id");
        }
        out["pending_approval"] = pending;
    }
    if !cards.is_empty() {
        let open: Vec<Value> = cards
            .iter()
            .map(|c| {
                let mut o = json!({"id": c.id, "method": c.method, "params": c.params});
                if details {
                    o["open_for_s"] = json!(c.opened.elapsed().as_secs());
                }
                o
            })
            .collect();
        out["open_requests"] = json!(open);
    }
    Ok(out)
}

/// The resume rows (system rows left out). User and assistant rows keep the
/// recorded shape `{role,text,timestamp,row_id[,display_kind]}`; an assistant
/// row with nothing to show (only tool calls) is left out and a `tool` row
/// takes upstream's display shape `{role:"tool",name,context,tool_call_id,
/// timestamp[,args]}` (`session_history.py:333-349`; not recorded: no
/// recording resumes a tool turn), its name and arguments read from the
/// calls of the assistant row before it.
pub(super) fn resume_rows(rows: Vec<MessageRecord>) -> Vec<Value> {
    rows_of(rows, false)
}

/// [`resume_rows`] with the `result` of each tool (the object of its `tool.complete`), so that a reopened
/// conversation still tells a failed call from a successful one, and what it answered.
fn resume_rows_detailed(rows: Vec<MessageRecord>) -> Vec<Value> {
    rows_of(rows, true)
}

/// Longest tool result sent back in a detailed row, in characters (the page cuts its display at 20000).
const ROW_RESULT_CHARS: usize = 20_000;

fn rows_of(rows: Vec<MessageRecord>, details: bool) -> Vec<Value> {
    let mut calls: HashMap<String, (String, Value)> = HashMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for m in rows {
        match m.role {
            Role::System => {}
            Role::Tool => {
                let id = m.tool_call_id.clone().unwrap_or_default();
                let (name, args) = calls
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| ("tool".to_owned(), json!({})));
                let mut row = json!({
                    "role": "tool",
                    "name": name,
                    "context": tool_context(&args),
                    "timestamp": secs(m.created_at),
                });
                if let Some(id) = m.tool_call_id {
                    row["tool_call_id"] = json!(id);
                }
                if args.as_object().is_some_and(|a| !a.is_empty()) {
                    row["args"] = args;
                }
                if details {
                    row["result"] = super::events::stored_tool_result(
                        row["name"].as_str().unwrap_or_default(),
                        &m.content,
                        ROW_RESULT_CHARS,
                    );
                }
                out.push(row);
            }
            Role::User | Role::Assistant => {
                if m.role == Role::Assistant {
                    remember_calls(m.tool_calls_json.as_deref(), &mut calls);
                    if m.content.trim().is_empty() {
                        continue;
                    }
                }
                let mut row = json!({
                    "role": m.role.as_str(),
                    "text": m.content,
                    "timestamp": secs(m.created_at),
                    // Global message id (the REST `id` of the same row).
                    "row_id": m.id,
                });
                // Only typed rows carry the key (the app's `MessageNormalizer`
                // skips `hidden`); ordinary rows keep the recorded shape.
                if let Some(kind) = &m.display_kind {
                    row["display_kind"] = json!(kind);
                }
                out.push(row);
            }
        }
    }
    out
}

/// Records `id -> (name, parsed arguments)` from a stored `tool_calls` list.
fn remember_calls(json: Option<&str>, calls: &mut HashMap<String, (String, Value)>) {
    let Some(Ok(Value::Array(list))) = json.map(serde_json::from_str::<Value>) else {
        return;
    };
    for c in list {
        let (Some(id), Some(name)) = (c["id"].as_str(), c["function"]["name"].as_str()) else {
            continue;
        };
        let args = c["function"]["arguments"]
            .as_str()
            .and_then(|a| serde_json::from_str::<Value>(a).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        calls.insert(id.to_owned(), (name.to_owned(), args));
    }
}

pub(super) async fn title(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let raw = match p.get("title") {
        Some(Value::String(t)) => t.as_str(),
        _ => return Err(super::invalid_params("invalid title")),
    };
    let title = validate_title(raw)?;
    let s = layer.resolve(&p).await?;
    layer
        .store
        .set_title(&SessionId(s.stored_id), &title)
        .await
        .map_err(store_error)?;
    emit_global(&ctx, "sessions.changed");
    Ok(json!({"pending": false, "title": title}))
}

pub(super) async fn interrupt(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    // An explicit stop also discards what was waiting behind the turn.
    layer.prompt_queue.clear(&s.stored_id);
    interrupt_turn(&layer, &s);
    Ok(json!({"status": "interrupted"}))
}

/// Stops the session's running turn, its sub-agents and the cards they left open. Answered the
/// same when nothing runs (upstream does not distinguish).
pub(crate) fn interrupt_turn(layer: &SessionLayer, s: &super::registry::SessionRef) {
    // Open cards are withdrawn first, so their `request.cancel {reason:
    // "interrupted"}` precede this result (interrupt_during_tool.jsonl:41-42).
    if let Some(turn) = layer.registry.running_turn(&s.runtime_id) {
        approvals::withdraw_all(s, &turn.inflight, "interrupted");
    }
    // The session's sub-agents stop too (upstream lets them run
    // once the parent turn is over), their cards withdrawn the same way.
    // Stopped first: a child woken by the withdrawal sees its cancel.
    if let Some(sub) = &layer.subagents {
        sub.interrupt_parent(&s.stored_id);
    }
    if let Some(bg) = layer.registry.background(&s.runtime_id) {
        approvals::withdraw_all(s, &bg, "interrupted");
    }
    layer.registry.interrupt(&s.runtime_id);
}
