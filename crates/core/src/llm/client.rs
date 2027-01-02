use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::time::Duration;

use bytes::Bytes;
use futures::stream::{BoxStream, Stream};
use futures::StreamExt;
use serde::Serialize;
use serde_json::Value;

use super::reasoning::{
    anthropic_levels, anthropic_limits, catalog_levels, keep_sent_notes, levels_in, nearest, pick,
    replay, set_effort, table_levels, Asked, Dialect, EffortScale, Levels,
};
use super::sse::SseParser;
use super::wire::{self, ApiFormat, WireState};

/// Chat-role tags (`<tool>`, `</system>`…) that OpenRouter's `regex-prompt-injection` guardrail
/// rejects with HTTP 403 (`role_tag_injection`) wherever they appear in a request, in any role, in
/// the arguments of a tool call, and also when JSON-escaped (`\u003ctool\u003e`). A message that
/// merely QUOTES one (a doc, a diff, a log, the model's own answer) must not make the whole turn
/// fail, now and at every later replay of the history: the tag is escaped on the wire
/// (`&lt;tool&gt;`); the stored history is left untouched.
pub(crate) fn neutralize_role_tags(text: &str) -> std::borrow::Cow<'_, str> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:<|\\u003c)\s*/?\s*(?:tool|system|assistant|function)\s*/?\s*(?:>|\\u003e)",
        )
        .expect("role tag pattern compiles")
    });
    re.replace_all(text, |c: &regex::Captures<'_>| {
        c[0].replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace("\\u003c", "&lt;")
            .replace("\\u003C", "&lt;")
            .replace("\\u003e", "&gt;")
            .replace("\\u003E", "&gt;")
    })
}

/// [`neutralize_role_tags`] on every string of a JSON value (message content, content parts, tool
/// call names and arguments). Only strings are rewritten; the structure is unchanged.
pub(crate) fn neutralize_value(v: &mut Value) {
    match v {
        Value::String(s) => {
            if let std::borrow::Cow::Owned(n) = neutralize_role_tags(s) {
                *s = n;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(neutralize_value),
        Value::Object(o) => o.values_mut().for_each(neutralize_value),
        _ => {}
    }
}

/// The messages of a request with their role tags escaped (content, tool call names and
/// arguments). Applied whatever the wire format: OpenRouter's `/chat/completions`, `/messages`
/// and `/responses` endpoints all run the same guardrail.
fn neutralized_messages(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    messages
        .iter()
        .map(|m| {
            let mut m = m.clone();
            if let std::borrow::Cow::Owned(n) = neutralize_role_tags(&m.content) {
                m.content = n;
            }
            if let Some(calls) = m.tool_calls.as_mut() {
                neutralize_value(calls);
            }
            m
        })
        .collect()
}

/// Maximum number of bytes read from an HTTP error body.
const MAX_ERROR_BODY: usize = 64 * 1024;

/// Maximum accumulated size of the arguments of ONE streamed tool call.
pub(crate) const MAX_TOOL_ARGS_BYTES: usize = 256 * 1024;

/// Maximum number of distinct tool calls (indices `0..16`) in one response.
pub(crate) const MAX_TOOL_CALLS: usize = 16;

/// Per-stream bookkeeping of streamed tool calls.
#[derive(Debug, Default)]
pub(crate) struct ToolState {
    /// Bytes of arguments received so far, per tool-call index.
    args: HashMap<usize, usize>,
    /// Whether some delta carried an explicit `index`.
    explicit_index: bool,
}

/// One tool-call fragment as a chunk, enforcing the per-call argument cap: past
/// [`MAX_TOOL_ARGS_BYTES`] a call is flagged once and its further fragments are dropped here, so
/// the stream goes on (the other calls and the turn are unaffected) and nothing is buffered.
pub(crate) fn tool_delta(
    tools: &mut ToolState,
    index: usize,
    id: Option<String>,
    name: Option<String>,
    fragment: &str,
) -> LlmChunk {
    let total = tools.args.entry(index).or_insert(0);
    let mut too_large = false;
    let args_fragment = if *total > MAX_TOOL_ARGS_BYTES {
        String::new()
    } else {
        *total += fragment.len();
        if *total > MAX_TOOL_ARGS_BYTES {
            too_large = true;
            String::new()
        } else {
            fragment.to_string()
        }
    };
    LlmChunk::ToolCallDelta {
        index,
        id,
        name,
        args_fragment,
        too_large,
    }
}

#[derive(Clone)]
pub struct LlmConfig {
    /// e.g. `https://openrouter.ai/api/v1`; the path of the wire format (`/chat/completions`,
    /// `/messages` or `/responses`) is appended.
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    /// Bounds connect + time to response headers, and the maximum idle gap
    /// between two chunks of the stream. The total stream duration is not bounded.
    pub request_timeout: Duration,
}

impl fmt::Debug for LlmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlmConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("model", &self.model)
            .field("request_timeout", &self.request_timeout)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    /// OpenAI `tool_calls` array of an assistant message (omitted when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Value>,
    /// Id of the call a `tool` message answers (omitted when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    pub model: String,
    /// OpenAI tool definitions; sent only when present and non-empty.
    pub tools: Option<Vec<Value>>,
    /// Reasoning effort asked by the session; see [`wire_effort`].
    pub reasoning_effort: Option<String>,
    /// The reasoning behind the tool calls of this turn, by id of the first call: given back to
    /// the providers that want it.
    pub reasoning: std::collections::BTreeMap<String, super::Reasoning>,
    /// Images that belong to the results of tool calls, as data URLs, by call id ([`crate::Tool::take_images`]).
    pub images: std::collections::BTreeMap<String, Vec<String>>,
    /// The model name asked by the caller, before the router put the provider's id in `model`.
    pub asked_model: Option<String>,
    /// The effort comes from the `auto` routing, not from a person: `low`, `medium` and `high` are
    /// then positions on the ladder of the model.
    pub effort_routed: bool,
    /// The levels the target model accepts on the wire (its `reasoning_levels`), set by the router:
    /// `None`: the levels its provider publishes, else the classic mapping (nothing above `high`).
    pub wire_levels: Option<Vec<String>>,
    /// The session asked for the fast mode; the router turns it into `service_tier` when the model
    /// declares a `fast_tier`.
    pub fast: bool,
    /// `service_tier` sent to the provider (the model's `fast_tier`), set by the router.
    pub service_tier: Option<String>,
    /// Text for THIS request only (plan mode, fan-out, recalled memory, round limit). It is written
    /// after everything else, past the cached prefix: the next request reads that prefix again
    /// whether the text is still there, has changed or is gone.
    pub notes: Option<String>,
    /// The longest answer declared for the model (`max_output_tokens`), set by the router and sent to every
    /// provider. A Messages request, which must carry a limit, asks for the one the provider publishes
    /// when none is declared.
    pub max_output_tokens: Option<u64>,
}

/// Age after which the published levels are read again, and wait after a failed read.
const LEVELS_TTL: Duration = Duration::from_secs(6 * 3600);
const LEVELS_RETRY: Duration = Duration::from_secs(300);
const LEVELS_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_LEVELS_BYTES: usize = 8 * 1024 * 1024;

/// What a provider publishes of its models.
#[derive(Default)]
struct Published {
    levels: std::collections::BTreeMap<String, Levels>,
    /// The longest answer of each model (Anthropic).
    max_output: std::collections::BTreeMap<String, u64>,
}

/// The catalog of the provider, and when it must be read again.
type LevelsCache = Option<(std::time::Instant, std::sync::Arc<Published>)>;

/// The names of the output limit in the request bodies.
const LIMIT_FIELDS: [&str; 3] = ["max_tokens", "max_completion_tokens", "max_output_tokens"];

/// The `reasoning_effort` a chosen level becomes on a model that declares the `levels` it accepts:
/// the nearest one, the lower of two at the same distance (`medium` on low/high is `low`). `None`
/// for an empty or unknown level. Without `levels`, [`wire_effort`].
pub fn wire_effort_with(effort: &str, levels: Option<&[String]>) -> Option<String> {
    match levels {
        Some(l) if !l.is_empty() => nearest(effort, l),
        _ => wire_effort(effort).map(str::to_owned),
    }
}

/// The `reasoning_effort` an OpenAI-compatible endpoint understands (`minimal|low|medium|high`).
/// The finer levels of the UI (`xhigh`, `max`, `ultra`) are the highest the wire knows: `high`.
/// `none`, empty or unknown: nothing is sent (the provider's default).
pub fn wire_effort(effort: &str) -> Option<&'static str> {
    match effort.trim().to_ascii_lowercase().as_str() {
        "minimal" => Some("minimal"),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" | "xhigh" | "max" | "ultra" => Some("high"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmChunk {
    ContentDelta(String),
    ReasoningDelta(String),
    /// One fragment of an OpenRouter `reasoning_details` block, as received.
    ReasoningDetail(Value),
    /// One fragment of a streamed tool call. `id` and `name` arrive in the
    /// first delta of an `index`; arguments are concatenated in order.
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        args_fragment: String,
        /// Set once, on the delta whose arguments crossed the per-call cap
        /// (256 KiB): the call is refused, its arguments are dropped.
        too_large: bool,
    },
    /// Why the reply ended, in the words of Chat Completions; see [`is_output_limit`].
    Finish(String),
    Usage {
        prompt: u32,
        completion: u32,
        /// Dollars billed for the call, as reported by the provider (OpenRouter's `usage.cost`),
        /// in nano-dollars; 0 when the provider reports none.
        cost_nusd: u64,
        /// Part of `prompt` the provider read from its prompt cache; 0 when it reports none.
        cached: u32,
    },
}

