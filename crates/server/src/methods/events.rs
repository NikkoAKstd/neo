//! Translation of core [`AgentEvent`]s into the events recorded from the
//! Python server (`tests/contract/recorded/session_create_prompt_stream.jsonl`),
//! and the frame builders shared by the turn driver.
//!
//! | `AgentEvent`        | wire event                                   | recording |
//! |---------------------|----------------------------------------------|-----------|
//! | `MessageStart`      | `message.start {turn_id}`                    | stream:12 |
//! | `MessageDelta`      | `message.delta {text,turn_id,segment,offset}`| stream:17 |
//! | `ReasoningDelta`    | `reasoning.delta {text}` (app alias, see below) | none (the recorded `thinking.delta` is a status ticker, not model reasoning) |
//! | `ToolGenerating`    | `tool.generating {name}`                     | tool_turn:15 |
//! | `ToolStart`         | `tool.start {tool_id,name,context,args}`     | tool_turn:17 |
//! | `ToolProgress`      | nothing (see below)                          | none |
//! | `ToolComplete`      | `tool.complete {tool_id,name,args,duration_s,result}` | tool_turn:22 |
//! | `MessageComplete`   | `message.complete {text,usage,status:"complete",persisted_turn}` | stream:23 |
//! | `Interrupted`       | `message.complete {…,status:"interrupted"}`  | interrupt:20, interrupt_during_tool:26 |
//! | `Error(msg)`        | `error {message}` (NOT recorded)             | none |
//!
//! `offset` counts UTF-16 code units of the text already streamed in the
//! segment (upstream `stream_segments.py`: the unit a JavaScript string
//! indexes in), `segment` is always 0 (recorded: still 0 after a tool).
//!
//! `tool.complete.result` is one uniform object per call, shaped like the
//! recorded `terminal` result (see `tool_result`); a refused
//! call (`BLOCKED: …` from the core: denied, expired, withdrawn, no client
//! able to answer) gets the recorded blocked object
//! (`approval_no_capabilities.jsonl:16`). `tool.progress` is NOT sent: it is
//! not recordable upstream (MCP progress only) and the app parses it as an
//! unknown event and drops it (`StreamEventParser.swift:259`,
//! `AppState.swift:40142`), so it would only cost bandwidth and `seq`s.
//!
//! Terminal events (`message.complete`, `error`) are NOT emitted by the
//! mapper: it only reports them as [`Terminal`], and the turn driver sends
//! exactly one per turn once `run_turn` has returned (see `turn.rs`).

use neo_core::{AgentError, AgentEvent, TurnOutcome, TurnUsage};
use neo_protocol::{event_frame, event_params};
use serde_json::{json, Value};

use crate::ws::Ctx;

/// Longest error text forwarded from the core (its messages are fixed
/// strings without provider data; the cap is a belt and braces).
const MAX_ERROR_CHARS: usize = 400;

/// How a turn ended, as shown to the client.
#[derive(Debug, Clone, PartialEq)]
pub enum Terminal {
    /// Full reply streamed and persisted; `usage` is `(prompt, completion)`.
    Complete {
        text: String,
        usage: Option<(u32, u32)>,
        /// Incomplete: the model reached its output limit.
        cut: bool,
    },
    /// Cancelled (interrupt or server shutdown); `text` is the partial reply.
    Interrupted { text: String },
    /// Failed; the message is a fixed string.
    Error(String),
}

/// What an [`AgentEvent`] becomes.
#[derive(Debug, Clone, PartialEq)]
pub enum Mapped {
    /// A live event: wire `type` and `payload`.
    Event(&'static str, Value),
    /// The turn is over; to be sent once, after `run_turn` returned.
    Terminal(Terminal),
}

/// Per-turn mapping state: the turn id, the streamed offset and the text.
#[derive(Debug)]
pub struct EventMapper {
    turn_id: String,
    offset: u64,
    text: String,
}

pub(super) fn random_turn_id() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        b = n.to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Default for EventMapper {
    fn default() -> Self {
        EventMapper::new()
    }
}

impl EventMapper {
    pub fn new() -> EventMapper {
        EventMapper::with_turn_id(random_turn_id())
    }

    /// A mapper whose events carry `turn_id` (the id the registry gave the turn).
    pub fn with_turn_id(turn_id: String) -> EventMapper {
        EventMapper {
            turn_id,
            offset: 0,
            text: String::new(),
        }
    }

