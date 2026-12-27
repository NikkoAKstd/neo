//! L'historique durable d'un sous-agent : l'[`EphemeralRepo`] de son tour, doublé d'une copie dans
//! le store (`subagent_history`), d'où `delegate_task` action `continue` le fait repartir après un
//! redémarrage, un échec ou un dépassement de délai.

use std::sync::atomic::{AtomicI64, Ordering};

use neo_core::{
    EphemeralRepo, HistoryMessage, NewHistoryMessage, RepoError, SessionRepo, SessionSnapshot,
};
use serde_json::{json, Value};

/// Le résultat donné à un appel que la coupure a laissé sans réponse.
const LOST_CALL: &str =
    "error: interrupted before this call returned; its effect is unknown, check before redoing it";

pub(super) struct JournalRepo {
    inner: EphemeralRepo,
    store: Option<neo_store::Store>,
    task: String,
    /// Prochain `seq` (0 : les réglages, écrits par le registre).
    seq: AtomicI64,
}

impl JournalRepo {
    pub(super) fn new(
        inner: EphemeralRepo,
        store: Option<neo_store::Store>,
        task: String,
    ) -> JournalRepo {
        JournalRepo {
            inner,
            store,
            task,
            seq: AtomicI64::new(1),
        }
    }
}

#[async_trait::async_trait]
impl SessionRepo for JournalRepo {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        self.inner.session(id).await
    }

    async fn history(&self, id: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        self.inner.history(id).await
    }

    async fn append(&self, id: &str, msg: NewHistoryMessage) -> Result<i64, RepoError> {
        let line = json!({
            "role": msg.role,
            "content": msg.content,
            "tool_calls_json": msg.tool_calls_json,
            "tool_call_id": msg.tool_call_id,
            "interrupted": msg.interrupted,
        })
        .to_string();
        let row = self.inner.append(id, msg).await?;
        if let Some(s) = &self.store {
            let seq = self.seq.fetch_add(1, Ordering::SeqCst);
            // Une écriture ratée ne coûte que la reprise : le tour continue.
            let _ = s.subagent_history_push(&self.task, seq, line).await;
        }
        Ok(row)
    }
}

fn message(role: &str, content: &str, call_id: Option<&str>) -> NewHistoryMessage {
    NewHistoryMessage {
        role: role.into(),
        content: content.into(),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: call_id.map(str::to_owned),
    }
}

/// Les messages stockés, prêts à être rejoués : chaque appel d'outil a son résultat (un provider
/// refuse la requête sinon).
pub(super) fn replayable(lines: &[String]) -> Vec<NewHistoryMessage> {
    let mut out: Vec<NewHistoryMessage> = Vec::new();
    // Les appels de la dernière réponse qui attendent leur résultat.
    let mut open: Vec<String> = Vec::new();
    for v in lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let text = |k: &str| v[k].as_str().map(str::to_owned);
        let Some(role) = text("role") else { continue };
        let call_id = text("tool_call_id");
        if role == "tool" {
            open.retain(|c| Some(c) != call_id.as_ref());
        } else {
            out.extend(open.drain(..).map(|c| message("tool", LOST_CALL, Some(&c))));
        }
        let calls = text("tool_calls_json");
        if let Some(Value::Array(a)) = calls.as_deref().and_then(|c| serde_json::from_str(c).ok()) {
            open = a
                .iter()
                .filter_map(|c| c["id"].as_str().map(str::to_owned))
                .collect();
        }
        let mut m = message(
            &role,
            &text("content").unwrap_or_default(),
            call_id.as_deref(),
        );
        m.tool_calls_json = calls;
        out.push(m);
    }
    out.extend(open.drain(..).map(|c| message("tool", LOST_CALL, Some(&c))));
    out
}

/// The calls with an effect (not read-only) of a stored history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Effects {
    /// Made at all.
    pub any: bool,
    /// Made, and nothing says how it ended.
    pub lost: bool,
}

pub(super) fn effects(lines: &[String]) -> Effects {
    let mut found = Effects::default();
    // The calls with an effect of the last reply that still wait for their result.
    let mut open: Vec<String> = Vec::new();
    for v in lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let id = v["tool_call_id"].as_str();
        if v["role"] == "tool" {
            let waited = open.len();
            open.retain(|c| Some(c.as_str()) != id);
            // A result written by the cut itself says nothing of what the call did.
            found.lost |= v["interrupted"] == true && open.len() < waited;
            continue;
        }
        found.lost |= !open.is_empty();
        open.clear();
        let calls = v["tool_calls_json"]
            .as_str()
            .and_then(|c| serde_json::from_str::<Value>(c).ok());
        for call in calls.iter().filter_map(Value::as_array).flatten() {
            let name = call["function"]["name"].as_str().unwrap_or("");
            if !neo_core::journal::replay_safe(name) {
                found.any = true;
                open.extend(call["id"].as_str().map(str::to_owned));
            }
        }
    }
    found.lost |= !open.is_empty();
    found
}
