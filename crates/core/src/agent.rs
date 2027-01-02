//! The turn loop: model calls, sequential tool calls, persistence.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Semaphore};
use tokio_util::sync::CancellationToken;

mod compaction;
pub use compaction::{
    CompactionNote, CompactionObserver, CompressError, CompressOutcome, CompressParams,
    CompressReport, ContextConfig, ContextResolver,
};

use crate::ephemeral::{SessionSteering, SteerInbox};
use crate::events::AgentEvent;
use crate::interaction::{ApprovalDecision, NoInteraction, TurnInteraction};
use crate::journal::{CallIntent, CallOutcome, RunJournal};
use crate::llm::{
    ChatMessage, ChatRequest, ErrorClass, FallbackEvent, LlmChunk, LlmError, LlmProvider,
    Reasoning, RouteCtx, RoutePolicy,
};
use crate::tokens::{estimate_with_anchor, UsageAnchor};
use crate::tool::{
    forbidden_for_child, forbidden_nested, usable_extra, DynamicTools, FrozenTool, Tool, ToolCtx,
    ToolHost, ToolOutput, ToolRegistry, LAZY_BRIDGE,
};
use crate::trace::{self, SpanKind, SpanStatus, TraceScope, TraceSource};

/// Appends to the description of `tool_search` the lazy tools this session has: the model looks for
/// what it knows to exist.
fn name_hidden(defs: &mut [Value], hidden: &[String]) {
    for d in defs {
        if d["function"]["name"] == LAZY_BRIDGE[0] {
            let named: Vec<String> = hidden
                .iter()
                .map(|n| match crate::tool::purpose(n) {
                    Some(p) => format!("{n} ({p})"),
                    None => n.clone(),
                })
                .collect();
            let text = format!(
                "{} Tools of this session that are not in your list (describe them with this tool, run \
                 them with `tool_call`): {}.",
                d["function"]["description"].as_str().unwrap_or_default(),
                named.join(", ")
            );
            d["function"]["description"] = Value::String(text);
        }
    }
}

/// Appends the names of the deferred MCP tools to the description of `tool_search`: without them
/// the model would not know they exist. Stable for a session (frozen set, prompt cache).
fn name_deferred(defs: &mut [Value], deferred: &[&str]) {
    for d in defs {
        if d["function"]["name"] == LAZY_BRIDGE[0] {
            let text = format!(
                "{} MCP tools loaded on demand, not in your list (describe them with this tool, \
                 run them with `tool_call`): {}.",
                d["function"]["description"].as_str().unwrap_or_default(),
                deferred.join(", ")
            );
            d["function"]["description"] = Value::String(text);
        }
    }
}

/// Cap on the accumulated assistant text of one model call.
pub const MAX_ASSISTANT_TEXT_BYTES: usize = 1_048_576;
/// Default tool rounds (model replies with calls that are executed) per turn; the server may
/// raise it with `tools.max_rounds` ([`Agent::with_max_tool_rounds`]). A sub-agent keeps this value
/// unless the server sets `delegation.max_rounds` on it (its in-memory history is then sized for it).
pub const MAX_TOOL_ROUNDS: usize = 12;
/// Default cap on the content of a stored `tool` message (truncation marker
/// included); a tool may ask for another one with [`Tool::max_output_bytes`].
///
/// [`Tool::max_output_bytes`]: crate::Tool::max_output_bytes
pub const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;
/// Highest cap a tool may ask for.
pub const MAX_TOOL_OUTPUT_CEILING_BYTES: usize = 256 * 1024 + 1024;
/// `session` / `always` approvals remembered per session (beyond: `once`).
pub const MAX_SESSION_APPROVALS: usize = 64;
/// Longest remembered `pattern_key`; a longer key is never remembered (`once`).
pub const MAX_PATTERN_KEY_BYTES: usize = 256;
/// After a cancel, how long a running tool may take to observe
/// `ToolCtx::cancel` and return its (interrupted) result before its future is
/// dropped. See [`Agent::with_tool_cancel_grace`].
pub const TOOL_CANCEL_GRACE: Duration = Duration::from_secs(3);
/// Sessions with remembered approvals; beyond, the least recently used
/// session's approvals are forgotten.
const MAX_APPROVAL_SESSIONS: usize = 256;
/// Raw arguments of all the calls of one reply; calls beyond are refused, so
/// the stored `tool_calls` stays far below the store's 1 MiB per field.
const MAX_ROUND_ARGS_BYTES: usize = 512 * 1024;
/// Serialized arguments of one nested call; beyond, it is refused (same cap
/// as the arguments of one model reply).
const MAX_NESTED_ARGS_BYTES: usize = MAX_ROUND_ARGS_BYTES;
/// Cap on one forwarded progress chunk.
const MAX_PROGRESS_CHUNK_BYTES: usize = 16 * 1024;
/// Progress chunks buffered between a tool and the turn.
const PROGRESS_BUFFER: usize = 16;
/// Cap on unparsable arguments echoed in `ToolStart`/`ToolComplete`.
const MAX_SHOWN_RAW_ARGS: usize = 4096;
const TRUNCATION_MARKER: &str = "\n[output truncated]";
/// Room for the line that says what was left out between the beginning and the end of an output.
const OMITTED_MARKER_ROOM: usize = 80;
/// Below this many bytes for the end, only the beginning is kept.
const MIN_KEPT_END: usize = 256;
const INTERRUPTED_CALL: &str = "error: the tool call was interrupted";
const NOT_RUN_CALL: &str = "error: not run, the turn was interrupted";

/// Markers of a tool call written as plain text (what a model that cannot call tools says when the
/// closing request offers none): `<tool_call>`, `<function=…>`, `[TOOL_CALLS]`…
const RAW_CALL_MARKERS: [&str; 9] = [
    "<tool_call",
    "<function=",
    "</function>",
    "<|tool_call",
    "<|python_tag|>",
    "[tool_calls]",
    "<tool_use",
    "<invoke ",
    "```tool_call",
];
/// Shortest prose kept in front of a raw tool call (below it, the notice stands alone).
const MIN_KEPT_PROSE_CHARS: usize = 40;

/// What the model is told, for the closing request only (never stored), once the cap is reached.
fn round_limit_notice(limit: usize) -> String {
    format!(
        "[system notice] The limit of {limit} tool rounds for one turn is reached, so no tool is \
         available any more. Reply to the user in plain text: what is done, what is left, and that \
         they can ask you to continue. Do not write tool calls."
    )
}

/// What the user reads when the closing reply cannot be used (empty, or a tool call in plain text).
fn round_limit_reply(limit: usize) -> String {
    format!(
        "I reached the limit of {limit} tool rounds for one turn and stopped before finishing. \
         Tell me to continue and I will pick up from where I left off."
    )
}

/// The closing reply of a turn stopped by the round cap, made fit for the user and for the history
/// the next turn reads: a plain-text tool call (or nothing at all) never becomes the answer.
fn closing_reply(text: String, limit: usize) -> String {
    closing_with(text, round_limit_reply(limit))
}

/// [`closing_reply`] with the text to fall back on.
fn closing_with(text: String, fallback: String) -> String {
    let lower = text.to_lowercase();
    let cut = RAW_CALL_MARKERS.iter().filter_map(|m| lower.find(m)).min();
    match cut {
        None if !text.trim().is_empty() => text,
        None => fallback,
        Some(at) => {
            let prose = text.get(..at).unwrap_or("").trim();
            if prose.chars().count() >= MIN_KEPT_PROSE_CHARS {
                format!("{prose}\n\n{fallback}")
            } else {
                fallback
            }
        }
    }
}
/// Times a reply stopped at the model's output limit is asked to go on, before it is kept as incomplete.
const MAX_CONTINUATIONS: usize = 2;

/// `display_kind` of an assistant message the model could not finish: it reached its output limit.
pub const DISPLAY_CUT: &str = "cut";

/// Asks for the rest of a reply stopped at the output limit. Never stored.
const CONTINUE_REPLY: &str = "[system note: your reply above was cut off because it reached the output limit. \
Continue it exactly where it stopped: do not repeat what is already written, do not apologize, do not start over. \
What you write is joined to it as is.]";

/// The answer to a call the output limit cut off: what is missing of it is unknown, so it never runs.
const CUT_CALL: &str = "error: this call was cut off because your reply reached the output limit, so it did not \
run. Sending it again as it was will be cut again: do the work in smaller steps (for a long file, write a first \
part, then add the others with separate calls).";

/// Nested requests queued per running call; the agent serves one at a time,
/// so a tool issuing more waits (backpressure).
const NESTED_QUEUE: usize = 1;
const NESTED_INTERRUPTED: &str = "the nested call was interrupted";

/// What the turn loop needs to know about a stored session (frozen at creation).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionSnapshot {
    pub id: String,
    pub model: String,
    pub system_prompt: String,
    /// Names of the registered tools offered to this session, frozen at its
    /// creation (like the prompt). `None`: every registered tool.
    pub tools: Option<Vec<String>>,
    /// Dynamic tools (MCP) offered to this session, frozen at its creation
    /// after the registered ones; routed through [`DynamicTools`].
    pub extra_tools: Vec<FrozenTool>,
    /// Reasoning effort chosen for the session (`None`: nobody chose; `"none"`: no reasoning).
    pub reasoning_effort: Option<String>,
    /// The session asked for the fast mode (a priority service tier, when its model has one).
    pub fast: bool,
    /// The session may spread work over many sub-agents (see [`crate::fan_out`]).
    pub fan_out: bool,
}

/// Where a tool name leads for one session.
enum Found<'a> {
    Registered(&'a dyn Tool),
    /// The live tool and the frozen `function` object (its schema is the
    /// one the model saw).
    Dynamic(Arc<dyn Tool>, Value),
    /// Frozen with the session but no longer provided.
    Gone,
    Unknown,
}

impl Found<'_> {
    fn tool(&self) -> Option<&dyn Tool> {
        match self {
            Found::Registered(t) => Some(*t),
            Found::Dynamic(t, _) => Some(t.as_ref()),
            _ => None,
        }
    }
}

/// hermes-agent's names for tools that have another name here.
pub fn upstream_alias(name: &str) -> Option<&'static str> {
    match name {
        "terminal" => Some("shell_exec"),
        "patch" => Some("patch_file"),
        "process_manage" => Some("process"),
        _ => None,
    }
}

fn tool_allowed(allowed: &Option<Vec<String>>, name: &str) -> bool {
    allowed
        .as_ref()
        .is_none_or(|list| list.iter().any(|n| n == name))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMessage {
    /// `"system"`, `"user"`, `"assistant"` or `"tool"`.
    pub role: String,
    pub content: String,
    pub interrupted: bool,
    /// Display hint kept with the message (`None` = ordinary).
    pub display_kind: Option<String>,
    /// OpenAI `tool_calls` array (JSON text) of an assistant message.
    pub tool_calls_json: Option<String>,
    /// Id of the call a `tool` message answers.
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewHistoryMessage {
    pub role: String,
    pub content: String,
    pub interrupted: bool,
    /// Display hint kept with the message (`None` = ordinary).
    pub display_kind: Option<String>,
    /// OpenAI `tool_calls` array (JSON text) of an assistant message.
    pub tool_calls_json: Option<String>,
    /// Id of the call a `tool` message answers.
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RepoError {
    #[error("session not found")]
    NotFound,
    #[error("content too large")]
    TooLarge,
    #[error("storage error: {0}")]
    Other(String),
}

/// Persistence port of the agent; implemented by `neo-store`.
#[async_trait::async_trait]
pub trait SessionRepo: Send + Sync {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError>;
    async fn history(&self, id: &str) -> Result<Vec<HistoryMessage>, RepoError>;
    /// Persists a message and returns its global row id.
    async fn append(&self, id: &str, msg: NewHistoryMessage) -> Result<i64, RepoError>;

    /// Replaces the history rows BEFORE index `keep_from` (an index into [`SessionRepo::history`])
    /// with one hidden `user` message holding `summary`, which the model still reads. System rows
    /// are never removed. Returns how many rows went. The session's compression counter grows and
    /// its usage anchor is cleared. The default refuses (an in-memory repo does not compact).
    async fn compact_before(
        &self,
        _id: &str,
        _keep_from: usize,
        _summary: String,
    ) -> Result<usize, RepoError> {
        Err(RepoError::Other("compaction is not supported".into()))
    }

    /// From now on the model reads [`crate::context::pruned_text`] instead of these rows (indices into
    /// [`SessionRepo::history`], tool results only), and `history` returns that text for them; what the
    /// person sees keeps the whole result. Returns how many changed. The default changes nothing.
    async fn prune_results(&self, _id: &str, _rows: &[usize]) -> Result<usize, RepoError> {
        Ok(0)
    }

    /// The usage kept for the session (`None`: nothing recorded or not supported).
    async fn usage_state(&self, _id: &str) -> Result<Option<StoredUsage>, RepoError> {
        Ok(None)
    }

    /// Adds the usage of one model call to the session's totals and moves its anchor.
    async fn record_usage(&self, _id: &str, _usage: UsageUpdate) -> Result<(), RepoError> {
        Ok(())
    }
}

/// Usage of a session as kept by the repo (totals, and the last model call as an anchor).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoredUsage {
    /// Prompt tokens, summed over every model call.
    pub input: u64,
    /// Completion tokens, summed over every model call.
    pub output: u64,
    /// Model calls.
    pub calls: u64,
    /// Compressions done.
    pub compressions: u64,
    /// `prompt_tokens` of the last call that reported usage.
    pub last_prompt: u64,
    pub last_completion: u64,
    /// History rows the last request covered; `None` once the rows changed (compression, model
    /// switch): the anchor no longer describes the history.
    pub anchor_rows: Option<usize>,
}

/// One model call's usage, to add to a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageUpdate {
    /// The model that served the call when it is not the session's (`routing.auto`: the session
    /// names the routing alias, the call went to a tier's model). `None`: the session's model.
    pub model: Option<String>,
    /// The difficulty tier the router chose (`routing.auto`), when `model` comes from it.
    pub tier: Option<String>,
    pub prompt: u64,
    pub completion: u64,
    /// Dollars the provider reported billing for the call, in nano-dollars (0: none reported).
    pub cost_nusd: u64,
    /// Part of `prompt` read from the provider's prompt cache (0: none reported).
    pub cached: u64,
    /// History rows the request covered.
    pub anchor_rows: usize,
    /// The person's own key paid for the call.
    pub own_key: bool,
}

/// The call ids of a stored `tool_calls` value, when it is a non-empty array
/// whose every element has a string `id`.
fn call_ids(v: &Value) -> Option<Vec<String>> {
    let a = v.as_array().filter(|a| !a.is_empty())?;
    a.iter()
        .map(|c| c["id"].as_str().map(str::to_string))
        .collect()
}

/// Replaces every `function.arguments` that is not the text of a JSON object
/// with `"{}"` (rows written before arguments were sanitized on write).
fn sanitize_call_arguments(v: &mut Value) {
    let Some(calls) = v.as_array_mut() else {
        return;
    };
    for c in calls {
        let ok = c["function"]["arguments"]
            .as_str()
            .is_some_and(|a| matches!(serde_json::from_str::<Value>(a), Ok(Value::Object(_))));
        if !ok {
            if let Some(f) = c.get_mut("function").and_then(Value::as_object_mut) {
                f.insert("arguments".into(), Value::String("{}".into()));
            }
        }
    }
}

fn tool_message(id: String, content: &str) -> ChatMessage {
    ChatMessage {
        role: "tool".into(),
        content: content.into(),
        tool_calls: None,
        tool_call_id: Some(id),
    }
}

/// Converts the stored history into request messages.
///
/// An assistant row whose stored `tool_calls_json` is not a non-empty array of
/// calls with ids (unparsable, `[]`, ...) becomes a plain assistant text
/// message (dropped when its text is empty), and the `tool` rows directly
/// following it are dropped too: the call ids are unreadable, and a `tool`
/// message without its `tool_calls` would make the provider reject the request.
/// A valid call left without its `tool` row (crash or storage failure in the
/// middle of a tool round) gets a synthetic interrupted `tool` message, and
/// arguments that are not a JSON object are replaced by `{}`, so the session
/// stays usable with strict providers.
pub(crate) fn history_to_chat(history: Vec<HistoryMessage>) -> Vec<ChatMessage> {
    let mut out = Vec::with_capacity(history.len());
    let mut dropping_tools = false;
    // Calls of the last assistant message still waiting for their `tool` row.
    let mut open: Vec<String> = Vec::new();
    for m in history {
        if m.role == "tool" {
            if dropping_tools {
                continue;
            }
            if let Some(id) = &m.tool_call_id {
                open.retain(|o| o != id);
            }
        } else {
            out.extend(open.drain(..).map(|id| tool_message(id, INTERRUPTED_CALL)));
            dropping_tools = false;
        }
        let mut tool_calls = None;
        if let Some(raw) = &m.tool_calls_json {
            let parsed = serde_json::from_str::<Value>(raw)
                .ok()
                .and_then(|v| call_ids(&v).map(|ids| (v, ids)));
            match parsed {
                Some((mut v, ids)) => {
                    sanitize_call_arguments(&mut v);
                    tool_calls = Some(v);
                    open = ids;
                }
                None => {
                    dropping_tools = true;
                    if m.content.is_empty() {
                        continue;
                    }
                }
            }
        }
        out.push(ChatMessage {
            role: m.role,
            content: m.content,
            tool_calls,
            tool_call_id: m.tool_call_id,
        });
    }
    out.extend(open.drain(..).map(|id| tool_message(id, INTERRUPTED_CALL)));
    out
}

/// Merges runs of CONSECUTIVE `user` messages (all plain text) into one,
/// joined with `\n\n`. Applied to the model request only: the stored history
/// is never touched. Any other role (assistant, even an interrupted one,
/// system, tool) breaks a run and is passed through unchanged. Idempotent.
pub(crate) fn merge_consecutive_users(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::with_capacity(messages.len());
    for m in messages {
        match out.last_mut() {
            Some(prev) if prev.role == "user" && m.role == "user" => {
                prev.content.push_str("\n\n");
                prev.content.push_str(&m.content);
            }
            _ => out.push(m),
        }
    }
    out
}

/// Longest prefix of `s` of at most `max` bytes, on a char boundary.
fn prefix(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Content of a stored `tool` message: no NUL (the store refuses it), at most
/// `max` bytes (the tool's cap, see [`MAX_TOOL_OUTPUT_CEILING_BYTES`]). When cut: the beginning and
/// the end (where a log says what went wrong), with what was left out in between.
fn cap_tool_output(s: String, max: usize) -> String {
    cap_tool_output_cut(s, max).0
}

/// [`cap_tool_output`], also telling whether the content was cut.
fn cap_tool_output_cut(s: String, max: usize) -> (String, bool) {
    let max = max.clamp(TRUNCATION_MARKER.len(), MAX_TOOL_OUTPUT_CEILING_BYTES);
    let s = if s.contains('\0') {
        s.replace('\0', "\u{FFFD}")
    } else {
        s
    };
    if s.len() <= max {
        return (s, false);
    }
    let half = max.saturating_sub(OMITTED_MARKER_ROOM) / 2;
    if half < MIN_KEPT_END {
        let mut out = prefix(&s, max - TRUNCATION_MARKER.len()).to_string();
        out.push_str(TRUNCATION_MARKER);
        return (out, true);
    }
    // Whole lines on both sides, unless a line is so long that half of the room would be lost.
    let mut head = prefix(&s, half);
    if let Some(n) = head.rfind('\n').filter(|n| *n >= half / 2) {
        head = &head[..n];
    }
    let mut from = s.len() - half;
    while !s.is_char_boundary(from) {
        from += 1;
    }
    if let Some(n) = s[from..].find('\n').filter(|n| *n <= half / 2) {
        from += n + 1;
    }
    let omitted = s[head.len()..from].trim_matches('\n');
    let out = format!(
        "{head}\n[... {} lines ({} bytes) omitted ...]\n{}",
        omitted.split('\n').count(),
        omitted.len(),
        &s[from..]
    );
    (out, true)
}

fn plain_message(role: &str, content: &str) -> ChatMessage {
    ChatMessage {
        role: role.to_owned(),
        content: content.to_owned(),
        tool_calls: None,
        tool_call_id: None,
    }
}

/// Arguments of a call: a JSON object (an empty text counts as `{}`).
fn parse_args(raw: &str) -> Result<Value, String> {
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(v) if v.is_object() => Ok(v),
        Ok(_) => Err("the arguments must be a JSON object".into()),
        Err(e) => Err(format!("the arguments are not valid JSON ({e})")),
    }
}

/// What [`Agent::stream_text`] got: the whole answer, how long it took and what it used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextAnswer {
    pub text: String,
    /// The model stopped at its output limit: `text` is incomplete.
    pub cut: bool,
    pub elapsed: Duration,
    /// Prompt and completion tokens; both 0 when the provider reported none.
    pub prompt: u32,
    pub completion: u32,
    /// Part of `prompt` the provider read from its cache.
    pub cached: u32,
    /// Dollars the provider reported billing, in nano-dollars (0: none reported).
    pub cost_nusd: u64,
    /// The person's own key paid for the answer.
    pub own_key: bool,
}