/// Whether a finish reason says the reply was cut at the output limit: `length`, or the provider's own
/// word when a gateway passes it on.
pub fn is_output_limit(reason: &str) -> bool {
    ["length", "max_tokens", "max_output_tokens", "model_length"]
        .iter()
        .any(|r| reason.eq_ignore_ascii_case(r))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    RateLimited,
    Server,
    ContextExceeded,
    Auth,
    Other,
}

/// What the provider said when it refused a request: its reason, as [`provider_detail`] cleaned it, and in how
/// many seconds to come back ([`LlmError::retry_after`]). Two errors that differ only by it are equal.
#[derive(Debug, Clone, Default)]
pub struct ProviderDetail(pub Option<String>, pub Option<u32>);

impl PartialEq for ProviderDetail {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for ProviderDetail {}

/// Who asks for the effort of `req`.
fn asked_of(req: &ChatRequest) -> Asked<'_> {
    match req.reasoning_effort.as_deref() {
        Some(e) if wire_effort(e).is_none() && e != "none" => Asked::Nobody,
        Some(e) if req.effort_routed => Asked::Router(e),
        Some(e) => Asked::Person(e),
        None => Asked::Nobody,
    }
}

/// Whether a refusal may be about the reasoning effort: it says so, or says nothing readable. A
/// refusal for another cause (context too long, unknown model…) is not sent again.
fn may_blame_effort(detail: Option<&str>) -> bool {
    detail.is_none_or(|d| {
        let d = d.to_ascii_lowercase();
        ["reasoning", "effort", "thinking"]
            .iter()
            .any(|w| d.contains(w))
    })
}

/// Whether a refusal is about the output limit: it names the field.
fn blames_limit(detail: Option<&str>) -> bool {
    detail.is_some_and(|d| {
        let d = d.to_ascii_lowercase();
        LIMIT_FIELDS.iter().any(|f| d.contains(f))
    })
}

/// The name of the output limit in a Chat Completions request: OpenAI refuses the older `max_tokens` on
/// its reasoning models, most other services only know that one.
fn limit_field(base_url: &str) -> &'static str {
    let host = reqwest::Url::parse(base_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_default();
    if host == "api.openai.com" || host.ends_with(".openai.azure.com") {
        "max_completion_tokens"
    } else {
        "max_tokens"
    }
}

/// Longest provider reason kept, in characters.
pub const PROVIDER_DETAIL_MAX: usize = 200;

