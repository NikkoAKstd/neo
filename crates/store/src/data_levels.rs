//! Which data may go to which model (`data_levels` of `config.yaml`, set by an administrator).
//!
//! A provider has the most sensitive data it may receive. A conversation takes the highest level of what its
//! agent can reach: the level declared for the agent (its folders and files) and those of the connectors it
//! can use. It is only offered the models whose provider reaches that level. Without anything declared,
//! nothing changes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::profiles::ProfileRegistry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Public,
    Internal,
    Confidential,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DataLevels {
    /// The most sensitive data each provider may receive. A provider not listed: public.
    pub providers: BTreeMap<String, Level>,
    /// The level of what an agent works on (its folders, its files). An agent not listed: public.
    pub agents: BTreeMap<String, Level>,
    /// The level of what a connector (MCP server) gives access to. Not listed: public.
    pub connectors: BTreeMap<String, Level>,
    /// The level of a host folder (a name of `tools.roots`). Not listed: public.
    pub folders: BTreeMap<String, Level>,
}

impl DataLevels {
    fn provider(&self, name: &str) -> Level {
        self.providers.get(name).copied().unwrap_or_default()
    }
}

/// The level of a conversation of `agent`: the highest of what it can reach.
pub fn level_of(config: &Config, profiles: &ProfileRegistry, agent: &str) -> Level {
    let levels = &config.data_levels;
    let declared = levels.agents.get(agent).copied().unwrap_or_default();
    let connector = |name: &String| levels.connectors.get(name).copied().unwrap_or_default();
    // An agent that declares its own servers reaches those; another, the global ones.
    let reached = match profiles.mcp_servers(agent) {
        _ if !config.mcp.enabled => None,
        Ok(Some(own)) => own.keys().map(connector).max(),
        Ok(None) => config.mcp_servers.keys().map(connector).max(),
        // What cannot be read is taken for the most sensitive.
        Err(_) => Some(Level::Confidential),
    };
    declared
        .max(reached.unwrap_or_default())
        .max(folders_of(config, profiles, agent))
}

/// The highest level of the host folders `agent` may reach: its own list, or every one of `tools.roots`.
fn folders_of(config: &Config, profiles: &ProfileRegistry, agent: &str) -> Level {
    let folders = &config.data_levels.folders;
    if folders.is_empty() {
        return Level::Public;
    }
    let level = |name: &String| folders.get(name).copied().unwrap_or_default();
    let own = match profiles.policy_doc(agent) {
        Ok(doc) => doc.and_then(|d| d.tools).and_then(|t| t.roots),
        // What cannot be read is taken for the most sensitive.
        Err(_) => return Level::Confidential,
    };
    match own {
        Some(roots) => roots.iter().map(|r| level(&r.name)).max(),
        None => config.tools.roots.iter().map(|r| level(&r.name)).max(),
    }
    .unwrap_or_default()
}

/// Whether `provider` may receive the data of `agent`, for a call that goes to no declared model.
pub fn provider_may(
    config: &Config,
    profiles: &ProfileRegistry,
    agent: &str,
    provider: &str,
) -> bool {
    config.data_levels.provider(provider) >= level_of(config, profiles, agent)
}

/// `allowed` (`None`: every model) without the models whose provider may not receive the data of `agent`.
/// The result may be empty: the turn is then refused, never sent elsewhere.
pub fn restrict(
    config: &Config,
    profiles: &ProfileRegistry,
    agent: &str,
    allowed: Option<Vec<String>>,
) -> Option<Vec<String>> {
    let level = level_of(config, profiles, agent);
    if level == Level::Public {
        return allowed;
    }
    let models = config.effective_models();
    let may = |name: &str| {
        models
            .get(name)
            .is_some_and(|m| config.data_levels.provider(&m.provider) >= level)
    };
    let mut list = allowed.unwrap_or_else(|| models.keys().cloned().collect());
    list.retain(|name| may(name));
    // Automatic routing sends the text to its router and to one of its tiers: all of them, or it is not offered.
    if let Some(auto) = &config.routing.auto {
        let tiers = [
            &auto.router,
            &auto.simple,
            &auto.intermediate,
            &auto.complex,
        ];
        if !tiers.iter().all(|m| may(m)) {
            list.retain(|name| name != &auto.alias);
        }
    }
    Some(list)
}
