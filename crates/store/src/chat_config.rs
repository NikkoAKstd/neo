//! `chat`: talking to the agents from Slack and Microsoft Teams. On the floor of the `config` tool: the agent never
//! opens a channel to itself.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatSettings {
    /// Address people open neo at, shown in messages ("" : no link).
    pub public_url: String,
    /// What neo itself writes there: `en` or `fr` (the agent answers in the language it is asked in).
    pub language: String,
    /// Messages accepted per login and per minute (1..=600).
    pub max_per_minute: u32,
    /// How long an approval card or a question waits in a thread, seconds (30..=86400).
    pub approval_timeout_s: u64,
    pub slack: SlackSettings,
    pub teams: TeamsSettings,
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            public_url: String::new(),
            language: "en".into(),
            max_per_minute: 20,
            approval_timeout_s: 900,
            slack: SlackSettings::default(),
            teams: TeamsSettings::default(),
        }
    }
}

/// A channel an administrator opened to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatChannel {
    pub id: String,
    /// The agent (profile) that answers there.
    pub agent: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SlackSettings {
    pub enabled: bool,
    /// Names of the variables (or secrets of the vault) with the app-level token (`xapp-…`) and the bot token
    /// (`xoxb-…`).
    pub app_token_env: String,
    pub bot_token_env: String,
    /// The agent of the direct messages.
    pub agent: String,
    pub channels: Vec<ChatChannel>,
    /// Slack's API; another one only in the tests.
    #[serde(skip)]
    pub api_url: String,
}

impl Default for SlackSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            app_token_env: "SLACK_APP_TOKEN".into(),
            bot_token_env: "SLACK_BOT_TOKEN".into(),
            agent: "default".into(),
            channels: Vec::new(),
            api_url: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TeamsSettings {
    /// False: `/api/chat/teams` answers 404.
    pub enabled: bool,
    /// Application (client) id of the bot, and the tenant it was made in.
    pub app_id: String,
    pub tenant_id: String,
    /// Name of the variable (or secret of the vault) with the client secret.
    pub secret_env: String,
    /// The agent of the personal chats.
    pub agent: String,
    pub channels: Vec<ChatChannel>,
    /// Where Microsoft publishes its keys and gives tokens; others only in the tests.
    #[serde(skip)]
    pub keys_url: String,
    #[serde(skip)]
    pub login_url: String,
}

impl Default for TeamsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            app_id: String::new(),
            tenant_id: String::new(),
            secret_env: "TEAMS_APP_SECRET".into(),
            agent: "default".into(),
            channels: Vec::new(),
            keys_url: String::new(),
            login_url: String::new(),
        }
    }
}

const MAX_CHANNELS: usize = 200;

fn channels(key: &str, all: &[ChatChannel]) -> Result<(), ConfigError> {
    let bad = |why: &str| Err(ConfigError::Invalid(format!("{key}.channels: {why}")));
    if all.len() > MAX_CHANNELS {
        return bad("at most 200");
    }
    let mut seen = std::collections::BTreeSet::new();
    for c in all {
        if c.id.is_empty() || c.id.len() > 200 || c.id.chars().any(|c| c.is_whitespace()) {
            return bad("each one needs the id of a channel, not its name");
        }
        if c.agent.is_empty() {
            return bad("each one needs an agent");
        }
        if !seen.insert(&c.id) {
            return bad("a channel is listed twice");
        }
    }
    Ok(())
}

/// A tenant or application id: goes into an address.
pub fn is_guid(s: &str) -> bool {
    s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

impl ChatSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let url = self.public_url.as_str();
        let url_ok = url.is_empty()
            || ((url.starts_with("https://") || url.starts_with("http://"))
                && !url.contains(['?', '#', '"', '<', '>', ' ', '(', ')']));
        let name = crate::secrets::valid_secret_name;
        let t = &self.teams;
        let checks = [
            (
                url_ok,
                "chat.public_url must be an http(s) address without query",
            ),
            (
                matches!(self.language.as_str(), "en" | "fr"),
                "chat.language must be en or fr",
            ),
            (
                (1..=600).contains(&self.max_per_minute),
                "chat.max_per_minute must be in 1..=600",
            ),
            (
                (30..=86_400).contains(&self.approval_timeout_s),
                "chat.approval_timeout_s must be in 30..=86400",
            ),
            (
                name(&self.slack.app_token_env) && name(&self.slack.bot_token_env),
                "chat.slack.app_token_env and bot_token_env must NAME a variable, never hold a token",
            ),
            (
                name(&t.secret_env),
                "chat.teams.secret_env must NAME a variable, never hold a secret",
            ),
            (
                !t.enabled || (is_guid(&t.app_id) && is_guid(&t.tenant_id)),
                "chat.teams needs app_id and tenant_id (both are ids like 00000000-0000-0000-0000-000000000000)",
            ),
        ];
        if let Some((_, why)) = checks.iter().find(|(ok, _)| !ok) {
            return Err(ConfigError::Invalid((*why).into()));
        }
        channels("chat.slack", &self.slack.channels)?;
        channels("chat.teams", &t.channels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_work_is_refused() {
        let ok = ChatSettings::default();
        assert!(ok.validate().is_ok());
        let bad = |f: &dyn Fn(&mut ChatSettings)| {
            let mut c = ChatSettings::default();
            f(&mut c);
            assert!(c.validate().is_err(), "{c:?}");
        };
        bad(&|c| c.public_url = "javascript:alert(1)".into());
        bad(&|c| c.slack.bot_token_env = "xoxb-1234-abc".into());
        bad(&|c| c.teams.enabled = true);
        bad(&|c| c.approval_timeout_s = 1);
        let twice = |id: &str| ChatChannel {
            id: id.into(),
            agent: "default".into(),
        };
        bad(&|c| c.slack.channels = vec![twice("C1"), twice("C1")]);
        bad(&|c| c.slack.channels = vec![twice("my channel")]);
    }
}