/// The provider's reason from an error body: `error.message` (OpenAI, OpenRouter, Anthropic shapes), else
/// a top-level `message` or `detail`. One line, control characters dropped, anything that looks like a key
/// or a token (a run of 20+ letters, digits, `-` or `_`, or a word starting `sk-`) replaced by `…`, cut to
/// [`PROVIDER_DETAIL_MAX`] characters. `None` for a body that is not such JSON (never raw HTML or text).
pub fn provider_detail(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let msg = v
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(Value::as_str)
        .or_else(|| v.get("message").and_then(Value::as_str))
        .or_else(|| v.get("detail").and_then(Value::as_str))?;
    let words: Vec<String> = msg
        .split_whitespace()
        .map(|w| {
            let tokenish = w.starts_with("sk-")
                || w.len() >= 20
                    && w.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if tokenish {
                "…".to_owned()
            } else {
                w.chars().filter(|c| !c.is_control()).collect()
            }
        })
        .collect();
    let line = words.join(" ");
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut out: String = line.chars().take(PROVIDER_DETAIL_MAX).collect();
    if line.chars().count() > PROVIDER_DETAIL_MAX {
        out.push('…');
    }
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LlmError {
    #[error("network error: {0}")]
    Network(String),
    /// No answer from the provider within the request timeout (connection, or time to the response
    /// headers). A silence in the middle of a stream is a `Network` error: the stream had started.
    #[error("timeout: {0}")]
    Timeout(String),
    /// The model asked for is not in the list the session may use (`models.allowed` of its
    /// profile); nothing was sent.
    #[error("model {0:?} is not allowed for this profile")]
    NotAllowed(String),
    #[error("provider returned HTTP {code} ({class:?})")]
    Status {
        code: u16,
        class: ErrorClass,
        /// The provider's own reason (`error.message` of its JSON body), cleaned and bounded: shown to
        /// the person in the turn's error, never logged (see [`LlmError::log_cause`]). Ignored by `==`.
        detail: ProviderDetail,
    },
    /// HTTP 429 that carried a `Retry-After` (seconds): the provider says when to come back. Counts as
    /// a rate limit everywhere (fallback, key switch, retry); only the message and the wait use the delay.
    #[error("provider is rate limiting requests (retry after {retry_after_s} s)")]
    Throttled { retry_after_s: u32 },
    #[error("decode error: {0}")]
    Decode(String),
    #[error("stream ended without finish or [DONE]")]
    Truncated,
    /// The model stopped at its output limit, and again when asked to go on: the answer is incomplete.
    #[error("the model reached its output limit before it finished")]
    OutputLimit,
    /// Every model of a fallback chain failed with a fallback trigger (names, in the order tried;
    /// `last` is the reason of the last failure).
    #[error("every model in the fallback chain failed (last: {last}): {}", models.join(", "))]
    FallbackExhausted {
        models: Vec<String>,
        last: super::FallbackReason,
    },
    /// The provider takes each person's own key and this person has none: nothing was sent.
    #[error("the provider {0:?} needs your own API key: add it in your settings")]
    OwnKeyMissing(String),
}

tokio::task_local! {
    /// The key of one person, for the request being opened (see `RouteCtx::keys`).
    static OWN_KEY: String;
}

/// Opens a request with `key` in place of every credential the provider's client holds.
pub(super) async fn with_own_key<F: std::future::Future>(key: String, request: F) -> F::Output {
    OWN_KEY.scope(key, request).await
}

impl LlmError {
    /// In how many seconds the provider asked to come back, when it did.
    pub fn retry_after(&self) -> Option<u32> {
        match self {
            LlmError::Throttled { retry_after_s } => Some(*retry_after_s),
            LlmError::Status { detail, .. } => detail.1,
            _ => None,
        }
    }

    /// A failure that may well not happen again: a network cut, a timeout, a rate limit, a server
    /// error, a stream cut short. A rejected key, an oversized context or a refused model will fail
    /// the same way every time.
    pub fn is_retryable(&self) -> bool {
        match self {
            LlmError::Network(_) | LlmError::Timeout(_) | LlmError::Truncated => true,
            LlmError::Throttled { .. } => true,
            LlmError::Status { class, .. } => {
                matches!(class, ErrorClass::RateLimited | ErrorClass::Server)
            }
            LlmError::FallbackExhausted { last, .. } => matches!(
                last,
                super::FallbackReason::RateLimit
                    | super::FallbackReason::ServerError
                    | super::FallbackReason::Timeout
                    | super::FallbackReason::Network
            ),
            LlmError::NotAllowed(_)
            | LlmError::OwnKeyMissing(_)
            | LlmError::Decode(_)
            | LlmError::OutputLimit => false,
        }
    }
}

/// Cheap to clone: clones share the HTTP connection pool.
#[derive(Clone)]
pub struct LlmClient {
    /// See [`Self::published_levels`].
    levels: std::sync::Arc<tokio::sync::Mutex<LevelsCache>>,
    /// Models whose provider refused the output limit declared for them.
    refuses_limit: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    /// Models whose provider refused the default reasoning effort.
    refuses_effort: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    http: reqwest::Client,
    cfg: LlmConfig,
    /// Reads the API key at each request (a key saved in the vault applies without a restart);
    /// when it answers, it replaces `cfg.api_key`.
    key_source: Option<KeySource>,
    /// Several keys of the provider, with a switch when one is refused (replaces `key_source`).
    key_pool: Option<KeyPool>,
    /// A bearer token from an identity provider (OAuth client credentials): replaces the API key.
    token_source: Option<std::sync::Arc<dyn super::TokenSource>>,
    format: ApiFormat,
    /// Claude on Google Vertex AI: the Messages format with the model in the URL (`…/models/<model>:streamRawPredict`)
    /// and `anthropic_version` in the body instead of a header.
    vertex: bool,
    /// Headers every request carries (gateways: `cf-aig-authorization`, `x-portkey-api-key`…); a value may
    /// reference variables as `${NAME}`, resolved through `vars` at each request.
    extra_headers: Vec<(String, String)>,
    /// Query parameters every request carries (Azure: `api-version`).
    extra_query: Vec<(String, String)>,
    vars: Option<VarSource>,
}

/// Reads a variable (secret) by name.
pub type VarSource = std::sync::Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// `text` with every `${NAME}` replaced by `vars(NAME)`; `None` when a variable is missing or the text is unterminated.
pub fn expand_vars(text: &str, vars: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let end = rest[i..].find('}')? + i;
        out.push_str(&vars(&rest[i + 2..end])?);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Reads an API key now (see [`LlmClient::with_key_source`]).
pub type KeySource = std::sync::Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Reads every API key of a provider now, in order of preference (see [`KeyPool`]).
pub type KeyList = std::sync::Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Several API keys (accounts) of one provider: requests use the first that is not cooling down; a key the provider
/// refuses for usage (`429`, `402`) or credentials (`401`, `403`) cools down (15 min / 60 min) and the request is
/// sent again with the next one. When every key cools down, the one that recovers first is tried (never a dead end).
#[derive(Clone)]
pub struct KeyPool {
    keys: KeyList,
    cooling: std::sync::Arc<std::sync::Mutex<Vec<(String, std::time::Instant)>>>,
}

pub const KEY_COOLDOWN_USAGE: Duration = Duration::from_secs(15 * 60);
pub const KEY_COOLDOWN_AUTH: Duration = Duration::from_secs(60 * 60);

impl KeyPool {
    pub fn new(keys: KeyList) -> KeyPool {
        KeyPool {
            keys,
            cooling: Default::default(),
        }
    }

    /// The key to use now.
    pub fn pick(&self) -> Option<String> {
        let keys = (self.keys)();
        let now = std::time::Instant::now();
        let mut cooling = self.cooling.lock().unwrap();
        cooling.retain(|(_, until)| *until > now);
        keys.iter()
            .find(|k| !cooling.iter().any(|(c, _)| c == *k))
            .cloned()
            .or_else(|| {
                keys.iter()
                    .min_by_key(|k| cooling.iter().find(|(c, _)| c == *k).map(|(_, u)| *u))
                    .cloned()
            })
    }

    /// `key` was refused with `code`; true when a different key is available now.
    pub fn failed(&self, key: &str, code: u16) -> bool {
        let wait = match code {
            429 | 402 => KEY_COOLDOWN_USAGE,
            401 | 403 => KEY_COOLDOWN_AUTH,
            _ => return false,
        };
        {
            let mut cooling = self.cooling.lock().unwrap();
            cooling.retain(|(k, _)| k != key);
            cooling.push((key.to_owned(), std::time::Instant::now() + wait));
        }
        self.pick().is_some_and(|k| k != key)
    }
}

/// The public catalog at `url` (no key is sent); `None` when it cannot be read.
async fn read_levels(
    rb: reqwest::RequestBuilder,
    parse: fn(&Value) -> Published,
) -> Option<Published> {
    let mut r = rb.send().await.ok()?.error_for_status().ok()?;
    let mut raw = Vec::new();
    while let Some(chunk) = r.chunk().await.ok()? {
        if raw.len() + chunk.len() > MAX_LEVELS_BYTES {
            return None;
        }
        raw.extend_from_slice(&chunk);
    }
    let read = parse(&serde_json::from_slice(&raw).ok()?);
    (!read.levels.is_empty() || !read.max_output.is_empty()).then_some(read)
}

impl LlmClient {
    pub fn new(cfg: LlmConfig) -> LlmClient {
        // No total `timeout`: a stream may legitimately last long. Idle gaps and
        // time-to-headers are bounded in `stream`.
        let http = crate::outbound::client_builder()
            .connect_timeout(cfg.request_timeout)
            .build()
            .expect("reqwest client (rustls) must build");
        LlmClient {
            levels: Default::default(),
            refuses_limit: Default::default(),
            refuses_effort: Default::default(),
            http,
            cfg,
            key_source: None,
            key_pool: None,
            token_source: None,
            format: ApiFormat::default(),
            vertex: false,
            extra_headers: Vec::new(),
            extra_query: Vec::new(),
            vars: None,
        }
    }

    /// The wire format of the provider (default: OpenAI Chat Completions). The messages and tools
    /// given to the client stay in the Chat Completions shape; they are translated on the way out,
    /// and the stream is translated back into [`LlmChunk`]s.
    pub fn with_format(mut self, format: ApiFormat) -> LlmClient {
        self.format = format;
        self
    }

    /// The API key is read through `source` at each request instead of once: what it answers
    /// wins over `LlmConfig::api_key`; `None` falls back to it.
    pub fn with_key_source(mut self, source: KeySource) -> LlmClient {
        self.key_source = Some(source);
        self
    }

    /// Several API keys with an automatic switch when one hits its limit or is refused.
    pub fn with_key_pool(mut self, pool: KeyPool) -> LlmClient {
        self.key_pool = Some(pool);
        self
    }

    /// The bearer token comes from `source` (OAuth client credentials) instead of an API key. A 401 from
    /// the provider drops the cached token and the request is sent once more with a fresh one.
    pub fn with_token_source(
        mut self,
        source: std::sync::Arc<dyn super::TokenSource>,
    ) -> LlmClient {
        self.token_source = Some(source);
        self
    }

    /// Claude on Vertex AI (see the `vertex` field); implies the Anthropic Messages format.
    pub fn with_anthropic_vertex(mut self) -> LlmClient {
        self.format = ApiFormat::AnthropicMessages;
        self.vertex = true;
        self
    }

    /// Headers and query parameters sent with every request; `${NAME}` in a value is read through `vars`.
    pub fn with_extras(
        mut self,
        headers: Vec<(String, String)>,
        query: Vec<(String, String)>,
        vars: VarSource,
    ) -> LlmClient {
        self.extra_headers = headers;
        self.extra_query = query;
        self.vars = Some(vars);
        self
    }

    /// Opens a streaming chat completion.
    ///
    /// The returned stream ends after `[DONE]` (or EOF following a
    /// `finish_reason`). A reply consisting only of `[DONE]` yields no chunk at
    /// all and no error: the agent layer must treat an empty reply as an error.
    /// A stream that ends with neither `[DONE]` nor a finish reason yields
    /// `LlmError::Truncated`. Dropping the stream closes the connection; no task
    /// is spawned.
    pub async fn stream(
        &self,
        mut req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        req.messages = neutralized_messages(&req.messages);
        let notes = req
            .notes
            .take()
            .map(|n| neutralize_role_tags(&n).into_owned());
        match self.format {
            ApiFormat::AnthropicMessages => {
                let mut body = wire::anthropic_body(&req);
                // The limit declared for the model wins; else what the provider says it can write.
                let room = match req.max_output_tokens {
                    Some(n) => Some(n),
                    None => self.published_room(&req.model).await,
                };
                if let Some(n) = room {
                    body["max_tokens"] = n.into();
                }
                wire::with_cache_markers(&mut body, self.format);
                wire::add_notes(&mut body, self.format, notes.as_deref());
                // Without published or declared levels nothing is sent: several models refuse the field.
                let levels = self.levels_of(&req).await;
                if !matches!(levels, Levels::Known(_)) {
                    return self.open(body).await;
                }
                let asked = asked_of(&req);
                if let Some(e) = pick(asked, &levels) {
                    wire::set_anthropic_effort(&mut body, &e);
                    // Both win over the room a deep effort takes.
                    if let Some(n) = room {
                        body["max_tokens"] = n.into();
                    }
                }
                if matches!(asked, Asked::Person(_)) {
                    return self.open(body).await;
                }
                return self.open_defaulted(&req.model, body).await;
            }
            ApiFormat::OpenAiResponses => {
                let mut body = wire::responses_body(&req);
                wire::add_notes(&mut body, self.format, notes.as_deref());
                let (effort, chosen) = self.effort_of(&req).await;
                match effort {
                    Some(e) => body["reasoning"] = serde_json::json!({"effort": e}),
                    None => {
                        body.as_object_mut().map(|o| o.remove("reasoning"));
                    }
                }
                if chosen {
                    return self.open(body).await;
                }
                return self.open_defaulted(&req.model, body).await;
            }
            ApiFormat::ChatCompletions => {}
        }
        let (effort, chosen) = self.effort_of(&req).await;
        let mut body = serde_json::json!({
            "model": req.model,
            "messages": req.messages,
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        if let Some(tools) = req.tools.filter(|t| !t.is_empty()) {
            body["tools"] = Value::Array(tools);
        }
        if let Some(n) = req.max_output_tokens {
            body[limit_field(&self.cfg.base_url)] = n.into();
        }
        let dialect = Dialect::of(&self.cfg.base_url);
        if let Some(e) = &effort {
            set_effort(&mut body, dialect, e);
        }
        let model = req.asked_model.as_deref().unwrap_or(&req.model);
        replay(&mut body, dialect, model, &req.reasoning);
        wire::show_images(&mut body, &req.images);
        if let Some(t) = req.service_tier.as_deref().filter(|t| !t.is_empty()) {
            body["service_tier"] = Value::from(t);
        }
        wire::with_cache_markers(&mut body, self.format);
        keep_sent_notes(&mut body, &req.reasoning);
        wire::add_notes(&mut body, self.format, notes.as_deref());
        if chosen || effort.is_none() {
            return self.open(body).await;
        }
        self.open_defaulted(&req.model, body).await
    }

    /// `rb` with the query, headers and credentials of the provider (`key`: the one picked in the pool).
    async fn authorized(
        &self,
        mut rb: reqwest::RequestBuilder,
        key: Option<String>,
    ) -> Result<reqwest::RequestBuilder, LlmError> {
        if !self.extra_query.is_empty() {
            rb = rb.query(&self.extra_query);
        }
        for (name, value) in &self.extra_headers {
            let vars = self
                .vars
                .clone()
                .unwrap_or_else(|| std::sync::Arc::new(|_| None));
            // A variable that is not set is an authentication failure: nothing is sent.
            let Some(v) = expand_vars(value, &*vars) else {
                return Err(LlmError::Status {
                    code: 401,
                    class: ErrorClass::Auth,
                    detail: Default::default(),
                });
            };
            rb = rb.header(name.as_str(), v);
        }
        let own = OWN_KEY.try_with(Clone::clone).ok();
        let token = match &self.token_source {
            Some(ts) if own.is_none() => Some(ts.token().await.map_err(token_error)?),
            _ => None,
        };
        let live_key = own
            .or(key)
            .or_else(|| self.key_source.as_ref().and_then(|f| f()));
        if self.format == ApiFormat::AnthropicMessages && !self.vertex {
            rb = rb.header("anthropic-version", wire::ANTHROPIC_VERSION);
        }
        // An access token is always a bearer (Anthropic's own API wants `x-api-key` only for its API keys).
        if let Some(t) = token.as_ref() {
            rb = rb.bearer_auth(t);
        } else if let Some(key) = live_key.as_ref().or(self.cfg.api_key.as_ref()) {
            rb = match self.format {
                ApiFormat::AnthropicMessages if !self.vertex => rb.header("x-api-key", key),
                _ => rb.bearer_auth(key),
            };
        }
        Ok(rb)
    }

    /// The effort to send for `req`, and whether a person chose it.
    async fn effort_of(&self, req: &ChatRequest) -> (Option<String>, bool) {
        let asked = asked_of(req);
        let levels = self.levels_of(req).await;
        (pick(asked, &levels), matches!(asked, Asked::Person(_)))
    }

    /// What to offer for `model`. The Messages format receives no effort without known levels: the model then
    /// keeps its own, and no automatic level is announced.
    pub(crate) async fn scale_of(&self, model: &str) -> EffortScale {
        let mut scale = EffortScale::of(&self.published_levels(model).await);
        if scale.levels.is_none() && self.format == ApiFormat::AnthropicMessages {
            scale.auto = None;
        }
        scale
    }

    /// The levels declared for the model of `req`, else those its provider publishes.
    async fn levels_of(&self, req: &ChatRequest) -> Levels {
        match &req.wire_levels {
            Some(l) => Levels::Known(l.clone()),
            None => self.published_levels(&req.model).await,
        }
    }

    /// The levels `model` accepts: those its provider publishes, else those of the built-in table.
    pub(crate) async fn published_levels(&self, model: &str) -> Levels {
        let messages = self.format == ApiFormat::AnthropicMessages;
        let openrouter = Dialect::of(&self.cfg.base_url) == Dialect::OpenRouter;
        if openrouter || (messages && !self.vertex) {
            let published = self
                .catalog_of_provider(!openrouter)
                .await
                .map_or(Levels::Unknown, |c| levels_in(&c.levels, model));
            if openrouter || published != Levels::Unknown {
                return published;
            }
        }
        let url = reqwest::Url::parse(&self.cfg.base_url).ok();
        let host = url.as_ref().and_then(|u| u.host_str()).unwrap_or_default();
        // The OpenAI-compatible endpoint of Anthropic ignores the effort, and other services that speak the
        // Messages format may refuse it.
        if !self.vertex && messages != (host == "api.anthropic.com") {
            return Levels::Unknown;
        }
        // Vertex names a version after `@`.
        table_levels(host, model.split('@').next().unwrap_or(model))
    }

    /// The room a Messages request asks for when no limit is declared: what the provider publishes for
    /// `model`, up to the room of a deep effort. `None`: it publishes nothing.
    async fn published_room(&self, model: &str) -> Option<u64> {
        if self.format != ApiFormat::AnthropicMessages || self.vertex {
            return None;
        }
        let read = self.catalog_of_provider(true).await?;
        let n = read.max_output.get(model).copied()?;
        Some(n.min(wire::ANTHROPIC_DEEP_MAX_TOKENS))
    }

    /// The catalog of the provider: OpenRouter's, or the one of the Anthropic API (`anthropic`). It is
    /// read once, then every [`LEVELS_TTL`]. A failed read keeps the last one.
    async fn catalog_of_provider(&self, anthropic: bool) -> Option<std::sync::Arc<Published>> {
        let mut cache = self.levels.lock().await;
        let now = std::time::Instant::now();
        if cache.as_ref().is_none_or(|(until, _)| *until <= now) {
            let url = format!("{}/models", self.cfg.base_url.trim_end_matches('/'));
            let read = async {
                if !anthropic {
                    let parse = |v: &Value| Published {
                        levels: catalog_levels(v),
                        ..Published::default()
                    };
                    return read_levels(self.http.get(&url), parse).await;
                }
                let key = self.key_pool.as_ref().and_then(|p| p.pick());
                let rb = self.http.get(&url).query(&[("limit", "1000")]);
                let parse = |v: &Value| Published {
                    levels: anthropic_levels(v),
                    max_output: anthropic_limits(v),
                };
                read_levels(self.authorized(rb, key).await.ok()?, parse).await
            };
            let read = tokio::time::timeout(LEVELS_TIMEOUT, read).await;
            *cache = Some(match read {
                Ok(Some(c)) => (now + LEVELS_TTL, std::sync::Arc::new(c)),
                _ => (
                    now + LEVELS_RETRY,
                    cache.take().map(|(_, c)| c).unwrap_or_default(),
                ),
            });
        }
        cache.as_ref().map(|(_, c)| c.clone())
    }

    /// [`Self::open`] for a body whose reasoning effort nobody chose: a provider that refuses the
    /// request with it gets it again without, and that model is not sent the default again.
    async fn open_defaulted(
        &self,
        model: &str,
        mut body: Value,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        let refused = self.refuses_effort.lock().is_ok_and(|s| s.contains(model));
        if !refused {
            match self.open(body.clone()).await {
                Err(LlmError::Status {
                    code: 400 | 422,
                    ref detail,
                    ..
                }) if may_blame_effort(detail.0.as_deref()) => {}
                other => return other,
            }
        }
        if let Some(o) = body.as_object_mut() {
            o.remove("reasoning");
            o.remove("reasoning_effort");
            o.remove("output_config");
        }
        let r = self.open(body).await;
        if let (Ok(_), Ok(mut s)) = (&r, self.refuses_effort.lock()) {
            s.insert(model.to_owned());
        }
        r
    }

    /// Like [`LlmClient::stream`] for messages already in the OpenAI JSON shape, which may carry
    /// multi-part `content` (`[{"type":"text",...},{"type":"image_url",...}]`). No
    /// tools. The other wire formats get the same parts translated (text and images).
    pub async fn stream_values(
        &self,
        model: &str,
        mut messages: Vec<Value>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        messages.iter_mut().for_each(neutralize_value);
        match self.format {
            ApiFormat::AnthropicMessages => {
                let mut body = wire::anthropic_body_values(model, &messages);
                if let Some(n) = self.published_room(model).await {
                    body["max_tokens"] = n.into();
                }
                return self.open(body).await;
            }
            ApiFormat::OpenAiResponses => {
                return self
                    .open(wire::responses_body_values(model, &messages))
                    .await
            }
            ApiFormat::ChatCompletions => {}
        }
        let mut body = serde_json::json!({
            "model": model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        let dialect = Dialect::of(&self.cfg.base_url);
        if let Some(e) = pick(Asked::Nobody, &self.published_levels(model).await) {
            set_effort(&mut body, dialect, &e);
            return self.open_defaulted(model, body).await;
        }
        self.open(body).await
    }

    /// [`Self::open_keyed`]; a provider that refuses the output limit declared for a model (the field, or a
    /// value above its own) gets the request again without, and that model is not sent it any more. A
    /// Messages request keeps its limit: the format requires one.
    async fn open(
        &self,
        mut body: Value,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        let limited = LIMIT_FIELDS.iter().any(|f| body.get(f).is_some());
        if self.format == ApiFormat::AnthropicMessages || !limited {
            return self.open_keyed(&body).await;
        }
        let model = body["model"].as_str().unwrap_or_default().to_owned();
        let refused = self.refuses_limit.lock().is_ok_and(|s| s.contains(&model));
        if !refused {
            match self.open_keyed(&body).await {
                Err(LlmError::Status {
                    code: 400 | 422,
                    ref detail,
                    ..
                }) if blames_limit(detail.0.as_deref()) => {}
                other => return other,
            }
        }
        if let Some(o) = body.as_object_mut() {
            for f in LIMIT_FIELDS {
                o.remove(f);
            }
        }
        let r = self.open_keyed(&body).await;
        if let (Ok(_), Ok(mut s)) = (&r, self.refuses_limit.lock()) {
            s.insert(model);
        }
        r
    }

    async fn open_keyed(
        &self,
        body: &Value,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        // The shared keys take no turn in a request paid with a person's own.
        if OWN_KEY.try_with(|_| ()).is_ok() {
            return self.open_once(body, None).await;
        }
        if let Some(pool) = &self.key_pool {
            // One try per key at most: a refused key cools down and the next one is used.
            let mut tried = 0;
            loop {
                let key = pool.pick();
                let r = self.open_once(body, key.clone()).await;
                tried += 1;
                let code = match &r {
                    Err(LlmError::Status { code, .. }) => Some(*code),
                    Err(LlmError::Throttled { .. }) => Some(429),
                    _ => None,
                };
                match (code, &key) {
                    (Some(code), Some(k)) if tried < 8 && pool.failed(k, code) => continue,
                    _ => return r,
                }
            }
        }
        let first = self.open_once(body, None).await;
        if let (Some(ts), Err(LlmError::Status { code: 401, .. })) = (&self.token_source, &first) {
            // The token may have been revoked before its expiry: one more try with a fresh one.
            ts.invalidate().await;
            return self.open_once(body, None).await;
        }
        first
    }

    async fn open_once(
        &self,
        body: &Value,
        key: Option<String>,
    ) -> Result<BoxStream<'static, Result<LlmChunk, LlmError>>, LlmError> {
        let mut body = body.clone();
        let path = if self.vertex {
            // The model is part of the URL, and the body carries the API version instead.
            let model = body
                .as_object_mut()
                .and_then(|o| o.remove("model"))
                .and_then(|m| m.as_str().map(str::to_owned))
                .unwrap_or_default();
            body["anthropic_version"] = Value::String("vertex-2023-10-16".into());
            format!("{model}:streamRawPredict")
        } else {
            self.format.path().to_owned()
        };
        let url = format!("{}/{}", self.cfg.base_url.trim_end_matches('/'), path);
        let mut rb = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .body(body.to_string());
        rb = self.authorized(rb, key).await?;
        let idle = self.cfg.request_timeout;
        let resp = match tokio::time::timeout(idle, rb.send()).await {
            Err(_) => return Err(LlmError::Timeout("timeout waiting for response".into())),
            Ok(Err(e)) if e.is_timeout() => {
                return Err(LlmError::Timeout(e.without_url().to_string()))
            }
            Ok(Err(e)) => return Err(LlmError::Network(e.without_url().to_string())),
            Ok(Ok(r)) => r,
        };
        let status = resp.status();
        if !status.is_success() {
            let retry_after = retry_after_s(resp.headers(), std::time::SystemTime::now());
            let body = read_capped(resp.bytes_stream(), idle).await;
            if let (429, Some(retry_after_s)) = (status.as_u16(), retry_after) {
                return Err(LlmError::Throttled { retry_after_s });
            }
            return Err(LlmError::Status {
                code: status.as_u16(),
                class: classify(status.as_u16(), &body),
                detail: ProviderDetail(provider_detail(&body), retry_after),
            });
        }
        let state = State {
            body: resp.bytes_stream().boxed(),
            parser: SseParser::new(),
            pending: VecDeque::new(),
            idle,
            done: false,
            saw_finish: false,
            pending_err: None,
            tool_state: ToolState::default(),
            format: self.format,
            wire: WireState::default(),
        };
        Ok(futures::stream::unfold(state, next_chunk).boxed())
    }
}

/// What a failed token fetch looks like to the agent: a refused client is an auth failure (HTTP 401),
/// the rest are network failures, so the fallback rules treat them like the provider's own.
fn token_error(e: super::TokenError) -> LlmError {
    use super::TokenError::*;
    match e {
        Refused(_) => LlmError::Status {
            code: 401,
            class: ErrorClass::Auth,
            detail: Default::default(),
        },
        Timeout => LlmError::Timeout("token endpoint".into()),
        Network(m) | Unusable(m) => LlmError::Network(format!("token endpoint: {m}")),
    }
}

struct State {
    body: BoxStream<'static, reqwest::Result<Bytes>>,
    parser: SseParser,
    pending: VecDeque<LlmChunk>,
    idle: Duration,
    done: bool,
    saw_finish: bool,
    /// Error to deliver once the valid chunks parsed before it are drained.
    pending_err: Option<LlmError>,
    tool_state: ToolState,
    format: ApiFormat,
    wire: WireState,
}

type Item = Result<LlmChunk, LlmError>;

async fn next_chunk(mut st: State) -> Option<(Item, State)> {
    loop {
        if let Some(c) = st.pending.pop_front() {
            return Some((Ok(c), st));
        }
        if let Some(e) = st.pending_err.take() {
            st.done = true;
            return Some((Err(e), st));
        }
        if st.done {
            return None;
        }
        match tokio::time::timeout(st.idle, st.body.next()).await {
            Err(_) => {
                st.done = true;
                let e = LlmError::Network("idle timeout between chunks".into());
                return Some((Err(e), st));
            }
            Ok(None) => {
                st.done = true;
                if st.saw_finish {
                    return None;
                }
                return Some((Err(LlmError::Truncated), st));
            }
            Ok(Some(Err(e))) => {
                st.done = true;
                let err = if st.saw_finish {
                    LlmError::Network(e.without_url().to_string())
                } else {
                    LlmError::Truncated
                };
                return Some((Err(err), st));
            }
            Ok(Some(Ok(bytes))) => {
                let events = st.parser.push(&bytes);
                for ev in events {
                    let data = ev.data.trim();
                    if data == "[DONE]" {
                        st.done = true;
                        break;
                    }
                    if data.is_empty() {
                        // Provider keep-alive (`data:` with nothing): ignore.
                        continue;
                    }
                    let parsed = match st.format {
                        ApiFormat::ChatCompletions => {
                            parse_event(&ev.data, &mut st.pending, &mut st.tool_state).map(
                                |finished| wire::Parsed {
                                    finished,
                                    done: false,
                                },
                            )
                        }
                        ApiFormat::AnthropicMessages => wire::parse_anthropic_event(
                            &ev.data,
                            &mut st.wire,
                            &mut st.tool_state,
                            &mut st.pending,
                        ),
                        ApiFormat::OpenAiResponses => wire::parse_responses_event(
                            &ev.data,
                            &mut st.wire,
                            &mut st.tool_state,
                            &mut st.pending,
                        ),
                    };
                    match parsed {
                        Ok(p) => {
                            st.saw_finish |= p.finished;
                            if p.done {
                                st.done = true;
                                break;
                            }
                        }
                        Err(e) => {
                            // Chunks parsed before the bad event are still
                            // delivered; the error follows them.
                            st.pending_err = Some(e);
                            break;
                        }
                    }
                }
                if st.parser.is_overflowed() && !st.done && st.pending_err.is_none() {
                    let e = LlmError::Decode("SSE event exceeds 1 MiB".into());
                    st.pending_err = Some(e);
                }
            }
        }
    }
}

/// Parses one JSON event into chunks; returns whether it carried a finish reason.
fn parse_event(
    data: &str,
    out: &mut VecDeque<LlmChunk>,
    tools: &mut ToolState,
) -> Result<bool, LlmError> {
    let v: Value = serde_json::from_str(data).map_err(|e| LlmError::Decode(e.to_string()))?;
    if let Some(err) = v.get("error") {
        return Err(wire::provider_error(err));
    }
    let mut finished = false;
    if let Some(choice) = v.get("choices").and_then(|c| c.get(0)) {
        let delta = choice.get("delta");
        let text = |key: &str| {
            delta
                .and_then(|d| d.get(key))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        };
        let (rc, r) = (text("reasoning_content"), text("reasoning"));
        if let Some(s) = rc {
            out.push_back(LlmChunk::ReasoningDelta(s.to_string()));
        }
        if let Some(s) = r.filter(|s| Some(*s) != rc) {
            out.push_back(LlmChunk::ReasoningDelta(s.to_string()));
        }
        if let Some(details) = delta
            .and_then(|d| d.get("reasoning_details"))
            .and_then(Value::as_array)
        {
            out.extend(details.iter().cloned().map(LlmChunk::ReasoningDetail));
        }
        if let Some(s) = text("content") {
            out.push_back(LlmChunk::ContentDelta(s.to_string()));
        }
        if let Some(calls) = delta
            .and_then(|d| d.get("tool_calls"))
            .and_then(Value::as_array)
        {
            for call in calls {
                let index = match call.get("index") {
                    Some(v) => {
                        let i = v
                            .as_u64()
                            .ok_or_else(|| LlmError::Decode("invalid tool call index".into()))?;
                        tools.explicit_index = true;
                        i
                    }
                    // Some providers omit `index` on a lone call: tolerated
                    // only while the stream never used an explicit one.
                    None if calls.len() == 1 && !tools.explicit_index => 0,
                    None => return Err(LlmError::Decode("tool call without index".into())),
                };
                if index >= MAX_TOOL_CALLS as u64 {
                    return Err(LlmError::Decode("too many tool calls".into()));
                }
                let index = index as usize;
                let func = call.get("function");
                let str_of = |v: Option<&Value>| {
                    v.and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                };
                let fragment = func
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                out.push_back(tool_delta(
                    tools,
                    index,
                    str_of(call.get("id")),
                    str_of(func.and_then(|f| f.get("name"))),
                    fragment,
                ));
            }
        }
        if let Some(r) = choice.get("finish_reason").and_then(Value::as_str) {
            out.push_back(LlmChunk::Finish(r.to_string()));
            finished = true;
        }
    }
    if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
        let n = |k: &str| {
            u.get(k)
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(u32::MAX as u64) as u32
        };
        out.push_back(LlmChunk::Usage {
            prompt: n("prompt_tokens"),
            completion: n("completion_tokens"),
            cost_nusd: nusd_of(u.get("cost")),
            // OpenAI and OpenRouter; DeepSeek has its own field.
            cached: wire::cached_of(u.get("prompt_tokens_details"))
                .max(n("prompt_cache_hit_tokens")),
        });
    }
    Ok(finished)
}

/// A provider-reported dollar amount (`usage.cost`) in nano-dollars; 0 when absent or invalid.
fn nusd_of(v: Option<&Value>) -> u64 {
    v.and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c > 0.0)
        .map_or(0, |c| (c * 1e9).round() as u64)
}

/// Reads at most `MAX_ERROR_BODY` bytes (waiting at most `idle` per chunk).
async fn read_capped(
    mut body: impl Stream<Item = reqwest::Result<Bytes>> + Unpin,
    idle: Duration,
) -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < MAX_ERROR_BODY {
        match tokio::time::timeout(idle, body.next()).await {
            Ok(Some(Ok(b))) => {
                let take = b.len().min(MAX_ERROR_BODY - out.len());
                out.extend_from_slice(&b[..take]);
            }
            _ => break,
        }
    }
    out
}

/// When the provider says to come back, in whole seconds (rounded up, at most a day): `Retry-After` (seconds
/// or an HTTP date), `retry-after-ms`, else the reset of the limit that ran out: `x-ratelimit-reset-requests`
/// and `-tokens` (OpenAI: `6m0s`), `x-ratelimit-reset` (OpenRouter: a Unix time). What cannot be read is
/// ignored.
fn retry_after_s(h: &reqwest::header::HeaderMap, now: std::time::SystemTime) -> Option<u32> {
    let get = |name: &str| h.get(name).and_then(|v| v.to_str().ok()).map(str::trim);
    let number = |v: &str| v.parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0);
    let whole = |secs: f64| secs.ceil().min(86_400.0) as u32;
    let until = |t: std::time::SystemTime| {
        t.duration_since(now)
            .map_or(0.0, |d: Duration| d.as_secs_f64())
    };
    if let Some(ms) = get("retry-after-ms").and_then(number) {
        return Some(whole(ms / 1000.0));
    }
    if let Some(v) = get("retry-after") {
        let secs = number(v).or_else(|| httpdate::parse_http_date(v).ok().map(until));
        if let Some(s) = secs {
            return Some(whole(s));
        }
    }
    let spent = ["requests", "tokens"]
        .into_iter()
        .filter(|k| get(&format!("x-ratelimit-remaining-{k}")).and_then(number) == Some(0.0))
        .filter_map(|k| get(&format!("x-ratelimit-reset-{k}")).and_then(go_duration))
        .reduce(f64::max);
    if let Some(s) = spent {
        return Some(whole(s));
    }
    if get("x-ratelimit-remaining").and_then(number) == Some(0.0) {
        // A Unix time, in seconds or in milliseconds.
        let at = get("x-ratelimit-reset")
            .and_then(number)
            .filter(|t| *t > 1e9)?;
        let at = if at > 1e11 { at / 1000.0 } else { at };
        let at = std::time::UNIX_EPOCH.checked_add(Duration::try_from_secs_f64(at).ok()?)?;
        return Some(whole(until(at)));
    }
    None
}

/// `1s`, `6m0s`, `20ms`, `1h2m3.5s`, in seconds.
fn go_duration(v: &str) -> Option<f64> {
    let (mut total, mut rest) = (0.0, v);
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let n: f64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let end = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        total += n * match &rest[..end] {
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 0.001,
            _ => return None,
        };
        rest = &rest[end..];
    }
    (!v.is_empty()).then_some(total)
}

