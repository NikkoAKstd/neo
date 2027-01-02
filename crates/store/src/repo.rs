//! Implements the agent's persistence port (`neo_core::SessionRepo`) on `Store`.

use neo_core::{
    FrozenTool, HistoryMessage, NewHistoryMessage, RepoError, SessionRepo, SessionSnapshot,
    StoredUsage, UsageUpdate,
};

use crate::{NewMessage, Role, SessionId, Store, StoreError};

fn map_err(e: StoreError) -> RepoError {
    match e {
        StoreError::NotFound(_) => RepoError::NotFound,
        StoreError::TooLarge { .. } => RepoError::TooLarge,
        other => RepoError::Other(other.to_string()),
    }
}

/// The tool names frozen in a session's `tools_json` (a JSON array of
/// strings). Anything else means no tools: fail closed.
fn tool_names(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

/// The dynamic tools frozen in a session's `mcp_tools_json` (a JSON array of
/// `{definition, provider_key}`). Anything else means none: fail closed.
fn frozen_tools(json: &str) -> Vec<FrozenTool> {
    serde_json::from_str(json).unwrap_or_else(|e| {
        eprintln!("neo-store: unreadable mcp_tools_json, no dynamic tools: {e}");
        Vec::new()
    })
}

#[async_trait::async_trait]
impl SessionRepo for Store {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        let rec = self
            .get_session(&SessionId(id.to_string()))
            .await
            .map_err(map_err)?;
        let reasoning_effort = self
            .session_reasoning_effort(&rec.id)
            .await
            .map_err(map_err)?;
        let fast = self.session_fast(&rec.id).await.map_err(map_err)?;
        let fan_out = self.session_fan_out(&rec.id).await.map_err(map_err)?;
        Ok(SessionSnapshot {
            id: rec.id.0,
            model: rec.model,
            system_prompt: rec.system_prompt,
            tools: Some(tool_names(&rec.tools_json)),
            extra_tools: frozen_tools(&rec.mcp_tools_json),
            reasoning_effort,
            fast,
            fan_out,
        })
    }

    async fn history(&self, id: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        let sid = SessionId(id.to_string());
        // Distinguish an unknown session from an empty one.
        self.get_session(&sid).await.map_err(map_err)?;
        let msgs = self.load_messages(&sid).await.map_err(map_err)?;
        Ok(msgs
            .into_iter()
            .map(|m| HistoryMessage {
                role: m.role.as_str().to_string(),
                content: m.model_content().into_owned(),
                interrupted: m.interrupted,
                display_kind: m.display_kind,
                tool_calls_json: m.tool_calls_json,
                tool_call_id: m.tool_call_id,
            })
            .collect())
    }

    async fn append(&self, id: &str, msg: NewHistoryMessage) -> Result<i64, RepoError> {
        let role = Role::parse(&msg.role)
            .ok_or_else(|| RepoError::Other(format!("unknown role {:?}", msg.role)))?;
        self.append_message(
            &SessionId(id.to_string()),
            NewMessage {
                role,
                content: msg.content,
                tool_calls_json: msg.tool_calls_json,
                tool_call_id: msg.tool_call_id,
                interrupted: msg.interrupted,
                display_kind: msg.display_kind,
            },
        )
        .await
        .map(|m| m.id)
        .map_err(map_err)
    }

    async fn compact_before(
        &self,
        id: &str,
        keep_from: usize,
        summary: String,
    ) -> Result<usize, RepoError> {
        Store::compact_before(self, &SessionId(id.to_string()), keep_from, summary)
            .await
            .map(|n| usize::try_from(n).unwrap_or(0))
            .map_err(map_err)
    }

    async fn prune_results(&self, id: &str, rows: &[usize]) -> Result<usize, RepoError> {
        Store::prune_tool_results(self, &SessionId(id.to_string()), rows)
            .await
            .map_err(map_err)
    }

    async fn usage_state(&self, id: &str) -> Result<Option<StoredUsage>, RepoError> {
        let u = self
            .session_usage(&SessionId(id.to_string()))
            .await
            .map_err(map_err)?;
        Ok(Some(StoredUsage {
            input: u.input,
            output: u.output,
            calls: u.calls,
            compressions: u.compressions,
            last_prompt: u.last_prompt,
            last_completion: u.last_completion,
            anchor_rows: u.anchor_rows.and_then(|r| usize::try_from(r).ok()),
        }))
    }

    async fn record_usage(&self, id: &str, usage: UsageUpdate) -> Result<(), RepoError> {
        if usage.own_key {
            let spent = crate::usage::Spent {
                input: usage.prompt,
                output: usage.completion,
                cached: usage.cached,
                cost_nusd: usage.cost_nusd,
            };
            self.own_key_ledger_add(&SessionId(id.to_string()), usage.model.as_deref(), spent)
                .await
                .map_err(map_err)?;
        }
        self.record_session_usage_as(
            &SessionId(id.to_string()),
            usage.model.as_deref(),
            usage.tier.as_deref(),
            usage.prompt,
            usage.completion,
            usage.cost_nusd,
            usage.cached,
            usage.anchor_rows as u64,
        )
        .await
        .map_err(map_err)
    }
}
