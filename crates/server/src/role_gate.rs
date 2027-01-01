//! Outils d'agent réservés à l'administrateur.
//!
//! L'API REST refuse à l'opérateur (et au lecteur) la configuration, les profils, les projets partagés et les
//! plugins (`roles.rs`). Mais l'agent d'une session d'opérateur avait ces mêmes pouvoirs par ses outils : la carte
//! d'approbation est validée par la personne même qui n'y a pas droit. Le rôle se juge donc ICI, à l'appel : le
//! propriétaire de la session (le login qui l'a ouverte) doit être administrateur. Une session sans propriétaire
//! (créée par le serveur) n'est pas concernée : ces outils ne lui sont pas offerts (`cron`) ou elle est sûre.

use std::sync::Arc;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::Role;
use neo_store::{SessionId, Store};
use serde_json::Value;

use crate::agent_tools::AgentLink;

/// Les outils soumis à ce contrôle.
pub fn is_admin_only(name: &str) -> bool {
    matches!(
        name,
        crate::config_tool::TOOL_NAME
            | crate::profile_tool::TOOL_NAME
            | crate::profile_tool::UPDATE_TOOL_NAME
            | crate::project_tool::TOOL_NAME
            | crate::agent_tools::PLUGIN_INSTALL
    )
}

/// Enrobe `tool` d'un contrôle de rôle si [`is_admin_only`].
pub fn gate(tool: Box<dyn Tool>, store: &Store, link: &Arc<AgentLink>) -> Box<dyn Tool> {
    if is_admin_only(tool.name()) {
        Box::new(AdminOnly {
            inner: tool,
            store: store.clone(),
            link: link.clone(),
        })
    } else {
        tool
    }
}

pub struct AdminOnly {
    inner: Box<dyn Tool>,
    store: Store,
    link: Arc<AgentLink>,
}

impl AdminOnly {
    /// `Err(raison)` si le propriétaire de la session n'est pas administrateur.
    async fn check(&self, session: &str) -> Result<(), String> {
        let Some(layer) = self.link.layer() else {
            return Err("this tool is not available right now".into());
        };
        let Some(gov) = layer.governance.get().cloned() else {
            return Err("this tool is not available right now".into());
        };
        let stored = layer
            .registry
            .get_runtime(session)
            .map_or_else(|| session.to_owned(), |s| s.stored_id);
        match self.store.session_owner(&SessionId(stored)).await {
            Ok(None) => Ok(()),
            Ok(Some(owner)) if gov.role(&owner).await == Role::Admin => Ok(()),
            Ok(Some(_)) => {
                gov.metrics
                    .access_denied
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Err(format!(
                    "refused: `{}` is reserved to administrators, and this session belongs to a login that is not one",
                    self.inner.name()
                ))
            }
            // Fail closed: a storage error never opens an administrator's tool.
            Err(_) => Err("refused: the owner of this session could not be checked".into()),
        }
    }
}

#[async_trait::async_trait]
impl Tool for AdminOnly {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn schema(&self) -> Value {
        self.inner.schema()
    }
    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        self.inner.approval(args)
    }
    async fn card_note(&self, session: &str) -> Option<String> {
        self.inner.card_note(session).await
    }
    fn prepare_args(&self, session: &str, args: Value) -> Value {
        self.inner.prepare_args(session, args)
    }
    fn max_output_bytes(&self) -> usize {
        self.inner.max_output_bytes()
    }
    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        self.check(&ctx.session_id).await?;
        self.inner.call(ctx, args).await
    }
}
