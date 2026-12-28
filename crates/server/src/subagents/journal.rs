//! L'historique durable d'un sous-agent : l'[`EphemeralRepo`] de son tour, doublé d'une copie dans
//! le store (`subagent_history`), d'où `delegate_task` action `continue` le fait repartir après un
//! redémarrage, un échec ou un dépassement de délai.

use std::sync::atomic::{AtomicI64, Ordering};

use neo_core::{
    EphemeralRepo, HistoryMessage, NewHistoryMessage, RepoError, SessionRepo, SessionSnapshot,
};
use serde_json::{json, Value};

use crate::clock::now_secs_f64;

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
            "at": now_secs_f64(),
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

/// What a sub-agent did, for the person who follows it.
#[derive(Debug, Default)]
pub struct Steps {
    /// Changes when the work starts again from nothing (`delegation.fallback`).
    pub epoch: String,
    /// `{kind: "text"|"told", text}` or `{kind: "tool", id, name, args, status, content?, seconds?}`, where
    /// `status` is `running`, `done` or `lost` (cut before its result).
    pub steps: Vec<Value>,
}

/// The stored messages as steps: what it wrote, what it was told on the way, and each tool call with its
/// result. The objective itself is not a step.
pub(super) fn steps(lines: &[String], running: bool) -> Steps {
    let mut out = Steps::default();
    let mut waiting: std::collections::HashMap<String, (usize, f64)> = Default::default();
    let mut told_the_goal = false;
    for v in lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let Some(role) = v["role"].as_str() else {
            continue;
        };
        let (text, at) = (v["content"].as_str().unwrap_or(""), v["at"].as_f64());
        if out.epoch.is_empty() {
            out.epoch = at.map_or_else(|| "0".into(), |t| format!("{t:.3}"));
        }
        match role {
            "tool" => {
                let id = v["tool_call_id"].as_str().unwrap_or("");
                if let Some((i, since)) = waiting.remove(id) {
                    let lost = v["interrupted"] == true;
                    out.steps[i]["status"] = json!(if lost { "lost" } else { "done" });
                    out.steps[i]["content"] = json!(text);
                    if let Some(s) = at.map(|t| t - since).filter(|s| since > 0.0 && *s >= 0.0) {
                        out.steps[i]["seconds"] = json!((s * 10.0).round() / 10.0);
                    }
                }
            }
            "user" if !told_the_goal => told_the_goal = true,
            _ => {
                if !text.trim().is_empty() {
                    let kind = if role == "user" { "told" } else { "text" };
                    out.steps.push(json!({"kind": kind, "text": text}));
                }
                let calls = v["tool_calls_json"]
                    .as_str()
                    .and_then(|c| serde_json::from_str::<Value>(c).ok());
                for call in calls.iter().filter_map(Value::as_array).flatten() {
                    let id = call["id"].as_str().unwrap_or("");
                    let args = call["function"]["arguments"].as_str().unwrap_or("");
                    waiting.insert(id.to_owned(), (out.steps.len(), at.unwrap_or(0.0)));
                    out.steps.push(json!({
                        "kind": "tool",
                        "id": id,
                        "name": call["function"]["name"],
                        "args": serde_json::from_str::<Value>(args).unwrap_or_else(|_| json!(args)),
                        "status": if running { "running" } else { "lost" },
                    }));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_pair_each_call_with_its_result() {
        let call = |id: &str, name: &str, args: &str| json!({"id": id, "function": {"name": name, "arguments": args}});
        let said = |text: &str, calls: Value, at: f64| json!({"role": "assistant", "content": text, "tool_calls_json": calls.to_string(), "at": at});
        let lines: Vec<String> = [
            json!({"toolsets": null}),
            json!({"role": "user", "content": "the goal", "at": 100.0}),
            said(
                "I look.",
                json!([
                    call("a", "read_file", r#"{"path":"x"}"#),
                    call("b", "shell_exec", "{oops")
                ]),
                101.0,
            ),
            json!({"role": "tool", "content": "the file", "tool_call_id": "a", "at": 103.5}),
            json!({"role": "user", "content": "hurry", "at": 104.0}),
        ]
        .iter()
        .map(Value::to_string)
        .collect();
        let s = steps(&lines, true);
        assert_eq!(s.epoch, "100.000");
        let kinds: Vec<&str> = s.steps.iter().filter_map(|x| x["kind"].as_str()).collect();
        assert_eq!(kinds, ["text", "tool", "tool", "told"]);
        assert_eq!(s.steps[1]["args"]["path"], "x");
        assert_eq!(s.steps[1]["content"], "the file");
        assert_eq!(
            (&s.steps[1]["status"], &s.steps[1]["seconds"]),
            (&json!("done"), &json!(2.5))
        );
        // Arguments that are no JSON are shown as they are; a call without a result still runs.
        assert_eq!(
            (&s.steps[2]["args"], &s.steps[2]["status"]),
            (&json!("{oops"), &json!("running"))
        );
        // Nothing runs any more in a task that is over.
        assert_eq!(steps(&lines, false).steps[2]["status"], "lost");
    }
}
