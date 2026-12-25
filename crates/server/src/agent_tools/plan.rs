//! `exit_plan_mode` : l'agent soumet son plan, l'utilisateur l'approuve (carte `clarify`), et le mode
//! plan de la session s'éteint. Voir `neo_core::plan_mode`.

use std::sync::Arc;

use neo_core::plan_mode::EXIT_TOOL;
use neo_core::{ApprovalSpec, Question, Tool, ToolCtx, ToolOutput, TurnInteraction};
use serde_json::{json, Value};

use super::AgentLink;

pub const TOOL_NAME: &str = EXIT_TOOL;
/// `qid` de la carte ; la réponse « approve » est la seule qui ouvre l'exécution.
pub const PLAN_QID: &str = "plan_mode";
pub const APPROVE: &str = "approve";
pub const KEEP_PLANNING: &str = "keep planning";
/// Plus long plan montré sur la carte (le modèle est prié de rester bref ; le surplus est coupé).
const MAX_PLAN_CHARS: usize = 20_000;
/// Plus long commentaire qui revient au modèle.
const MAX_COMMENT_CHARS: usize = 1000;

pub struct ExitPlanModeTool {
    link: Arc<AgentLink>,
    interaction: Arc<dyn TurnInteraction>,
}

impl ExitPlanModeTool {
    pub fn new(link: Arc<AgentLink>, interaction: Arc<dyn TurnInteraction>) -> ExitPlanModeTool {
        ExitPlanModeTool { link, interaction }
    }
}

/// Ce que l'utilisateur a répondu à la carte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Approve,
    /// Rester en mode plan, avec ce commentaire (peut être vide).
    Revise(String),
}

pub fn parse_decision(answer: &str) -> Decision {
    let a = answer.trim();
    if a.eq_ignore_ascii_case(APPROVE) {
        return Decision::Approve;
    }
    if a.eq_ignore_ascii_case(KEEP_PLANNING) {
        return Decision::Revise(String::new());
    }
    Decision::Revise(a.chars().take(MAX_COMMENT_CHARS).collect())
}

#[async_trait::async_trait]
impl Tool for ExitPlanModeTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Only in plan mode: submit your plan to the user and ask to leave plan \
                mode. Call it once you have explored enough, with a complete plan in Markdown (goal, \
                files involved, ordered steps, risks). If the user approves, the write and execute \
                tools become available again; otherwise you stay in plan mode and get their comment.",
            "parameters": {
                "type": "object",
                "properties": {
                    "plan": {"type": "string", "description": "The plan, in Markdown."}
                },
                "required": ["plan"]
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        // La carte du plan est la demande : approuver un plan n'approuve aucune action.
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let plan = args
            .get("plan")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or("invalid arguments: `plan` must be a non-empty string")?;
        let agent = self
            .link
            .agent()
            .ok_or("the agent is not available to leave plan mode")?;
        let modes = agent.plan_modes();
        if !modes.is_on(&ctx.session_id) {
            return Err("plan mode is not on for this session: there is nothing to leave".into());
        }
        let shown: String = plan.chars().take(MAX_PLAN_CHARS).collect();
        let q = Question {
            qid: PLAN_QID.into(),
            question: format!("Plan to approve:\n\n{shown}"),
            choices: vec![APPROVE.into(), KEEP_PLANNING.into()],
            multi_select: false,
        };
        let answers = self
            .interaction
            .clarify(&ctx.session_id, vec![q], &ctx.cancel)
            .await
            .map_err(|e| format!("the plan could not be submitted ({e}); plan mode stays on"))?;
        match parse_decision(answers.first().map(String::as_str).unwrap_or("")) {
            Decision::Approve => {
                modes.set(&ctx.session_id, false);
                Ok(ToolOutput {
                    content: json!({
                        "approved": true,
                        "note": "The user approved the plan. Plan mode is off: carry it out now. \
                                 Risky actions still ask for their own approval."
                    })
                    .to_string(),
                    truncated: false,
                })
            }
            Decision::Revise(comment) => Ok(ToolOutput {
                content: json!({
                    "approved": false,
                    "comment": comment,
                    "note": "The user did not approve. Plan mode stays on: revise the plan and submit it again."
                })
                .to_string(),
                truncated: false,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_approve_word_opens_the_execution() {
        assert_eq!(parse_decision(" Approve "), Decision::Approve);
        assert_eq!(
            parse_decision("keep planning"),
            Decision::Revise(String::new())
        );
        assert_eq!(
            parse_decision("add a rollback step"),
            Decision::Revise("add a rollback step".into())
        );
        assert_eq!(parse_decision(""), Decision::Revise(String::new()));
    }
}