    /// The assistant text streamed so far.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Maps one core event; `None` for events with nothing to show (empty deltas).
    pub fn map(&mut self, e: &AgentEvent) -> Option<Mapped> {
        match e {
            AgentEvent::MessageStart => Some(Mapped::Event(
                "message.start",
                json!({"turn_id": self.turn_id}),
            )),
            AgentEvent::MessageDelta(d) => {
                if d.is_empty() {
                    return None;
                }
                let payload = json!({
                    "text": d,
                    "turn_id": self.turn_id,
                    "segment": 0,
                    "offset": self.offset,
                });
                self.offset += d.encode_utf16().count() as u64;
                self.text.push_str(d);
                Some(Mapped::Event("message.delta", payload))
            }
            AgentEvent::ReasoningDelta(d) => {
                if d.is_empty() {
                    return None;
                }
                Some(Mapped::Event("reasoning.delta", json!({"text": d})))
            }
            AgentEvent::ToolGenerating { name } => {
                Some(Mapped::Event("tool.generating", json!({"name": name})))
            }
            AgentEvent::ToolStart {
                tool_id,
                name,
                args,
            } => Some(Mapped::Event(
                "tool.start",
                json!({
                    "tool_id": tool_id,
                    "name": name,
                    "context": tool_context(args),
                    "args": args,
                }),
            )),
            AgentEvent::ToolProgress { .. } => None,
            AgentEvent::ToolComplete {
                tool_id,
                name,
                args,
                duration_s,
                result,
                error,
            } => Some(Mapped::Event(
                "tool.complete",
                tool_complete_payload(tool_id, name, args, *duration_s, result, *error),
            )),
            AgentEvent::MessageComplete { text, usage, cut } => {
                Some(Mapped::Terminal(Terminal::Complete {
                    text: text.clone(),
                    usage: *usage,
                    cut: *cut,
                }))
            }
            // The app's compaction edges (`HermesClient.StatusUpdateKind`): `compacting` while the
            // summary is written, then the terminal `compacted` edge (the app re-reads the
            // transcript). The text leads with the compaction marker; a failure keeps the edge (so
            // the app's "compacting" state ends) and leads with `⚠`, which the app reads as a
            // diagnostic.
            // The model call was rate limited and will be tried again: the app shows it as the turn's
            // status (the turn is still running).
            AgentEvent::RateLimited {
                retry_in_s,
                attempt,
                max,
                reason,
            } => Some(Mapped::Event(
                "status.update",
                json!({
                    "kind": "rate_limited",
                    "reason": reason,
                    "text": format!(
                        "Retrying in {retry_in_s} s ({attempt}/{max}): {}",
                        neo_core::retry_cause(reason)
                    ),
                    "retry_in_s": retry_in_s,
                    "attempt": attempt,
                    "max": max,
                }),
            )),
            AgentEvent::Compacting => Some(Mapped::Event(
                "status.update",
                json!({"kind": "compacting", "text": "\u{1F5DC}\u{FE0F} Compressing context..."}),
            )),
            AgentEvent::Compacted {
                removed,
                before_tokens,
                after_tokens,
            } => Some(Mapped::Event(
                "status.update",
                json!({
                    "kind": "compacted",
                    "text": format!(
                        "\u{2713} Context compressed: {removed} messages summarized (~{before_tokens} -> ~{after_tokens} tokens)"
                    ),
                }),
            )),
            AgentEvent::CompactionFailed => Some(Mapped::Event(
                "status.update",
                json!({
                    "kind": "compacted",
                    "text": "\u{26A0} Context compression failed; continuing without it",
                }),
            )),
            // The call went to another declared model: an `other` status the app shows as is
            // (names of declared models and a fixed reason word, never a key, URL or content).
            AgentEvent::ModelFallback { from, to, reason } => Some(Mapped::Event(
                "status.update",
                json!({
                    "kind": "fallback",
                    "text": format!("\u{21AA} Model {from} unavailable ({reason}); using {to}"),
                    "from": from,
                    "to": to,
                    "reason": reason,
                }),
            )),
            // `routing.auto`: the difficulty the router rated the turn and the effort it set, for the
            // small line under the answer (declared model names and fixed words only).
            AgentEvent::Routed {
                tier,
                effort,
                model,
                fallback,
            } => Some(Mapped::Event(
                "status.update",
                json!({
                    "kind": "routed",
                    "text": match (&effort, &fallback) {
                        (Some(e), None) => format!("{tier} \u{00B7} effort {e}"),
                        (None, None) => tier.clone(),
                        (Some(e), Some(_)) => format!("{tier} (fallback) \u{00B7} effort {e}"),
                        (None, Some(_)) => format!("{tier} (fallback)"),
                    },
                    "fallback": fallback,
                    "tier": tier,
                    "effort": effort,
                    "model": model,
                }),
            )),
            AgentEvent::Interrupted => Some(Mapped::Terminal(Terminal::Interrupted {
                text: self.text.clone(),
            })),
            AgentEvent::Error(m) => Some(Mapped::Terminal(Terminal::Error(
                m.chars().take(MAX_ERROR_CHARS).collect(),
            ))),
        }
    }
}

/// Longest `context` of a `tool.start`, in characters (upstream: an 80-char
/// preview, `session_history.py:337`).
const TOOL_CONTEXT_CHARS: usize = 80;

/// Short summary of a call for `tool.start.context`: its command, path,
/// pattern or first question, whitespace collapsed, cut to 80 characters.
pub fn tool_context(args: &Value) -> String {
    let raw = ["command", "path", "pattern"]
        .iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
        .or_else(|| args["questions"][0]["question"].as_str())
        .unwrap_or("");
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(TOOL_CONTEXT_CHARS).collect()
}

/// `user_summary` texts of a refused call (recorded wording).
const SUMMARY_DENIED: &str = "You denied this command \u{2014} it did not run.";
const SUMMARY_WITHDRAWN: &str =
    "The approval prompt was withdrawn or never reached you \u{2014} the command did not run.";
/// Core text of a call the user denied (`neo_core` agent).
const CORE_DENIED_PREFIX: &str = "BLOCKED: the user denied";

/// Prefix the core puts before a failed call's text.
const CORE_ERROR_PREFIX: &str = "error: ";

/// Splits the daemon's `shell_exec` footer (`daemon/shell.rs`, last line):
/// `[exit code N]` gives the output before it and `N`; a `[killed…]` footer
/// (signal, time limit, cancel) keeps the whole text and gives -1, as no exit
/// code exists then. `None` when the text carries no footer (never ran).
fn shell_footer(text: &str) -> Option<(&str, i64)> {
    let (body, last) = match text.rsplit_once('\n') {
        Some((b, l)) => (b, l),
        None => ("", text),
    };
    if let Some(code) = last
        .strip_prefix("[exit code ")
        .and_then(|r| r.strip_suffix(']'))
        .and_then(|n| n.parse::<i64>().ok())
    {
        return Some((body, code));
    }
    last.starts_with("[killed").then_some((text, -1))
}

/// `tool.complete.result`, one uniform object for every tool,
/// shaped like the recorded `terminal` result (`tool_turn.jsonl:22`):
/// - a `shell_exec` that ran: `{output, exit_code, error:null}`, the exit
///   code read from the daemon's footer (-1 when killed, never made up);
/// - an `mcp__…` success: `{"result": "<text>"}` (recorded, `mcp_turn.jsonl:59`);
/// - any other success: `{output, exit_code:0, error:null}`;
/// - a call refused by the user or because no client can answer (`BLOCKED:`
///   from the core): the recorded blocked object;
/// - any other failure (daemon down, invalid arguments, refusal by the
///   tool, interruption before it ran): `{output:"", exit_code:-1, error}`.
///
/// The internal `clarify` tool answers JSON by construction: decoded as is.
/// The `approval` key is added by the turn driver when a card approved the
/// call. Known gap (no data on the wire): `read_file` has none of the
/// recorded `total_lines`/`file_size`/`is_binary` keys.
fn tool_result(name: &str, result: &str, error: bool) -> Value {
    // Recorded: `clarify` answers and a `delegate_task` dispatch are objects
    // (`subagent_delegate.jsonl:22`).
    let dispatch = matches!(
        name,
        "delegate_task" | neo_core::fan_out::TOOL | crate::workflow::TOOL
    );
    if name == "clarify" || (dispatch && !error) {
        if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(result) {
            return v;
        }
    }
    // Recorded (`mcp_turn.jsonl:59`): an MCP tool's text as `{"result": "<text>"}`.
    if name.starts_with("mcp__") && !error {
        return json!({ "result": result });
    }
    if error && result.starts_with("BLOCKED:") {
        let summary = if result.starts_with(CORE_DENIED_PREFIX) {
            SUMMARY_DENIED
        } else {
            SUMMARY_WITHDRAWN
        };
        return json!({
            "output": "",
            "exit_code": -1,
            "error": result,
            "status": "blocked",
            "user_summary": summary,
        });
    }
    let text = if error {
        result.strip_prefix(CORE_ERROR_PREFIX).unwrap_or(result)
    } else {
        result
    };
    if name == "shell_exec" {
        if let Some((output, code)) = shell_footer(text) {
            return json!({"output": output, "exit_code": code, "error": null});
        }
    }
    if error {
        json!({"output": "", "exit_code": -1, "error": result})
    } else {
        json!({"output": result, "exit_code": 0, "error": null})
    }
}

/// The same object from the text stored in the conversation, which does not say apart that the call failed:
/// the core marks it with a fixed prefix.
///
/// Long outputs are cut to `max` characters.
pub(super) fn stored_tool_result(name: &str, text: &str, max: usize) -> Value {
    // A command that ran says so in its footer, whatever its output starts with (`error: ` for cargo).
    let ran = name == "shell_exec" && shell_footer(text).is_some();
    let error = !ran && (text.starts_with(CORE_ERROR_PREFIX) || text.starts_with("BLOCKED:"));
    let mut v = tool_result(name, text, error);
    for k in ["output", "result", "error"] {
        if let Some(Value::String(s)) = v.get_mut(k) {
            if let Some((cut, _)) = s.char_indices().nth(max) {
                s.truncate(cut);
                s.push('\u{2026}');
            }
        }
    }
    v
}

/// Payload of a `tool.complete` (recorded keys, `tool_turn.jsonl:22`).
pub fn tool_complete_payload(
    tool_id: &str,
    name: &str,
    args: &Value,
    duration_s: f64,
    result: &str,
    error: bool,
) -> Value {
    json!({
        "tool_id": tool_id,
        "name": name,
        "args": args,
        "duration_s": finite(duration_s),
        "result": tool_result(name, result, error),
    })
}

/// How `run_turn` ended, as seen by the turn driver.
#[derive(Debug)]
pub enum TurnEnd {
    Returned(Result<TurnOutcome, AgentError>),
    /// `run_turn` panicked.
    Panicked,
}

/// Fixed client-facing message for a turn error: never carries the error
/// text, which may hold provider bodies, paths or keys.
pub fn fixed_error_message(e: &AgentError) -> &'static str {
    match e {
        AgentError::Repo(_) => "storage error",
        AgentError::Llm(_) => "the provider request failed",
        AgentError::EmptyReply => "empty reply from the model",
        AgentError::ReplyTooLarge => "reply too large",
        AgentError::OutputLimit => "the model reached its output limit before it answered",
        AgentError::MissingUserMessage => "internal error",
        AgentError::Blocked(_) => "the turn was blocked by a hook",
    }
}

