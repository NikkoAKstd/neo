//! Events emitted by a turn towards its consumer.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    MessageStart,
    MessageDelta(String),
    ReasoningDelta(String),
    /// The model started streaming a call of tool `name` (once per call).
    ToolGenerating {
        name: String,
    },
    /// A call is about to run (before its approval, if any). `args` is the
    /// parsed arguments, or the raw text as a JSON string when it does not parse.
    ToolStart {
        tool_id: String,
        name: String,
        args: Value,
    },
    /// Partial output of a running call.
    ToolProgress {
        tool_id: String,
        chunk: String,
    },
    /// The call ended; `result` is what the model sees (capped). `error` is
    /// true for a refusal, invalid arguments, a tool failure or an interruption.
    ToolComplete {
        tool_id: String,
        name: String,
        args: Value,
        duration_s: f64,
        result: String,
        error: bool,
    },
    /// `text` is the text of the LAST model call of the turn (the closing
    /// reply); `usage` is `(prompt_tokens, completion_tokens)` summed over the
    /// turn's model calls, when the provider reported it.
    MessageComplete {
        text: String,
        usage: Option<(u32, u32)>,
        /// The reply is incomplete: the model reached its output limit, and again when asked to go on.
        cut: bool,
    },
    /// The model call failed for a cause that passes (a rate limit first of all, hence the name): the agent
    /// waits `retry_in_s` seconds, then tries again (`attempt` of `max`).
    RateLimited {
        retry_in_s: u32,
        attempt: u32,
        max: u32,
        /// [`crate::llm::LlmError::log_cause`]: `rate_limit`, `server_error`, `timeout`, `network` or
        /// `stream_truncated`.
        reason: String,
    },
    /// The context is being compressed before the next model call.
    Compacting,
    /// The older turns were replaced by a summary (`removed` rows; token estimates).
    Compacted {
        removed: usize,
        before_tokens: u64,
        after_tokens: u64,
    },
    /// The summary could not be made: the turn goes on without compressing.
    CompactionFailed,
    /// The model of the call failed before answering and the call went to a fallback model
    /// (declared names only; `reason` is `rate_limit`, `server_error`, `timeout`, `network`,
    /// `auth` or `context_exceeded`).
    ModelFallback {
        from: String,
        to: String,
        reason: String,
    },
    /// `routing.auto` picked the model of this turn (once per turn, before the first call; never for a
    /// sub-agent): the difficulty `tier` the router rated the request, the `effort` it set (`None`: the
    /// session's effort stays) and the declared `model` the turn runs on. Declared names only.
    Routed {
        tier: String,
        effort: Option<String>,
        model: String,
        /// `unsure` or `error` when the router could not decide and `fallback_tier` was used.
        fallback: Option<String>,
    },
    Interrupted,
    Error(String),
}

/// Why a call is tried again ([`AgentEvent::RateLimited`]), for a person.
pub fn retry_cause(reason: &str) -> &'static str {
    match reason {
        "server_error" => "provider error",
        "timeout" => "no answer from the provider",
        "network" => "provider unreachable",
        "stream_truncated" => "answer cut short",
        _ => "provider rate limited (HTTP 429)",
    }
}
