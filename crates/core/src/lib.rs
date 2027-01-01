//! neo-core

mod agent;
pub mod approval;
pub mod budget;
pub mod call_limits;
pub mod cli;
pub mod context;
mod effort_table;
mod ephemeral;
mod events;
pub mod fan_out;
pub mod hooks;
mod interaction;
pub mod journal;
pub mod llm;
pub mod mcp_builtin;
pub mod media;
pub mod model_catalog;
pub mod model_meta;
mod model_table;
pub mod netpolicy;
pub mod outbound;
pub mod plan_mode;
mod price_table;
pub mod profile_policy;
pub mod redact;
pub mod roots;
mod score_table;
pub mod sensitive;
pub mod site_policy;
pub mod taint;
pub mod tokens;
mod tool;
pub mod trace;
pub mod veil;
mod vision_table;

pub use agent::{
    upstream_alias, Agent, AgentError, CompactionNote, CompactionObserver, CompressError,
    CompressOutcome, CompressParams, CompressReport, ContextConfig, ContextResolver,
    HistoryMessage, NewHistoryMessage, RepoError, Routed, SessionRepo, SessionSnapshot,
    StoredUsage, TextAnswer, ToolProbe, TurnContext, TurnOutcome, TurnRouter, TurnUsage,
    UsageUpdate, DISPLAY_CUT, MAX_ASSISTANT_TEXT_BYTES, MAX_PATTERN_KEY_BYTES,
    MAX_SESSION_APPROVALS, MAX_TOOL_OUTPUT_BYTES, MAX_TOOL_OUTPUT_CEILING_BYTES, MAX_TOOL_ROUNDS,
    RATE_LIMIT_MAX_WAIT_S, RATE_LIMIT_RETRIES, TOOL_CANCEL_GRACE, TRANSIENT_RETRIES,
};
pub use approval::{ApprovalMode, ApprovalPolicy, CronMode, PackagesMode, PolicyRefusal};
pub use ephemeral::{
    ephemeral_message_limit, EphemeralRepo, SessionSteering, SteerError, SteerInbox,
    EPHEMERAL_MAX_BYTES, EPHEMERAL_MAX_MESSAGES, MAX_STEER_BYTES, MAX_STEER_QUEUE, SUBAGENT_TOOLS,
};
pub use events::{retry_cause, AgentEvent};
pub use interaction::{
    ApprovalDecision, ClarifyTool, NoInteraction, Question, TurnInteraction, MAX_CLARIFY_CHOICES,
    MAX_CLARIFY_QUESTIONS,
};
pub use tool::{
    forbidden_for_child, ApprovalSpec, DynamicTools, FrozenTool, Tool, ToolCtx, ToolHost,
    ToolOutput, ToolRegistry, LAZY_BRIDGE, MCP_DEFAULT_SCHEMA_BYTES_PER_SESSION,
    MCP_MAX_DEFERRED_BYTES, MCP_MAX_SCHEMA_BYTES_PER_SESSION, MCP_MAX_SCHEMA_BYTES_PER_TOOL,
};

/// Variable d'environnement posée par le démon d'outils dans tout shell ou script qu'il lance.
/// Le CLI `neo` s'en sert pour refuser ce qui écrirait dans l'espace du bac à sable au lieu du
/// stock du service (`docs/fr/contributing/notes/workspaces.md`).
pub const SANDBOX_ENV: &str = "NEO_TOOL_SANDBOX";
