//! `--input-format stream-json` : une session pilotée par un script. Chaque ligne de stdin est un
//! objet JSON ; les réponses sortent en `stream-json` sur stdout (événements, puis un objet
//! `result` par message).
//!
//! Entrée : `{"type":"user","text":"…"}` (un tour, les suivants attendent), `{"type":"interrupt"}`
//! (annule le tour en cours), `{"type":"approval_response","id":"a1","decision":"once|session|always|deny"}`
//! et `{"type":"clarify_response","id":"c1","answers":["…"]}` (réponses aux cartes, qui sortent en
//! `approval_request` / `clarify_request`). Une carte sans réponse au bout de `approval_timeout_s`
//! est refusée. La fin de stdin termine la session après le tour en cours.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::{ApprovalDecision, ApprovalSpec, Question, TurnInteraction};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::bridge::Pending;
use crate::chat::Chat;
use crate::json_out::put_line;
use crate::render::{put, Sink};
use crate::Result;

/// Attente d'une réponse à une carte.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(300);
/// Plus longue ligne d'entrée acceptée.
const MAX_LINE: usize = 1 << 20;

/// Les cartes d'approbation et `clarify` posées au script plutôt qu'au terminal.
pub struct StreamFront {
    out: Sink,
    pending: Pending,
    timeout: Duration,
}

impl StreamFront {
    pub fn new(out: Sink) -> StreamFront {
        StreamFront {
            out,
            pending: Pending::default(),
            timeout: ANSWER_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> StreamFront {
        self.timeout = timeout;
        self
    }
}

/// `once` / `session` / `always` ; le reste (et ce que la carte n'offre pas) : refus.
pub fn decision(word: &str, spec: &ApprovalSpec) -> ApprovalDecision {
    match word.trim().to_lowercase().as_str() {
        "once" | "allow" | "yes" => ApprovalDecision::Once,
        "session" if spec.allow_session => ApprovalDecision::Session,
        "always" if spec.allow_permanent => ApprovalDecision::Always,
        _ => ApprovalDecision::Deny,
    }
}

#[async_trait::async_trait]
impl TurnInteraction for StreamFront {
    async fn approve(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        let Some((id, rx)) = self.pending.open("a") else {
            return ApprovalDecision::Deny;
        };
        put_line(
            &self.out,
            &json!({
                "type": "approval_request", "id": id, "session_id": session,
                "command": spec.command, "description": spec.description,
                "allow_session": spec.allow_session, "allow_permanent": spec.allow_permanent
            }),
        );
        let answer = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            _ = tokio::time::sleep(self.timeout) => {
                self.pending.close(&id);
                return ApprovalDecision::Expired;
            }
            a = rx => a.ok(),
        };
        self.pending.close(&id);
        match answer {
            Some(v) => decision(v.as_str().unwrap_or(""), spec),
            None => ApprovalDecision::Deny,
        }
    }

    async fn clarify(
        &self,
        session: &str,
        questions: Vec<Question>,
        cancel: &CancellationToken,
    ) -> std::result::Result<Vec<String>, String> {
        let Some((id, rx)) = self.pending.open("c") else {
            return Err("too many open questions".into());
        };
        let qs: Vec<Value> = questions
            .iter()
            .map(|q| json!({"qid": q.qid, "question": q.question, "choices": q.choices, "multi_select": q.multi_select}))
            .collect();
        put_line(
            &self.out,
            &json!({"type": "clarify_request", "id": id, "session_id": session, "questions": qs}),
        );
        let answer = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err("the turn was interrupted".to_owned()),
            _ = tokio::time::sleep(self.timeout) => Err("the client did not answer in time".to_owned()),
            a = rx => a.map_err(|_| "the client did not answer".to_owned()),
        };
        self.pending.close(&id);
        let v = answer?;
        let list = v
            .as_array()
            .ok_or("the answer must be a list of strings")?
            .iter()
            .map(|a| a.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or("the answer must be a list of strings")?;
        if list.len() != questions.len() {
            return Err("one answer per question is needed".into());
        }
        Ok(list)
    }
}

/// Un message d'entrée, une fois lu.
#[derive(Debug, PartialEq)]
enum Msg {
    User(String),
    Interrupt,
    Approval(String, String),
    Clarify(String, Value),
}

fn parse(line: &str) -> std::result::Result<Msg, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("not JSON: {e}"))?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    match v.get("type").and_then(Value::as_str) {
        Some("user") => match s("text")
            .or_else(|| s("message"))
            .filter(|t| !t.trim().is_empty())
        {
            Some(t) => Ok(Msg::User(t)),
            None => Err("a `user` message needs a non-empty `text`".into()),
        },
        Some("interrupt") => Ok(Msg::Interrupt),
        Some("approval_response") => match (s("id"), s("decision")) {
            (Some(i), Some(d)) => Ok(Msg::Approval(i, d)),
            _ => Err("`approval_response` needs `id` and `decision`".into()),
        },
        Some("clarify_response") => match (s("id"), v.get("answers")) {
            (Some(i), Some(a)) => Ok(Msg::Clarify(i, a.clone())),
            _ => Err("`clarify_response` needs `id` and `answers`".into()),
        },
        Some(other) => Err(format!(
            "unknown message type {:?}",
            other.chars().take(30).collect::<String>()
        )),
        None => Err("missing `type`".into()),
    }
}