/// What [`Agent::probe`] saw of a model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolProbe {
    /// It called the tool it was asked to call.
    pub called: bool,
    pub elapsed: Duration,
    pub prompt: u32,
    pub completion: u32,
    pub cached: u32,
    pub cost_nusd: u64,
}

/// Token usage of a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnUsage {
    /// Prompt tokens, summed over the turn's model calls.
    pub prompt: u32,
    /// Completion tokens, summed over the turn's model calls.
    pub completion: u32,
    /// Model calls made by the turn (one per tool round, plus the closing one).
    pub calls: u32,
    /// Prompt tokens of the last model call that reported usage (the context
    /// actually used).
    pub last_prompt: u32,
    /// Dollars the provider reported billing for the turn's calls, in nano-dollars (0: none reported).
    pub cost_nusd: u64,
    /// Part of `prompt` read from the provider's prompt cache (0: none reported).
    pub cached: u32,
}

/// How a turn ended.
///
/// The terminal events (`AgentEvent::Interrupted`, `AgentEvent::Error`)
/// are best-effort: they are not awaited, so a stalled or dropped consumer, or
/// a cancellation racing the error, can lose them. The caller must therefore
/// derive its terminal signal from the value returned by `run_turn`, never
/// rely on having seen a terminal event.
///
/// `row_ids` lists, in persist order, the global ids of EVERY row this call
/// persisted: for [`Agent::run_turn_persisted`] that excludes the prompt
/// (stored by the caller), for [`Agent::run_turn`] it starts with the user
/// row. `usage` is `Some` when the provider reported usage at least once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    /// The full reply was streamed and persisted under `assistant_row_id`
    /// (global message id), the last of `row_ids`.
    Completed {
        assistant_row_id: i64,
        row_ids: Vec<i64>,
        usage: Option<TurnUsage>,
        /// The reply is incomplete: the model reached its output limit, and again when asked to go on.
        cut: bool,
    },
    /// Cancelled, or the events receiver was dropped. Any partial text was
    /// persisted with `interrupted = true`; `assistant_row_id` is its global
    /// id, or else the id of the last assistant row (with tool calls) this turn
    /// persisted, `None` when the turn persisted no assistant row.
    Interrupted {
        assistant_row_id: Option<i64>,
        row_ids: Vec<i64>,
        usage: Option<TurnUsage>,
    },
}

impl TurnOutcome {
    /// The final assistant row (see the variants).
    pub fn assistant_row_id(&self) -> Option<i64> {
        match self {
            TurnOutcome::Completed {
                assistant_row_id, ..
            } => Some(*assistant_row_id),
            TurnOutcome::Interrupted {
                assistant_row_id, ..
            } => *assistant_row_id,
        }
    }

    /// Every row persisted by the call, in persist order.
    pub fn row_ids(&self) -> &[i64] {
        match self {
            TurnOutcome::Completed { row_ids, .. } | TurnOutcome::Interrupted { row_ids, .. } => {
                row_ids
            }
        }
    }

