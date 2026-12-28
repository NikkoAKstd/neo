//! Tâches de sous-agents (table `subagent_tasks`) : état durable d'une tâche déléguée.

use crate::sql::{params, OptionalExtension};

use crate::sessions::now_ms;
use crate::{Result, Store};

/// Lignes gardées au plus (les plus anciennes terminées sautent).
pub const MAX_SUBAGENT_TASKS: usize = 500;
/// Seules les tâches les plus récentes gardent leur historique (chacun peut peser plusieurs Mio).
const MAX_SUBAGENT_HISTORIES: usize = 50;
/// Les historiques des sous-agents d'une session supprimée partent avec elle (`?1` : la session).
pub(crate) const DROP_HISTORY_OF_PARENT: &str = "DELETE FROM subagent_history WHERE task_id IN \
     (SELECT id FROM subagent_tasks WHERE parent = ?1)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentTaskRow {
    pub id: String,
    pub parent: String,
    pub delegation_id: String,
    pub task_index: i64,
    pub goal: String,
    /// `running`, `completed`, `failed`, `error`, `timeout`, `interrupted`.
    pub status: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub summary: String,
    pub schema: Option<String>,
    pub structured: Option<String>,
    pub structured_error: Option<String>,
    pub tool_count: i64,
}

const COLS: &str = "id, parent, delegation_id, task_index, goal, status, started_at, ended_at, \
                    summary, schema, structured, structured_error, tool_count";

fn row(r: &crate::sql::Row<'_>) -> crate::sql::Result<SubagentTaskRow> {
    Ok(SubagentTaskRow {
        id: r.get(0)?,
        parent: r.get(1)?,
        delegation_id: r.get(2)?,
        task_index: r.get(3)?,
        goal: r.get(4)?,
        status: r.get(5)?,
        started_at: r.get(6)?,
        ended_at: r.get(7)?,
        summary: r.get(8)?,
        schema: r.get(9)?,
        structured: r.get(10)?,
        structured_error: r.get(11)?,
        tool_count: r.get(12)?,
    })
}

