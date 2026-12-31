//! The interaction port of a turn: approvals and `clarify` questions asked to
//! the user, implemented by the server (cards over WebSocket).

use std::sync::Arc;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::tool::{ApprovalSpec, Tool, ToolCtx, ToolOutput};

/// The user's answer to an approval card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Run this call only.
    Once,
    /// Run, and approve the same `pattern_key` for the rest of the session.
    Session,
    /// Like `Session` for this process; persisting it is the caller's job.
    Always,
    Deny,
    /// No answer before the timeout; behaves like `Deny`.
    Expired,
    /// Refused by the approval policy without a card (hardline floor, `approvals.deny`, unattended
    /// run with `approvals.cron_mode: deny`): the model is told why, whatever yolo or the mode say.
    Refused(crate::approval::PolicyRefusal),
}

/// One `clarify` question (recorded shape `{qid,question,choices,multi_select}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub qid: String,
    pub question: String,
    pub choices: Vec<String>,
    pub multi_select: bool,
}

/// Asks the user something on behalf of a running turn. Implementations take
/// the session id, so one server-wide instance can serve every session.
#[async_trait::async_trait]
pub trait TurnInteraction: Send + Sync {
    /// The agent DROPS this future when the turn stops (cancel, or the events
    /// consumer is gone): an implementation must withdraw its pending card on
    /// drop (e.g. a guard), not only when `cancel` fires.
    async fn approve(
        &self,
        session: &str,
        spec: &ApprovalSpec,
        cancel: &CancellationToken,
    ) -> ApprovalDecision;
    /// The turn goes on after a tool, which may have given up on a card that still waited. An implementation that takes
    /// something back from the turn while a card waits (its place on the server) gives it again here.
    async fn resume(&self, _session: &str, _cancel: &CancellationToken) {}
    /// One answer per question, in order; `Err` is a tool error for the model.
    async fn clarify(
        &self,
        session: &str,
        questions: Vec<Question>,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, String>;
}

/// A client that cannot answer: every approval is denied, every question fails.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoInteraction;

#[async_trait::async_trait]
impl TurnInteraction for NoInteraction {
    async fn approve(
        &self,
        _session: &str,
        _spec: &ApprovalSpec,
        _cancel: &CancellationToken,
    ) -> ApprovalDecision {
        ApprovalDecision::Deny
    }
    async fn clarify(
        &self,
        _session: &str,
        _questions: Vec<Question>,
        _cancel: &CancellationToken,
    ) -> Result<Vec<String>, String> {
        Err("the attached client cannot answer questions".into())
    }
}

/// Questions per `clarify` call.
pub const MAX_CLARIFY_QUESTIONS: usize = 8;
/// Choices per question.
pub const MAX_CLARIFY_CHOICES: usize = 8;
/// Bytes of one question or choice text.
const MAX_CLARIFY_TEXT: usize = 2048;

/// The internal `clarify` tool (no daemon): asks the user through
/// [`TurnInteraction::clarify`]. Registered by the server.
pub struct ClarifyTool {
    interaction: Arc<dyn TurnInteraction>,
}

impl ClarifyTool {
    pub fn new(interaction: Arc<dyn TurnInteraction>) -> ClarifyTool {
        ClarifyTool { interaction }
    }
}

fn text_field(v: &Value, what: &str) -> Result<String, String> {
    let s = v
        .as_str()
        .ok_or_else(|| format!("`{what}` must be a string"))?;
    if s.is_empty() || s.len() > MAX_CLARIFY_TEXT {
        return Err(format!("`{what}` must be 1..={MAX_CLARIFY_TEXT} bytes"));
    }
    Ok(s.to_string())
}

/// Validates the model's `questions` argument; `qid` defaults to `q<index>`.
fn parse_questions(args: &Value) -> Result<Vec<Question>, String> {
    let list = args["questions"]
        .as_array()
        .ok_or("`questions` must be an array")?;
    if list.is_empty() || list.len() > MAX_CLARIFY_QUESTIONS {
        return Err(format!(
            "`questions` must hold 1..={MAX_CLARIFY_QUESTIONS} questions"
        ));
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, q) in list.iter().enumerate() {
        let question = text_field(&q["question"], "question")?;
        let choices = match &q["choices"] {
            Value::Null => Vec::new(),
            Value::Array(c) if c.len() <= MAX_CLARIFY_CHOICES => c
                .iter()
                .map(|c| text_field(c, "choices[]"))
                .collect::<Result<_, _>>()?,
            _ => {
                return Err(format!(
                    "`choices` must be an array of at most {MAX_CLARIFY_CHOICES} strings"
                ))
            }
        };
        let qid = match &q["qid"] {
            Value::Null => format!("q{i}"),
            v => text_field(v, "qid")?,
        };
        out.push(Question {
            qid,
            question,
            choices,
            multi_select: q["multi_select"].as_bool().unwrap_or(false),
        });
    }
    Ok(out)
}

#[async_trait::async_trait]
impl Tool for ClarifyTool {
    fn name(&self) -> &str {
        "clarify"
    }

    fn schema(&self) -> Value {
        json!({
            "name": "clarify",
            "description": "Ask the user one or more questions and wait for the answers.",
            "parameters": {
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "maxItems": MAX_CLARIFY_QUESTIONS,
                        "items": {
                            "type": "object",
                            "properties": {
                                "qid": {"type": "string"},
                                "question": {"type": "string"},
                                "choices": {"type": "array", "items": {"type": "string"}},
                                "multi_select": {"type": "boolean"}
                            },
                            "required": ["question"]
                        }
                    }
                },
                "required": ["questions"]
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let questions = parse_questions(&args)?;
        let asked: Vec<String> = questions.iter().map(|q| q.question.clone()).collect();
        let answers = self
            .interaction
            .clarify(&ctx.session_id, questions, &ctx.cancel)
            .await?;
        let pairs: Vec<Value> = asked
            .iter()
            .enumerate()
            .map(|(i, q)| json!({"question": q, "answer": answers.get(i)}))
            .collect();
        Ok(ToolOutput {
            content: json!({ "answers": pairs }).to_string(),
            truncated: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_validated_and_bounded() {
        let q = parse_questions(&json!({"questions":[{"question":"a","choices":["x"]}]})).unwrap();
        assert_eq!(
            q,
            [Question {
                qid: "q0".into(),
                question: "a".into(),
                choices: vec!["x".into()],
                multi_select: false
            }]
        );
        let many: Vec<Value> = (0..9).map(|_| json!({"question":"a"})).collect();
        assert!(parse_questions(&json!({ "questions": many })).is_err());
        assert!(parse_questions(&json!({"questions":[]})).is_err());
        assert!(parse_questions(&json!({"questions":[{"question":""}]})).is_err());
        assert!(parse_questions(&json!({"questions":[{"question":"a","choices":"x"}]})).is_err());
        let long = "x".repeat(MAX_CLARIFY_TEXT + 1);
        assert!(parse_questions(&json!({"questions":[{ "question": long }]})).is_err());
    }
}
