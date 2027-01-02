//! What neo writes there by itself (#176): the result of a scheduled task, in a private message to its owner or in a
//! channel of the administrator's list. Everything is judged again at the moment of sending: access, link, list.

use std::sync::Arc;

use neo_store::{Store, StoreError};
use serde_json::json;

use super::{format, link_to, may_act, slack, t, ChatState, Place, Platform};
use crate::governance::Governance;

/// `deliver`: a private message to whoever owns the task.
pub const TO_OWNER: &str = "slack";
/// `deliver`: `slack:<channel id>`.
pub const TO_CHANNEL: &str = "slack:";
/// A long result goes in this many messages at most.
const PARTS: usize = 3;

/// Is it a destination of this module?
pub fn is_chat(deliver: &str) -> bool {
    deliver == TO_OWNER || deliver.starts_with(TO_CHANNEL)
}

/// What a finished task says.
pub struct Report {
    pub name: String,
    pub failed: bool,
    /// The result, or why it failed (never said in a channel).
    pub body: String,
    /// The conversation of the run.
    pub session: String,
}

/// What sending needs of the server.
pub struct Outbound {
    pub store: Store,
    pub config: Arc<neo_store::config::Config>,
    pub governance: Arc<Governance>,
    pub chat: Arc<ChatState>,
    pub secrets: Arc<crate::secrets::Secrets>,
}

impl Outbound {
    /// The channels a task can post in: none while Slack is off.
    pub fn channels(&self) -> Vec<String> {
        match self.config.chat.slack.enabled {
            true => {
                let c = &self.config.chat.slack.channels;
                c.iter().map(|c| c.id.clone()).collect()
            }
            false => Vec::new(),
        }
    }

    /// What a person reads for a channel of [`Outbound::channels`]: its name when Slack says it, else its id.
    pub async fn channel_label(&self, id: &str) -> String {
        let name = match &self.chat.slack {
            Some(slack) => slack.channel_name(id).await,
            None => None,
        };
        name.map_or_else(|| id.to_owned(), |n| format!("#{n}"))
    }

    pub fn enabled(&self) -> bool {
        self.config.chat.slack.enabled
    }

    /// The accounts a private message goes to. Nobody owns a task of a personal server: its person's accounts then.
    async fn accounts(&self, owner: Option<&str>) -> Result<Vec<String>, StoreError> {
        let links = match owner {
            Some(o) => self.store.chat_links(o).await?.0,
            None if !self.governance.enterprise() => self.store.chat_links_all().await?,
            None => Vec::new(),
        };
        let mut out = Vec::new();
        for l in links.into_iter().filter(|l| l.who.platform == slack::NAME) {
            if may_act(&self.config, &self.store, &self.governance, &l.login)
                .await
                .is_ok()
            {
                out.push(l.who.account);
            }
        }
        Ok(out)
    }

    /// May a person choose `deliver` for a task of `owner` read by `private` only? The words to say when not.
    pub async fn check(
        &self,
        deliver: &str,
        owner: Option<&str>,
        private: bool,
    ) -> Result<(), &'static str> {
        if !self.enabled() {
            return Err("Slack is not connected on this server");
        }
        if let Some(channel) = deliver.strip_prefix(TO_CHANNEL) {
            if private {
                return Err("only its owner reads the results of this task: it cannot be posted in a channel");
            }
            if !self.channels().iter().any(|c| c == channel) {
                return Err("this channel is not in the administrator's list");
            }
            if match &self.chat.slack {
                Some(slack) => slack.outside(channel).await,
                None => false,
            } {
                return Err(
                    "neo is not in this channel: invite it there first (/invite @neo in Slack)",
                );
            }
            return Ok(());
        }
        if owner.is_none() && self.governance.enterprise() {
            return Err("a task of the team goes to a channel");
        }
        match self.accounts(owner).await {
            Ok(a) if !a.is_empty() => Ok(()),
            _ => Err("no Slack account is linked: link it first in Settings › Integrations"),
        }
    }

    /// Sends `report` to `deliver`. `Err`: why nothing, or not all of it, arrived.
    pub async fn send(
        &self,
        deliver: &str,
        owner: Option<&str>,
        private: bool,
        report: &Report,
    ) -> Result<(), String> {
        self.check(deliver, owner, private).await?;
        let c = &self.config.chat;
        let slack = self
            .chat
            .slack
            .clone()
            .ok_or("Slack is not connected on this server")?;
        let channel = deliver.strip_prefix(TO_CHANNEL);
        let (places, who) = match channel {
            Some(id) => (vec![Place::of_slack(id, false)], owner.unwrap_or("system")),
            None => {
                let to = self.accounts(owner).await.map_err(|e| e.to_string())?;
                let places = to.iter().map(|a| Place::of_slack(a, true)).collect();
                (places, owner.unwrap_or("system"))
            }
        };
        let there = link_to(c, &report.session).unwrap_or_default();
        let title = match report.failed {
            false => t(c, "result", "résultat"),
            true => t(c, "failed", "échec"),
        };
        let head = format!(
            "**{} « {} » — {title}**",
            t(c, "Scheduled task", "Tâche planifiée"),
            report.name
        );
        // Why it failed may quote an action or a file: not for a whole channel.
        let body = match report.failed && channel.is_some() {
            true => String::new(),
            false => report.body.clone(),
        };
        let text = format::harmless(&self.secrets.redact(&format!("{head}\n\n{body}")));
        let (mut parts, cut) = format::parts(&text, slack.max_chars(), PARTS);
        // The way back to the run's conversation, which says the whole of it.
        if let Some(last) = parts.last_mut().filter(|_| !there.is_empty() || cut) {
            if cut {
                last.push_str(&format!(
                    "\n\n_{}_",
                    t(c, "The rest is in neo.", "La suite est dans neo.")
                ));
            }
            if !there.is_empty() {
                last.push_str(&format!("\n\n{there}"));
            }
        }
        let mut sent = Ok(());
        for place in &places {
            for part in &parts {
                if let Err(e) = slack.say(place, part).await {
                    sent = Err(e);
                    break;
                }
            }
        }
        self.governance.audit(
            who,
            "chat.delivery",
            &report.session,
            if sent.is_ok() { "ok" } else { "error" },
            json!({"to": deliver}),
        );
        sent
    }
}
