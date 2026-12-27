//! `api`: the OpenAI-compatible API (`/v1`). On the floor of the `config` tool: the agent never opens it.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiSettings {
    /// False: every `/v1` address answers 404 and no key can be made.
    pub enabled: bool,
    /// Calls accepted per key and per minute (1..=6000).
    pub max_per_minute: u32,
    /// Calls of one key at work at the same time (1..=64).
    pub max_concurrent: u32,
    /// How long a call waits for an approval card, seconds, for the keys that wait (10..=3600).
    pub approval_timeout_s: u64,
}

impl Default for ApiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_per_minute: 60,
            max_concurrent: 4,
            approval_timeout_s: 300,
        }
    }
}

impl ApiSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let checks = [
            (
                (1..=6000).contains(&self.max_per_minute),
                "api.max_per_minute must be in 1..=6000",
            ),
            (
                (1..=64).contains(&self.max_concurrent),
                "api.max_concurrent must be in 1..=64",
            ),
            (
                (10..=3600).contains(&self.approval_timeout_s),
                "api.approval_timeout_s must be in 10..=3600",
            ),
        ];
        match checks.iter().find(|(ok, _)| !ok) {
            Some((_, why)) => Err(ConfigError::Invalid((*why).into())),
            None => Ok(()),
        }
    }
}
