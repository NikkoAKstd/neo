//! Outils d'agent « rapides », servis par le serveur lui-même :
//! [`session_search`], [`cronjob`], [`tool_search`], [`artifact`] (les livrables).
//!
//! Chacun est enregistré avec les outils (`tools.enabled`, comme `config` et `kanban_*`), gelé dans la
//! session à sa création, et se retrouve dans `forbidden_for_child` (jamais d'enfant de
//! `delegate_task`). Ils appellent la session, le modèle ou le planificateur par [`AgentLink`], lié
//! une fois l'état du serveur assemblé.

pub mod artifact;
pub mod artifact_live;
pub mod browser;
pub mod computer;
pub mod cron_scan;
pub mod cronjob;
pub mod http_call;
pub mod image_generate;
pub mod model_usage;
pub mod plan;
pub mod plugin_install;
pub mod redact;
pub mod send_message;
pub mod session_search;
pub mod text_to_speech;
pub mod todo;
pub mod tool_search;
pub mod video_generate;
pub mod vision;
pub mod web_extract;

use std::sync::{Arc, OnceLock, Weak};

use neo_core::{Agent, Tool};
use neo_store::config::Config;
use neo_store::Store;

use crate::cron::CronService;
use crate::log::Logger;
use crate::methods::SessionLayer;

/// Les noms de ces outils (dans l'ordre d'enregistrement).
pub const SESSION_SEARCH: &str = session_search::TOOL_NAME;
pub const CRONJOB_MANAGE: &str = cronjob::TOOL_NAME;
pub const PLUGIN_INSTALL: &str = plugin_install::TOOL_NAME;
pub const SEND_MESSAGE: &str = send_message::TOOL_NAME;
pub const TODO_LIST: &str = todo::TOOL_NAME;
pub const ARTIFACT: &str = artifact::TOOL_NAME;
pub const ARTIFACT_LIVE: &str = artifact_live::TOOL_NAME;
pub const HTTP_CALL: &str = http_call::TOOL_NAME;
pub const EXIT_PLAN_MODE: &str = plan::TOOL_NAME;
pub const TOOL_SEARCH: &str = tool_search::SEARCH_NAME;
pub const TOOL_CALL: &str = tool_search::CALL_NAME;

/// Ce que les outils ne peuvent pas tenir à la construction (l'état est assemblé après le registre) :
/// la couche des sessions, le planificateur et l'agent, liés ensuite par [`AgentLink::bind`].
#[derive(Default)]
pub struct AgentLink {
    layer: OnceLock<Weak<SessionLayer>>,
    cron: OnceLock<Weak<CronService>>,
    agent: OnceLock<Weak<Agent>>,
    computers: OnceLock<Arc<crate::computer::Computers>>,
}

impl AgentLink {
    pub fn bind(&self, layer: &Arc<SessionLayer>, cron: &Arc<CronService>, agent: &Arc<Agent>) {
        let _ = self.layer.set(Arc::downgrade(layer));
        let _ = self.cron.set(Arc::downgrade(cron));
        let _ = self.agent.set(Arc::downgrade(agent));
    }

    /// The screens of the `computer` tool, made with the tools and before the layer.
    pub fn bind_computers(&self, c: &Arc<crate::computer::Computers>) {
        let _ = self.computers.set(c.clone());
    }

    pub fn computers(&self) -> Option<Arc<crate::computer::Computers>> {
        self.computers.get().cloned()
    }

    pub fn layer(&self) -> Option<Arc<SessionLayer>> {
        self.layer.get().and_then(Weak::upgrade)
    }

    pub fn cron(&self) -> Option<Arc<CronService>> {
        self.cron.get().and_then(Weak::upgrade)
    }

    pub fn agent(&self) -> Option<Arc<Agent>> {
        self.agent.get().and_then(Weak::upgrade)
    }
}

/// Les outils à enregistrer : `session_search` et `tool_search` toujours, `cronjob_manage` sauf
/// `cron.agent.enabled: false`, `tool_call` avec des outils paresseux (`tools.lazy`) ou avec MCP.
pub fn tools(
    store: &Store,
    link: &Arc<AgentLink>,
    config: &Arc<Config>,
    interaction: Arc<dyn neo_core::TurnInteraction>,
) -> Vec<Box<dyn Tool>> {
    let lazy = config.tools.lazy.clone();
    let mut out: Vec<Box<dyn Tool>> = vec![
        Box::new(session_search::SessionSearchTool::new(
            store.clone(),
            link.clone(),
            config.clone(),
        )),
        Box::new(tool_search::ToolSearchTool::new(
            store.clone(),
            link.clone(),
            lazy.clone(),
        )),
        Box::new(todo::TodoTool::new(store.clone()).with_interaction(interaction.clone())),
        Box::new(artifact::ArtifactTool::new(store.clone())),
        Box::new(artifact_live::ArtifactLiveTool::new(
            store.clone(),
            link.clone(),
            config.clone(),
        )),
        Box::new(crate::interview::InterviewTool::new(
            store.clone(),
            link.clone(),
        )),
        Box::new(plan::ExitPlanModeTool::new(link.clone(), interaction)),
        Box::new(send_message::SendMessageTool::new(link.clone())),
        Box::new(http_call::HttpCallTool::new(
            store.clone(),
            link.clone(),
            config.clone(),
        )),
    ];
    if config.cron.agent.enabled {
        out.push(Box::new(cronjob::CronJobTool::new(
            store.clone(),
            link.clone(),
            config.clone(),
            Logger::stderr(),
        )));
    }
    // Installation de plugins demandée par l'agent : seulement si un humain a ouvert l'installation.
    if config.plugins.install.enabled {
        out.push(Box::new(plugin_install::PluginInstallTool::new(
            config.clone(),
        )));
    }
    // MCP tools over the session budget are only reachable through `tool_call`.
    if !lazy.is_empty() || config.mcp.enabled {
        out.push(Box::new(tool_search::ToolCallTool::new(lazy)));
    }
    out
}
