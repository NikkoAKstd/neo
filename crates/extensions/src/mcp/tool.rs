//! Outils `mcp__<serveur>__<outil>` offerts au noyau par [`McpDynamicTools`].

use std::sync::Arc;

use async_trait::async_trait;
use neo_core::{ApprovalSpec, DynamicTools, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use super::content::{render_redacted, McpCallResult};
use super::defs::ToolGrant;
use super::pool::McpPool;
use super::{mcp_tool_name, redact, ServerCall, ServerRequests, MCP_OUTPUT_MAX_BYTES};

/// `command` d'une carte d'approbation, au plus (octets).
pub const MCP_APPROVAL_COMMAND_MAX: usize = 4096;

/// Le serveur hôte, côté session : fabrique le gestionnaire des requêtes qu'un serveur MCP
/// envoie pendant l'appel d'un outil (élicitation, sampling).
pub trait McpHost: Send + Sync {
    fn requests(&self, server: &str, session_id: &str, call_id: &str) -> Arc<dyn ServerRequests>;
}

/// Ce que l'hôte accorde à la conversation qui appelle, jugé à CHAQUE appel : la liste d'outils d'une conversation est
/// figée à sa création, un droit retiré depuis doit pourtant s'appliquer.
#[async_trait]
pub trait McpGate: Send + Sync {
    /// Pourquoi cette conversation ne peut plus appeler cet outil ; `None` : elle le peut.
    async fn refusal(&self, server: &str, tool: &str, session_id: &str) -> Option<String>;

    /// The connection this call goes through: the server's own, or the one of the person who asks. `Err`: why no
    /// connection may be used.
    async fn route(&self, server: &str, _tool: &str, _session_id: &str) -> Result<String, String> {
        Ok(server.to_owned())
    }

    /// Whose account a call of this conversation uses, as the approval card says it; `None`: nothing to say.
    async fn account(&self, _server: &str, _session_id: &str) -> Option<String> {
        None
    }

    /// What the result holds beyond short text (files, images, a long text), kept for the conversation: the
    /// result as the model will read it. By default, unchanged.
    async fn keep(
        &self,
        _server: &str,
        _session_id: &str,
        _secrets: &[String],
        result: McpCallResult,
    ) -> McpCallResult {
        result
    }
}

/// Trouve l'outil vivant d'un outil figé (`provider_key` = `mcp:<serveur>:<outil>`).
pub struct McpDynamicTools {
    pool: Arc<McpPool>,
    host: Option<Arc<dyn McpHost>>,
    gate: Option<Arc<dyn McpGate>>,
}

impl McpDynamicTools {
    pub fn new(pool: Arc<McpPool>) -> Self {
        McpDynamicTools {
            pool,
            host: None,
            gate: None,
        }
    }

    pub fn with_gate(mut self, gate: Arc<dyn McpGate>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Avec un hôte : les serveurs qui ont déclaré l'élicitation ou le sampling peuvent
    /// interroger l'utilisateur ou le modèle pendant un appel.
    pub fn with_host(mut self, host: Arc<dyn McpHost>) -> Self {
        self.host = Some(host);
        self
    }
}

impl DynamicTools for McpDynamicTools {
    /// Construit l'outil avec la définition **courante** du serveur ; serveur disparu
    /// (ou clé mal formée) : `None`.
    fn resolve(&self, provider_key: &str) -> Option<Arc<dyn Tool>> {
        let (server, tool) = provider_key.strip_prefix("mcp:")?.split_once(':')?;
        if server.is_empty() || tool.is_empty() {
            return None;
        }
        let def = self.pool.def(server)?;
        Some(Arc::new(McpTool {
            pool: self.pool.clone(),
            name: mcp_tool_name(server, tool),
            server: server.to_string(),
            tool: tool.to_string(),
            grant: def.grant(tool).0,
            secrets: def.secrets,
            host: self.host.clone(),
            gate: self.gate.clone(),
        }))
    }
}

/// Un outil d'un serveur MCP, appelé par le pool.
pub struct McpTool {
    pool: Arc<McpPool>,
    name: String,
    server: String,
    tool: String,
    grant: ToolGrant,
    secrets: Vec<String>,
    host: Option<Arc<dyn McpHost>>,
    gate: Option<Arc<dyn McpGate>>,
}

#[async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }

    /// Schéma minimal : le noyau se sert de la définition figée de la session.
    fn schema(&self) -> Value {
        json!({
            "name": self.name,
            "description": format!("[MCP {}] {}", self.server, self.tool),
            "parameters": {"type": "object", "properties": {}},
        })
    }

    /// Une carte selon [`ToolGrant`] ; clé = nom de l'outil. Un outil éteint n'en demande pas : l'appel est refusé.
    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let each_time = match self.grant {
            ToolGrant::Off | ToolGrant::Allow => return None,
            ToolGrant::AskEachTime => true,
            ToolGrant::Ask => false,
        };
        let command = redact(&format!("{} {args}", self.name), &self.secrets);
        Some(ApprovalSpec {
            command: cut(&command, MCP_APPROVAL_COMMAND_MAX),
            description: format!("MCP {} : {}", self.server, self.tool),
            // Une autre clé : un « toujours » donné avant que l'outil passe dans `tools.ask` ne vaut plus.
            pattern_key: if each_time {
                format!("{}:ask", self.name)
            } else {
                self.name.clone()
            },
            allow_session: !each_time,
            allow_permanent: !each_time,
            tainted_by: Vec::new(),
        })
    }

    async fn card_note(&self, session: &str) -> Option<String> {
        self.gate.as_ref()?.account(&self.server, session).await
    }

    fn max_output_bytes(&self) -> usize {
        MCP_OUTPUT_MAX_BYTES
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        // Relu ici : la carte a pu attendre des minutes, le droit être retiré entre-temps.
        if let Some(gate) = &self.gate {
            if let Some(why) = gate
                .refusal(&self.server, &self.tool, &ctx.session_id)
                .await
            {
                return Err(why);
            }
        }
        match self.pool.def(&self.server) {
            Some(d) if d.grant(&self.tool).0 != ToolGrant::Off => {}
            _ => return Err(not_granted(&self.server, &self.tool)),
        }
        let connection = match &self.gate {
            Some(gate) => {
                gate.route(&self.server, &self.tool, &ctx.session_id)
                    .await?
            }
            None => self.server.clone(),
        };
        let server_call = self.host.as_ref().map(|h| ServerCall {
            handler: h.requests(&self.server, &ctx.session_id, &ctx.call_id),
        });
        match self
            .pool
            .call_with(&connection, &self.tool, args, &ctx.cancel, server_call)
            .await
        {
            Ok(r) => match render_redacted(
                &match &self.gate {
                    Some(g) => {
                        g.keep(&self.server, &ctx.session_id, &self.secrets, r)
                            .await
                    }
                    None => r,
                },
                &self.secrets,
            ) {
                (Ok(content), truncated) => Ok(ToolOutput { content, truncated }),
                (Err(text), _) => Err(text),
            },
            Err(e) => Err(redact(&e.to_string(), &self.secrets)),
        }
    }
}

/// Ce que le modèle lit quand un outil lui a été retiré.
pub fn not_granted(server: &str, tool: &str) -> String {
    format!(
        "the tool '{tool}' of MCP server '{server}' has been switched off by the administrator: \
         do not call it again in this conversation"
    )
}

/// `s` en `max` octets au plus, `…` compris s'il est coupé.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max - '…'.len_utf8();
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}