impl Store {
    /// Enregistre une tâche qui démarre (`running`).
    pub async fn subagent_task_start(&self, t: SubagentTaskRow) -> Result<()> {
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO subagent_tasks (id, parent, delegation_id, task_index, goal, \
                 status, started_at, summary, schema, tool_count) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 'running', ?6, '', ?7, 0) \
                 ON CONFLICT(id) DO UPDATE SET parent = excluded.parent, delegation_id = excluded.delegation_id, \
                 task_index = excluded.task_index, goal = excluded.goal, status = excluded.status, \
                 started_at = excluded.started_at, summary = excluded.summary, schema = excluded.schema, \
                 tool_count = excluded.tool_count",
                params![t.id, t.parent, t.delegation_id, t.task_index, t.goal, now_ms(), t.schema],
            )?;
            conn.execute(
                "DELETE FROM subagent_tasks WHERE status != 'running' AND id IN \
                 (SELECT id FROM subagent_tasks WHERE status != 'running' \
                  ORDER BY started_at DESC LIMIT -1 OFFSET ?1)",
                [MAX_SUBAGENT_TASKS as i64],
            )?;
            conn.execute(
                "DELETE FROM subagent_history WHERE task_id NOT IN \
                 (SELECT id FROM subagent_tasks ORDER BY started_at DESC LIMIT ?1)",
                [MAX_SUBAGENT_HISTORIES as i64],
            )?;
            Ok(())
        })
        .await
    }

    /// Termine une tâche : statut, résumé, JSON structuré validé (ou la raison de son absence).
    pub async fn subagent_task_finish(
        &self,
        id: &str,
        status: &str,
        summary: &str,
        structured: Option<String>,
        structured_error: Option<String>,
        tool_count: i64,
    ) -> Result<()> {
        let (id, status, summary) = (id.to_owned(), status.to_owned(), summary.to_owned());
        self.write(move |conn| {
            conn.execute(
                "UPDATE subagent_tasks SET status = ?2, ended_at = ?3, summary = ?4, \
                 structured = ?5, structured_error = ?6, tool_count = ?7 WHERE id = ?1",
                params![
                    id,
                    status,
                    now_ms(),
                    summary,
                    structured,
                    structured_error,
                    tool_count
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Une tâche DE ce parent (une tâche d'une autre session n'existe pas).
    pub async fn subagent_task_get(
        &self,
        parent: &str,
        id: &str,
    ) -> Result<Option<SubagentTaskRow>> {
        let (parent, id) = (parent.to_owned(), id.to_owned());
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {COLS} FROM subagent_tasks WHERE id = ?1 AND parent = ?2"),
                    params![id, parent],
                    row,
                )
                .optional()?)
        })
        .await
    }

    /// Les tâches d'un parent (ou d'une délégation), les plus récentes d'abord, `limit` au plus.
    pub async fn subagent_tasks_of(
        &self,
        parent: &str,
        delegation_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<SubagentTaskRow>> {
        let (parent, d) = (parent.to_owned(), delegation_id.map(str::to_owned));
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {COLS} FROM subagent_tasks WHERE parent = ?1 \
                 AND (?2 IS NULL OR delegation_id = ?2) \
                 ORDER BY started_at DESC, task_index ASC LIMIT ?3"
            ))?;
            let rows = st
                .query_map(params![parent, d, limit.min(100)], row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Ajoute une ligne à l'historique d'une tâche (voir la migration 0083).
    pub async fn subagent_history_push(
        &self,
        task_id: &str,
        seq: i64,
        message: String,
    ) -> Result<()> {
        let task_id = task_id.to_owned();
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO subagent_history (task_id, seq, message) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(task_id, seq) DO UPDATE SET message = excluded.message",
                params![task_id, seq, message],
            )?;
            Ok(())
        })
        .await
    }

    /// L'historique d'une tâche, dans l'ordre (vide : rien à reprendre).
    pub async fn subagent_history(&self, task_id: &str) -> Result<Vec<String>> {
        let task_id = task_id.to_owned();
        self.read(move |conn| {
            let mut q = conn
                .prepare("SELECT message FROM subagent_history WHERE task_id = ?1 ORDER BY seq")?;
            let rows = q.query_map(params![task_id], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The history to resume a task from: empty once it completed (its summary is its result; the lines
    /// stay for whoever wants to see what it did).
    pub async fn subagent_history_unfinished(&self, task_id: &str) -> Result<Vec<String>> {
        let id = task_id.to_owned();
        let done = self
            .read(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT 1 FROM subagent_tasks WHERE id = ?1 AND status = 'completed'",
                        params![id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some())
            })
            .await?;
        if done {
            return Ok(Vec::new());
        }
        self.subagent_history(task_id).await
    }

    /// Retire les lignes d'une tâche à partir de `from` (0 : tout).
    pub async fn subagent_history_truncate(&self, task_id: &str, from: i64) -> Result<()> {
        let task_id = task_id.to_owned();
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM subagent_history WHERE task_id = ?1 AND seq >= ?2",
                params![task_id, from],
            )?;
            Ok(())
        })
        .await
    }

    /// The results of these tasks are owed to `parent`, until [`Store::subagent_owed_clear`].
    pub async fn subagent_owe(&self, parent: &str, tasks: Vec<String>) -> Result<()> {
        let parent = parent.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            for id in &tasks {
                tx.execute(
                    "INSERT INTO subagent_owed (task_id, parent) VALUES (?1, ?2) \
                     ON CONFLICT(task_id) DO NOTHING",
                    params![id, parent],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The conversation has the results of these tasks, or nobody waits for them any more.
    pub async fn subagent_owed_clear(&self, tasks: Vec<String>) -> Result<()> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            for id in &tasks {
                tx.execute("DELETE FROM subagent_owed WHERE task_id = ?1", params![id])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The tasks whose results are still owed, by delegation and in order. Those of a deleted conversation are
    /// forgotten.
    pub async fn subagent_owed(&self) -> Result<Vec<SubagentTaskRow>> {
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM subagent_owed WHERE parent NOT IN (SELECT id FROM sessions) \
                 OR task_id NOT IN (SELECT id FROM subagent_tasks)",
                [],
            )?;
            let mut st = conn.prepare(&format!(
                "SELECT {COLS} FROM subagent_tasks WHERE id IN (SELECT task_id FROM subagent_owed) \
                 ORDER BY delegation_id, task_index"
            ))?;
            let rows = st.query_map([], row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Au démarrage du serveur : toute tâche `running` est `interrupted` (son processus n'existe
    /// plus ; elle n'est JAMAIS relancée). Rend le nombre de tâches marquées.
    pub async fn subagent_tasks_interrupt_running(&self) -> Result<usize> {
        self.write(move |conn| {
            Ok(conn.execute(
                "UPDATE subagent_tasks SET status = 'interrupted', ended_at = ?1, \
                 summary = 'the server restarted while this subagent was running; it was not restarted \
                 (resume it with delegate_task action=continue)' \
                 WHERE status = 'running'",
                [now_ms()],
            )?)
        })
        .await
    }
}
