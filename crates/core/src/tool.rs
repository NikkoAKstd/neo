//! Tool abstraction and registry.

use std::sync::Arc;

use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// What a call needs approved before it runs (decided by the tool, server side).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalSpec {
    /// The command shown to the user.
    pub command: String,
    pub description: String,
    /// Key under which `session` / `always` decisions are remembered (exact match).
    pub pattern_key: String,
    /// Whether the user may answer `session`.
    pub allow_session: bool,
    /// Whether the user may answer `always`.
    pub allow_permanent: bool,
    /// Set by the agent, never by a tool (a tool writes `Vec::new()`): the untrusted sources the
    /// context has read, when the taint policy is strict. A non-empty list voids every remembered
    /// approval for this call (`session`, `always`) and is shown on the card.
    pub tainted_by: Vec<String>,
}

/// Runs a tool on behalf of a running tool (`execute_code` scripts), under
/// the same policy as a call of the model: the tool must exist and be offered
/// to the session, its required arguments are checked, its approval is asked
/// (same `session` / `always` memory; the card's description starts with
/// `via <calling tool>: `), its arguments are capped at 512 KiB serialized
/// and its output is capped. `delegate_task`,
/// `clarify` and `execute_code` are always refused, and a nested call cannot
/// nest again (its own [`ToolCtx::host`] is `None`). `Err` is a tool error.
#[async_trait::async_trait]
pub trait ToolHost: Send + Sync {
    async fn call_nested(
        &self,
        session: &str,
        tool: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<ToolOutput, String>;
}

/// Per-call context handed to [`Tool::call`].
#[derive(Clone)]
pub struct ToolCtx {
    pub session_id: String,
    pub call_id: String,
    /// Cancelled when the turn is interrupted (the call future is also dropped).
    pub cancel: CancellationToken,
    /// Partial output, forwarded as `AgentEvent::ToolProgress` (bounded channel:
    /// a slow consumer slows the tool down).
    pub progress: mpsc::Sender<String>,
    /// Runs nested tool calls for this call (`None`: not allowed here).
    pub host: Option<Arc<dyn ToolHost>>,
}

impl std::fmt::Debug for ToolCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolCtx")
            .field("session_id", &self.session_id)
            .field("call_id", &self.call_id)
            .field("cancel", &self.cancel)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub content: String,
    /// The tool already cut its output.
    pub truncated: bool,
}

#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    /// The OpenAI `function` object: `{"name", "description", "parameters"}`.
    /// `parameters.required` (array of key names) is checked before every call.
    fn schema(&self) -> Value;
    /// `Some` when this call must be approved before it runs.
    fn approval(&self, args: &Value) -> Option<ApprovalSpec>;
    /// What the approval card adds about this call that only the session knows, such as the account that will
    /// act. The default adds nothing.
    async fn card_note(&self, _session: &str) -> Option<String> {
        None
    }
    /// Completes the arguments of a call with what only the session knows (a session whose
    /// folder is a host root gets that folder as the base of relative paths and as the `cwd` of
    /// commands). Called before the approval and the call, for a model call and for a nested one,
    /// so the card shows what runs. The default changes nothing.
    fn prepare_args(&self, _session: &str, args: Value) -> Value {
        args
    }
    /// Cap on the stored output of one call, in bytes. The core holds it to
    /// [`crate::MAX_TOOL_OUTPUT_CEILING_BYTES`]; the default is
    /// [`crate::MAX_TOOL_OUTPUT_BYTES`].
    fn max_output_bytes(&self) -> usize {
        crate::MAX_TOOL_OUTPUT_BYTES
    }
    /// The images the call `call_id` gave besides its text, as data URLs (`data:image/jpeg;base64,…`). Asked once,
    /// after a call that succeeded. The model sees them for the rest of the turn; they are never stored.
    fn take_images(&self, _session: &str, _call_id: &str) -> Vec<String> {
        Vec::new()
    }
    /// Runs the call. `Err` is a tool error the model sees, never a failed turn.
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String>;
}

/// A tool offered to one session, frozen with it at its creation: its
/// OpenAI definition and the key under which [`DynamicTools`] finds it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrozenTool {
    /// `{"type":"function","function":{"name",...}}`.
    pub definition: Value,
    pub provider_key: String,
    /// Loaded on demand: the definition does not fit the session budget, so it is not sent to
    /// the model, which finds it with `tool_search` and runs it with `tool_call`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

impl FrozenTool {
    /// The tool name the model calls (`function.name`).
    pub fn name(&self) -> Option<&str> {
        self.definition["function"]["name"].as_str()
    }
}

/// Finds the live implementation of a [`FrozenTool`].
pub trait DynamicTools: Send + Sync {
    /// `None`: the tool is gone (the call fails with a tool error).
    fn resolve(&self, provider_key: &str) -> Option<Arc<dyn Tool>>;
}

/// The two tools that make lazy loading work: `tool_search` finds a hidden tool and describes it,
/// `tool_call` runs it. Lazy tools are only left out of the list when a session has both.
pub const LAZY_BRIDGE: [&str; 2] = ["tool_search", "tool_call"];

/// What a tool hidden by default is for, in a few words: enough for the model to think of it.
pub(crate) fn purpose(name: &str) -> Option<&'static str> {
    Some(match name {
        "artifact_live" => "an HTML page whose figures stay up to date",
        "cronjob_manage" => "scheduled tasks and reminders",
        "interview" => "questions to someone without an account, by a link",
        "session_search" => "past conversations",
        "send_message" => "a notification to the user",
        "skill_create" => "save a new skill",
        "skill_manage" => "edit or delete a skill",
        _ => return None,
    })
}