    pub fn usage(&self) -> Option<TurnUsage> {
        match self {
            TurnOutcome::Completed { usage, .. } | TurnOutcome::Interrupted { usage, .. } => *usage,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentError {
    #[error("storage: {0}")]
    Repo(#[from] RepoError),
    #[error("llm: {0}")]
    Llm(#[from] LlmError),
    #[error("empty reply from the model")]
    EmptyReply,
    #[error("reply too large")]
    ReplyTooLarge,
    /// The model reached its output limit before it wrote anything (its thinking counts in it).
    #[error("the model reached its output limit before it answered")]
    OutputLimit,
    #[error("the last stored message is not a user message")]
    MissingUserMessage,
    /// A `pre_llm_call` hook refused the turn before any request was sent (the reason is the
    /// hook's own, already bounded and masked; it goes to the journal, not to the client).
    #[error("blocked by a hook: {0}")]
    Blocked(String),
}

impl AgentError {
    /// Running the same turn again may succeed (a transient provider or network failure).
    pub fn is_retryable(&self) -> bool {
        matches!(self, AgentError::Llm(e) if e.is_retryable())
    }
}

/// `session` / `always` approvals by session id, then `pattern_key`, bounded.
#[derive(Default)]
struct ApprovalMemory {
    by_session: HashMap<String, HashSet<String>>,
    /// Sessions from least to most recently used.
    order: VecDeque<String>,
}

impl ApprovalMemory {
    fn touch(&mut self, session: &str) {
        if let Some(i) = self.order.iter().position(|s| s == session) {
            if let Some(s) = self.order.remove(i) {
                self.order.push_back(s);
            }
        }
    }

    fn contains(&mut self, session: &str, key: &str) -> bool {
        let hit = self
            .by_session
            .get(session)
            .is_some_and(|s| s.contains(key));
        if hit {
            self.touch(session);
        }
        hit
    }

    /// No-op for a key over [`MAX_PATTERN_KEY_BYTES`] or a session already
    /// holding [`MAX_SESSION_APPROVALS`] keys (the decision counts as `once`).
    fn remember(&mut self, session: &str, key: &str) {
        if key.len() > MAX_PATTERN_KEY_BYTES {
            return;
        }
        if let Some(set) = self.by_session.get_mut(session) {
            if set.len() < MAX_SESSION_APPROVALS {
                set.insert(key.to_string());
            }
            self.touch(session);
            return;
        }
        if self.by_session.len() >= MAX_APPROVAL_SESSIONS {
            if let Some(old) = self.order.pop_front() {
                self.by_session.remove(&old);
            }
        }
        self.by_session
            .insert(session.to_string(), HashSet::from([key.to_string()]));
        self.order.push_back(session.to_string());
    }

    fn forget(&mut self, session: &str) {
        if self.by_session.remove(session).is_some() {
            self.order.retain(|s| s != session);
        }
    }
}

/// Context added to ONE turn's model requests: never stored, never shown as history, and only for
/// the primary agent (a child never gets it). It is DATA: its source fences and bounds it.
#[async_trait::async_trait]
pub trait TurnContext: Send + Sync {
    /// A block for the system message; `None`: nothing. It must be the SAME from one turn to the
    /// next: the system message comes first, a change there makes the provider read the whole
    /// conversation again instead of its cache.
    async fn context_for(&self, session: &str, user_text: &str) -> Option<String>;

    /// What is recalled for the turn whose last user message is `user_text`, different each time:
    /// sent after the conversation ([`ChatRequest::notes`]), past the cached prefix.
    async fn recall_for(&self, _session: &str, _user_text: &str) -> Option<String> {
        None
    }

    /// `rows` rows of the history are about to be replaced by a summary (primary agent only). Counts
    /// only, never the text. Must not block: a provider is told through a bounded queue.
    async fn pre_compress(&self, _session: &str, _rows: usize) {}
}

/// Automatic routing (`routing.auto`): picks, for ONE turn, the model of the difficulty tier of the
/// request. Only a session (or sub-agent) whose model IS the routing alias is routed; any other
/// model is left alone, so routing is chosen per agent, never imposed.
#[async_trait::async_trait]
pub trait TurnRouter: Send + Sync {
    /// The model to run this turn on when `model` is the routing alias; `None`: `model` is not it.
    /// `prompt` is the user message (or the task of a sub-agent). Never fails: a router that cannot
    /// decide answers with its fallback tier.
    async fn route(&self, session: &str, model: &str, prompt: &str) -> Option<Routed>;
}

/// The router's choice for one turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routed {
    /// The model the turn runs on.
    pub model: String,
    /// The tier it was picked for (`simple`, `intermediate`, `complex`): only for the statistics.
    pub tier: String,
    /// The reasoning effort of this turn when the router sets it (`routing.auto.effort`), replacing the
    /// session's; `none` sends nothing (the provider's default). `None`: the session's effort stays.
    pub effort: Option<String>,
    /// Why the router's verdict was not used, when it was not: `unsure` (probability under
    /// `min_confidence`, or an unreadable answer) or `error` (call failed, timed out). The tier is then
    /// `fallback_tier`. `None`: the router chose.
    pub fallback: Option<String>,
}

pub struct Agent {
    llm: Arc<dyn LlmProvider>,
    repo: Arc<dyn SessionRepo>,
    /// Shared with the forks ([`Agent::fork`]).
    tools: Arc<ToolRegistry>,
    /// Shared with the forks: a child asks for the parent's session.
    approvals: Arc<Mutex<ApprovalMemory>>,
    tool_cancel_grace: Duration,
    /// Tool rounds allowed per turn (see [`Agent::with_max_tool_rounds`]).
    max_rounds: usize,
    /// Wait and retry a model call the provider rate limited ([`Agent::with_rate_limit_retry`]).
    rate_retry: bool,
    /// Retries and longest wait of [`Agent::with_rate_limit_retry`].
    retry_bounds: RetryBounds,
    /// A sub-agent ([`Agent::fork`]): the tools of [`forbidden_for_child`]
    /// are refused by name.
    child: bool,
    /// Resolves the frozen `extra_tools` (shared with the forks).
    dynamic: Option<Arc<dyn DynamicTools>>,
    /// Bounds the simultaneous model calls (see [`Agent::with_llm_gate`]).
    llm_gate: Option<Arc<Semaphore>>,
    /// Steering messages (see [`Agent::with_steering`]).
    inbox: Option<Arc<SteerInbox>>,
    /// Steering of the sessions' turns (see [`Agent::steering`]).
    steering: Arc<SessionSteering>,
    /// Automatic compression of the context (see [`Agent::with_context`]); `None`: never.
    context: Option<Arc<dyn ContextResolver>>,
    /// Compression state by session (cooldowns, anti-loop).
    compaction: Arc<Mutex<compaction::CompactionMemory>>,
    /// Told what the automatic compression did (never any content).
    observer: Option<CompactionObserver>,
    /// How long a failed summary blocks the next automatic attempt of its session.
    failure_cooldown: Duration,
    /// The models a session may use (unset: every one); shared with the forks.
    route: Arc<std::sync::OnceLock<Arc<dyn RoutePolicy>>>,
    /// Tools left OUT of the list sent to the model (lazy loading, see [`Agent::with_lazy_tools`]).
    lazy: Vec<String>,
    /// Code Mode: an `execute_code` script may call the session's MCP tools.
    mcp_code_mode: bool,
    /// Masks the secrets of a tool's output (and of the arguments shown to the app) before it is
    /// stored, sent to the app or given back to the model (see [`Agent::with_output_redactor`]).
    redactor: Option<crate::redact::RedactFn>,
    /// For the tools named in `.1` (the user's own words read back, such as `session_search`), only
    /// this masking applies instead of `redactor`: the values the server knows, not the shapes.
    redactor_known_only: Option<(crate::redact::RedactFn, Vec<String>)>,
    /// The model of a session in plan mode (`routing.plan`), when set.
    plan_model: Option<String>,
    /// Event hooks declared by the human (see [`Agent::with_hooks`]); shared with the forks.
    hooks: Option<Arc<dyn crate::hooks::ToolHooks>>,
    /// Per-turn recalled context (see [`TurnContext`]); never shared with a fork.
    turn_context: Option<Arc<dyn TurnContext>>,
    /// What the cards say about untrusted content in the context (see [`Agent::with_taint`]).
    taint_policy: crate::taint::TaintPolicy,
    /// Tool names the human declared as untrusted sources, besides the built-in ones.
    taint_tools: Vec<String>,
    /// Sessions in plan mode: read-only tools only (see [`crate::plan_mode`]); shared with the forks.
    plan: crate::plan_mode::PlanModes,
    /// Per-session ceilings on one turn (see [`crate::budget`]); the primary agent only.
    budgets: crate::budget::Budgets,
    /// Where the configured budgets come from (the server); explicit session budgets win.
    budget_policy: Option<Arc<dyn crate::budget::BudgetPolicy>>,
    /// `routing.auto`: the model of a turn chosen by difficulty; shared with the children.
    turn_router: Option<Arc<dyn TurnRouter>>,
    /// What each call was about to do and did (see [`crate::journal`]); the primary agent only.
    journal: Option<Arc<dyn RunJournal>>,
    /// Where the spans of a turn go (see [`crate::trace`]); not inherited by a sub-agent, which is
    /// given the scope of the call that started it.
    trace_source: Option<Arc<dyn TraceSource>>,
    trace_scope: Option<TraceScope>,
}

enum Sent {
    Ok,
    /// Cancelled or the receiver is gone: the turn must stop.
    Stop,
}

/// One complete call of a model reply.
struct PendingCall {
    id: String,
    name: String,
    /// Raw arguments text (as streamed).
    args: String,
    /// Refused before running (e.g. arguments over the round budget).
    refused: Option<String>,
}

impl PendingCall {
    /// Arguments as stored and replayed: the raw text when it is a JSON
    /// object, else `{}` (the `tool` message tells the model what was wrong).
    fn stored_args(&self) -> &str {
        if self.refused.is_none() && !self.args.trim().is_empty() && parse_args(&self.args).is_ok()
        {
            &self.args
        } else {
            "{}"
        }
    }
}

#[derive(Default)]
struct CallAcc {
    id: Option<String>,
    name: Option<String>,
    args: String,
    /// The streamed arguments crossed the per-call cap: the call is refused.
    too_large: bool,
}

/// What one turn has persisted and consumed so far.
#[derive(Default)]
struct TurnState {
    trace: Option<TraceScope>,
    rows: Vec<i64>,
    /// Last assistant row with tool calls.
    last_assistant: Option<i64>,
    usage: TurnUsage,
    usage_reported: bool,
    /// `(prompt, completion, cost, cached)` of the last model call, until the loop has taken it.
    fresh_usage: Option<(u32, u32, u64, u32)>,
    /// The fallback that answered the last call, when the model asked for did not.
    answered_by: Option<String>,
    /// The person's own key paid for the last call.
    own_key: bool,
    /// What the model already wrote of a reply that is being continued (see [`MAX_CONTINUATIONS`]).
    carried: String,
    /// The closing reply is incomplete: the model reached its output limit.
    cut: bool,
    /// Per `(tool, arguments)` of this turn: the last result (hashed) and how often it came back.
    seen: std::collections::HashMap<(String, String), (u64, u32)>,
}

/// From this many identical results of one identical call, the model is told to change course.
const REPEATS_BEFORE_NOTE: u32 = 3;

impl TurnState {
    /// `content`, followed by a note when this very call keeps returning this very result (a loop
    /// that burns paid rounds). A changed result (polling that progresses) starts the count again.
    fn note_repeat(&mut self, call: &PendingCall, content: String) -> String {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        content.hash(&mut h);
        let now = h.finish();
        let entry = self
            .seen
            .entry((call.name.clone(), call.args.clone()))
            .or_insert((now, 0));
        *entry = (now, if entry.0 == now { entry.1 + 1 } else { 1 });
        let n = entry.1;
        if n < REPEATS_BEFORE_NOTE {
            return content;
        }
        format!(
            "{content}\n[note: this exact call has now returned this exact result {n} times in \
             this turn; calling it again will not help. Change the arguments, use another tool, or \
             tell the user what blocks you.]"
        )
    }

    fn usage(&self) -> Option<TurnUsage> {
        self.usage_reported.then_some(self.usage)
    }
}

/// End of one model call.
enum Round {
    /// The reply is complete.
    Reply {
        text: String,
        calls: Vec<PendingCall>,
        reasoning: Reasoning,
        /// The model stopped at its output limit: the text, or the last call, is unfinished.
        cut: bool,
    },
    /// The turn ends with this result (already persisted and reported).
    End(Result<TurnOutcome, AgentError>),
}

/// How a call's execution ended.
enum Exec {
    /// Ran (or was refused) normally: output, or a tool error for the model.
    Done(Result<String, String>),
    /// The turn stopped (cancel or consumer gone); the tool's own result when
    /// it returned within the grace period.
    Stopped(Option<Result<String, String>>),
}

/// End of one tool call.
struct CallEnd {
    /// Content of the `tool` message (capped).
    content: String,
    /// The `tool` message is marked interrupted.
    interrupted: bool,
    /// The tool answered with an error (or the call was refused).
    error: bool,
    /// The turn must stop after persisting this call.
    stop: bool,
    /// What the call shows to the model besides `content` ([`Tool::take_images`]).
    images: Vec<String>,
}

/// Results with images a request carries at most, and how many are left once that is exceeded: dropping several at
/// once keeps the start of the request the same from one round to the next, which the prompt caches need.
const IMAGES_MAX: usize = 8;
const IMAGES_KEPT: usize = 3;

/// Adds the images of a call to those of the turn (`shown`, oldest first).
fn show(shown: &mut Vec<(String, Vec<String>)>, call: &str, images: Vec<String>) {
    if images.is_empty() {
        return;
    }
    shown.push((call.to_owned(), images));
    if shown.len() > IMAGES_MAX {
        shown.drain(..shown.len() - IMAGES_KEPT);
    }
}

/// What a call runs within: the turn's session, its frozen tool set and its
/// channels to the client.
#[derive(Clone, Copy)]
struct Scope<'a> {
    session: &'a str,
    /// Tools offered to the session (`None`: all registered).
    allowed: &'a Option<Vec<String>>,
    /// Dynamic tools frozen with the session.
    extra: &'a [FrozenTool],
    cancel: &'a CancellationToken,
    events: &'a mpsc::Sender<AgentEvent>,
    interaction: &'a dyn TurnInteraction,
    /// Untrusted content the context has read so far (see [`crate::taint`]).
    taint: &'a Mutex<crate::taint::Taint>,
    /// Where the spans of this call hang.
    trace: Option<&'a TraceScope>,
}

/// Why a call is not run.
enum Refusal {
    /// A tool error (shown to the model as `error: ...`).
    Error(String),
    /// Blocked by the user's answer (shown as is).
    Blocked(&'static str),
    /// The turn stopped while asking.
    Stopped,
}

const DENIED: &str = "BLOCKED: the user denied this command; it was not run. Do not retry it.";
const EXPIRED: &str =
    "BLOCKED: the approval request expired without an answer; the command was not run.";

/// One nested call asked by a running tool, answered on `reply`.
struct NestedRequest {
    session: String,
    tool: String,
    args: Value,
    reply: oneshot::Sender<Result<ToolOutput, String>>,
}

/// The [`ToolHost`] of one running call: a handle on the request channel the
/// agent serves while the call's future is pending (the agent borrows the
/// turn's interaction, so the host cannot hold it).
struct NestedHost {
    tx: mpsc::Sender<NestedRequest>,
}

#[async_trait::async_trait]
impl ToolHost for NestedHost {
    async fn call_nested(
        &self,
        session: &str,
        tool: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<ToolOutput, String> {
        let (reply, answer) = oneshot::channel();
        let req = NestedRequest {
            session: session.to_string(),
            tool: tool.to_string(),
            args,
            reply,
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(NESTED_INTERRUPTED.into()),
            r = self.tx.send(req) => r.map_err(|_| NESTED_INTERRUPTED.to_string())?,
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(NESTED_INTERRUPTED.into()),
            r = answer => r.unwrap_or_else(|_| Err(NESTED_INTERRUPTED.into())),
        }
    }
}

/// Retries of a model call after a rate limit (HTTP 429), and the longest wait accepted for one, unless
/// [`Agent::with_rate_limit_bounds`] says otherwise.
pub const RATE_LIMIT_RETRIES: u32 = 2;
pub const RATE_LIMIT_MAX_WAIT_S: u32 = 30;
/// Retries after a failure that passes (server error, network, timeout, stream cut before its first word),
/// unless [`Agent::with_transient_retries`] says otherwise.
pub const TRANSIENT_RETRIES: u32 = 2;
/// A call that took the whole timeout is tried again once: each try costs that time again, and the
/// provider may have worked, and billed, for nothing.
const TIMEOUT_RETRIES: u32 = 1;

/// How often and how long a model call that failed is tried again.
#[derive(Debug, Clone, Copy)]
struct RetryBounds {
    rate_limit: u32,
    transient: u32,
    max_wait_s: u32,
}

/// The tries of one model call.
#[derive(Debug, Clone, Copy, Default)]
struct Tries {
    rate_limit: u32,
    transient: u32,
}

/// The next try of a call: when, and which one it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Retry {
    wait_s: u32,
    attempt: u32,
    max: u32,
}

impl RetryBounds {
    /// Whether to try again after `e`, or `None` when it would fail the same way, when there were enough
    /// tries, or when the provider asks to wait longer than accepted. Nothing of an answer was received and
    /// no tool was run: the same request can be sent again. `jitter` (0 to 1) spreads the clients that
    /// failed together.
    fn next(&self, e: &LlmError, tries: &mut Tries, jitter: f64) -> Option<Retry> {
        let rate_limited = matches!(
            e,
            LlmError::Throttled { .. }
                | LlmError::Status {
                    class: ErrorClass::RateLimited,
                    ..
                }
        );
        let (count, max, wait_s) = if rate_limited {
            let after = tries.rate_limit;
            (
                &mut tries.rate_limit,
                self.rate_limit,
                if after == 0 { 5 } else { 15 },
            )
        } else {
            let max = match e {
                LlmError::Timeout(_) | LlmError::Status { code: 408, .. } => {
                    self.transient.min(TIMEOUT_RETRIES)
                }
                LlmError::Network(_)
                | LlmError::Truncated
                | LlmError::Status {
                    class: ErrorClass::Server,
                    ..
                } => self.transient,
                // Every model of the chain was tried already, and nothing else changes by itself.
                _ => return None,
            };
            // 1 s, 2 s, 4 s…, of which the second half is drawn at random.
            let full = f64::from(1u32 << tries.transient.min(9));
            let wait = (full / 2.0 + full / 2.0 * jitter.clamp(0.0, 1.0)).ceil() as u32;
            (&mut tries.transient, max, wait.min(self.max_wait_s))
        };
        let wait_s = e.retry_after().unwrap_or(wait_s).max(1);
        if *count >= max || wait_s > self.max_wait_s {
            return None;
        }
        *count += 1;
        Some(Retry {
            wait_s,
            attempt: *count,
            max,
        })
    }
}

/// A number drawn between 0 and 1.
fn jitter() -> f64 {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 2];
    let _ = ring::rand::SystemRandom::new().fill(&mut b);
    f64::from(u16::from_le_bytes(b)) / f64::from(u16::MAX)
}

fn describe(e: &LlmError) -> String {
    match e {
        LlmError::Throttled { retry_after_s } => {
            return format!(
                "the provider is rate limiting requests (HTTP 429): try again in {retry_after_s} s"
            )
        }
        LlmError::Status {
            class,
            code,
            detail,
        } => {
            let base = match class {
                ErrorClass::RateLimited => "the provider is rate limiting requests (HTTP 429)",
                ErrorClass::Server => "the provider reported a server error",
                ErrorClass::ContextExceeded => {
                    "the conversation exceeds the model's context window"
                }
                ErrorClass::Auth if *code == 403 => {
                    "the provider denied access (HTTP 403): the key may not be allowed for this model"
                }
                ErrorClass::Auth => "the provider rejected the credentials",
                ErrorClass::Other => "the provider rejected the request",
            };
            // The provider's own reason, when it gave one: it tells a refused key from a moderation
            // flag, a spending limit or an unsupported parameter, which the status alone cannot.
            return match (&detail.0, class) {
                (Some(d), ErrorClass::Auth) if *code == 403 => {
                    format!("the provider denied access (HTTP 403): {d}")
                }
                (Some(d), ErrorClass::Auth | ErrorClass::Other) => {
                    format!("{base} (HTTP {code}): {d}")
                }
                // A rate limit, a server error or a full context say all there is to say.
                (Some(_), _) => base.to_string(),
                (None, _) => base.to_string(),
            };
        }
        LlmError::Network(_) => "network error while contacting the provider",
        LlmError::Timeout(_) => "the provider did not answer in time",
        LlmError::NotAllowed(_) => "this model is not allowed for this profile",
        LlmError::OwnKeyMissing(_) => "this model needs your own API key",
        LlmError::Decode(_) => "the provider sent an unreadable response",
        LlmError::Truncated => "the provider's stream ended unexpectedly",
        LlmError::OutputLimit => "the model reached its output limit before it finished",
        LlmError::FallbackExhausted { .. } => "every configured model failed",
    }
    .to_string()
}

/// Whether `v` serializes to at most `max` bytes (stops counting past it).
fn fits_json(v: &Value, max: usize) -> bool {
    struct Budget(usize);
    impl std::io::Write for Budget {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(b.len())
                .ok_or_else(|| std::io::Error::other("over budget"))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(max), v).is_ok()
}

fn tool_result(r: Result<crate::tool::ToolOutput, String>) -> Result<String, String> {
    match r {
        Ok(out) => Ok(out.content),
        Err(e) => Err(format!("error: {e}")),
    }
}

impl Agent {
    pub fn new(
        llm: impl LlmProvider + 'static,
        repo: Arc<dyn SessionRepo>,
        tools: ToolRegistry,
    ) -> Agent {
        Agent {
            llm: Arc::new(llm),
            repo,
            tools: Arc::new(tools),
            approvals: Arc::new(Mutex::new(ApprovalMemory::default())),
            tool_cancel_grace: TOOL_CANCEL_GRACE,
            max_rounds: MAX_TOOL_ROUNDS,
            rate_retry: false,
            retry_bounds: RetryBounds {
                rate_limit: RATE_LIMIT_RETRIES,
                transient: TRANSIENT_RETRIES,
                max_wait_s: RATE_LIMIT_MAX_WAIT_S,
            },
            child: false,
            dynamic: None,
            llm_gate: None,
            inbox: None,
            steering: Arc::new(SessionSteering::new()),
            context: None,
            compaction: Arc::new(Mutex::new(compaction::CompactionMemory::default())),
            observer: None,
            failure_cooldown: compaction::FAILURE_COOLDOWN,
            route: Arc::default(),
            lazy: Vec::new(),
            mcp_code_mode: false,
            redactor: None,
            redactor_known_only: None,
            plan_model: None,
            turn_router: None,
            journal: None,
            trace_source: None,
            trace_scope: None,
            hooks: None,
            turn_context: None,
            taint_policy: crate::taint::TaintPolicy::default(),
            taint_tools: Vec::new(),
            plan: Default::default(),
            budgets: Default::default(),
            budget_policy: None,
        }
    }

    /// The sessions in plan mode (the server shares the same set with the tool that leaves it).
    pub fn with_plan_modes(mut self, plan: crate::plan_mode::PlanModes) -> Agent {
        self.plan = plan;
        self
    }

    /// Where the configured budgets (`budget:`) come from.
    pub fn with_budget_policy(mut self, policy: Arc<dyn crate::budget::BudgetPolicy>) -> Agent {
        self.budget_policy = Some(policy);
        self
    }

    pub fn budgets(&self) -> &crate::budget::Budgets {
        &self.budgets
    }

    /// Why the day's budget of `session` forbids more work, when it does (asked before each agent of a
    /// fan-out, which is not a turn of the session).
    pub async fn daily_exhausted(&self, session: &str) -> Option<String> {
        self.budget_policy.as_ref()?.daily_exhausted(session).await
    }

    pub fn plan_modes(&self) -> &crate::plan_mode::PlanModes {
        &self.plan
    }

    /// Provenance of the context (see [`crate::taint`]): `policy` tells what a card says and does
    /// once an untrusted tool (`web_*`, MCP, or a name of `extra_sources`) has answered.
    /// Inherited by the children.
    pub fn with_taint(
        mut self,
        policy: crate::taint::TaintPolicy,
        extra_sources: Vec<String>,
    ) -> Agent {
        self.taint_policy = policy;
        self.taint_tools = extra_sources;
        self
    }

    /// Every tool output passes through `redactor` BEFORE it is capped, stored, sent to the app as
    /// an event or given back to the model: a secret the redactor knows never reaches any of them
    /// in clear. The arguments shown in the events are masked too (the arguments the tool runs with
    /// are not touched). Inherited by the children ([`Agent::fork`]).
    pub fn with_output_redactor(mut self, redactor: crate::redact::RedactFn) -> Agent {
        self.redactor = Some(redactor);
        self
    }

    /// `routing.plan`: while a session is in plan mode its turns run on this model (declared alias)
    /// instead of the session's; approving the plan gives the session its own model back.
    pub fn with_plan_model(mut self, model: Option<String>) -> Agent {
        self.plan_model = model.filter(|m| !m.trim().is_empty());
        self
    }

    /// Event hooks (`hooks:` of config.yaml): `pre_tool_call` may refuse a call, `post_tool_call`
    /// and `turn_end` only observe. Inherited by the children ([`Agent::fork`]).
    pub fn with_hooks(mut self, hooks: Arc<dyn crate::hooks::ToolHooks>) -> Agent {
        self.hooks = Some(hooks);
        self
    }

    /// For the tools of `names`, only `known_only` (the values the server knows) masks their output
    /// instead of the full masking: they hand back the user's own words (an explicit read of a past
    /// conversation), which a shape-based masker would alter.
    pub fn with_known_only_redaction(
        mut self,
        known_only: crate::redact::RedactFn,
        names: Vec<String>,
    ) -> Agent {
        self.redactor_known_only = Some((known_only, names));
        self
    }

    fn mask(&self, tool: &str, s: String) -> String {
        if let Some((f, names)) = &self.redactor_known_only {
            if self.redactor.is_some() && names.iter().any(|n| n == tool) {
                return f(&s);
            }
        }
        match &self.redactor {
            Some(f) => f(&s),
            None => s,
        }
    }

    fn mask_args(&self, v: Value) -> Value {
        match &self.redactor {
            Some(f) => crate::redact::redact_json_with(&v, &|s| f(s)),
            None => v,
        }
    }

    /// Code Mode for MCP: an `execute_code` script may call the MCP tools frozen in its session
    /// (same policy as a model call: approval card `via execute_code`, output cap). A child never
    /// gets them (its nested calls are refused by name). Off by default.
    pub fn with_mcp_code_mode(mut self, on: bool) -> Agent {
        self.mcp_code_mode = on;
        self
    }

    /// Whether the nested call made `via` that tool may reach an MCP tool: the lazy `tool_call`
    /// bridge, or an `execute_code` script when Code Mode is on.
    fn mcp_reachable(&self, via: &str) -> bool {
        via == "tool_call" || (via == "execute_code" && self.mcp_code_mode)
    }

    /// Routes the turns of sessions whose model is the routing alias (see [`TurnRouter`]).
    pub fn with_turn_router(mut self, r: Arc<dyn TurnRouter>) -> Agent {
        self.turn_router = Some(r);
        self
    }

    /// Adds recalled context to each primary turn (see [`TurnContext`]).
    pub fn with_turn_context(mut self, c: Arc<dyn TurnContext>) -> Agent {
        self.turn_context = Some(c);
        self
    }

    /// Lazy tools: the `names` are not sent to the model when the session also has the bridge
    /// ([`LAZY_BRIDGE`]: `tool_search` to find them, `tool_call` to run them); a session without both
    /// keeps the full list (a lazy tool would be unreachable). The list sent never changes during
    /// a conversation: nothing is ever added to it (prompt cache). A lazy tool stays in the session's
    /// frozen set, so a call by its own name is served like any other (same approval, same refusals).
    /// A child never gets the bridge and keeps its full (filtered) list. Empty: no effect.
    pub fn with_lazy_tools(mut self, names: Vec<String>) -> Agent {
        self.lazy = names;
        self
    }

    /// The lazy tool a `tool_call` runs, and its arguments; `None`: another call, or one the bridge
    /// answers itself (an MCP tool, a name that is not lazy, malformed arguments).
    fn unbridged(
        &self,
        call: &PendingCall,
        allowed: &Option<Vec<String>>,
    ) -> Option<(String, String)> {
        if call.name != LAZY_BRIDGE[1] || call.refused.is_some() {
            return None;
        }
        let args = parse_args(&call.args).ok()?;
        let args = args.as_object()?;
        if args.keys().any(|k| k != "name" && k != "arguments") {
            return None;
        }
        let name = args.get("name")?.as_str()?.trim();
        let known = self.lazy.iter().any(|l| l == name)
            && !LAZY_BRIDGE.contains(&name)
            && self.tools.get(name).is_some()
            && tool_allowed(allowed, name);
        let inner = match args.get("arguments") {
            None | Some(Value::Null) => "{}".to_owned(),
            Some(v @ Value::Object(_)) => v.to_string(),
            // Some models send the arguments as JSON text.
            Some(Value::String(s)) => parse_args(s).ok()?.to_string(),
            Some(_) => return None,
        };
        known.then(|| (name.to_owned(), inner))
    }

    /// The person allowed `keys` in advance for this session, as the `session` choice of a card does
    /// (same limits: refusals and `security.taint: strict` still win); `false`: takes them back.
    pub fn allow_for_session(&self, session: &str, keys: &[&str], allowed: bool) {
        let mut memory = self.approvals.lock().unwrap();
        for k in keys {
            if allowed {
                memory.remember(session, k);
            } else if let Some(set) = memory.by_session.get_mut(session) {
                set.remove(*k);
            }
        }
    }

    /// One non-streaming completion: the model's whole text answer to `messages`
    /// (no tools). Used for summaries; shares the LLM gate with turns.
    pub async fn complete_text(
        &self,
        model: &str,
        messages: Vec<ChatMessage>,
    ) -> Result<String, LlmError> {
        self.complete_text_limited(model, messages, None).await
    }

    /// [`Agent::complete_text`] with the models the caller may use (`allowed`, declared names):
    /// the fallbacks of `model` are limited to them, `model` itself must be one of them.
    pub async fn complete_text_limited(
        &self,
        model: &str,
        messages: Vec<ChatMessage>,
        allowed: Option<&[String]>,
    ) -> Result<String, LlmError> {
        Ok(self.complete_counted(model, messages, allowed).await?.0)
    }

    /// [`Agent::complete_text`] with what the call took: a caller that keeps its own count.
    pub async fn complete_text_counted(
        &self,
        model: &str,
        messages: Vec<ChatMessage>,
    ) -> Result<(String, TurnUsage), LlmError> {
        self.complete_counted(model, messages, None).await
    }

    async fn complete_counted(
        &self,
        model: &str,
        messages: Vec<ChatMessage>,
        allowed: Option<&[String]>,
    ) -> Result<(String, TurnUsage), LlmError> {
        let _permit = match &self.llm_gate {
            None => None,
            Some(gate) => gate.clone().acquire_owned().await.ok(),
        };
        let ctx = RouteCtx {
            allowed,
            observer: None,
            keys: None,
        };
        // A call beside a turn (a title, a summary, a tool that asks a model) shows in the trace it
        // belongs to. Dropped on an error: recorded as cancelled.
        let mut span = trace::current()
            .or_else(|| self.trace_scope.clone())
            .map(|t| t.start(SpanKind::Model, &format!("chat {model}")));
        if let Some(s) = &mut span {
            s.set("gen_ai.request.model", model);
        }
        let mut out = String::new();
        let mut used = TurnUsage::default();
        let mut continued = 0usize;
        let cut = loop {
            let mut asked = messages.clone();
            if !out.is_empty() {
                asked.push(plain_message("assistant", &out));
                asked.push(plain_message("user", CONTINUE_REPLY));
            }
            let req = ChatRequest {
                messages: asked,
                model: model.to_owned(),
                ..ChatRequest::default()
            };
            let mut tries = Tries::default();
            let mut stream = loop {
                match self.llm.stream_routed(req.clone(), &ctx).await {
                    Ok(s) => break s,
                    Err(e) if self.rate_retry => {
                        let Some(r) = self.retry_bounds.next(&e, &mut tries, jitter()) else {
                            return Err(e);
                        };
                        tokio::time::sleep(Duration::from_secs(u64::from(r.wait_s))).await;
                    }
                    Err(e) => return Err(e),
                }
            };
            let (before, mut cut) = (out.len(), false);
            while let Some(chunk) = stream.next().await {
                match chunk? {
                    LlmChunk::ContentDelta(d) => out.push_str(&d),
                    LlmChunk::Finish(reason) => cut |= crate::llm::is_output_limit(&reason),
                    LlmChunk::Usage {
                        prompt,
                        completion,
                        cost_nusd,
                        cached,
                    } => {
                        used.prompt = used.prompt.saturating_add(prompt);
                        used.completion = used.completion.saturating_add(completion);
                        used.cost_nusd = used.cost_nusd.saturating_add(cost_nusd);
                        used.cached = used.cached.saturating_add(cached);
                        used.calls += 1;
                    }
                    _ => {}
                }
            }
            let wrote = !out[before..].trim().is_empty();
            if !cut || !wrote || continued >= MAX_CONTINUATIONS {
                break cut;
            }
            continued += 1;
        };
        if let Some(mut s) = span {
            s.set("gen_ai.usage.input_tokens", used.prompt);
            s.set("gen_ai.usage.output_tokens", used.completion);
            s.end(if cut {
                SpanStatus::Error
            } else {
                SpanStatus::Ok
            });
        }
        // Half a summary, half a JSON answer: the caller would take it for the whole.
        if cut {
            return Err(LlmError::OutputLimit);
        }
        Ok((out, used))
    }

    /// One plain answer of `model` and of it alone (no tool, no fallback), its text sent to `deltas`
    /// as it comes: what a side by side comparison shows. An answer longer than a stored message is
    /// refused. Shares the LLM gate with turns; the time counted starts once past it.
    pub async fn stream_text(
        &self,
        session: &str,
        model: &str,
        messages: Vec<ChatMessage>,
        effort: Option<String>,
        deltas: mpsc::Sender<String>,
    ) -> Result<TextAnswer, String> {
        let _permit = match &self.llm_gate {
            None => None,
            Some(gate) => gate.clone().acquire_owned().await.ok(),
        };
        let started = std::time::Instant::now();
        let only = [model.to_owned()];
        // A person asked for this answer: their own key pays, as for a turn.
        let keys = match self.route.get() {
            Some(r) => r.own_keys(session).await,
            None => Default::default(),
        };
        let ctx = RouteCtx {
            allowed: Some(&only),
            observer: None,
            keys: Some(&keys),
        };
        let req = ChatRequest {
            messages,
            model: model.to_owned(),
            reasoning_effort: effort,
            ..ChatRequest::default()
        };
        let mut stream = self
            .llm
            .stream_routed(req, &ctx)
            .await
            .map_err(|e| describe(&e))?;
        let mut out = TextAnswer::default();
        if let Some(r) = self.route.get().filter(|_| !keys.is_empty()) {
            out.own_key = r.paid_by_own_key(session, model).await;
        }
        while let Some(chunk) = stream.next().await {
            match chunk.map_err(|e| describe(&e))? {
                LlmChunk::ContentDelta(d) => {
                    if out.text.len() + d.len() > MAX_ASSISTANT_TEXT_BYTES {
                        return Err("the answer is too long".to_owned());
                    }
                    out.text.push_str(&d);
                    // Nobody listens any more: the caller gave up, its future is about to be dropped.
                    let _ = deltas.send(d).await;
                }
                LlmChunk::Usage {
                    prompt,
                    completion,
                    cost_nusd,
                    cached,
                } => {
                    out.cached = cached;
                    out.prompt = prompt;
                    out.completion = completion;
                    out.cost_nusd = cost_nusd;
                }
                LlmChunk::Finish(reason) => out.cut |= crate::llm::is_output_limit(&reason),
                _ => {}
            }
        }
        out.elapsed = started.elapsed();
        if out.cut && out.text.trim().is_empty() {
            return Err(describe(&LlmError::OutputLimit));
        }
        if out.text.trim().is_empty() {
            return Err("empty reply from the model".to_owned());
        }
        Ok(out)
    }

    /// Asks `model`, and it alone, to call a tool that does nothing: does it answer, does it call
    /// tools? A provider that refuses tools is asked again without them. Costs one short exchange.
    pub async fn probe(&self, model: &str) -> Result<ToolProbe, String> {
        let _permit = match &self.llm_gate {
            None => None,
            Some(gate) => gate.clone().acquire_owned().await.ok(),
        };
        let started = std::time::Instant::now();
        let mut seen = match self.probe_once(model, true).await {
            Err(LlmError::Status {
                class: ErrorClass::Other,
                ..
            }) => self.probe_once(model, false).await,
            r => r,
        }
        .map_err(|e| describe(&e))?
        .ok_or("empty reply from the model")?;
        seen.elapsed = started.elapsed();
        Ok(seen)
    }

    /// `None`: neither a word nor a call.
    async fn probe_once(&self, model: &str, tools: bool) -> Result<Option<ToolProbe>, LlmError> {
        const NAME: &str = "ping";
        let only = [model.to_owned()];
        let ctx = RouteCtx {
            allowed: Some(&only),
            observer: None,
            keys: None,
        };
        let tool = json!({"type": "function", "function": {
            "name": NAME,
            "description": "Answers pong.",
            "parameters": {"type": "object", "properties": {}},
        }});
        let ask = if tools {
            "This is a connection test. Call the tool `ping` once, and write nothing."
        } else {
            "This is a connection test. Answer with the single word pong."
        };
        let req = ChatRequest {
            messages: vec![ChatMessage {
                role: "user".to_owned(),
                content: ask.to_owned(),
                tool_calls: None,
                tool_call_id: None,
            }],
            model: model.to_owned(),
            tools: tools.then(|| vec![tool]),
            ..ChatRequest::default()
        };
        let mut stream = self.llm.stream_routed(req, &ctx).await?;
        let (mut out, mut text) = (ToolProbe::default(), false);
        while let Some(chunk) = stream.next().await {
            match chunk? {
                LlmChunk::ContentDelta(d) => text |= !d.trim().is_empty(),
                LlmChunk::ToolCallDelta { name: Some(n), .. } => out.called |= n == NAME,
                LlmChunk::Usage {
                    prompt,
                    completion,
                    cost_nusd,
                    cached,
                } => {
                    out.cached = cached;
                    out.prompt = prompt;
                    out.completion = completion;
                    out.cost_nusd = cost_nusd;
                }
                _ => {}
            }
        }
        Ok((out.called || text).then_some(out))
    }

    /// One non-streaming completion for messages in the OpenAI JSON shape with multi-part
    /// `content` (an image as a data URL: `vision_analyze`). Only `model` is asked (no
    /// fallback), and only when `allowed` lets it; a provider that cannot send such messages
    /// answers an error. Shares the LLM gate with turns.
    pub async fn complete_values(
        &self,
        model: &str,
        messages: Vec<Value>,
        allowed: Option<&[String]>,
    ) -> Result<String, LlmError> {
        let _permit = match &self.llm_gate {
            None => None,
            Some(gate) => gate.clone().acquire_owned().await.ok(),
        };
        let ctx = RouteCtx {
            allowed,
            observer: None,
            keys: None,
        };
        let mut stream = self.llm.stream_values(model, messages, &ctx).await?;
        let mut out = String::new();
        let mut cut = false;
        while let Some(chunk) = stream.next().await {
            match chunk? {
                LlmChunk::ContentDelta(d) => out.push_str(&d),
                LlmChunk::Finish(reason) => cut |= crate::llm::is_output_limit(&reason),
                _ => {}
            }
        }
        if cut {
            out.push_str("\n[incomplete: the model reached its output limit]");
        }
        Ok(out)
    }

    /// A sub-agent over `repo`: same LLM client, same tool registry and same
    /// `session` / `always` approval memory as `self` (a child runs under
    /// its parent's session id, so the parent's answers cover it and its
    /// answers cover the parent). Its turns run the same loop (same
    /// [`MAX_TOOL_ROUNDS`] budget, same argument and output caps), with the
    /// tools of `repo`'s snapshot only, and `delegate_task`, `clarify`,
    /// `execute_code`, `cronjob_manage` refused by name whatever the
    /// snapshot says (depth 1). No gate and no steering unless added.
    /// Like [`Agent::fork`], but NOT a sub-agent: the restrictions of a child (no memory or skill
    /// tools) do not apply, the tools of `repo`'s snapshot decide. For work the server starts
    /// itself with a short, explicit tool list (the skill review), never for a model's own
    /// delegation.
    pub fn fork_with_snapshot_tools(&self, repo: Arc<dyn SessionRepo>) -> Agent {
        let mut a = self.fork(repo);
        a.child = false;
        a
    }

    pub fn fork(&self, repo: Arc<dyn SessionRepo>) -> Agent {
        Agent {
            llm: self.llm.clone(),
            repo,
            tools: self.tools.clone(),
            approvals: self.approvals.clone(),
            tool_cancel_grace: self.tool_cancel_grace,
            // Not inherited: a child's in-memory history is sized for the default budget.
            max_rounds: MAX_TOOL_ROUNDS,
            rate_retry: self.rate_retry,
            retry_bounds: self.retry_bounds,
            child: true,
            dynamic: self.dynamic.clone(),
            llm_gate: None,
            inbox: None,
            steering: Arc::new(SessionSteering::new()),
            // A child runs over an in-memory repo, bounded by its own limits.
            context: None,
            compaction: Arc::new(Mutex::new(compaction::CompactionMemory::default())),
            observer: None,
            failure_cooldown: self.failure_cooldown,
            route: self.route.clone(),
            lazy: Vec::new(),
            mcp_code_mode: false,
            redactor: self.redactor.clone(),
            redactor_known_only: self.redactor_known_only.clone(),
            plan_model: self.plan_model.clone(),
            turn_router: self.turn_router.clone(),
            journal: None,
            trace_source: None,
            trace_scope: None,
            hooks: self.hooks.clone(),
            turn_context: None,
            taint_policy: self.taint_policy,
            taint_tools: self.taint_tools.clone(),
            plan: self.plan.clone(),
            // A child spends its own limits, not its parent's budget.
            budgets: Default::default(),
            budget_policy: self.budget_policy.clone(),
        }
    }

    /// Tells which models each session may use (its profile's `models.allowed`): the fallbacks of
    /// a request are limited to them, and a request for another model is refused.
    pub fn with_route_policy(self, route: Arc<dyn RoutePolicy>) -> Agent {
        self.bind_route_policy(route);
        self
    }

    /// Like [`Agent::with_route_policy`] on an agent already shared (the server binds its session
    /// policies once it has built them). The first policy bound stays.
    pub fn bind_route_policy(&self, route: Arc<dyn RoutePolicy>) {
        let _ = self.route.set(route);
    }

    /// The models `session` may use, `None` for all.
    pub(crate) fn allowed_models(&self, session: &str) -> Option<Vec<String>> {
        self.route.get().and_then(|r| r.allowed_models(session))
    }

    /// Turns on the automatic compression of the context: before each model call, when the
    /// estimated request reaches the threshold `resolver` gives for the session, the older turns
    /// are replaced by a summary (see [`Agent::compress_session`]).
    pub fn with_context(mut self, resolver: Arc<dyn ContextResolver>) -> Agent {
        self.context = Some(resolver);
        self
    }

    /// Reports what the automatic compression did (a log line: counts and fixed classes only).
    pub fn with_compaction_observer(mut self, observer: CompactionObserver) -> Agent {
        self.observer = Some(observer);
        self
    }

    /// Overrides the cooldown after a failed summary (tests).
    pub fn with_failure_cooldown(mut self, cooldown: Duration) -> Agent {
        self.failure_cooldown = cooldown;
        self
    }

    /// Resolves the dynamic tools frozen in the sessions' snapshots.
    pub fn with_dynamic_tools(mut self, dynamic: Arc<dyn DynamicTools>) -> Agent {
        self.dynamic = Some(dynamic);
        self
    }

    fn find<'a>(&'a self, extra: &[FrozenTool], name: &str) -> Found<'a> {
        // The registry wins (`extra` never collides with it, see
        // `usable_extra`).
        if let Some(t) = self.tools.get(name) {
            return Found::Registered(t);
        }
        // An upstream name for a tool this session has under another name (`terminal` for
        // `shell_exec`...): the same tool, with the same approval and the same limits. Only an
        // exact, fixed pair; the model is told nothing new (the list it sees is unchanged).
        if extra.iter().all(|t| t.name() != Some(name)) {
            if let Some(real) = upstream_alias(name) {
                if let Some(t) = self.tools.get(real) {
                    return Found::Registered(t);
                }
            }
        }
        match extra.iter().find(|t| t.name() == Some(name)) {
            Some(f) => match self
                .dynamic
                .as_ref()
                .and_then(|d| d.resolve(&f.provider_key))
            {
                Some(t) => Found::Dynamic(t, f.definition["function"].clone()),
                None => Found::Gone,
            },
            None => Found::Unknown,
        }
    }

    /// Each model call first takes a permit of `gate` (held while the reply
    /// streams, released before its tools run), observing cancellation.
    pub fn with_llm_gate(mut self, gate: Arc<Semaphore>) -> Agent {
        self.llm_gate = Some(gate);
        self
    }

    /// Before each model call, the messages queued in `inbox` are appended
    /// to the history as `user` messages (and so reach that call).
    pub fn with_steering(mut self, inbox: Arc<SteerInbox>) -> Agent {
        self.inbox = Some(inbox);
        self
    }

    /// The steering of the turns of this agent's sessions: the server opens a session's inbox
    /// when its turn starts, and the loop drains it before each model call.
    pub fn steering(&self) -> Arc<SessionSteering> {
        self.steering.clone()
    }

    /// The stored snapshot of a session (what a fork derives its own from).
    pub async fn session_snapshot(&self, session: &str) -> Result<SessionSnapshot, RepoError> {
        self.repo.session(session).await
    }

    /// Tool rounds allowed per turn (default [`MAX_TOOL_ROUNDS`]); at least 1. Not inherited by
    /// the children ([`Agent::fork`]).
    pub fn with_max_tool_rounds(mut self, rounds: usize) -> Agent {
        self.max_rounds = rounds.max(1);
        self
    }

    /// How many times a rate limited call is tried again, and the longest wait accepted for one, in
    /// seconds (`fallback.rate_limit_retries`, `fallback.rate_limit_max_wait_secs`).
    pub fn with_rate_limit_bounds(mut self, retries: u32, max_wait_s: u32) -> Agent {
        self.retry_bounds.rate_limit = retries;
        self.retry_bounds.max_wait_s = max_wait_s;
        self
    }

    /// How many times a call is tried again after a failure that passes (`fallback.transient_retries`).
    pub fn with_transient_retries(mut self, retries: u32) -> Agent {
        self.retry_bounds.transient = retries;
        self
    }

    /// Waits and tries again (bounded: [`RATE_LIMIT_RETRIES`], [`TRANSIENT_RETRIES`],
    /// [`RATE_LIMIT_MAX_WAIT_S`]) when the provider rate limits a model call or fails before its first word,
    /// telling the host through [`AgentEvent::RateLimited`]. Off by default; inherited by the children.
    pub fn with_rate_limit_retry(mut self, on: bool) -> Agent {
        self.rate_retry = on;
        self
    }

    /// Overrides [`TOOL_CANCEL_GRACE`] (tests).
    pub fn with_tool_cancel_grace(mut self, grace: Duration) -> Agent {
        self.tool_cancel_grace = grace;
        self
    }

    pub fn tools(&self) -> &ToolRegistry {
        self.tools.as_ref()
    }

    /// Writes down what each call of a turn is about to do and did (see [`crate::journal`]).
    /// Not inherited by the children ([`Agent::fork`]).
    pub fn with_run_journal(mut self, journal: Arc<dyn RunJournal>) -> Agent {
        self.journal = Some(journal);
        self
    }

    /// Traces the turns of this agent (see [`crate::trace`]).
    pub fn with_trace_source(mut self, source: Arc<dyn TraceSource>) -> Agent {
        self.trace_source = Some(source);
        self
    }

    /// Traces the turns of this agent (a sub-agent) under `scope`.
    pub fn with_trace_scope(mut self, scope: TraceScope) -> Agent {
        self.trace_scope = Some(scope);
        self
    }

    fn turn_trace(&self, session: &str) -> Option<TraceScope> {
        self.trace_scope
            .clone()
            .or_else(|| self.trace_source.as_ref().and_then(|s| s.scope(session)))
    }

    fn run_journal(&self) -> Option<&Arc<dyn RunJournal>> {
        self.journal.as_ref().filter(|_| !self.child)
    }

    /// Forgets the `session` / `always` approvals remembered for `session`
    /// (to call when the session is deleted or evicted).
    pub fn forget_session_approvals(&self, session: &str) {
        self.approvals.lock().unwrap().forget(session);
        self.compaction.lock().unwrap().forget(session);
    }

    /// Sends on the bounded channel, waiting for the consumer but observing `cancel`.
    async fn send(
        events: &mpsc::Sender<AgentEvent>,
        cancel: &CancellationToken,
        ev: AgentEvent,
    ) -> Sent {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Sent::Stop,
            r = events.send(ev) => if r.is_ok() { Sent::Ok } else { Sent::Stop },
        }
    }

