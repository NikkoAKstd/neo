//! What a front-end living in this process (the terminal) asks of a session, without a connection:
//! the code of `session.compress`, `session.context_breakdown`, `session.undo`, `session.branch`,
//! `prompt.btw`, `session.learn` and `rollback.*`, on a stored session. Errors are a sentence to show.

use std::sync::Arc;

use neo_core::profile_policy::EffectivePolicy;
use neo_protocol::RpcError;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{compress, edit, learn, rollback, side, validate_title, SessionLayer};

/// A file as it was before the agent wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// `c<N>`, growing with time.
    pub id: String,
    pub age_s: i64,
    pub tool: String,
    pub path: String,
}

fn said(e: RpcError) -> String {
    e.message.to_string()
}

impl SessionLayer {
    /// The registry must know a session before its rows are rewritten.
    fn known(&self, stored: &str) -> Result<(), String> {
        let known = self.registry.ensure(stored).map(|_| ());
        known.map_err(|_| "too many active sessions".to_owned())
    }

    /// Replaces the old part of the conversation with a summary; see `session.compress`.
    pub async fn compact(&self, stored: &str, focus: Option<&str>) -> Result<Value, String> {
        self.known(stored)?;
        compress::compress_stored(self, stored, focus)
            .await
            .map_err(said)
    }

    /// What fills the context window; see `session.context_breakdown`.
    pub async fn context_of(&self, stored: &str) -> Result<Value, String> {
        compress::breakdown_stored(self, stored).await.map_err(said)
    }

    /// Removes the last turn; how many messages went.
    pub async fn undo_turn(&self, stored: &str) -> Result<i64, String> {
        self.known(stored)?;
        edit::undo_stored(self, stored).await.map_err(said)
    }

    /// Copies the conversation (and its files, when they can be) into a new session; see
    /// `session.branch`.
    pub async fn branch_off(
        self: &Arc<Self>,
        stored: &str,
        name: Option<&str>,
    ) -> Result<Value, String> {
        let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => Some(validate_title(n).map_err(said)?),
            None => None,
        };
        edit::branch_stored(self, stored, name, None, true)
            .await
            .map_err(said)
    }

    /// Answers a question from the conversation, without adding anything to it.
    pub async fn side_answer(&self, stored: &str, question: &str) -> Result<String, String> {
        let who = self
            .store
            .session_owner(&neo_store::SessionId(stored.to_owned()))
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let _slot = side::side_slot(self, &who).map_err(said)?;
        let (model, messages) = side::side_messages(self, stored, question)
            .await
            .map_err(said)?;
        self.agent.complete_text(&model, messages).await
    }

    /// Reads the conversation again for what is worth keeping; see `session.learn`.
    pub async fn learn_from(&self, stored: &str) -> Result<Value, String> {
        learn::learn_stored(self, stored).await.map_err(said)
    }

    /// The rules that apply to the session.
    pub fn policy_of(&self, stored: &str) -> Arc<EffectivePolicy> {
        self.interaction.policies().effective(stored)
    }

    /// The files the agent wrote over, the latest first; `None`: `tools.checkpoints.enabled` is off.
    pub async fn saved_files(&self, stored: &str) -> Result<Option<Vec<Saved>>, String> {
        rollback::saved(self, stored).await
    }

    /// What changed in a file since it was saved as `id`.
    pub async fn saved_diff(&self, stored: &str, id: &str) -> Result<String, String> {
        rollback::saved_diff(self, stored, id).await
    }

    /// Puts a file back as it was saved.
    pub async fn restore_saved(&self, stored: &str, file: &Saved) -> Result<(), String> {
        rollback::put_back(self, &CancellationToken::new(), stored, file).await
    }
}