pub(crate) fn classify(code: u16, body: &[u8]) -> ErrorClass {
    match code {
        429 => ErrorClass::RateLimited,
        500..=599 => ErrorClass::Server,
        401 | 403 => ErrorClass::Auth,
        400 | 413 | 422 if is_context_exceeded(body) => ErrorClass::ContextExceeded,
        _ => ErrorClass::Other,
    }
}

fn is_context_exceeded(body: &[u8]) -> bool {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        let err = v.get("error").unwrap_or(&v);
        if err.get("code").and_then(Value::as_str) == Some("context_length_exceeded") {
            return true;
        }
    }
    let text = String::from_utf8_lossy(body).to_lowercase();
    // Anthropic: `prompt is too long: N tokens > M maximum`.
    text.contains("context length")
        || text.contains("maximum context")
        || text.contains("prompt is too long")
}

#[cfg(test)]
mod detail_tests {
    use super::provider_detail;

    #[test]
    fn the_reason_comes_from_the_json_message_only() {
        let or = br#"{"error":{"code":403,"message":"Your chosen model requires moderation and your input was flagged"}}"#;
        assert_eq!(
            provider_detail(or).as_deref(),
            Some("Your chosen model requires moderation and your input was flagged")
        );
        assert_eq!(
            provider_detail(br#"{"error":"Key limit exceeded"}"#).as_deref(),
            Some("Key limit exceeded")
        );
        assert_eq!(
            provider_detail(br#"{"detail":"forbidden"}"#).as_deref(),
            Some("forbidden")
        );
        assert_eq!(provider_detail(b"<html>403 Forbidden</html>"), None);
        assert_eq!(provider_detail(br#"{"error":{"code":403}}"#), None);
    }

    #[test]
    fn keys_and_tokens_are_masked_and_the_text_is_bounded() {
        let body = br#"{"error":{"message":"bad key sk-or-v1-abc and token ABCDEFGHIJKLMNOPQRSTUVWXYZ012345 here\nnext"}}"#;
        let d = provider_detail(body).unwrap();
        assert_eq!(d, "bad key … and token … here next");
        let long = format!(r#"{{"error":{{"message":"{}"}}}}"#, "word ".repeat(100));
        let d = provider_detail(long.as_bytes()).unwrap();
        assert!(d.chars().count() <= super::PROVIDER_DETAIL_MAX + 1 && d.ends_with('…'));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(tool_calls: Value) -> String {
        serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":tool_calls},"finish_reason":null}]})
            .to_string()
    }

    fn feed(events: &[String]) -> Result<Vec<LlmChunk>, LlmError> {
        let mut out = VecDeque::new();
        let mut budget = ToolState::default();
        for e in events {
            parse_event(e, &mut out, &mut budget)?;
        }
        Ok(out.into())
    }

    #[test]
    fn one_call_over_three_deltas() {
        let got = feed(&[
            ev(serde_json::json!([{"index":0,"id":"c1","type":"function","function":{"name":"read_file","arguments":""}}])),
            ev(serde_json::json!([{"index":0,"function":{"arguments":"{\"pa"}}])),
            ev(serde_json::json!([{"index":0,"function":{"arguments":"th\":1}"}}])),
        ])
        .unwrap();
        assert_eq!(
            got,
            vec![
                LlmChunk::ToolCallDelta {
                    index: 0,
                    id: Some("c1".into()),
                    name: Some("read_file".into()),
                    args_fragment: String::new(),
                    too_large: false
                },
                LlmChunk::ToolCallDelta {
                    index: 0,
                    id: None,
                    name: None,
                    args_fragment: "{\"pa".into(),
                    too_large: false
                },
                LlmChunk::ToolCallDelta {
                    index: 0,
                    id: None,
                    name: None,
                    args_fragment: "th\":1}".into(),
                    too_large: false
                },
            ]
        );
    }

    #[test]
    fn two_interleaved_calls_keep_their_index() {
        let got = feed(&[
            ev(serde_json::json!([
                {"index":0,"id":"a","function":{"name":"f","arguments":"1"}},
                {"index":1,"id":"b","function":{"name":"g","arguments":"x"}}
            ])),
            ev(serde_json::json!([{"index":1,"function":{"arguments":"y"}}])),
            ev(serde_json::json!([{"index":0,"function":{"arguments":"2"}}])),
        ])
        .unwrap();
        let seq: Vec<(usize, &str)> = got
            .iter()
            .map(|c| match c {
                LlmChunk::ToolCallDelta {
                    index,
                    args_fragment,
                    ..
                } => (*index, args_fragment.as_str()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(seq, vec![(0, "1"), (1, "x"), (1, "y"), (0, "2")]);
    }

    #[test]
    fn arguments_of_one_call_are_capped_at_256_kib() {
        let big = "a".repeat(MAX_TOOL_ARGS_BYTES);
        let first =
            ev(serde_json::json!([{"index":0,"id":"a","function":{"name":"f","arguments":big}}]));
        let more = ev(serde_json::json!([{"index":0,"function":{"arguments":"b"}}]));
        assert!(feed(std::slice::from_ref(&first)).is_ok());
        // Over the cap: not a stream error, the call is flagged too large
        // and its further fragments are dropped (nothing buffered).
        let got = feed(&[first, more.clone(), more]).unwrap();
        let flags: Vec<(bool, usize)> = got
            .iter()
            .filter_map(|c| match c {
                LlmChunk::ToolCallDelta {
                    too_large,
                    args_fragment,
                    ..
                } => Some((*too_large, args_fragment.len())),
                _ => None,
            })
            .collect();
        assert_eq!(flags, [(false, MAX_TOOL_ARGS_BYTES), (true, 0), (false, 0)]);
        // The cap is per call: a second index starts from zero.
        let big = "a".repeat(MAX_TOOL_ARGS_BYTES);
        let two = ev(serde_json::json!([
            {"index":0,"function":{"arguments":big.clone()}},
            {"index":1,"function":{"arguments":big}}
        ]));
        assert!(feed(&[two]).is_ok());
    }

    #[test]
    fn tool_call_indices_are_capped_without_allocating_per_index() {
        for idx in [16u64, 4_294_967_295] {
            let e = ev(
                serde_json::json!([{"index":idx,"id":"a","function":{"name":"f","arguments":""}}]),
            );
            assert!(matches!(feed(&[e]), Err(LlmError::Decode(_))), "{idx}");
        }
        let ok = ev(serde_json::json!([{"index":15,"function":{"arguments":""}}]));
        assert!(feed(&[ok]).is_ok());
    }

    #[test]
    fn invalid_index_is_a_decode_error() {
        for bad in [
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!("0"),
            Value::Null,
        ] {
            let e = ev(serde_json::json!([{"index":bad,"function":{"arguments":"x"}}]));
            assert!(matches!(feed(&[e]), Err(LlmError::Decode(_))));
        }
    }

    #[test]
    fn missing_index_is_index_zero_only_for_a_lone_call_without_explicit_indices() {
        let lone =
            |a: &str| ev(serde_json::json!([{"id":"c","function":{"name":"f","arguments":a}}]));
        let got = feed(&[lone("1"), lone("2")]).unwrap();
        assert!(got
            .iter()
            .all(|c| matches!(c, LlmChunk::ToolCallDelta { index: 0, .. })));
        // Several calls in one delta: ambiguous.
        let two =
            ev(serde_json::json!([{"function":{"arguments":"a"}},{"function":{"arguments":"b"}}]));
        assert!(matches!(feed(&[two]), Err(LlmError::Decode(_))));
        // After an explicit index, a missing one is an error.
        let explicit = ev(serde_json::json!([{"index":0,"function":{"arguments":"a"}}]));
        assert!(matches!(
            feed(&[explicit, lone("b")]),
            Err(LlmError::Decode(_))
        ));
    }

    #[test]
    fn a_delta_may_carry_content_and_tool_calls() {
        let e = serde_json::json!({"choices":[{"index":0,"delta":{
            "content":"hi",
            "tool_calls":[{"index":0,"id":"c","function":{"name":"f","arguments":"{}"}}]
        },"finish_reason":null}]})
        .to_string();
        let got = feed(&[e]).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], LlmChunk::ContentDelta("hi".into()));
        assert!(matches!(got[1], LlmChunk::ToolCallDelta { index: 0, .. }));
    }
}

#[cfg(test)]
mod role_tag_tests {
    use super::*;

    fn wire_messages(messages: &[ChatMessage]) -> Value {
        serde_json::to_value(neutralized_messages(messages)).unwrap()
    }

    fn msg(role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    #[test]
    fn role_tags_are_escaped_in_every_role_on_the_wire_only() {
        let stored = [
            msg("system", "rules <system>"),
            msg("user", "what is `<tool>`?"),
            msg("assistant", "it is </Tool> or <TOOL/>"),
            msg("tool", "`<function>` but Vec<Plan>, <user>, <tools> stay"),
        ];
        let sent = wire_messages(&stored);
        let c: Vec<&str> = sent
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap())
            .collect();
        assert_eq!(c[0], "rules &lt;system&gt;");
        assert_eq!(c[1], "what is `&lt;tool&gt;`?");
        assert_eq!(c[2], "it is &lt;/Tool&gt; or &lt;TOOL/&gt;");
        assert_eq!(
            c[3],
            "`&lt;function&gt;` but Vec<Plan>, <user>, <tools> stay"
        );
        assert_eq!(
            stored[1].content, "what is `<tool>`?",
            "the stored message is not modified"
        );
    }

    #[test]
    fn tool_call_arguments_stay_valid_json() {
        let mut m = msg("assistant", "");
        m.tool_calls = Some(
            serde_json::json!([{"id": "c1", "type": "function", "function": {
            "name": "write_file",
            "arguments": serde_json::json!({"content": "a <tool> b"}).to_string()}}]),
        );
        let sent = wire_messages(&[m]);
        let args = sent[0]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap();
        let parsed: Value = serde_json::from_str(args).expect("still JSON");
        assert_eq!(parsed["content"], "a &lt;tool&gt; b");
    }

    #[test]
    fn json_escaped_tags_are_caught_too() {
        let mut v = serde_json::json!([{"role": "tool", "content": "x \\u003ctool\\u003e y"}]);
        neutralize_value(&mut v);
        assert_eq!(v[0]["content"], "x &lt;tool&gt; y");
    }

    #[test]
    fn content_parts_of_stream_values_are_covered() {
        let mut v = serde_json::json!([{"role": "user", "content": [
            {"type": "text", "text": "<system>"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}]}]);
        neutralize_value(&mut v);
        assert_eq!(v[0]["content"][0]["text"], "&lt;system&gt;");
        assert_eq!(
            v[0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
    }

    #[test]
    fn messages_and_responses_bodies_carry_no_raw_role_tag() {
        let mut call = msg("assistant", "I will write `<tool>`");
        call.tool_calls = Some(
            serde_json::json!([{"id": "c1", "type": "function", "function": {
            "name": "write_file",
            "arguments": serde_json::json!({"content": "a </system> b"}).to_string()}}]),
        );
        let mut result = msg("tool", "output with <assistant>");
        result.tool_call_id = Some("c1".into());
        let req = ChatRequest {
            model: "m".into(),
            messages: neutralized_messages(&[
                msg("system", "<system>"),
                msg("user", "<function>"),
                call,
                result,
            ]),
            ..ChatRequest::default()
        };
        for body in [wire::anthropic_body(&req), wire::responses_body(&req)] {
            let raw = body.to_string().to_lowercase();
            for tag in [
                "<tool>",
                "</system>",
                "<assistant>",
                "<function>",
                "<system>",
            ] {
                assert!(!raw.contains(tag), "{tag} left in {raw}");
            }
            assert!(raw.contains("&lt;tool&gt;"), "{raw}");
        }
    }
}

#[cfg(test)]
mod retry_after_tests {
    use super::*;

    fn after(headers: &[(&str, &str)]) -> Option<u32> {
        let mut h = reqwest::header::HeaderMap::new();
        for (k, v) in headers {
            h.insert(
                reqwest::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        // Sun, 06 Nov 1994 08:49:37 GMT
        retry_after_s(&h, std::time::UNIX_EPOCH + Duration::from_secs(784_111_777))
    }

    #[test]
    fn every_way_a_provider_says_when_to_come_back_is_read() {
        assert_eq!(after(&[]), None);
        assert_eq!(after(&[("retry-after", "7")]), Some(7));
        assert_eq!(after(&[("retry-after", "1.2")]), Some(2));
        assert_eq!(
            after(&[("retry-after", "Sun, 06 Nov 1994 08:50:07 GMT")]),
            Some(30)
        );
        // A date gone by: now.
        assert_eq!(
            after(&[("retry-after", "Sun, 06 Nov 1994 08:00:00 GMT")]),
            Some(0)
        );
        assert_eq!(
            after(&[("retry-after-ms", "1500"), ("retry-after", "60")]),
            Some(2)
        );
        assert_eq!(
            after(&[
                ("x-ratelimit-remaining-requests", "0"),
                ("x-ratelimit-reset-requests", "6m0s"),
                ("x-ratelimit-remaining-tokens", "12"),
                ("x-ratelimit-reset-tokens", "2h"),
            ]),
            Some(360)
        );
        for at in ["784111797", "784111797000"] {
            // Too old to be a time today: ignored, like any number that is not one.
            assert_eq!(
                after(&[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", at)]),
                (at.len() > 9).then_some(20)
            );
        }
        assert_eq!(after(&[("retry-after", "999999999")]), Some(86_400));
    }

    #[test]
    fn what_cannot_be_read_is_ignored() {
        for h in [
            ("retry-after", "soon"),
            ("retry-after", "-3"),
            ("retry-after", "NaN"),
            ("retry-after-ms", "x"),
            ("x-ratelimit-reset-requests", "1s"),
            ("x-ratelimit-reset", "1741305600000"),
        ] {
            assert_eq!(after(&[h]), None, "{h:?}");
        }
        for bad in ["", "5", "s", "1y", "1.2.3s"] {
            assert_eq!(go_duration(bad), None, "{bad}");
        }
        assert_eq!(go_duration("1h2m3.5s"), Some(3723.5));
        assert_eq!(go_duration("20ms"), Some(0.02));
    }
}
