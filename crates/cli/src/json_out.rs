//! Sortie lisible par une machine (`--output-format json|stream-json`) : stdout ne reçoit que du
//! JSON (un objet final, ou une ligne par événement), stderr garde les notes.

use neo_core::AgentEvent;
use serde_json::{json, Value};

use crate::render::{put, Sink};

/// Format de sortie d'une requête unique (`-q`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum OutputFormat {
    /// La réponse en clair (par défaut).
    #[default]
    Text,
    /// Un seul objet JSON à la fin du tour.
    Json,
    /// Une ligne JSON par événement, puis l'objet final.
    #[value(name = "stream-json")]
    StreamJson,
}

/// Format de l'entrée : `stream-json` lit des messages JSON, un par ligne, sur stdin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum InputFormat {
    #[default]
    Text,
    #[value(name = "stream-json")]
    StreamJson,
}

impl OutputFormat {
    pub fn is_json(self) -> bool {
        self != OutputFormat::Text
    }
}

/// Un événement du noyau en JSON (`type` en minuscules, champs à plat).
pub fn event_json(ev: &AgentEvent) -> Value {
    match ev {
        AgentEvent::MessageStart => json!({"type": "message_start"}),
        AgentEvent::MessageDelta(t) => json!({"type": "message_delta", "text": t}),
        AgentEvent::ReasoningDelta(t) => json!({"type": "reasoning_delta", "text": t}),
        AgentEvent::ToolGenerating { name } => json!({"type": "tool_generating", "name": name}),
        AgentEvent::ToolStart {
            tool_id,
            name,
            args,
        } => {
            json!({"type": "tool_start", "id": tool_id, "name": name, "args": args})
        }
        AgentEvent::ToolProgress { tool_id, chunk } => {
            json!({"type": "tool_progress", "id": tool_id, "chunk": chunk})
        }
        AgentEvent::ToolComplete {
            tool_id,
            name,
            duration_s,
            result,
            error,
            ..
        } => json!({
            "type": "tool_complete", "id": tool_id, "name": name,
            "duration_s": duration_s, "result": result, "error": error
        }),
        AgentEvent::MessageComplete { text, usage, cut } => {
            let mut v = json!({
                "type": "message_complete", "text": text, "usage": usage_json(*usage)
            });
            if *cut {
                v["finish_reason"] = json!("length");
            }
            v
        }
        AgentEvent::RateLimited {
            retry_in_s,
            attempt,
            max,
            reason,
        } => json!({
            "type": "rate_limited", "retry_in_s": retry_in_s, "attempt": attempt, "max": max,
            "reason": reason
        }),
        AgentEvent::Compacting => json!({"type": "compacting"}),
        AgentEvent::Compacted {
            removed,
            before_tokens,
            after_tokens,
        } => json!({
            "type": "compacted", "removed": removed,
            "before_tokens": before_tokens, "after_tokens": after_tokens
        }),
        AgentEvent::CompactionFailed => json!({"type": "compaction_failed"}),
        AgentEvent::Routed {
            tier,
            effort,
            model,
            fallback,
        } => {
            json!({"type": "routed", "tier": tier, "effort": effort, "model": model, "fallback": fallback})
        }
        AgentEvent::ModelFallback { from, to, reason } => {
            json!({"type": "model_fallback", "from": from, "to": to, "reason": reason})
        }
        AgentEvent::Interrupted => json!({"type": "interrupted"}),
        AgentEvent::Error(e) => json!({"type": "error", "message": e}),
    }
}

pub fn usage_json(usage: Option<(u32, u32)>) -> Value {
    match usage {
        Some((p, c)) => json!({"prompt_tokens": p, "completion_tokens": c}),
        None => Value::Null,
    }
}

/// Écrit une ligne JSON sur `sink`.
pub fn put_line(sink: &Sink, v: &Value) {
    put(sink, &format!("{v}\n"));
}

/// Ce que le rendu JSON retient d'un tour, pour l'objet final.
#[derive(Debug, Default)]
pub struct Collected {
    pub text: String,
    pub usage: Option<(u32, u32)>,
    /// Part des tokens d'entrée relue du cache du provider.
    pub cached: u32,
    pub tool_calls: u32,
    pub tool_errors: u32,
    pub error: Option<String>,
    pub interrupted: bool,
    /// The reply is incomplete: the model reached its output limit.
    pub cut: bool,
}

pub struct JsonRenderer {
    out: Sink,
    stream: bool,
    pub got: Collected,
}

impl JsonRenderer {
    pub fn new(out: Sink, format: OutputFormat) -> JsonRenderer {
        JsonRenderer {
            out,
            stream: format == OutputFormat::StreamJson,
            got: Collected::default(),
        }
    }

    pub fn init(&self, session_id: &str) {
        if self.stream {
            put_line(
                &self.out,
                &json!({"type": "init", "session_id": session_id}),
            );
        }
    }

    pub fn handle(&mut self, ev: AgentEvent) {
        match &ev {
            AgentEvent::MessageComplete { text, usage, cut } => {
                self.got.text = text.clone();
                self.got.usage = *usage;
                self.got.cut = *cut;
            }
            AgentEvent::ToolComplete { error, .. } => {
                self.got.tool_calls += 1;
                if *error {
                    self.got.tool_errors += 1;
                }
            }
            AgentEvent::Interrupted => self.got.interrupted = true,
            AgentEvent::Error(e) => self.got.error = Some(e.clone()),
            _ => {}
        }
        if self.stream {
            put_line(&self.out, &event_json(&ev));
        }
    }
}

/// L'objet final (`type: "result"`), commun à `json` et `stream-json`.
pub fn result_json(
    session_id: &str,
    subtype: &str,
    got: &Collected,
    duration_ms: u128,
    structured: Option<Value>,
) -> Value {
    let mut v = json!({
        "type": "result",
        "subtype": subtype,
        "is_error": subtype != "success",
        "session_id": session_id,
        "result": got.text,
        "usage": usage_json(got.usage),
        "tool_calls": got.tool_calls,
        "tool_errors": got.tool_errors,
        "duration_ms": duration_ms as u64,
    });
    if got.cut {
        v["finish_reason"] = json!("length");
    }
    if let Some(e) = &got.error {
        v["error"] = json!(e);
    }
    if let Some(s) = structured {
        v["structured_output"] = s;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_flat_tagged_objects() {
        let v = event_json(&AgentEvent::MessageDelta("hi".into()));
        assert_eq!(v, json!({"type": "message_delta", "text": "hi"}));
        let v = event_json(&AgentEvent::MessageComplete {
            text: "ok".into(),
            usage: Some((3, 4)),
            cut: false,
        });
        assert_eq!(v["usage"]["completion_tokens"], 4);
        assert!(v.get("finish_reason").is_none());
        let v = event_json(&AgentEvent::MessageComplete {
            text: "o".into(),
            usage: None,
            cut: true,
        });
        assert_eq!(v["finish_reason"], "length");
    }

    #[test]
    fn result_marks_errors_and_carries_structured_output() {
        let got = Collected {
            text: "{\"a\":1}".into(),
            ..Default::default()
        };
        let ok = result_json("s1", "success", &got, 12, Some(json!({"a": 1})));
        assert_eq!(ok["is_error"], false);
        assert_eq!(ok["structured_output"]["a"], 1);
        let bad = result_json("s1", "schema_mismatch", &got, 12, None);
        assert_eq!(bad["is_error"], true);
        assert!(ok.get("finish_reason").is_none());
        let cut = Collected { cut: true, ..got };
        let v = result_json("s1", "success", &cut, 12, None);
        assert_eq!(v["finish_reason"], "length");
    }
}