    /// Persists a message and records its row id in the turn.
    async fn append(
        &self,
        session: &str,
        msg: NewHistoryMessage,
        st: &mut TurnState,
    ) -> Result<i64, RepoError> {
        let id = self.repo.append(session, msg).await?;
        st.rows.push(id);
        Ok(id)
    }

    /// Persists the partial text, if any, marked interrupted.
    async fn persist_partial(
        &self,
        session: &str,
        text: String,
        st: &mut TurnState,
    ) -> Result<Option<i64>, RepoError> {
        let text = std::mem::take(&mut st.carried) + &text;
        if text.is_empty() {
            return Ok(None);
        }
        self.append(
            session,
            NewHistoryMessage {
                role: "assistant".into(),
                content: text,
                interrupted: true,
                display_kind: None,
                tool_calls_json: None,
                tool_call_id: None,
            },
            st,
        )
        .await
        .map(Some)
    }

    /// Persists `user_text` as the session's next `user` message, then runs
    /// the turn ([`Agent::run_turn_persisted`]) with [`NoInteraction`]: every
    /// approval is refused and `clarify` fails. The outcome's `row_ids` start
    /// with the user row.
    pub async fn run_turn(
        &self,
        session: &str,
        user_text: String,
        cancel: CancellationToken,
        events: mpsc::Sender<AgentEvent>,
    ) -> Result<TurnOutcome, AgentError> {
        self.repo.session(session).await?;
        let mut st = TurnState::default();
        self.append(
            session,
            NewHistoryMessage {
                role: "user".into(),
                content: user_text,
                interrupted: false,
                display_kind: None,
                tool_calls_json: None,
                tool_call_id: None,
            },
            &mut st,
        )
        .await?;
        self.run(session, cancel, events, &NoInteraction, st).await
    }

