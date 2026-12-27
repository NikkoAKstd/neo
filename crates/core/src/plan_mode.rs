//! Mode plan : une session en mode plan explore (lecture seule) et propose un plan avec
//! `exit_plan_mode` ; l'utilisateur l'approuve, et seulement alors les outils qui écrivent ou
//! exécutent redeviennent disponibles. Le mode n'est jamais persisté (comme le yolo) : un
//! redémarrage ramène la session en exécution normale.
//!
//! Ce n'est PAS une approbation d'action : un plan approuvé n'ouvre aucune carte à l'avance, chaque
//! action à risque garde la sienne. C'est un filtre de plus, jamais une permission de plus.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// L'outil par lequel l'agent soumet son plan et demande à sortir du mode plan.
pub const EXIT_TOOL: &str = "exit_plan_mode";

/// Sessions en mode plan au plus (la borne protège la mémoire).
const MAX_SESSIONS: usize = 1000;

/// Outils permis en mode plan : lecture, recherche (`explore` : un sous-agent qui n'a que des outils de
/// lecture), questions, liste de tâches. Tout le reste
/// (`shell_exec`, écriture, `execute_code`, MCP, mémoire, cron, délégation…) est refusé : une
/// commande shell ne peut pas être prouvée sans effet de bord.
const READ_ONLY: [&str; 15] = [
    "code_intel",
    "read_file",
    "list_dir",
    "search_files",
    "explore",
    "web_search",
    "web_fetch",
    "web_extract",
    "vision_analyze",
    "session_search",
    "skill_view",
    "skills_list",
    "tool_search",
    "clarify",
    "todo_list",
];

/// L'outil est-il permis en mode plan ?
pub fn allowed_in_plan(tool: &str) -> bool {
    tool == EXIT_TOOL || READ_ONLY.contains(&tool)
}

/// Le message que voit le modèle quand un appel est refusé en mode plan.
pub fn refusal(tool: &str) -> String {
    format!(
        "error: plan mode is on: `{}` is unavailable because it could change something. Explore with \
         read-only tools ({}), then call `{EXIT_TOOL}` with your plan to ask the user to approve it.",
        tool.chars().take(64).collect::<String>(),
        READ_ONLY[..5].join(", "),
    )
}

/// La consigne ajoutée aux requêtes d'une session en mode plan (jamais stockée).
pub fn note() -> String {
    format!(
        "[Plan mode is ON. You may only read and search: no file is written, no command runs. \
         Explore what you need, then call `{EXIT_TOOL}` with a complete plan in Markdown (goal, files \
         involved, ordered steps, risks). Do not start the work before the user approves the plan.]"
    )
}

/// Les sessions (id stocké) en mode plan. Bon marché à cloner : l'état est partagé.
#[derive(Debug, Clone, Default)]
pub struct PlanModes(Arc<Mutex<HashSet<String>>>);

impl PlanModes {
    pub fn is_on(&self, session: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(session)
    }

    /// Active ou coupe le mode. `false` : trop de sessions en mode plan (rien n'est changé).
    pub fn set(&self, session: &str, on: bool) -> bool {
        let mut g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if on {
            if !g.contains(session) && g.len() >= MAX_SESSIONS {
                return false;
            }
            g.insert(session.to_owned());
        } else {
            g.remove(session);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reading_tools_pass() {
        assert!(allowed_in_plan("read_file"));
        assert!(allowed_in_plan(EXIT_TOOL));
        for t in [
            "shell_exec",
            "write_file",
            "patch_file",
            "execute_code",
            "memory",
            "mcp__x__y",
            "delegate_task",
        ] {
            assert!(!allowed_in_plan(t), "{t}");
        }
    }

    #[test]
    fn the_mode_is_per_session_and_shared_between_clones() {
        let m = PlanModes::default();
        let c = m.clone();
        assert!(!m.is_on("a"));
        assert!(c.set("a", true));
        assert!(m.is_on("a") && !m.is_on("b"));
        c.set("a", false);
        assert!(!m.is_on("a"));
    }

    #[test]
    fn the_set_is_bounded() {
        let m = PlanModes::default();
        for i in 0..MAX_SESSIONS {
            assert!(m.set(&i.to_string(), true));
        }
        assert!(!m.set("extra", true));
        assert!(m.set("0", true));
        assert!(m.set("0", false));
        assert!(m.set("extra", true));
    }
}