/// Message used when the turn task itself failed.
pub const INTERNAL_TURN_ERROR: &str = "internal error";

/// Message of the `error` terminal of a turn that hit `MAX_TURN_DURATION` (default of `tools.max_turn_s`).
pub const TURN_TIMEOUT_MESSAGE: &str = "turn exceeded the maximum duration";

/// Why the provider call of a failed turn failed (a fixed vocabulary, see
/// [`neo_core::LlmError::log_cause`]); `None` for any other failure.
pub fn error_cause(end: &TurnEnd) -> Option<String> {
    match end {
        TurnEnd::Returned(Err(AgentError::Llm(e))) => Some(e.log_cause()),
        _ => None,
    }
}

/// Fixed class text of a failed turn, for the runtime log: never carries the
/// error text.
pub fn error_class(end: &TurnEnd) -> &'static str {
    match end {
        TurnEnd::Returned(Err(e)) => fixed_error_message(e),
        _ => INTERNAL_TURN_ERROR,
    }
}

/// The single terminal of a turn. The core's terminal events are best
/// effort (an `Error` can be lost when cancel wins, a late cancel can return
/// `Completed` without `MessageComplete`, `Err(Repo)` carries no event), so
/// when the stream did not carry one it is derived from the return value.
pub fn resolve_terminal(captured: Option<Terminal>, streamed: &str, end: &TurnEnd) -> Terminal {
    if let Some(t) = captured {
        return t;
    }
    match end {
        TurnEnd::Returned(Ok(TurnOutcome::Completed { cut, .. })) => Terminal::Complete {
            text: streamed.to_owned(),
            usage: None,
            cut: *cut,
        },
        TurnEnd::Returned(Ok(TurnOutcome::Interrupted { .. })) => Terminal::Interrupted {
            text: streamed.to_owned(),
        },
        TurnEnd::Returned(Err(e)) => Terminal::Error(fixed_error_message(e).to_owned()),
        TurnEnd::Panicked => Terminal::Error(INTERNAL_TURN_ERROR.to_owned()),
    }
}