    /// Runs one turn entirely on the caller's task. The LAST stored message
    /// (a `user` one) is the turn's prompt and is ALREADY persisted: it is not
    /// appended again, and the model request is the system prompt followed by
    /// the stored history.
    ///
    /// Tools: the registered tools are offered to the model. A reply with
    /// calls is persisted (assistant message with `tool_calls`; arguments that
    /// are not a JSON object are stored as `{}`), then the calls run ONE AT A
    /// TIME, each answered by a persisted `tool` message, and the model is
    /// called again. Invalid arguments, unknown tools, refused or expired
    /// approvals and tool failures are `tool` messages the model sees, never a
    /// failed turn. After [`MAX_TOOL_ROUNDS`] executed rounds, a reply that
    /// still asks for tools gets an error `tool` message per call and the
    /// model is called one last time WITHOUT tools for the closing text.
    /// The stored history never holds a call without its `tool` message: on
    /// cancel, the running call (given [`TOOL_CANCEL_GRACE`] to return its own
    /// interrupted result) and the calls not yet run get a `tool` message
    /// marked interrupted.
    ///
    /// The final assistant message is written only once: complete
    /// (`interrupted = false`), or, when the turn is cancelled / fails / is cut
    /// while it streams, as the non-empty partial text with `interrupted =
    /// true`. Cancellation and a dropped `events` receiver both end the turn
    /// with `Ok(TurnOutcome::Interrupted { .. })`. The final `Interrupted`
    /// event is best-effort (not awaited: the consumer may be gone or stalled).
    /// Errors are reported as an `AgentEvent::Error` first, then returned.
    pub async fn run_turn_persisted(
        &self,
        session: &str,
        cancel: CancellationToken,
        events: mpsc::Sender<AgentEvent>,
        interaction: &dyn TurnInteraction,
    ) -> Result<TurnOutcome, AgentError> {
        self.run(session, cancel, events, interaction, TurnState::default())
            .await
    }

    /// One turn, then the `session_end` hooks (every outcome; never for a sub-agent).
    async fn run(
        &self,
        session: &str,
        cancel: CancellationToken,
        events: mpsc::Sender<AgentEvent>,
        interaction: &dyn TurnInteraction,
        st: TurnState,
    ) -> Result<TurnOutcome, AgentError> {
        let r = self
            .run_inner(session, cancel, events, interaction, st)
            .await;
        if let (Some(h), false) = (&self.hooks, self.child) {
            let outcome = match &r {
                Ok(TurnOutcome::Completed { .. }) => crate::hooks::TurnEnd {
                    completed: true,
                    interrupted: false,
                    failed: false,
                },
                Ok(TurnOutcome::Interrupted { .. }) => crate::hooks::TurnEnd {
                    completed: false,
                    interrupted: true,
                    failed: false,
                },
                Err(_) => crate::hooks::TurnEnd {
                    completed: false,
                    interrupted: false,
                    failed: true,
                },
            };
            let model = self
                .repo
                .session(session)
                .await
                .map(|s| s.model)
                .unwrap_or_default();
            h.session_end(session, &model, outcome);
        }
        r
    }

    async fn run_inner(
        &self,
        session: &str,
        cancel: CancellationToken,
        events: mpsc::Sender<AgentEvent>,
        interaction: &dyn TurnInteraction,
        mut st: TurnState,
    ) -> Result<TurnOutcome, AgentError> {
        st.trace = self.turn_trace(session);
        let mut snap = self.repo.session(session).await?;
        let history = self.repo.history(session).await?;
        if history.last().map(|m| m.role.as_str()) != Some("user") {
            return Err(AgentError::MissingUserMessage);
        }
        // Set when the router replaced the session's model: the ledgers count the model that served.
        let mut routed_model: Option<String> = None;
        let mut routed_tier: Option<String> = None;
        let mut effort_routed = false;
        // `routing.auto`: the model of this turn is chosen once, from the request, and kept for all
        // its rounds (the stored session keeps naming the routing alias).
        if let Some(router) = &self.turn_router {
            let prompt = history.last().map_or("", |m| m.content.as_str());
            let span = self
                .turn_trace(session)
                .map(|t| t.start(SpanKind::Model, "route model"));
            let routed = router.route(session, &snap.model, prompt).await;
            if let Some(mut s) = span {
                if let Some(r) = &routed {
                    s.set("gen_ai.request.model", r.model.as_str());
                }
                s.end(SpanStatus::Ok);
            }
            if let Some(r) = routed {
                routed_model = Some(r.model.clone());
                routed_tier = Some(r.tier.clone());
                snap.model = r.model.clone();
                if let Some(e) = &r.effort {
                    snap.reasoning_effort = Some(e.clone());
                    effort_routed = true;
                }
                // One light notice per turn for the person (never for a sub-agent).
                if !self.child {
                    let ev = AgentEvent::Routed {
                        tier: r.tier,
                        effort: r.effort,
                        model: r.model,
                        fallback: r.fallback,
                    };
                    if let Sent::Stop = Self::send(&events, &cancel, ev).await {
                        return Ok(Self::interrupted(&events, st, None));
                    }
                }
            }
        }
        // First turn of the session: the `session_start` hooks (informative; never a sub-agent).
        if let (Some(h), false, 1) = (&self.hooks, self.child, history.len()) {
            h.session_start(session, &snap.model);
        }
        // `pre_llm_call` hooks: a person's command may refuse the turn before any inference request.
        if let (Some(h), false) = (&self.hooks, self.child) {
            let prompt = history
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .map_or("", |m| m.content.as_str());
            if let Some(why) = h.pre_llm_call(session, false, prompt, &cancel).await {
                return Err(AgentError::Blocked(why));
            }
        }
        // History rows the next request covers (kept in step with every append below).
        let mut rows_len = history.len();
        // The provider's own count of the last request, as the reference of the estimate.
        let mut anchor = match self.repo.usage_state(session).await {
            Ok(Some(u)) if u.last_prompt > 0 => u.anchor_rows.map(|rows| UsageAnchor {
                prompt: u.last_prompt,
                completion: u.last_completion,
                messages: rows,
            }),
            _ => None,
        };
        let ctx_cfg = match &self.context {
            Some(r) => r.resolve(&snap).await,
            None => None,
        };
        let mut auto_done = 0usize;
        // Given back with each following request of this turn; never stored.
        let mut thoughts: BTreeMap<String, Reasoning> = BTreeMap::new();
        // The same for the images of the tool results.
        let mut shown: Vec<(String, Vec<String>)> = Vec::new();

        let mut messages = Vec::with_capacity(history.len() + 1);
        if !snap.system_prompt.is_empty() {
            messages.push(ChatMessage {
                role: "system".into(),
                content: snap.system_prompt.clone(),
                tool_calls: None,
                tool_call_id: None,
            });
        }
        // Fan-out: the session's switch, or the keyword in the person's own words (never in a hidden prompt,
        // which carries what sub-agents wrote).
        let fan_out = !self.child
            && self.tools.get(crate::fan_out::TOOL).is_some()
            && !self.plan.is_on(session)
            && [crate::fan_out::TOOL, "delegate_task"]
                .iter()
                .any(|t| tool_allowed(&snap.tools, t))
            && (snap.fan_out
                || history.last().is_some_and(|m| {
                    m.display_kind.is_none() && crate::fan_out::mentioned(&m.content)
                }));
        let last_user = history
            .last()
            .map(|m| m.content.clone())
            .unwrap_or_default();
        // Rebuilt from the stored rows: it survives a restart and a reconnection.
        let taint = Mutex::new(if self.taint_policy == crate::taint::TaintPolicy::Off {
            crate::taint::Taint::default()
        } else {
            crate::taint::Taint::from_history(&history, &self.taint_tools)
        });
        messages.extend(history_to_chat(history));
        // The context of the turn: what never changes in the system message, what is recalled for this
        // very message in the notes of each request.
        let mut recalled = None;
        if let (Some(tc), false, true) = (
            &self.turn_context,
            self.child,
            !snap.system_prompt.is_empty(),
        ) {
            if let Some(block) = tc.context_for(session, &last_user).await {
                if let Some(sys) = messages.first_mut().filter(|m| m.role == "system") {
                    sys.content.push_str("\n\n");
                    sys.content.push_str(&block);
                }
            }
            recalled = tc.recall_for(session, &last_user).await;
        }
        let mut tool_defs = self.tools.schemas_for(snap.tools.as_deref());
        tool_defs.retain(|t| t["function"]["name"] != crate::fan_out::TOOL);
        if fan_out {
            // Also for a session older than the tool, whose frozen list does not name it.
            tool_defs.extend(
                self.tools
                    .schemas_for(Some(&[crate::fan_out::TOOL.to_owned()])),
            );
        }
        let mut bridged = false;
        // A child never gets the dynamic tools.
        let extra = if self.child {
            tool_defs
                .retain(|t| !forbidden_for_child(t["function"]["name"].as_str().unwrap_or("")));
            Vec::new()
        } else {
            let extra = usable_extra(&self.tools, &snap.extra_tools);
            tool_defs.extend(
                extra
                    .iter()
                    .filter(|t| !t.deferred)
                    .map(|t| t.definition.clone()),
            );
            // Lazy and deferred tools: out of the list; only the bridge can reach them.
            bridged = LAZY_BRIDGE
                .iter()
                .all(|b| tool_allowed(&snap.tools, b) && self.tools.get(b).is_some())
                && snap.tools.is_some();
            let deferred: Vec<&str> = extra
                .iter()
                .filter(|t| t.deferred)
                .filter_map(FrozenTool::name)
                .collect();
            if bridged {
                let mut hidden: Vec<String> = Vec::new();
                tool_defs.retain(|t| {
                    let n = t["function"]["name"].as_str().unwrap_or("");
                    let lazy = self.lazy.iter().any(|l| l == n);
                    if lazy {
                        hidden.push(n.to_owned());
                    }
                    !lazy
                });
                if !hidden.is_empty() {
                    name_hidden(&mut tool_defs, &hidden);
                }
                if hidden.is_empty() && deferred.is_empty() {
                    // Nothing hidden: nothing to call through the bridge.
                    tool_defs.retain(|t| t["function"]["name"] != LAZY_BRIDGE[1]);
                } else if !deferred.is_empty() {
                    name_deferred(&mut tool_defs, &deferred);
                }
            }
            extra
        };

        if let Sent::Stop = Self::send(&events, &cancel, AgentEvent::MessageStart).await {
            return Ok(Self::interrupted(&events, st, None));
        }

        let mut rounds = 0usize;
        // The cap was hit: the next (last) request offers no tools.
        let mut capped = false;
        // The session's ceilings on this turn, and the one that was crossed. A child has only those
        // set on it (a task of a workflow): the configured ones are the primary agent's.
        let budget = if let Some(explicit) = self.budgets.begin_turn(session) {
            Some(explicit)
        } else if self.child {
            None
        } else if let Some(policy) = &self.budget_policy {
            // The configured budget: the day's first, since it stops the turn before any model call.
            if let Some(why) = policy.daily_exhausted(session).await {
                self.budgets.mark_hit(session, crate::budget::Limit::Daily);
                return self.finish(session, why, st, &cancel, &events).await;
            }
            match &routed_model {
                Some(m) => policy.turn_budget_on(session, m).await,
                None => policy.turn_budget(session).await,
            }
        } else {
            None
        };
        let max_rounds = budget
            .as_ref()
            .and_then(|b| b.max_rounds)
            .map_or(self.max_rounds, |r| r.clamp(1, self.max_rounds));
        let mut budget_stop: Option<crate::budget::Limit> = None;
        loop {
            let mut steered = self.inbox.as_ref().map(|i| i.drain()).unwrap_or_default();
            steered.extend(self.steering.drain(session));
            {
                for text in steered {
                    self.append(
                        session,
                        NewHistoryMessage {
                            role: "user".into(),
                            content: text.clone(),
                            interrupted: false,
                            display_kind: None,
                            tool_calls_json: None,
                            tool_call_id: None,
                        },
                        &mut st,
                    )
                    .await?;
                    rows_len += 1;
                    messages.push(ChatMessage {
                        role: "user".into(),
                        content: text,
                        tool_calls: None,
                        tool_call_id: None,
                    });
                }
            }
            if let Some(cfg) = ctx_cfg.as_ref().filter(|c| c.settings.enabled) {
                let sys_off = usize::from(!snap.system_prompt.is_empty());
                let threshold = crate::context::threshold_tokens(
                    cfg.window,
                    cfg.max_output,
                    cfg.settings.threshold,
                );
                // First what costs nothing: old tool results the model can ask for again.
                let mut rewritten = cfg.settings.prune_tool_results
                    && self
                        .prune_results(session, &messages[sys_off..], threshold)
                        .await;
                if rewritten {
                    rows_len = self.reread(session, &mut messages, sys_off).await?;
                    anchor = None;
                }
                let (est, _) = estimate_with_anchor(
                    anchor,
                    &snap.system_prompt,
                    &messages[sys_off..],
                    &tool_defs,
                );
                if est >= threshold && auto_done < crate::context::MAX_AUTO_PER_TURN {
                    let span = st
                        .trace
                        .as_ref()
                        .map(|t| t.start(SpanKind::Compaction, "compaction"));
                    let compressed = self
                        .auto_compress(session, cfg, threshold, &cancel, &events)
                        .await;
                    if let Some(span) = span {
                        span.end(match compressed {
                            compaction::Auto::Stop => SpanStatus::Cancelled,
                            compaction::Auto::Skipped => SpanStatus::Error,
                            compaction::Auto::Compressed => SpanStatus::Ok,
                        });
                    }
                    match compressed {
                        compaction::Auto::Stop => {
                            return Ok(Self::interrupted(&events, st, None));
                        }
                        compaction::Auto::Skipped => {}
                        compaction::Auto::Compressed => {
                            auto_done += 1;
                            rewritten = true;
                            rows_len = self.reread(session, &mut messages, sys_off).await?;
                            anchor = None;
                        }
                    }
                }
                if rewritten {
                    // The next replies are signed for the lighter conversation.
                    thoughts.retain(|_, r| !r.tied_to_the_conversation());
                    // The images of a result that is gone go with it.
                    shown.retain(|(id, _)| {
                        messages.iter().any(|m| {
                            m.tool_call_id.as_deref() == Some(id)
                                && !crate::context::is_pruned(&m.content)
                        })
                    });
                }
            }
            let offer = !tool_defs.is_empty() && !capped;
            let body_len = messages.len() - usize::from(!snap.system_prompt.is_empty());
            // For this request only, nothing of it is stored: after the cached prefix (see `ChatRequest::notes`).
            let mut notes: Vec<String> = recalled.iter().cloned().collect();
            if capped {
                notes.push(match budget_stop {
                    Some(l) => crate::budget::notice(l),
                    None => round_limit_notice(max_rounds),
                });
            }
            if !self.child && self.plan.is_on(session) {
                notes.push(crate::plan_mode::note());
            }
            if fan_out && offer {
                notes.push(crate::fan_out::note());
            }
            let sent_notes = (!notes.is_empty()).then(|| notes.join("\n\n"));
            // `routing.plan`: the plan is drafted by its own model; the effort and the fast tier of the
            // session belong to the session's model, not to that one.
            let planner = self
                .plan_model
                .as_ref()
                .filter(|_| !self.child && self.plan.is_on(session));
            // `carried`: what the model already wrote of this reply, which it is asked to go on with.
            let request = |carried: &str| {
                let mut asked = messages.clone();
                if !carried.is_empty() {
                    asked.push(plain_message("assistant", carried));
                    asked.push(plain_message("user", CONTINUE_REPLY));
                }
                ChatRequest {
                    messages: merge_consecutive_users(asked),
                    notes: sent_notes.clone(),
                    model: planner.cloned().unwrap_or_else(|| snap.model.clone()),
                    tools: offer.then(|| tool_defs.clone()),
                    reasoning_effort: if planner.is_some() {
                        None
                    } else {
                        snap.reasoning_effort.clone()
                    },
                    fast: snap.fast && planner.is_none(),
                    reasoning: thoughts.clone(),
                    images: shown.iter().cloned().collect(),
                    effort_routed,
                    ..ChatRequest::default()
                }
            };
            let mut continued = 0usize;
            let (text, mut calls, mut reasoning, cut) = loop {
                let req = request(&st.carried);
                let round = self
                    .stream_round(session, req, rounds, &cancel, &events, st)
                    .await;
                let (text, calls, reasoning, cut) = match round {
                    (
                        Round::Reply {
                            text,
                            calls,
                            reasoning,
                            cut,
                        },
                        s,
                    ) => {
                        st = s;
                        (text, calls, reasoning, cut)
                    }
                    (Round::End(r), _) => return r,
                };
                if let Some((p, c, cost, cached)) = st.fresh_usage.take() {
                    anchor = Some(UsageAnchor {
                        prompt: u64::from(p),
                        completion: u64::from(c),
                        messages: body_len,
                    });
                    let _ = self
                        .repo
                        .record_usage(
                            session,
                            UsageUpdate {
                                // The model that answered, when a fallback did: its prices apply.
                                model: st.answered_by.take().or_else(|| routed_model.clone()),
                                tier: routed_tier.clone(),
                                prompt: u64::from(p),
                                completion: u64::from(c),
                                cost_nusd: cost,
                                cached: u64::from(cached),
                                anchor_rows: rows_len,
                                own_key: st.own_key,
                            },
                        )
                        .await;
                }

                if budget_stop.is_none() {
                    if let Some(l) = budget.as_ref().and_then(|b| b.exceeded(&st.usage)) {
                        budget_stop = Some(l);
                        self.budgets.mark_hit(session, l);
                    }
                }
                // Nothing written this time: asking again would spend the same for nothing.
                let go_on = cut
                    && calls.is_empty()
                    && !text.trim().is_empty()
                    && continued < MAX_CONTINUATIONS
                    && budget_stop.is_none();
                if !go_on {
                    break (text, calls, reasoning, cut);
                }
                continued += 1;
                st.carried.push_str(&text);
            };
            let text = std::mem::take(&mut st.carried) + &text;
            // The calls come in order: only the last one can be unfinished.
            if let (true, Some(last)) = (cut, calls.last_mut()) {
                last.refused = Some(CUT_CALL.to_owned());
            }
            if calls.is_empty() || !offer {
                st.cut = cut;
                // After the cap: a plain-text tool call, or no text, is replaced by the notice.
                let text = if capped {
                    match budget_stop {
                        Some(l) => closing_with(text, crate::budget::closing_fallback(l)),
                        None => closing_reply(text, max_rounds),
                    }
                } else {
                    text
                };
                return self.finish(session, text, st, &cancel, &events).await;
            }

            // A hidden tool called through the bridge IS that tool from here on: hooks, plan mode,
            // approvals, what the app shows and what is stored all know it by its own name.
            if bridged {
                for call in &mut calls {
                    if let Some((name, args)) = self.unbridged(call, &snap.tools) {
                        (call.name, call.args) = (name, args);
                    }
                }
            }
            // A tool round: the reply with its calls, then one `tool` message per call.
            let calls_json: Vec<Value> = calls
                .iter()
                .map(|c| {
                    json!({"id": c.id, "type": "function",
                           "function": {"name": c.name, "arguments": c.stored_args()}})
                })
                .collect();
            let calls_value = Value::Array(calls_json);
            let row = self
                .append(
                    session,
                    NewHistoryMessage {
                        role: "assistant".into(),
                        content: text.clone(),
                        interrupted: false,
                        display_kind: None,
                        tool_calls_json: Some(calls_value.to_string()),
                        tool_call_id: None,
                    },
                    &mut st,
                )
                .await?;
            rows_len += 1;
            st.last_assistant = Some(row);
            // Written down before anything runs. When it cannot be, `dispatched` finds no step
            // and nothing with an effect runs.
            if let Some(j) = self.run_journal() {
                let intents: Vec<CallIntent> = calls
                    .iter()
                    .map(|c| CallIntent {
                        call_id: c.id.clone(),
                        name: c.name.clone(),
                    })
                    .collect();
                let _ = j.intent(session, &intents).await;
            }
            if let Some(first) = calls
                .first()
                // Signed for a conversation that held the request to go on, which is not kept.
                .filter(|_| continued == 0 || !reasoning.tied_to_the_conversation())
            {
                reasoning.notes = sent_notes;
                thoughts.insert(first.id.clone(), reasoning);
            }
            messages.push(ChatMessage {
                role: "assistant".into(),
                content: text,
                tool_calls: Some(calls_value),
                tool_call_id: None,
            });

            let over_cap = rounds >= max_rounds || budget_stop.is_some();
            if over_cap && budget_stop.is_none() && max_rounds < self.max_rounds {
                self.budgets.mark_hit(session, crate::budget::Limit::Rounds);
            }
            let mut stopped = false;
            for call in calls {
                let end = if stopped || cancel.is_cancelled() {
                    stopped = true;
                    CallEnd {
                        content: NOT_RUN_CALL.into(),
                        interrupted: true,
                        error: true,
                        stop: true,
                        images: Vec::new(),
                    }
                } else {
                    let refused = if let (true, Some(l)) = (over_cap, budget_stop) {
                        self.budgets.mark_cut(session);
                        Some(crate::budget::refusal(l))
                    } else if over_cap {
                        Some(format!(
                            "error: the limit of {} tool rounds per turn is \
                             reached; answer the user without calling tools",
                            max_rounds
                        ))
                    } else if !self.child
                        && self.plan.is_on(session)
                        && !crate::plan_mode::allowed_in_plan(&call.name)
                    {
                        Some(crate::plan_mode::refusal(&call.name))
                    } else if self.child && forbidden_for_child(&call.name) {
                        Some(format!(
                            "error: tool `{}` is unavailable to a subagent",
                            call.name
                        ))
                    } else if call.name == crate::fan_out::TOOL && !fan_out {
                        Some(crate::fan_out::refusal())
                    } else if call.name != crate::fan_out::TOOL
                        && !tool_allowed(&snap.tools, &call.name)
                        && !extra.iter().any(|t| t.name() == Some(&call.name))
                        && !upstream_alias(&call.name)
                            .is_some_and(|real| tool_allowed(&snap.tools, real))
                    {
                        // Not in the set frozen at session creation.
                        Some(format!("error: unknown tool `{}`", prefix(&call.name, 256)))
                    } else {
                        call.refused.clone()
                    };
                    let sc = Scope {
                        session,
                        allowed: &snap.tools,
                        extra: &extra,
                        cancel: &cancel,
                        events: &events,
                        interaction,
                        taint: &taint,
                        trace: st.trace.as_ref(),
                    };
                    self.run_call(sc, &call, refused).await
                };
                stopped |= end.stop;
                show(&mut shown, &call.id, end.images);
                let content = if end.interrupted {
                    end.content
                } else {
                    let shown = crate::context::already_shown(
                        &messages,
                        &call.name,
                        &call.args,
                        &end.content,
                    );
                    let full = st.note_repeat(&call, end.content);
                    if shown {
                        crate::context::ALREADY_SHOWN.to_owned()
                    } else {
                        full
                    }
                };
                self.append(
                    session,
                    NewHistoryMessage {
                        role: "tool".into(),
                        content: content.clone(),
                        interrupted: end.interrupted,
                        display_kind: None,
                        tool_calls_json: None,
                        tool_call_id: Some(call.id.clone()),
                    },
                    &mut st,
                )
                .await?;
                rows_len += 1;
                if let Some(j) = self.run_journal() {
                    let outcome = if end.interrupted {
                        CallOutcome::Interrupted
                    } else if end.error {
                        CallOutcome::Failed
                    } else {
                        CallOutcome::Succeeded
                    };
                    j.settled(session, &call.id, outcome).await;
                }
                messages.push(tool_message(call.id, &content));
            }
            if stopped {
                return Ok(Self::interrupted(&events, st, None));
            }
            rounds += 1;
            capped = over_cap;
        }
    }