/// Lit stdin jusqu'à sa fin ; chaque `user` donne un tour (en série), les réponses aux cartes et
/// l'interruption agissent aussitôt, même pendant un tour.
pub async fn run(
    chat: &mut Chat,
    schema: Option<&Value>,
    input: impl AsyncBufRead + Unpin + Send + 'static,
    front: Arc<StreamFront>,
    err: &Sink,
) -> Result<u8> {
    let (tx, mut rx) = mpsc::channel::<String>(32);
    let current: Arc<Mutex<CancellationToken>> = Arc::default();
    let reader_current = current.clone();
    let reader_front = front.clone();
    let out = front.out.clone();
    let reader = tokio::spawn(async move {
        let mut lines = input.lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim().is_empty() {
                continue;
            }
            if line.len() > MAX_LINE {
                put_line(
                    &out,
                    &json!({"type": "error", "message": "input line too long"}),
                );
                continue;
            }
            match parse(&line) {
                Ok(Msg::User(t)) => {
                    if tx.send(t).await.is_err() {
                        break;
                    }
                }
                Ok(Msg::Interrupt) => reader_current
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .cancel(),
                Ok(Msg::Approval(id, d)) => {
                    reader_front.pending.resolve(&id, Value::String(d));
                }
                Ok(Msg::Clarify(id, a)) => {
                    reader_front.pending.resolve(&id, a);
                }
                Err(e) => put_line(&out, &json!({"type": "error", "message": e})),
            }
        }
    });
    while let Some(text) = rx.recv().await {
        let cancel = CancellationToken::new();
        *current.lock().unwrap_or_else(|p| p.into_inner()) = cancel.clone();
        if let Err(e) =
            crate::cmd::run_json_turn(chat, &text, schema, &front.out, err, cancel).await
        {
            put_line(
                &front.out,
                &json!({"type": "error", "message": e.to_string()}),
            );
            put(err, &format!("neo: {e}\n"));
        }
    }
    reader.abort();
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_lines_are_checked() {
        assert_eq!(
            parse(r#"{"type":"user","text":"hi"}"#),
            Ok(Msg::User("hi".into()))
        );
        assert_eq!(parse(r#"{"type":"interrupt"}"#), Ok(Msg::Interrupt));
        assert_eq!(
            parse(r#"{"type":"approval_response","id":"a1","decision":"once"}"#),
            Ok(Msg::Approval("a1".into(), "once".into()))
        );
        for bad in [
            "nope",
            r#"{"text":"x"}"#,
            r#"{"type":"user","text":"  "}"#,
            r#"{"type":"approval_response","id":"a1"}"#,
            r#"{"type":"rocket"}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_decision_never_exceeds_what_the_card_offers() {
        let spec = ApprovalSpec {
            command: "x".into(),
            description: String::new(),
            pattern_key: "k".into(),
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        };
        assert_eq!(decision("once", &spec), ApprovalDecision::Once);
        assert_eq!(decision("always", &spec), ApprovalDecision::Deny);
        assert_eq!(decision("???", &spec), ApprovalDecision::Deny);
    }
}