/// Facts about a finished turn that the terminal payload reports.
pub struct TurnFacts<'a> {
    pub model: &'a str,
    /// Global id of the user message, persisted before the turn started.
    pub user_row_id: i64,
    /// Global id of the assistant row the core persisted (complete reply or
    /// interrupted partial); `None` when nothing was persisted.
    pub assistant_row_id: Option<i64>,
    /// Every row the turn persisted after the user row, in order
    /// (assistant rows with calls, `tool` rows, the reply).
    pub rows: Vec<i64>,
    /// Usage over the turn's model calls, when the provider reported it.
    pub usage: Option<TurnUsage>,
    pub elapsed_s: f64,
}

impl TurnEnd {
    /// The persisted assistant row id the core reported, if any.
    pub fn assistant_row_id(&self) -> Option<i64> {
        match self {
            TurnEnd::Returned(Ok(o)) => o.assistant_row_id(),
            _ => None,
        }
    }

    /// The rows the core persisted after the user row.
    pub fn row_ids(&self) -> Vec<i64> {
        match self {
            TurnEnd::Returned(Ok(o)) => o.row_ids().to_vec(),
            _ => Vec::new(),
        }
    }

    /// The usage the core reported.
    pub fn usage(&self) -> Option<TurnUsage> {
        match self {
            TurnEnd::Returned(Ok(o)) => o.usage(),
            _ => None,
        }
    }
}