/// Tools a child agent never gets: the list below, the memory and skills tools
/// and every `mcp__*` tool.
pub fn forbidden_for_child(name: &str) -> bool {
    matches!(
        name,
        "delegate_task"
            | "fan_out"
            | "workflow"
            | "explore"
            // Pushes and pull requests are for the conversation the person follows.
            | "code_remote"
            | "code_review"
            | "review_comments"
            // One browser per conversation, whose cards the person follows.
            | "browser"
            // The same for a screen: two hands on one mouse is one too many.
            | "computer"
            | "clarify"
            | "execute_code"
            | "cronjob_manage"
            | "send_message"
            | "todo_list"
            | "artifact"
            | "artifact_live"
            // A link to someone outside is for the conversation the person follows.
            | "interview"
            | "memory"
            | "skills_list"
            | "skill_view"
            | "skill_create"
            | "skill_manage"
            | "profile_create"
            | "profile_update"
            | "project_share"
            | "config"
            | "session_search"
            | "tool_search"
            | "tool_call"
            // A cost: a child never spends the person's image budget.
            | "image_generate"
            | "video_generate"
            | "text_to_speech"
            // Installs third-party code: its card is for the person (docs/fr/contributing/notes/workspaces.md).
            | "plugin_install"
    ) || name.starts_with("mcp__")
        || name.starts_with("kanban_")
        || name.starts_with("oracle_")
}

/// Cap on one frozen definition, serialized.
pub const MCP_MAX_SCHEMA_BYTES_PER_TOOL: usize = 16_384;
/// What all the frozen definitions of a session may weigh, serialized, unless `mcp.max_schema_bytes_per_session`
/// says otherwise.
pub const MCP_DEFAULT_SCHEMA_BYTES_PER_SESSION: usize = 24_576;
/// The ceiling of that setting (its validated range ends here): the core never offers more.
pub const MCP_MAX_SCHEMA_BYTES_PER_SESSION: usize = 65_536;
/// What the deferred definitions of a session may weigh: kept with the session, never sent whole.
pub const MCP_MAX_DEFERRED_BYTES: usize = 1_048_576;

/// The frozen tools the core agrees to offer: the dynamic tool space is
/// `mcp__*`, so a definition without a `function` shape and an `mcp__` name,
/// one that collides with a registered tool or repeats a name, or one over
/// the size caps is dropped (logged), never offered or routed.
pub(crate) fn usable_extra(registry: &ToolRegistry, extra: &[FrozenTool]) -> Vec<FrozenTool> {
    let mut out: Vec<FrozenTool> = Vec::new();
    let mut total = 0usize;
    let mut deferred = 0usize;
    for t in extra {
        let name = t.name().unwrap_or_default();
        let size = t.definition.to_string().len();
        let why = if t.definition["type"] != "function" || !t.definition["function"].is_object() {
            Some("not a function definition")
        } else if !name.starts_with("mcp__") {
            Some("name outside the mcp__ space")
        } else if registry.get(name).is_some() {
            Some("name of a registered tool")
        } else if out.iter().any(|o| o.name() == Some(name)) {
            Some("duplicate name")
        } else if size > MCP_MAX_SCHEMA_BYTES_PER_TOOL {
            Some("definition too large")
        } else if t.deferred && deferred + size > MCP_MAX_DEFERRED_BYTES {
            Some("too many deferred definitions")
        } else if !t.deferred && total + size > MCP_MAX_SCHEMA_BYTES_PER_SESSION {
            Some("session definitions too large")
        } else {
            None
        };
        match why {
            Some(w) => eprintln!(
                "neo-core: dropped frozen tool `{}`: {w}",
                name.chars().take(64).collect::<String>()
            ),
            None => {
                if t.deferred {
                    deferred += size;
                } else {
                    total += size;
                }
                out.push(t.clone());
            }
        }
    }
    out
}

/// Tools a nested call (`execute_code` script) may never run.
pub(crate) fn forbidden_nested(name: &str) -> bool {
    matches!(
        name,
        "delegate_task"
            | "fan_out"
            | "workflow"
            | "explore"
            | "clarify"
            | "execute_code"
            | "memory"
            | "config"
            | "cronjob_manage"
            | "project_share"
            | "session_search"
            | "tool_call"
            // A cost: its card is for the person, not for a script's loop.
            | "image_generate"
            | "video_generate"
            | "text_to_speech"
            | "plugin_install"
            | "send_message"
            | "artifact_live"
            | "interview"
    ) || name.starts_with("mcp__")
}

/// Registry of the tools offered to the model.
#[derive(Default)]
pub struct ToolRegistry {
    tools: Vec<Box<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> ToolRegistry {
        ToolRegistry::default()
    }

    /// Adds a tool; a tool with the same name replaces the previous one.
    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.tools.retain(|t| t.name() != tool.name());
        self.tools.push(tool);
    }

    /// OpenAI tool definitions (`{"type":"function","function":schema}`), in
    /// registration order.
    pub fn schemas(&self) -> Vec<Value> {
        self.tools
            .iter()
            .map(|t| serde_json::json!({"type": "function", "function": t.schema()}))
            .collect()
    }

    /// Like [`ToolRegistry::schemas`], limited to the tools named in
    /// `allowed` (`None`: all).
    pub fn schemas_for(&self, allowed: Option<&[String]>) -> Vec<Value> {
        self.tools
            .iter()
            .filter(|t| allowed.is_none_or(|a| a.iter().any(|n| n == t.name())))
            .map(|t| serde_json::json!({"type": "function", "function": t.schema()}))
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(|t| t.as_ref())
    }

    /// Names of the registered tools, in registration order.
    pub fn names(&self) -> Vec<String> {
        self.tools.iter().map(|t| t.name().to_owned()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }
}
