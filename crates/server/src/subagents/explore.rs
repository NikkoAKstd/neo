//! `explore {question, where?}` : un sous-agent en lecture seule fouille les fichiers du dossier de la
//! session et seule sa réponse revient, dans le même tour. Tout ce qu'il a lu pour la trouver reste hors
//! de la conversation, qui sinon le relirait à chaque appel au modèle suivant.
//!
//! C'est un sous-agent ordinaire (mêmes bornes, même suivi à l'écran, `delegation.max_children`,
//! `routing.delegation` pour son modèle), avec l'agent intégré [`built_in`]. Un fichier
//! `<home>/agents/explore.md` le remplace : autre consigne, autre modèle, autres outils de sous-agent.

use std::path::PathBuf;
use std::sync::Arc;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use super::agents::AgentDef;
use super::{Group, SubagentRegistry, SubagentStatus, TaskSpec};

pub const TOOL_NAME: &str = "explore";
/// Tours d'outils d'une exploration : assez pour chercher puis lire, pas pour tout parcourir.
const MAX_ROUNDS: usize = 25;
const ROLE: &str = "You answer ONE question about the files of this project for another agent, which will \
act on your answer without opening what you opened. You only read. Search first; on a long file, ask \
read_file for its outline, then for the symbol or the lines you need.\n\
Reply with the answer and nothing else: what it is, where it is (`path:line` for every claim), and the few \
lines of code that matter, quoted exactly. Say what you looked for and did not find, and what you are not \
sure of. No account of your steps, no whole files. 400 words at most.";

/// L'agent `explore`, quand aucun fichier ne le définit.
pub(super) fn built_in(name: &str) -> Option<AgentDef> {
    (name == TOOL_NAME).then(|| AgentDef {
        name: TOOL_NAME.into(),
        description: "Answers a question about the files, read only".into(),
        toolsets: Some(vec!["read".into()]),
        model: None,
        max_rounds: Some(MAX_ROUNDS),
        prompt: ROLE.into(),
        path: PathBuf::new(),
    })
}

pub struct ExploreTool {
    registry: Arc<SubagentRegistry>,
}

impl ExploreTool {
    pub fn new(registry: Arc<SubagentRegistry>) -> ExploreTool {
        ExploreTool { registry }
    }
}

/// Le tour s'arrête (l'appel est abandonné) : l'exploration aussi.
struct StopOnDrop<'a> {
    registry: &'a SubagentRegistry,
    parent: &'a str,
    id: &'a str,
}

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        // Sans effet sur un sous-agent terminé.
        self.registry.interrupt(self.parent, self.id);
    }
}

#[async_trait::async_trait]
impl Tool for ExploreTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        json!({
            "name": TOOL_NAME,
            "description": "Ask a read-only sub-agent a question about the files here and get back only \
                its answer, with `path:line` references: what it read to find it does not fill your \
                context. Use it when the answer takes several searches and files (where something is \
                done, how a feature works, what uses it). Do not use it for a file or a symbol you can \
                already name (read_file, search_files), nor instead of reading the lines you are about \
                to change.",
            "parameters": {
                "type": "object",
                "properties": {
                    "question": {
                        "type": "string",
                        "description": "One self-contained question: the sub-agent sees nothing of this conversation."
                    },
                    "where": {
                        "type": "string",
                        "description": "Optional: folders, files or names to start from."
                    }
                },
                "required": ["question"]
            }
        })
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let question = args["question"]
            .as_str()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .ok_or("`question` must be a non-empty string")?;
        let start = match &args["where"] {
            Value::Null => None,
            Value::String(s) if s.trim().is_empty() => None,
            Value::String(s) => Some(format!("Start from: {}", s.trim())),
            _ => return Err("`where` must be a string".into()),
        };
        let task = TaskSpec {
            worktree: false,
            agent: Some(TOOL_NAME.into()),
            goal: question.to_owned(),
            context: start,
            schema: None,
            toolsets: None,
        };
        let group = Group {
            delegation_id: format!("explore_{}", super::random_hex(4)),
            first_index: 0,
            task_count: 1,
            fan_out: None,
            max_rounds: None,
            timeout: None,
        };
        let launched = self
            .registry
            .launch(&ctx.session_id, vec![task], None, group)
            .await
            .map_err(|e| e.to_string())?;
        let _hold = launched.hold;
        let _stop = StopOnDrop {
            registry: &self.registry,
            parent: &ctx.session_id,
            id: &launched.ids[0].0,
        };
        let handle = launched
            .handles
            .into_iter()
            .next()
            .ok_or("nothing started")?;
        let r = handle
            .await
            .map_err(|_| "the exploration stopped on an internal error")?;
        if r.status != SubagentStatus::Completed || r.summary.trim().is_empty() {
            return Err(format!(
                "the exploration gave no answer ({}): look yourself, or ask a narrower question",
                if r.summary.trim().is_empty() {
                    r.status.as_str()
                } else {
                    r.summary.trim()
                }
            ));
        }
        Ok(ToolOutput {
            content: r.summary,
            truncated: false,
        })
    }
}