fn finite(x: f64) -> f64 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

fn round1(x: f64) -> f64 {
    finite((x * 10.0).round() / 10.0)
}

/// `usage` of a turn that reached the model, keys as recorded (stream:23;
/// without `avg_tps` for an interrupted turn, interrupt_during_tool:26).
/// `calls` counts the model calls (one per tool round plus the closing one)
/// and `context_used` is the prompt of the last call. The context window of
/// the provider's model is unknown here: `context_max` is 0, which the app
/// reads as "no reading".
fn usage_full(model: &str, u: &TurnUsage, elapsed_s: f64, with_tps: bool) -> Value {
    let calls = f64::from(u.calls.max(1));
    let mut v = json!({
        "model": model,
        "input": u.prompt,
        "output": u.completion,
        "reasoning": 0,
        "prompt": u.prompt,
        "completion": u.completion,
        "total": u64::from(u.prompt) + u64::from(u.completion),
        "calls": u.calls,
        "context_used": u.last_prompt,
        "context_max": 0,
        "context_percent": 0,
        "context_source": "provider_usage",
        "context_estimated": false,
        "compressions": 0,
        "avg_latency_s": round1(elapsed_s / calls),
        "active_subagents": 0,
    });
    if with_tps {
        let tps = if elapsed_s > 0.0 {
            f64::from(u.completion) / elapsed_s
        } else {
            0.0
        };
        v["avg_tps"] = json!(round1(tps));
    }
    v
}

/// `usage` of an interrupted turn without any reported usage, keys as
/// recorded (interrupt:20).
fn usage_empty(model: &str) -> Value {
    json!({
        "model": model, "input": 0, "output": 0, "reasoning": 0, "prompt": 0,
        "completion": 0, "total": 0, "calls": 0, "compressions": 0, "active_subagents": 0,
    })
}

/// The persisted rows of a turn: the user row, then every row the turn
/// wrote (4 for one tool call: user, assistant with calls, tool, reply).
fn row_ids(f: &TurnFacts<'_>) -> Vec<i64> {
    let rest: Vec<i64> = if f.rows.is_empty() {
        f.assistant_row_id.into_iter().collect()
    } else {
        f.rows.clone()
    };
    std::iter::once(f.user_row_id).chain(rest).collect()
}

