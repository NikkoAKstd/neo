//! Outils `mcp__<serveur>__<outil>` offerts au noyau par [`McpDynamicTools`].

use std::sync::Arc;

use async_trait::async_trait;
use neo_core::{ApprovalSpec, DynamicTools, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use super::content::render_redacted;
use super::pool::McpPool;
use super::{mcp_tool_name, redact, ServerCall, ServerRequests, MCP_OUTPUT_MAX_BYTES};

/// `command` d'une carte d'approbation, au plus (octets).
pub const MCP_APPROVAL_COMMAND_MAX: usize = 4096;

/// Le serveur hôte, côté session : fabrique le gestionnaire des requêtes qu'un serveur MCP
/// envoie pendant l'appel d'un outil (élicitation, sampling).
pub trait McpHost: Send + Sync {
    fn requests(&self, server: &str, session_id: &str, call_id: &str) -> Arc<dyn ServerRequests>;
}

/// Trouve l'outil vivant d'un outil figé (`provider_key` = `mcp:<serveur>:<outil>`).
pub struct McpDynamicTools {
    pool: Arc<McpPool>,
    host: Option<Arc<dyn McpHost>>,
}

impl McpDynamicTools {
    pub fn new(pool: Arc<McpPool>) -> Self {
        McpDynamicTools { pool, host: None }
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
            require_approval: def.require_approval,
            secrets: def.secrets,
            host: self.host.clone(),
        }))
    }
}

/// Un outil d'un serveur MCP, appelé par le pool.
pub struct McpTool {
    pool: Arc<McpPool>,
    name: String,
    server: String,
    tool: String,
    require_approval: bool,
    secrets: Vec<String>,
    host: Option<Arc<dyn McpHost>>,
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

    /// une carte par appel sauf `require_approval: false` ; clé = nom de l'outil.
    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        if !self.require_approval {
            return None;
        }
        let command = redact(&format!("{} {args}", self.name), &self.secrets);
        Some(ApprovalSpec {
            command: cut(&command, MCP_APPROVAL_COMMAND_MAX),
            description: format!("MCP {} : {}", self.server, self.tool),
            pattern_key: self.name.clone(),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    }

    fn max_output_bytes(&self) -> usize {
        MCP_OUTPUT_MAX_BYTES
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let server_call = self.host.as_ref().map(|h| ServerCall {
            handler: h.requests(&self.server, &ctx.session_id, &ctx.call_id),
        });
        match self
            .pool
            .call_with(&self.server, &self.tool, args, &ctx.cancel, server_call)
            .await
        {
            Ok(r) => match render_redacted(&r, &self.secrets) {
                (Ok(content), truncated) => Ok(ToolOutput { content, truncated }),
                (Err(text), _) => Err(text),
            },
            Err(e) => Err(redact(&e.to_string(), &self.secrets)),
        }
    }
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
