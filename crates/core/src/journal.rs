//! The run journal: what a turn was about to do, and what is known to have been done.
//!
//! The history keeps the messages; it cannot tell whether a call whose result is missing ran. The host
//! gives the agent a [`RunJournal`] so that this is written down as it happens:
//!
//! 1. [`RunJournal::intent`]: the calls of a model reply, before any of them runs;
//! 2. [`RunJournal::permits`]: before the approval of a call, to refuse one that must not run again;
//! 3. [`RunJournal::dispatched`]: right before the tool is invoked, after hooks and approval. It is
//!    durable when it returns, and an error means the call is NOT run (fail closed);
//! 4. [`RunJournal::settled`]: once the result row is stored.
//!
//! A call dispatched and never settled has an unknown outcome. The agent never runs a call again by
//! itself. Only the primary agent is journaled: the call of a sub-agent is covered by the parent's
//! `delegate_task` (or `fan_out`) call.

use async_trait::async_trait;
use serde_json::Value;

/// One call of a model reply, as announced before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallIntent {
    pub call_id: String,
    pub name: String,
}

/// How a call ended, as the agent saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallOutcome {
    Succeeded,
    /// The tool answered with an error (or the call was refused before it ran).
    Failed,
    /// The turn stopped while the call was pending or running.
    Interrupted,
}

#[async_trait]
pub trait RunJournal: Send + Sync {
    /// The calls of one reply, stored with their assistant row, before the first one runs.
    async fn intent(&self, session: &str, calls: &[CallIntent]) -> Result<(), String>;

    /// May this call be asked for and run? `Err` (given to the model): no, and no card is shown.
    async fn permits(&self, session: &str, name: &str, args: &Value) -> Result<(), String>;

    /// The tool is about to be invoked with `args` (the ones it receives). `Err`: do not invoke it;
    /// the text is given to the model. No argument is stored, only a digest.
    async fn dispatched(
        &self,
        session: &str,
        call_id: &str,
        name: &str,
        args: &Value,
    ) -> Result<(), String>;

    /// The result row of the call is stored.
    async fn settled(&self, session: &str, call_id: &str, outcome: CallOutcome);
}

/// Whether calling `tool` again cannot change anything outside the conversation: the tools that plan
/// mode allows, which only read. Everything else (commands, writes, MCP tools whatever they claim,
/// delegation) is taken as a side effect.
pub fn replay_safe(tool: &str) -> bool {
    crate::plan_mode::allowed_in_plan(tool) && tool != crate::plan_mode::EXIT_TOOL
}