/// Wire event (`type`, `payload`) of a terminal.
pub fn terminal_event(t: &Terminal, f: &TurnFacts<'_>) -> (&'static str, Value) {
    let u = f.user_row_id;
    match t {
        Terminal::Complete { text, usage, cut } => {
            // The core's turn usage; the event's sums when the outcome is lost.
            let reported = f.usage.or_else(|| {
                usage.map(|(prompt, completion)| TurnUsage {
                    prompt,
                    completion,
                    calls: 1,
                    last_prompt: prompt,
                    cost_nusd: 0,
                    cached: 0,
                })
            });
            let usage = usage_full(
                f.model,
                &reported.unwrap_or(TurnUsage {
                    prompt: 0,
                    completion: 0,
                    calls: 1,
                    last_prompt: 0,
                    cost_nusd: 0,
                    cached: 0,
                }),
                f.elapsed_s,
                true,
            );
            let mut persisted = json!({
                "row_ids": row_ids(f),
                "complete": true,
                "user_row_id": u,
                "user_row_ids": [u],
            });
            if let Some(a) = f.assistant_row_id {
                persisted["final_assistant_row_id"] = json!(a);
            }
            let mut payload = json!({
                // Trimmed as recorded (the deltas end with a space, the
                // complete text does not); the stored message is untouched.
                "text": text.trim(),
                "usage": usage,
                "status": "complete",
                "persisted_turn": persisted,
            });
            // Only on a cut reply: the ordinary payload keeps the recorded shape.
            if *cut {
                payload["finish_reason"] = json!("length");
            }
            ("message.complete", payload)
        }
        Terminal::Interrupted { text } => {
            // The user row is always persisted (before the turn starts); the
            // partial reply only when non-empty. No text at all is `null`
            // (interrupt_during_tool:26), a partial one is trimmed
            // (interrupt:20).
            let text = text.trim();
            let text = if text.is_empty() {
                Value::Null
            } else {
                json!(text)
            };
            let usage = match &f.usage {
                Some(u) => usage_full(f.model, u, f.elapsed_s, false),
                None => usage_empty(f.model),
            };
            (
                "message.complete",
                json!({
                    "text": text,
                    "usage": usage,
                    "status": "interrupted",
                    "persisted_turn": {
                        "row_ids": row_ids(f),
                        "complete": false,
                        "user_row_id": u,
                        "user_row_ids": [u],
                    },
                }),
            )
        }
        Terminal::Error(m) => ("error", json!({"message": m})),
    }
}

/// Builds the `event` frame of a session event; `seq` goes inside `params`,
/// as recorded.
pub fn session_event_frame(kind: &str, runtime_id: &str, seq: u64, payload: Value) -> String {
    let mut params = event_params(kind, Some(runtime_id), payload);
    if let Some(m) = params.as_object_mut() {
        m.insert("seq".into(), json!(seq));
    }
    event_frame(params)
}

/// Frame of a global event: `session_id: ""`, no `seq` (recorded: `sessions.changed`).
pub fn global_frame(kind: &str) -> String {
    event_frame(event_params(kind, Some(""), json!({})))
}

/// Sends a global event to one connection.
pub fn emit_global(ctx: &Ctx, kind: &str) {
    let _ = ctx.emit(global_frame(kind));
}

#[cfg(test)]
mod cause_tests {
    use super::*;
    use neo_core::llm::{ErrorClass, LlmError};

    #[test]
    fn a_provider_failure_names_its_cause_and_any_other_failure_names_none() {
        let e = AgentError::Llm(LlmError::Status {
            code: 429,
            class: ErrorClass::RateLimited,
            detail: Default::default(),
        });
        assert_eq!(
            error_cause(&TurnEnd::Returned(Err(e))).as_deref(),
            Some("rate_limit")
        );
        assert_eq!(
            error_cause(&TurnEnd::Returned(Err(AgentError::EmptyReply))),
            None
        );
        assert_eq!(error_cause(&TurnEnd::Panicked), None);
    }
}

#[cfg(test)]
mod stored_result_tests {
    use super::*;

    #[test]
    fn a_stored_result_tells_failures_apart() {
        let r = |n: &str, t: &str| stored_tool_result(n, t, 100);
        assert_eq!(r("read_file", "fn main() {}")["error"], Value::Null);
        assert_eq!(r("read_file", "error: no such file")["exit_code"], -1);
        assert_eq!(
            r("write_file", "BLOCKED: the user denied this command")["status"],
            "blocked"
        );
        // cargo starts its output with `error: `: the footer says how the command ended.
        let ran = r("shell_exec", "error: could not compile\n[exit code 101]");
        assert_eq!(ran["exit_code"], 101);
        assert_eq!(ran["output"], "error: could not compile");
        assert_eq!(
            r("shell_exec", "error: lint\n[exit code 0]")["exit_code"],
            0
        );
        // Cut on a character, and the exit code survives the cut.
        let long = format!("{}\n[exit code 3]", "é".repeat(500));
        let cut = r("shell_exec", &long);
        assert_eq!(cut["exit_code"], 3);
        assert_eq!(cut["output"].as_str().unwrap().chars().count(), 101);
    }
}