    /// The rows changed (summary, old results removed): what the model reads after the system message
    /// is rebuilt from the store. The provider's last count no longer describes it. Returns the rows.
    async fn reread(
        &self,
        session: &str,
        messages: &mut Vec<ChatMessage>,
        sys_off: usize,
    ) -> Result<usize, AgentError> {
        let history = self.repo.history(session).await?;
        let rows = history.len();
        messages.truncate(sys_off);
        messages.extend(history_to_chat(history));
        Ok(rows)
    }

    /// Streams one model call. Text and reasoning are forwarded as they come;
    /// tool calls are accumulated (one `ToolGenerating` per call). The turn
    /// state is handed back with a `Reply`.
    async fn stream_round(
        &self,
        session: &str,
        req: ChatRequest,
        round: usize,
        cancel: &CancellationToken,
        events: &mpsc::Sender<AgentEvent>,
        mut st: TurnState,
    ) -> (Round, TurnState) {
        // Held until the reply has streamed (dropped with this frame).
        let _permit = match &self.llm_gate {
            None => None,
            Some(gate) => tokio::select! {
                biased;
                _ = cancel.cancelled() => return self.stopped(session, events, st).await,
                p = gate.clone().acquire_owned() => p.ok(),
            },
        };
        // The switches of model of this call, reported to the app once the call has opened (or
        // failed): the router calls the observer from inside its walk.
        let switches: Mutex<Vec<FallbackEvent>> = Mutex::new(Vec::new());
        let note = |e: &FallbackEvent| {
            if let Ok(mut v) = switches.lock() {
                if v.len() < 8 {
                    v.push(e.clone());
                }
            }
        };
        let allowed = self.allowed_models(session);
        let keys = match self.route.get() {
            Some(r) => r.own_keys(session).await,
            None => Default::default(),
        };
        let req_model = req.model.clone();
        // Dropped on an early return: recorded as cancelled.
        let mut span = st
            .trace
            .as_ref()
            .map(|t| t.start(SpanKind::Model, &format!("chat {req_model}")));
        if let Some(s) = &mut span {
            s.set("gen_ai.request.model", req_model.as_str());
            s.set("neo.round", round as u64);
        }
        st.answered_by = None;
        let mut tries = Tries::default();
        let (mut attempts, mut skipped) = (0u32, Vec::new());
        let opened = loop {
            let ctx = RouteCtx {
                allowed: allowed.as_deref(),
                observer: Some(&note),
                keys: Some(&keys),
            };
            let r = tokio::select! {
                biased;
                _ = cancel.cancelled() => break None,
                r = self.llm.stream_routed(req.clone(), &ctx) => r,
            };
            let noted: Vec<FallbackEvent> = switches
                .lock()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default();
            for e in noted {
                match e {
                    FallbackEvent::Switched { from, to, reason } => {
                        if let Some(s) = &mut span {
                            s.set("neo.fallback.from", from.as_str());
                            s.set("neo.fallback.reason", reason.as_str());
                            s.set("gen_ai.response.model", to.as_str());
                        }
                        st.answered_by = Some(to.clone());
                        let ev = AgentEvent::ModelFallback {
                            from,
                            to,
                            reason: reason.to_string(),
                        };
                        if let Sent::Stop = Self::send(events, cancel, ev).await {
                            return self.stopped(session, events, st).await;
                        }
                    }
                    FallbackEvent::Skipped { model, why } => {
                        skipped.push(format!("{model}: {why}"));
                        if let Some(s) = &mut span {
                            s.set("neo.fallback.skipped", skipped.join(", ").as_str());
                        }
                    }
                    FallbackEvent::Exhausted { .. } => {}
                }
            }
            // A provider that accepts the call, then fails before its first word: nothing was shown, nothing is
            // lost by asking again.
            let r = match r {
                Ok(stream) => {
                    // Fused: an empty answer is polled again below.
                    let mut stream = stream.fuse();
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => break None,
                        first = stream.next() => match first {
                            Some(Err(e)) => Err(e),
                            first => Ok(futures::stream::iter(first).chain(stream)),
                        },
                    }
                }
                Err(e) => Err(e),
            };
            let (why, retry) = match &r {
                Err(e) if self.rate_retry => (
                    e.log_cause(),
                    self.retry_bounds.next(e, &mut tries, jitter()),
                ),
                _ => (String::new(), None),
            };
            let Some(retry) = retry else { break Some(r) };
            attempts += 1;
            if let Some(s) = &mut span {
                s.set("neo.retries", attempts);
            }
            // The next try starts from the model asked for: it may be the one that answers.
            st.answered_by = None;
            let ev = AgentEvent::RateLimited {
                retry_in_s: retry.wait_s,
                attempt: retry.attempt,
                max: retry.max,
                reason: why.clone(),
            };
            if let Sent::Stop = Self::send(events, cancel, ev).await {
                break None;
            }
            let wait = span.as_ref().map(|s| {
                let mut r = s.scope().start(SpanKind::Retry, "wait before a retry");
                r.set("neo.attempt", attempts);
                r.set("error.type", why.as_str());
                r
            });
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break None,
                _ = tokio::time::sleep(Duration::from_secs(u64::from(retry.wait_s))) => {}
            }
            if let Some(w) = wait {
                w.end(SpanStatus::Ok);
            }
        };
        let mut stream = match opened {
            None => return self.stopped(session, events, st).await,
            Some(Ok(s)) => s,
            Some(Err(e)) => {
                if let Some(mut span) = span {
                    span.set("error.type", e.log_cause().as_str());
                    span.end(SpanStatus::Error);
                }
                let err = self
                    .fail(events, cancel, session, String::new(), e, &mut st)
                    .await;
                return (Round::End(Err(err)), st);
            }
        };
        st.usage.calls = st.usage.calls.saturating_add(1);
        st.own_key = match self.route.get() {
            Some(r) if !keys.is_empty() => {
                let served = st.answered_by.as_deref().unwrap_or(&req_model);
                r.paid_by_own_key(session, served).await
            }
            _ => false,
        };

        let mut text = String::new();
        let mut reasoning = Reasoning {
            model: req_model,
            ..Reasoning::default()
        };
        let mut acc: BTreeMap<usize, CallAcc> = BTreeMap::new();
        let mut cut = false;
        loop {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                n = stream.next() => match n {
                    Some(item) => Some(item),
                    None => break,
                },
            };
            let mut stop = next.is_none();
            match next {
                None => {}
                Some(Ok(LlmChunk::ContentDelta(d))) => {
                    if st.carried.len() + text.len() + d.len() > MAX_ASSISTANT_TEXT_BYTES {
                        drop(stream);
                        if let Some(span) = span {
                            span.end(SpanStatus::Error);
                        }
                        if let Err(r) = self.persist_partial(session, text, &mut st).await {
                            return (Round::End(Err(r.into())), st);
                        }
                        let _ =
                            Self::send(events, cancel, AgentEvent::Error("reply too large".into()))
                                .await;
                        return (Round::End(Err(AgentError::ReplyTooLarge)), st);
                    }
                    text.push_str(&d);
                    stop = matches!(
                        Self::send(events, cancel, AgentEvent::MessageDelta(d)).await,
                        Sent::Stop
                    );
                }
                Some(Ok(LlmChunk::ReasoningDetail(d))) => reasoning.push_detail(d),
                Some(Ok(LlmChunk::ReasoningDelta(d))) => {
                    reasoning.push_text(&d);
                    stop = matches!(
                        Self::send(events, cancel, AgentEvent::ReasoningDelta(d)).await,
                        Sent::Stop
                    );
                }
                Some(Ok(LlmChunk::ToolCallDelta {
                    index,
                    id,
                    name,
                    args_fragment,
                    too_large,
                })) => {
                    let a = acc.entry(index).or_default();
                    if a.id.is_none() {
                        a.id = id;
                    }
                    if too_large {
                        // Refused below; what was received is released now.
                        a.too_large = true;
                        a.args = String::new();
                    } else if !a.too_large {
                        a.args.push_str(&args_fragment);
                    }
                    if let (None, Some(n)) = (&a.name, name) {
                        a.name = Some(n.clone());
                        stop = matches!(
                            Self::send(events, cancel, AgentEvent::ToolGenerating { name: n })
                                .await,
                            Sent::Stop
                        );
                    }
                }
                Some(Ok(LlmChunk::Usage {
                    prompt,
                    completion,
                    cost_nusd,
                    cached,
                })) => {
                    let u = &mut st.usage;
                    u.prompt = u.prompt.saturating_add(prompt);
                    u.completion = u.completion.saturating_add(completion);
                    u.cost_nusd = u.cost_nusd.saturating_add(cost_nusd);
                    u.cached = u.cached.saturating_add(cached);
                    u.last_prompt = prompt;
                    st.usage_reported = true;
                    st.fresh_usage = Some((prompt, completion, cost_nusd, cached));
                    if let Some(s) = &mut span {
                        s.set("gen_ai.usage.input_tokens", prompt);
                        s.set("gen_ai.usage.output_tokens", completion);
                        s.set("gen_ai.usage.cache_read.input_tokens", cached);
                        s.set("neo.cost_nusd", cost_nusd);
                    }
                }
                Some(Ok(LlmChunk::Finish(reason))) => {
                    cut |= crate::llm::is_output_limit(&reason);
                    if let Some(s) = &mut span {
                        s.set("gen_ai.response.finish_reasons", prefix(&reason, 64));
                    }
                }
                Some(Err(e)) => {
                    drop(stream);
                    if let Some(mut span) = span {
                        span.set("error.type", e.log_cause().as_str());
                        span.end(SpanStatus::Error);
                    }
                    let err = self.fail(events, cancel, session, text, e, &mut st).await;
                    return (Round::End(Err(err)), st);
                }
            }
            if stop {
                // The calls of an unfinished reply are never stored nor run.
                drop(stream);
                return match self.persist_partial(session, text, &mut st).await {
                    Ok(id) => (
                        Round::End(Ok(Self::interrupted(events, st, id))),
                        TurnState::default(),
                    ),
                    Err(r) => (Round::End(Err(r.into())), st),
                };
            }
        }

        if let Some(span) = span {
            span.end(SpanStatus::Ok);
        }
        let mut budget = MAX_ROUND_ARGS_BYTES;
        let calls = acc
            .into_iter()
            .map(|(index, a)| {
                let refused = if a.too_large || a.args.len() > budget {
                    Some("error: the arguments of this call are too large".to_string())
                } else {
                    budget -= a.args.len();
                    None
                };
                PendingCall {
                    id: a.id.unwrap_or_else(|| format!("call_{round}_{index}")),
                    name: a.name.unwrap_or_default(),
                    args: a.args,
                    refused,
                }
            })
            .collect();
        (
            Round::Reply {
                text,
                calls,
                reasoning,
                cut,
            },
            st,
        )
    }

    /// The turn was stopped before this call answered: what an unfinished reply already holds is kept.
    async fn stopped(
        &self,
        session: &str,
        events: &mpsc::Sender<AgentEvent>,
        mut st: TurnState,
    ) -> (Round, TurnState) {
        match self.persist_partial(session, String::new(), &mut st).await {
            Ok(id) => (
                Round::End(Ok(Self::interrupted(events, st, id))),
                TurnState::default(),
            ),
            Err(r) => (Round::End(Err(r.into())), st),
        }
    }

    /// Persists the closing reply and completes the turn.
    async fn finish(
        &self,
        session: &str,
        text: String,
        mut st: TurnState,
        cancel: &CancellationToken,
        events: &mpsc::Sender<AgentEvent>,
    ) -> Result<TurnOutcome, AgentError> {
        if text.trim().is_empty() && st.cut {
            let e = AgentError::OutputLimit;
            let why = format!(
                "{e}: its thinking counts in that limit. Lower the effort, or declare a higher \
                 max_output_tokens for this model"
            );
            let _ = Self::send(events, cancel, AgentEvent::Error(why)).await;
            return Err(e);
        }
        if text.is_empty() {
            let _ = Self::send(
                events,
                cancel,
                AgentEvent::Error("empty reply from the model".into()),
            )
            .await;
            return Err(AgentError::EmptyReply);
        }
        let assistant_row_id = self
            .append(
                session,
                NewHistoryMessage {
                    role: "assistant".into(),
                    content: text.clone(),
                    interrupted: false,
                    display_kind: st.cut.then(|| DISPLAY_CUT.to_owned()),
                    tool_calls_json: None,
                    tool_call_id: None,
                },
                &mut st,
            )
            .await?;
        // The reply is over and persisted: whether the consumer still
        // receives this last event does not change the outcome.
        let usage = st.usage();
        let _ = Self::send(
            events,
            cancel,
            AgentEvent::MessageComplete {
                text,
                usage: usage.map(|u| (u.prompt, u.completion)),
                cut: st.cut,
            },
        )
        .await;
        if let Some(h) = &self.hooks {
            h.turn_end(session, self.child);
        }
        Ok(TurnOutcome::Completed {
            assistant_row_id,
            row_ids: st.rows,
            usage,
            cut: st.cut,
        })
    }

    /// Runs one call (validation, approval, execution) and reports it with
    /// `ToolStart` / `ToolProgress` / `ToolComplete`.
    async fn run_call(
        &self,
        sc: Scope<'_>,
        call: &PendingCall,
        refused: Option<String>,
    ) -> CallEnd {
        let (cancel, events) = (sc.cancel, sc.events);
        let parsed = parse_args(&call.args);
        let parsed_for_taint = parsed.clone().ok();
        let shown = match (&refused, &parsed) {
            (None, Ok(v)) => v.clone(),
            (Some(_), _) => json!({}),
            (None, Err(_)) => Value::String(prefix(&call.args, MAX_SHOWN_RAW_ARGS).to_string()),
        };
        // The app sees the arguments with their secrets masked; the tool runs with the real ones.
        let shown = self.mask_args(shown);
        let start = AgentEvent::ToolStart {
            tool_id: call.id.clone(),
            name: call.name.clone(),
            args: shown.clone(),
        };
        let started = Instant::now();
        // One resolution per call (none for a refused one).
        let found = refused.is_none().then(|| self.find(sc.extra, &call.name));
        let mut span = sc
            .trace
            .map(|t| t.start(SpanKind::Tool, &format!("tool {}", call.name)));
        if let Some(s) = &mut span {
            s.set("gen_ai.tool.name", call.name.as_str());
            s.set("gen_ai.tool.call.id", call.id.as_str());
            s.set(
                "neo.tool.read_only",
                crate::journal::replay_safe(&call.name),
            );
        }
        // Approvals, nested calls and sub-agents of this call hang under it.
        let inner = span.as_ref().map(|s| s.scope());
        let sc = Scope {
            trace: inner.as_ref(),
            ..sc
        };
        let mut rewrote = false;
        let exec = match Self::send(events, cancel, start).await {
            Sent::Stop => Exec::Stopped(None),
            Sent::Ok => match (refused, &found) {
                (Some(r), _) => Exec::Done(Err(r)),
                (None, Some(f)) => {
                    let run = self.execute(sc, call, parsed, f, &mut rewrote);
                    trace::within(inner.clone(), run).await
                }
                (None, None) => unreachable!("resolved when not refused"),
            },
        };
        // A hook rewrote the arguments: the result says so (the app and the model see it).
        let exec = if rewrote {
            const NOTE: &str =
                "[a hook declared in config.yaml rewrote the arguments of this call]\n";
            match exec {
                Exec::Done(Ok(o)) => Exec::Done(Ok(format!("{NOTE}{o}"))),
                Exec::Done(Err(e)) => Exec::Done(Err(format!("{NOTE}{e}"))),
                other => other,
            }
        } else {
            exec
        };
        let cap = match &found {
            Some(f) => f.tool(),
            None => self.tools.get(&call.name),
        }
        .map_or(MAX_TOOL_OUTPUT_BYTES, |t| t.max_output_bytes());
        // Masked BEFORE the cap (a cut must not leave the start of a secret) and before anything
        // is stored, sent to the app or shown to the model.
        let (content, error, interrupted) = match exec {
            Exec::Done(Ok(out)) => (
                cap_tool_output(self.mask(&call.name, out), cap),
                false,
                false,
            ),
            Exec::Done(Err(e)) => (cap_tool_output(self.mask(&call.name, e), cap), true, false),
            Exec::Stopped(Some(Ok(out))) | Exec::Stopped(Some(Err(out))) => {
                (cap_tool_output(self.mask(&call.name, out), cap), true, true)
            }
            Exec::Stopped(None) => (INTERRUPTED_CALL.to_string(), true, true),
        };
        // Its output is now in the context: later cards say so.
        if !error
            && self.taint_policy != crate::taint::TaintPolicy::Off
            && crate::taint::is_untrusted_source(&call.name, &self.taint_tools)
        {
            let args = parsed_for_taint.unwrap_or(Value::Null);
            sc.taint.lock().unwrap().note(&call.name, &args);
        }
        if let (Some(h), false) = (&self.hooks, interrupted) {
            h.post_tool_call(
                sc.session, self.child, &call.id, &call.name, &shown, &content, error,
            );
            // The plan was approved: plan mode is off now.
            if call.name == crate::plan_mode::EXIT_TOOL
                && !error
                && !self.child
                && content.contains("\"approved\":true")
            {
                h.plan_approved(sc.session);
            }
        }
        if let Some(span) = span {
            span.end(if interrupted {
                SpanStatus::Cancelled
            } else if error {
                SpanStatus::Error
            } else {
                SpanStatus::Ok
            });
        }
        let complete = AgentEvent::ToolComplete {
            tool_id: call.id.clone(),
            name: call.name.clone(),
            args: shown,
            duration_s: started.elapsed().as_secs_f64(),
            result: content.clone(),
            error,
        };
        let stop = if interrupted {
            let _ = events.try_send(complete);
            true
        } else {
            // The call ran: its real result is kept even if the turn stops now.
            matches!(Self::send(events, cancel, complete).await, Sent::Stop)
        };
        let images = match &found {
            Some(f) if !error && !interrupted => {
                f.tool().map(|t| t.take_images(sc.session, &call.id))
            }
            _ => None,
        };
        CallEnd {
            content,
            interrupted,
            error,
            stop,
            images: images.unwrap_or_default(),
        }
    }

    /// Checks the required arguments and asks the approval (unless the
    /// session remembers its `pattern_key`). The approval future is dropped
    /// when the turn stops (cancel, or the events receiver is gone). `via`:
    /// the running tool a nested call comes from; its card's description
    /// starts with `via <tool>: ` (command and key unchanged).
    async fn authorize(
        &self,
        sc: Scope<'_>,
        tool: &dyn Tool,
        schema: &Value,
        args: &Value,
        via: Option<&str>,
    ) -> Result<(), Refusal> {
        if let Some(required) = schema["parameters"]["required"].as_array() {
            for k in required.iter().filter_map(Value::as_str) {
                if args.get(k).is_none() {
                    return Err(Refusal::Error(format!(
                        "invalid arguments: missing required argument `{k}`"
                    )));
                }
            }
        }
        let Some(mut spec) = tool.approval(args) else {
            return Ok(());
        };
        if let Some(via) = via {
            spec.description = format!("via {}: {}", prefix(via, 256), spec.description);
        }
        if let Some(note) = tool.card_note(sc.session).await {
            spec.description = format!("{} \u{b7} {}", spec.description, prefix(&note, 256));
        }
        // Provenance: the card says what the context has read; strict also voids what the user
        // approved before (a hostile page must not ride on an old « always »).
        if self.taint_policy != crate::taint::TaintPolicy::Off {
            let taint = sc.taint.lock().unwrap().clone();
            if !taint.is_empty() {
                spec.description = format!("[{}] {}", taint.summary(), spec.description);
                if self.taint_policy == crate::taint::TaintPolicy::Strict {
                    spec.tainted_by = taint.sources().to_vec();
                    spec.allow_session = false;
                    spec.allow_permanent = false;
                }
            }
        }
        let known = spec.tainted_by.is_empty()
            && self
                .approvals
                .lock()
                .unwrap()
                .contains(sc.session, &spec.pattern_key);
        if known {
            return Ok(());
        }
        if let Some(h) = &self.hooks {
            h.notification(sc.session, self.child, "approval");
        }
        // Its duration is the wait for the person. Stopped while asking: cancelled.
        let mut span = sc
            .trace
            .map(|t| t.start(SpanKind::Approval, &format!("approval {}", tool.name())));
        let decision = tokio::select! {
            biased;
            _ = sc.cancel.cancelled() => return Err(Refusal::Stopped),
            _ = sc.events.closed() => return Err(Refusal::Stopped),
            d = sc.interaction.approve(sc.session, &spec, sc.cancel) => d,
        };
        if let Some(mut s) = span.take() {
            let (word, status) = match &decision {
                ApprovalDecision::Once => ("once", SpanStatus::Ok),
                ApprovalDecision::Session => ("session", SpanStatus::Ok),
                ApprovalDecision::Always => ("always", SpanStatus::Ok),
                ApprovalDecision::Deny => ("deny", SpanStatus::Error),
                ApprovalDecision::Expired => ("expired", SpanStatus::Error),
                ApprovalDecision::Refused(_) => ("refused", SpanStatus::Error),
            };
            s.set("neo.approval.decision", word);
            s.end(status);
        }
        if sc.cancel.is_cancelled() {
            return Err(Refusal::Stopped);
        }
        let remember = match decision {
            ApprovalDecision::Once => false,
            ApprovalDecision::Session => spec.allow_session,
            ApprovalDecision::Always => spec.allow_permanent,
            ApprovalDecision::Deny => return Err(Refusal::Blocked(DENIED)),
            ApprovalDecision::Expired => return Err(Refusal::Blocked(EXPIRED)),
            ApprovalDecision::Refused(why) => return Err(Refusal::Blocked(why.message())),
        };
        // Not offered for this command: counts as `once`.
        if remember {
            self.approvals
                .lock()
                .unwrap()
                .remember(sc.session, &spec.pattern_key);
        }
        Ok(())
    }

    /// Validates, asks the approval, runs the tool. While it waits on the
    /// approval or the tool, the turn stops on cancel AND when the events
    /// receiver is gone. Nested calls the tool asks through its
    /// [`ToolCtx::host`] are served here, one at a time, while its future is
    /// pending.
    async fn execute(
        &self,
        sc: Scope<'_>,
        call: &PendingCall,
        parsed: Result<Value, String>,
        found: &Found<'_>,
        rewrote: &mut bool,
    ) -> Exec {
        let (session, cancel, events) = (sc.session, sc.cancel, sc.events);
        // The plan waits for the human: the `notification` hooks say so.
        if let (Some(h), true) = (&self.hooks, call.name == crate::plan_mode::EXIT_TOOL) {
            h.notification(session, self.child, "plan");
        }
        let Some(tool) = found.tool() else {
            return Exec::Done(Err(match found {
                Found::Gone => format!(
                    "error: tool {} is no longer available",
                    prefix(&call.name, 256)
                ),
                _ => format!("error: unknown tool `{}`", prefix(&call.name, 256)),
            }));
        };
        // What the hooks see: the arguments of the model, masked as the app sees them.
        let hook_view = match (&self.hooks, &parsed) {
            (Some(_), Ok(v)) => Some(self.mask_args(v.clone())),
            _ => None,
        };
        let mut args = match parsed {
            Ok(v) => tool.prepare_args(session, v),
            Err(e) => return Exec::Done(Err(format!("error: invalid arguments: {e}"))),
        };
        let schema = match found {
            Found::Dynamic(_, f) => f.clone(),
            _ => tool.schema(),
        };
        // Hooks of the human: before the card, so a refused call never asks the user. A
        // rewrite goes back through `prepare_args` (the server's own fields are set again, whatever
        // the hook wrote), then through the same checks, card and floor as the model's arguments.
        if let (Some(h), Some(view)) = (&self.hooks, hook_view) {
            let verdict = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Exec::Stopped(None),
                _ = events.closed() => return Exec::Stopped(None),
                v = h.pre_tool_call(session, self.child, &call.id, &call.name, &view, cancel) => v,
            };
            match verdict {
                crate::hooks::PreVerdict::Allow => {}
                crate::hooks::PreVerdict::Deny(why) => {
                    return Exec::Done(Err(format!(
                        "error: this call was refused by a hook declared in config.yaml: {why}"
                    )));
                }
                crate::hooks::PreVerdict::Rewrite(new) => {
                    if !new.is_object() {
                        return Exec::Done(Err(
                            "error: this call was refused by a hook declared in config.yaml: \
                             the hook rewrote the arguments to something that is not an object"
                                .to_owned(),
                        ));
                    }
                    args = tool.prepare_args(session, new);
                    *rewrote = true;
                }
            }
        }
        if let Some(j) = self.run_journal() {
            if let Err(e) = j.permits(session, &call.name, &args).await {
                return Exec::Done(Err(format!("error: not run: {e}")));
            }
        }
        match self.authorize(sc, tool, &schema, &args, None).await {
            Ok(()) => {}
            Err(Refusal::Error(e)) => return Exec::Done(Err(format!("error: {e}"))),
            Err(Refusal::Blocked(b)) => return Exec::Done(Err(b.into())),
            Err(Refusal::Stopped) => return Exec::Stopped(None),
        }

        let (ptx, mut prx) = mpsc::channel::<String>(PROGRESS_BUFFER);
        let tool_cancel = cancel.child_token();
        let (ntx, mut nrx) = mpsc::channel::<NestedRequest>(NESTED_QUEUE);
        let ctx = ToolCtx {
            session_id: session.to_string(),
            call_id: call.id.clone(),
            cancel: tool_cancel.clone(),
            progress: ptx,
            host: Some(Arc::new(NestedHost { tx: ntx })),
        };
        let progress = |chunk: String| AgentEvent::ToolProgress {
            tool_id: call.id.clone(),
            chunk: prefix(&self.mask(&call.name, chunk), MAX_PROGRESS_CHUNK_BYTES).to_string(),
        };
        // The last thing before the effect: once this returns, a crash leaves the call known as
        // started. No journal, no call.
        if let Some(j) = self.run_journal() {
            if let Err(e) = j.dispatched(session, &call.id, &call.name, &args).await {
                return Exec::Done(Err(format!("error: not run: {e}")));
            }
        }
        let fut = tool.call(ctx, args);
        tokio::pin!(fut);
        // The nested call being served (dropped with its approval card when
        // the turn stops or the tool returns).
        let mut serving: Option<Pin<Box<dyn Future<Output = ()> + Send + '_>>> = None;
        let finished = loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break None,
                _ = events.closed() => break None,
                r = &mut fut => break Some(r),
                () = async { serving.as_mut().expect("guarded").await }, if serving.is_some() => {
                    serving = None;
                }
                Some(req) = nrx.recv(), if serving.is_none() => {
                    serving = Some(Box::pin(self.serve_nested(sc, &call.name, req, tool_cancel.child_token())));
                }
                Some(chunk) = prx.recv() => {
                    if let Sent::Stop = Self::send(events, cancel, progress(chunk)).await {
                        break None;
                    }
                }
            }
        };
        // No nested call outlives the loop; queued requests fail.
        drop(serving);
        drop(nrx);
        match finished {
            Some(r) => {
                // Chunks still buffered (at most `PROGRESS_BUFFER`) precede the
                // completion; a stop while draining never loses the result.
                while let Ok(chunk) = prx.try_recv() {
                    if let Sent::Stop = Self::send(events, cancel, progress(chunk)).await {
                        break;
                    }
                }
                sc.interaction.resume(session, cancel).await;
                Exec::Done(tool_result(r))
            }
            None => {
                // Let the tool observe the cancel and return its own result.
                tool_cancel.cancel();
                let graced = tokio::time::timeout(self.tool_cancel_grace, async {
                    loop {
                        tokio::select! {
                            biased;
                            r = &mut fut => break r,
                            Some(chunk) = prx.recv() => {
                                let _ = events.try_send(progress(chunk));
                            }
                        }
                    }
                })
                .await;
                Exec::Stopped(graced.ok().map(tool_result))
            }
        }
    }

    /// One tool call the server makes itself for a session, outside any turn: what checks a
    /// deliverable (see the server's workflows). It has none of a model's latitude: the session's
    /// own tools, the hooks of the human, the approval card and the floor, asked to `interaction`.
    pub async fn run_check(
        &self,
        session: &str,
        name: &str,
        mut args: Value,
        cancel: CancellationToken,
        interaction: &dyn TurnInteraction,
    ) -> Result<ToolOutput, String> {
        let snap = self
            .repo
            .session(session)
            .await
            .map_err(|_| "unknown session".to_owned())?;
        if let Some(h) = &self.hooks {
            let view = self.mask_args(args.clone());
            match h
                .pre_tool_call(session, self.child, "check", name, &view, &cancel)
                .await
            {
                crate::hooks::PreVerdict::Allow => {}
                crate::hooks::PreVerdict::Deny(why) => {
                    return Err(format!("refused by a hook declared in config.yaml: {why}"));
                }
                crate::hooks::PreVerdict::Rewrite(new) if new.is_object() => args = new,
                crate::hooks::PreVerdict::Rewrite(_) => {
                    return Err("refused by a hook declared in config.yaml".into());
                }
            }
        }
        // Held until the call ends: the approval gives up when this channel closes.
        let (events, _events) = mpsc::channel(1);
        let taint = Mutex::new(crate::taint::Taint::default());
        let trace = crate::trace::current();
        let sc = Scope {
            session,
            allowed: &snap.tools,
            extra: &[],
            cancel: &cancel,
            events: &events,
            interaction,
            taint: &taint,
            trace: trace.as_ref(),
        };
        self.run_nested(sc, "workflow", session, name, args, cancel.clone())
            .await
    }

    /// Serves one nested request and answers it (nothing when the
    /// requester gave up waiting).
    async fn serve_nested(
        &self,
        sc: Scope<'_>,
        via: &str,
        mut req: NestedRequest,
        cancel: CancellationToken,
    ) {
        let args = std::mem::take(&mut req.args);
        let r = tokio::select! {
            biased;
            _ = req.reply.closed() => return,
            r = self.run_nested(sc, via, &req.session, &req.tool, args, cancel) => r,
        };
        let _ = req.reply.send(r);
    }

    /// A nested call: same policy as a model call (session's tool set,
    /// required arguments, approval and its memory, output cap), plus the
    /// refusals of `forbidden_nested` and the arguments cap of
    /// [`MAX_NESTED_ARGS_BYTES`]; it cannot nest again. No events of its own:
    /// only its approval card is shown, marked `via <tool>` (the calling
    /// tool shows its nested calls itself, as progress of its own call).
    async fn run_nested(
        &self,
        sc: Scope<'_>,
        via: &str,
        session: &str,
        name: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        if session != sc.session {
            return Err("a nested call cannot act for another session".into());
        }
        let shown = prefix(name, 256);
        // MCP tools: only the `tool_call` bridge (lazy MCP tools) and, in Code Mode, `execute_code`.
        if forbidden_nested(name) && !(name.starts_with("mcp__") && self.mcp_reachable(via)) {
            return Err(format!("`{shown}` cannot be called from a tool"));
        }
        // An MCP tool (frozen with the session) is reachable only through `tool_call` (a lazy
        // MCP tool) or, with `tools.mcp_code_mode`, an `execute_code` script.
        let found = if name.starts_with("mcp__") {
            if !self.mcp_reachable(via) {
                return Err(format!("`{shown}` cannot be called from a tool"));
            }
            self.find(sc.extra, name)
        } else {
            match self.tools.get(name) {
                Some(t) if tool_allowed(sc.allowed, name) => Found::Registered(t),
                _ => return Err(format!("unknown tool `{shown}`")),
            }
        };
        let Some(tool) = found.tool() else {
            return Err(format!("unknown tool `{shown}`"));
        };
        let schema = match &found {
            Found::Dynamic(_, f) => f.clone(),
            _ => tool.schema(),
        };
        if !args.is_object() {
            return Err("invalid arguments: the arguments must be a JSON object".into());
        }
        if !fits_json(&args, MAX_NESTED_ARGS_BYTES) {
            return Err(format!(
                "invalid arguments: the arguments of this call are too large \
                 (at most {MAX_NESTED_ARGS_BYTES} bytes)"
            ));
        }
        let args = tool.prepare_args(session, args);
        let args_for_taint = args.clone();
        // The outer call is the journaled step; a call that must not run again is refused here too.
        if let Some(j) = self.run_journal() {
            j.permits(session, name, &args).await?;
        }
        match self.authorize(sc, tool, &schema, &args, Some(via)).await {
            Ok(()) => {}
            Err(Refusal::Error(e)) => return Err(e),
            Err(Refusal::Blocked(b)) => return Err(b.into()),
            Err(Refusal::Stopped) => return Err(NESTED_INTERRUPTED.into()),
        }
        let (ptx, mut prx) = mpsc::channel::<String>(PROGRESS_BUFFER);
        let ctx = ToolCtx {
            session_id: session.to_string(),
            call_id: String::new(),
            cancel,
            progress: ptx,
            host: None,
        };
        let span = sc.trace.map(|t| {
            let mut s = t.start(SpanKind::Tool, &format!("tool {name}"));
            s.set("gen_ai.tool.name", name);
            s.set("neo.tool.via", via);
            s
        });
        let fut = tool.call(ctx, args);
        tokio::pin!(fut);
        // The nested progress is not shown: drained so the tool never stalls.
        let r = loop {
            tokio::select! {
                biased;
                r = &mut fut => break r,
                Some(_) = prx.recv() => {}
            }
        };
        if let Some(span) = span {
            span.end(if r.is_ok() {
                SpanStatus::Ok
            } else {
                SpanStatus::Error
            });
        }
        let cap = tool.max_output_bytes();
        match r {
            Ok(out) => {
                // A script that fetched the web: its own result now carries that content.
                if self.taint_policy != crate::taint::TaintPolicy::Off
                    && crate::taint::is_untrusted_source(name, &self.taint_tools)
                {
                    sc.taint.lock().unwrap().note(name, &args_for_taint);
                }
                let (content, cut) = cap_tool_output_cut(out.content, cap);
                Ok(ToolOutput {
                    content,
                    truncated: out.truncated || cut,
                })
            }
            Err(e) => Err(cap_tool_output(e, cap)),
        }
    }

    fn interrupted(
        events: &mpsc::Sender<AgentEvent>,
        st: TurnState,
        partial_row: Option<i64>,
    ) -> TurnOutcome {
        let _ = events.try_send(AgentEvent::Interrupted);
        TurnOutcome::Interrupted {
            assistant_row_id: partial_row.or(st.last_assistant),
            usage: st.usage(),
            row_ids: st.rows,
        }
    }

    /// Persists the partial text (marked), emits the Error event and builds the error.
    async fn fail(
        &self,
        events: &mpsc::Sender<AgentEvent>,
        cancel: &CancellationToken,
        session: &str,
        partial: String,
        e: LlmError,
        st: &mut TurnState,
    ) -> AgentError {
        if let Err(r) = self.persist_partial(session, partial, st).await {
            let _ = Self::send(events, cancel, AgentEvent::Error("storage error".into())).await;
            return AgentError::Repo(r);
        }
        let _ = Self::send(events, cancel, AgentEvent::Error(describe(&e))).await;
        AgentError::Llm(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_403_is_told_apart_from_a_rejected_key() {
        let status = |code| LlmError::Status {
            code,
            class: ErrorClass::Auth,
            detail: Default::default(),
        };
        assert_eq!(
            describe(&status(401)),
            "the provider rejected the credentials"
        );
        assert!(describe(&status(403)).contains("HTTP 403"));
    }

    #[test]
    fn the_provider_reason_is_shown_when_it_gave_one() {
        let e = LlmError::Status {
            code: 403,
            class: ErrorClass::Auth,
            detail: crate::llm::ProviderDetail(Some("Key limit exceeded".into()), None),
        };
        assert_eq!(
            describe(&e),
            "the provider denied access (HTTP 403): Key limit exceeded"
        );
        let other = LlmError::Status {
            code: 400,
            class: ErrorClass::Other,
            detail: crate::llm::ProviderDetail(Some("tools are not supported".into()), None),
        };
        assert_eq!(
            describe(&other),
            "the provider rejected the request (HTTP 400): tools are not supported"
        );
    }

    fn hm(role: &str, content: &str, calls: Option<&str>, id: Option<&str>) -> HistoryMessage {
        HistoryMessage {
            role: role.into(),
            content: content.into(),
            interrupted: false,
            display_kind: None,
            tool_calls_json: calls.map(str::to_string),
            tool_call_id: id.map(str::to_string),
        }
    }

    #[test]
    fn a_long_turn_keeps_its_last_images_only() {
        let mut shown = Vec::new();
        show(&mut shown, "text", Vec::new());
        assert!(shown.is_empty());
        for i in 0..IMAGES_MAX {
            show(&mut shown, &format!("c{i}"), vec!["data:".into()]);
        }
        assert_eq!(shown.len(), IMAGES_MAX);
        show(&mut shown, "last", vec!["data:".into()]);
        let left: Vec<&str> = shown.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(left, ["c6", "c7", "last"]);
    }

    #[test]
    fn valid_tool_history_is_kept() {
        let v = history_to_chat(vec![
            hm("user", "q", None, None),
            hm("assistant", "", Some(r#"[{"id":"c1"}]"#), None),
            hm("tool", "ok", None, Some("c1")),
        ]);
        assert_eq!(v.len(), 3);
        assert!(v[1].tool_calls.is_some());
        assert_eq!(v[2].tool_call_id.as_deref(), Some("c1"));
    }

    #[test]
    fn invalid_tool_calls_json_leaves_no_orphan_tool_message() {
        let v = history_to_chat(vec![
            hm("user", "q", None, None),
            hm("assistant", "thinking", Some("{broken"), None),
            hm("tool", "r1", None, Some("c1")),
            hm("tool", "r2", None, Some("c2")),
            hm("assistant", "done", None, None),
        ]);
        let roles: Vec<(&str, &str)> = v
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(
            roles,
            [
                ("user", "q"),
                ("assistant", "thinking"),
                ("assistant", "done")
            ]
        );
        assert!(v
            .iter()
            .all(|m| m.tool_calls.is_none() && m.tool_call_id.is_none()));
        // Empty text: the assistant row disappears altogether.
        let v = history_to_chat(vec![
            hm("assistant", "", Some("{broken"), None),
            hm("tool", "r", None, Some("c")),
        ]);
        assert!(v.is_empty());
    }

    #[test]
    fn empty_tool_calls_array_is_dropped_like_an_invalid_one() {
        let v = history_to_chat(vec![
            hm("user", "q", None, None),
            hm("assistant", "text", Some("[]"), None),
            hm("assistant", "", Some("[]"), None),
            hm("assistant", "obj", Some(r#"{"id":"c1"}"#), None),
        ]);
        let p: Vec<(&str, &str)> = v
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(
            p,
            [("user", "q"), ("assistant", "text"), ("assistant", "obj")]
        );
        assert!(v.iter().all(|m| m.tool_calls.is_none()));
    }

    #[test]
    fn calls_without_their_tool_message_get_a_synthetic_one() {
        let v = history_to_chat(vec![
            hm("user", "q", None, None),
            hm("assistant", "", Some(r#"[{"id":"c1"},{"id":"c2"}]"#), None),
            hm("tool", "r1", None, Some("c1")),
            hm("user", "next", None, None),
            hm("assistant", "", Some(r#"[{"id":"c3"}]"#), None),
        ]);
        let p: Vec<(&str, Option<&str>)> = v
            .iter()
            .map(|m| (m.role.as_str(), m.tool_call_id.as_deref()))
            .collect();
        assert_eq!(
            p,
            [
                ("user", None),
                ("assistant", None),
                ("tool", Some("c1")),
                ("tool", Some("c2")),
                ("user", None),
                ("assistant", None),
                ("tool", Some("c3")),
            ]
        );
        assert_eq!(v[3].content, INTERRUPTED_CALL);
    }

    #[test]
    fn tool_output_cap_keeps_char_boundaries_and_strips_nul() {
        let m = MAX_TOOL_OUTPUT_BYTES;
        assert_eq!(cap_tool_output("a\0b".into(), m), "a\u{FFFD}b");
        let s = "é".repeat(MAX_TOOL_OUTPUT_BYTES);
        let c = cap_tool_output(s, m);
        assert!(c.len() <= MAX_TOOL_OUTPUT_BYTES);
        assert!(c.contains(" bytes) omitted ...]") && c.starts_with('é') && c.ends_with('é'));
        let exact = "x".repeat(MAX_TOOL_OUTPUT_BYTES);
        assert_eq!(cap_tool_output(exact.clone(), m), exact);
        // A larger cap is honoured up to the ceiling, never beyond.
        let wide = "x".repeat(MAX_TOOL_OUTPUT_CEILING_BYTES);
        assert_eq!(cap_tool_output(wide.clone(), usize::MAX), wide);
        let c = cap_tool_output(wide + "y", usize::MAX);
        assert!(c.len() <= MAX_TOOL_OUTPUT_CEILING_BYTES);
        assert!(c.len() > MAX_TOOL_OUTPUT_CEILING_BYTES - 100);
        // Too small for two ends: the beginning alone.
        assert!(cap_tool_output("y".repeat(500), 200).ends_with(TRUNCATION_MARKER));
    }

    #[test]
    fn a_long_output_keeps_whole_lines_of_both_ends_and_counts_the_others() {
        let log: String = (1..=5000).map(|i| format!("line {i}\n")).collect();
        let c = cap_tool_output(log.clone() + "error: it broke", 4096);
        assert!(c.len() <= 4096);
        assert!(c.starts_with("line 1\nline 2\n") && c.ends_with("line 5000\nerror: it broke"));
        let (head, rest) = c.split_once("\n[... ").unwrap();
        let (count, tail) = rest.split_once(" omitted ...]\n").unwrap();
        let lines: usize = count.split(' ').next().unwrap().parse().unwrap();
        assert_eq!(head.lines().count() + lines + tail.lines().count(), 5001);
        assert!(log.contains(&format!("{}\n", head.lines().last().unwrap())));
        assert!(log.contains(&format!("\n{}\n", tail.lines().next().unwrap())));
    }

    #[test]
    fn stored_arguments_that_are_not_an_object_are_replayed_as_empty_object() {
        let raw = r#"[{"id":"c1","type":"function","function":{"name":"f","arguments":"{bad"}},
                      {"id":"c2","type":"function","function":{"name":"f","arguments":"{\"a\":1}"}}]"#;
        let v = history_to_chat(vec![
            hm("user", "q", None, None),
            hm("assistant", "", Some(raw), None),
            hm("tool", "e", None, Some("c1")),
            hm("tool", "ok", None, Some("c2")),
        ]);
        let calls = v[1].tool_calls.as_ref().unwrap();
        assert_eq!(calls[0]["function"]["arguments"], "{}");
        assert_eq!(calls[1]["function"]["arguments"], r#"{"a":1}"#);
    }

    #[test]
    fn approval_memory_caps_keys_and_evicts_the_least_recent_session() {
        let mut m = ApprovalMemory::default();
        let long = "k".repeat(MAX_PATTERN_KEY_BYTES + 1);
        m.remember("s", &long);
        assert!(!m.contains("s", &long), "over-long key counts as once");
        m.remember("s", &"k".repeat(MAX_PATTERN_KEY_BYTES));
        assert!(m.contains("s", &"k".repeat(MAX_PATTERN_KEY_BYTES)));

        for i in 0..MAX_SESSION_APPROVALS + 5 {
            m.remember("s", &format!("key{i}"));
        }
        assert_eq!(m.by_session["s"].len(), MAX_SESSION_APPROVALS);

        let mut m = ApprovalMemory::default();
        for i in 0..MAX_APPROVAL_SESSIONS {
            m.remember(&format!("s{i}"), "k");
        }
        // s0 is used again: s1 becomes the least recently used.
        assert!(m.contains("s0", "k"));
        m.remember("new", "k");
        assert_eq!(m.by_session.len(), MAX_APPROVAL_SESSIONS);
        assert!(m.contains("new", "k"));
        assert!(m.contains("s0", "k"));
        assert!(
            !m.contains("s1", "k"),
            "least recently used session evicted"
        );
        m.forget("new");
        assert!(!m.contains("new", "k"));
        assert_eq!(m.order.len(), m.by_session.len());
    }

    #[test]
    fn arguments_must_be_an_object() {
        assert_eq!(parse_args("").unwrap(), json!({}));
        assert_eq!(parse_args(r#"{"a":1}"#).unwrap(), json!({"a":1}));
        assert!(parse_args("[1]").is_err());
        assert!(parse_args("{x").is_err());
    }

    fn cm(role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    fn pairs(v: &[ChatMessage]) -> Vec<(&str, &str)> {
        v.iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect()
    }

    #[test]
    fn two_consecutive_users_are_joined_with_a_blank_line() {
        let out = merge_consecutive_users(vec![cm("user", "a"), cm("user", "b")]);
        assert_eq!(pairs(&out), [("user", "a\n\nb")]);
    }

    #[test]
    fn three_consecutive_users_merge_into_one() {
        let out = merge_consecutive_users(vec![cm("user", "a"), cm("user", "b"), cm("user", "c")]);
        assert_eq!(pairs(&out), [("user", "a\n\nb\n\nc")]);
    }

    #[test]
    fn never_merges_across_an_assistant() {
        let out = merge_consecutive_users(vec![
            cm("user", "a"),
            cm("assistant", "partial"),
            cm("user", "b"),
            cm("user", "c"),
        ]);
        assert_eq!(
            pairs(&out),
            [("user", "a"), ("assistant", "partial"), ("user", "b\n\nc")]
        );
    }

    #[test]
    fn merge_keeps_system_and_tool_messages_untouched() {
        let input = vec![
            cm("system", "s1"),
            cm("system", "s2"),
            cm("user", "a"),
            cm("tool", "t1"),
            cm("tool", "t2"),
            cm("user", "b"),
        ];
        let out = merge_consecutive_users(input);
        assert_eq!(
            pairs(&out),
            [
                ("system", "s1"),
                ("system", "s2"),
                ("user", "a"),
                ("tool", "t1"),
                ("tool", "t2"),
                ("user", "b")
            ]
        );
    }

    #[test]
    fn merge_is_idempotent_and_handles_empty() {
        assert!(merge_consecutive_users(vec![]).is_empty());
        let once =
            merge_consecutive_users(vec![cm("user", "a"), cm("user", "b"), cm("assistant", "x")]);
        let twice = merge_consecutive_users(once.clone());
        assert_eq!(pairs(&once), pairs(&twice));
    }
}

#[cfg(test)]
mod rate_limit_tests {
    use super::*;

    const BOUNDS: RetryBounds = RetryBounds {
        rate_limit: 2,
        transient: 3,
        max_wait_s: 30,
    };

    fn status(code: u16, class: ErrorClass, after: Option<u32>) -> LlmError {
        LlmError::Status {
            code,
            class,
            detail: crate::llm::ProviderDetail(None, after),
        }
    }

    /// The waits of a call that fails with `e` until it is given up.
    fn waits(bounds: RetryBounds, e: &LlmError, jitter: f64) -> Vec<u32> {
        let mut tries = Tries::default();
        std::iter::from_fn(|| bounds.next(e, &mut tries, jitter).map(|r| r.wait_s)).collect()
    }

    #[test]
    fn the_wait_follows_retry_after_and_is_capped() {
        let throttled = |s| LlmError::Throttled { retry_after_s: s };
        assert_eq!(waits(BOUNDS, &throttled(7), 0.0), [7, 7]);
        assert_eq!(waits(BOUNDS, &throttled(0), 0.0), [1, 1]);
        assert_eq!(waits(BOUNDS, &throttled(31), 0.0), [0u32; 0]);
        let plain = status(429, ErrorClass::RateLimited, None);
        assert_eq!(waits(BOUNDS, &plain, 0.0), [5, 15]);
        // An overloaded provider says when to come back too.
        let busy = |after| status(503, ErrorClass::Server, after);
        assert_eq!(waits(BOUNDS, &busy(Some(12)), 0.0), [12, 12, 12]);
        assert_eq!(waits(BOUNDS, &busy(Some(300)), 0.0), [0u32; 0]);
    }

    #[test]
    fn a_failure_that_passes_is_tried_again_later_and_later_and_not_for_ever() {
        for e in [
            status(500, ErrorClass::Server, None),
            LlmError::Network("reset".into()),
            LlmError::Truncated,
        ] {
            assert_eq!(waits(BOUNDS, &e, 1.0), [1, 2, 4], "{e}");
            assert_eq!(waits(BOUNDS, &e, 0.0), [1, 1, 2], "{e}");
        }
        let many = RetryBounds {
            transient: 10,
            ..BOUNDS
        };
        let all = waits(many, &LlmError::Truncated, 1.0);
        assert_eq!(all.len(), 10);
        assert_eq!(all.iter().max(), Some(&30));
        // Each try of a timeout costs the whole delay again.
        assert_eq!(waits(BOUNDS, &LlmError::Timeout("60 s".into()), 1.0), [1]);
        let none = RetryBounds {
            transient: 0,
            ..BOUNDS
        };
        assert_eq!(waits(none, &LlmError::Truncated, 1.0), [0u32; 0]);
    }

    #[test]
    fn what_would_fail_the_same_way_is_not_tried_again() {
        for e in [
            status(400, ErrorClass::Other, None),
            status(400, ErrorClass::ContextExceeded, None),
            status(401, ErrorClass::Auth, Some(3)),
            LlmError::Decode("not JSON".into()),
            LlmError::OutputLimit,
            LlmError::NotAllowed("m".into()),
            LlmError::FallbackExhausted {
                models: vec!["a".into(), "b".into()],
                last: crate::llm::FallbackReason::ServerError,
            },
        ] {
            assert_eq!(waits(BOUNDS, &e, 1.0), [0u32; 0], "{e}");
        }
    }

    #[test]
    fn a_limit_and_a_failure_are_counted_apart() {
        let mut tries = Tries::default();
        let limit = status(429, ErrorClass::RateLimited, None);
        let mut next = |e: &LlmError| BOUNDS.next(e, &mut tries, 1.0).map(|r| (r.attempt, r.max));
        assert_eq!(next(&limit), Some((1, 2)));
        assert_eq!(next(&LlmError::Truncated), Some((1, 3)));
        assert_eq!(next(&limit), Some((2, 2)));
        assert_eq!(next(&limit), None);
        assert_eq!(next(&LlmError::Truncated), Some((2, 3)));
    }

    #[test]
    fn the_message_names_the_limit_and_the_delay() {
        assert!(describe(&LlmError::Throttled { retry_after_s: 42 }).contains("42 s"));
    }
}
