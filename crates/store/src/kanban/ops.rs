//! Kanban : ce dont la boucle des workers, les diagnostics, les pièces jointes et l'import/export
//! ont besoin au-delà des règles de vie d'une tâche (`super`).
//!
//! Un run est « courant » tant que la tâche est `running` et que sa ligne de `kanban_runs` est vivante
//! (`running` ou `waiting_approval`). Toute fin de run passe par une méthode qui vérifie qu'il est
//! encore courant : un worker dont la tâche a été reprise (`reclaim`), terminée par l'utilisateur ou
//! par un de ses propres outils ne peut donc rien écraser (le résultat est `None`, rien n'est écrit).

use super::{
    clear_worker, emit, get_task_in, link_in, now_s, open_parents, opt, run_from_row,
    set_status_in, setting, task_from_row, text, KanbanComment, KanbanEvent, KanbanRun, KanbanTask,
    StatusChange, LIVE_RUN, RUN_SELECT, TASK_SELECT,
};
use crate::sql::{params, Connection, OptionalExtension, TransactionBehavior};
use crate::{Result, Store, StoreError};
use serde_json::{json, Value};

const MAX_ERROR: usize = 500;
const MAX_ASSIGNEE: usize = 100;
/// Tâches (non terminées) examinées par les diagnostics d'un tableau.
const MAX_DIAG_TASKS: usize = 500;
/// Événements lus par tâche pour les diagnostics.
const DIAG_EVENTS: u32 = 60;
const MAX_CHILDREN: usize = 20;

fn invalid(m: impl Into<String>) -> StoreError {
    StoreError::InvalidContent(m.into())
}

fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Ce que prend le worker d'une tâche : la tâche passée `running` et son run.
#[derive(Debug, Clone)]
pub struct KanbanClaim {
    pub task: KanbanTask,
    pub run: KanbanRun,
}

/// Suite donnée à l'échec d'un run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureVerdict {
    /// La tâche est remise `ready` (`failures` échecs de suite).
    Retry { failures: i64 },
    /// La limite est atteinte : la tâche est `blocked`.
    GaveUp { failures: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KanbanAttachment {
    pub id: i64,
    pub task_id: String,
    pub filename: String,
    pub stored_name: String,
    pub content_type: Option<String>,
    pub size: i64,
    pub uploaded_by: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct KanbanStats {
    pub by_status: Vec<(String, i64)>,
    pub by_assignee: Vec<(String, Vec<(String, i64)>)>,
    pub oldest_ready_age_seconds: Option<i64>,
    pub now: i64,
}

/// Une tâche fille proposée par le décomposeur (`parents` : indices dans la liste).
#[derive(Debug, Clone, Default)]
pub struct NewKanbanChild {
    pub title: String,
    pub body: Option<String>,
    pub assignee: Option<String>,
    pub parents: Vec<usize>,
}

/// Une tâche avec ce qu'il faut aux diagnostics.
#[derive(Debug, Clone)]
pub struct KanbanDiagInput {
    pub task: KanbanTask,
    pub events: Vec<KanbanEvent>,
    pub runs: Vec<KanbanRun>,
    /// Parents that are neither done nor archived.
    pub open_parents: Vec<String>,
}

fn attachment_from_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<KanbanAttachment> {
    Ok(KanbanAttachment {
        id: r.get(0)?,
        task_id: r.get(1)?,
        filename: r.get(2)?,
        stored_name: r.get(3)?,
        content_type: r.get(4)?,
        size: r.get(5)?,
        uploaded_by: r.get(6)?,
        created_at: r.get(7)?,
    })
}

const ATTACHMENT_SELECT: &str =
    "SELECT id, task_id, filename, stored_name, content_type, size, uploaded_by, \
    created_at FROM kanban_attachments";

/// Le run `run_id` est-il le run vivant de la tâche (elle-même `running`) ?
fn is_current(conn: &Connection, task: &str, run_id: i64) -> Result<bool> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT 1 FROM kanban_runs r JOIN kanban_tasks t ON t.id = r.task_id \
                 WHERE r.id = ?1 AND r.task_id = ?2 AND t.status = 'running' AND r.{LIVE_RUN}"
            ),
            params![run_id, task],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn fresh_task_id(conn: &Connection) -> Result<String> {
    for _ in 0..16 {
        let hex: String = conn.query_row("SELECT lower(hex(randomblob(4)))", [], |r| r.get(0))?;
        let cand = format!("t_{hex}");
        let taken = conn
            .query_row(
                "SELECT 1 FROM kanban_tasks WHERE id = ?1",
                params![cand],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !taken {
            return Ok(cand);
        }
    }
    Err(StoreError::Conflict("no free task id".into()))
}

/// Retour à `ready` (ou `todo` si un parent est ouvert) d'une tâche dont le worker disparaît.
fn requeue(conn: &Connection, t: &KanbanTask, outcome: &str, reason: &str) -> Result<()> {
    clear_worker(conn, &t.id, outcome, None, Some(reason))?;
    let status = if open_parents(conn, &t.id)?.is_empty() {
        "ready"
    } else {
        "todo"
    };
    conn.execute(
        "UPDATE kanban_tasks SET status = ?2, updated_at = ?3 WHERE id = ?1",
        params![t.id, status, now_s()],
    )?;
    emit(
        conn,
        &t.board,
        Some(&t.id),
        "reclaimed",
        Some(json!({"reason": reason, "outcome": outcome})),
        None,
    )?;
    Ok(())
}

impl Store {
    // ----------------------------------------------------------- dispatcher

    /// Tâches `ready` des tableaux vivants, les plus prioritaires puis les plus anciennes d'abord.
    pub async fn kanban_ready(&self, limit: u32) -> Result<Vec<KanbanTask>> {
        self.read(move |conn| {
            let sql = format!(
                "{TASK_SELECT} JOIN kanban_boards b ON b.slug = t.board \
                 WHERE t.status = 'ready' AND b.archived = 0 \
                 ORDER BY t.priority DESC, t.created_at, t.id LIMIT {limit}"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], task_from_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Tâches d'un statut sur les tableaux vivants (le tri de `kanban_ready`).
    pub async fn kanban_with_status(&self, status: &str, limit: u32) -> Result<Vec<KanbanTask>> {
        let status = status.to_owned();
        self.read(move |conn| {
            let sql = format!(
                "{TASK_SELECT} JOIN kanban_boards b ON b.slug = t.board \
                 WHERE t.status = ?1 AND b.archived = 0 \
                 ORDER BY t.priority DESC, t.created_at, t.id LIMIT {limit}"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![status], task_from_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Prend une tâche `ready` : elle passe `running` et un run s'ouvre. `None` si elle n'est plus
    /// prenable (déjà prise, plus `ready`, parent rouvert).
    pub async fn kanban_claim(&self, id: &str, profile: &str) -> Result<Option<KanbanClaim>> {
        let (id, profile) = (id.to_owned(), profile.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            if t.status != "ready" || !open_parents(&tx, &id)?.is_empty() {
                return Ok(None);
            }
            let now = now_s();
            tx.execute(
                "UPDATE kanban_tasks SET status = 'running', started_at = ?2, updated_at = ?2, \
                   last_heartbeat_at = ?2, worker_session = NULL, block_reason = NULL WHERE id = ?1",
                params![id, now],
            )?;
            tx.execute(
                "INSERT INTO kanban_runs (task_id, profile, status, started_at, last_heartbeat_at) \
                 VALUES (?1, ?2, 'running', ?3, ?3)",
                params![id, profile, now],
            )?;
            let run_id = tx.last_insert_rowid();
            emit(
                &tx,
                &t.board,
                Some(&id),
                "claimed",
                Some(json!({"profile": profile})),
                Some(run_id),
            )?;
            let task = get_task_in(&tx, &id)?;
            let run = tx.query_row(
                &format!("{RUN_SELECT} WHERE id = ?1"),
                params![run_id],
                run_from_row,
            )?;
            tx.commit()?;
            Ok(Some(KanbanClaim { task, run }))
        })
        .await
    }

    /// Rattache la session du worker au run courant (et la marque `source = 'kanban'`).
    pub async fn kanban_bind_session(&self, id: &str, run_id: i64, session: &str) -> Result<bool> {
        let (id, session) = (id.to_owned(), session.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !is_current(&tx, &id, run_id)? {
                return Ok(false);
            }
            let t = get_task_in(&tx, &id)?;
            tx.execute(
                "UPDATE kanban_tasks SET worker_session = ?2 WHERE id = ?1",
                params![id, session],
            )?;
            tx.execute(
                "UPDATE kanban_runs SET session_id = ?2 WHERE id = ?1",
                params![run_id, session],
            )?;
            // The worker works for the owner of the task.
            tx.execute(
                "UPDATE sessions SET source = 'kanban', owner = ?2, team_read = ?3 WHERE id = ?1",
                params![
                    session,
                    t.owner,
                    crate::cron::team_read(t.owner.as_deref(), &t.results)
                ],
            )?;
            emit(
                &tx,
                &t.board,
                Some(&id),
                "spawned",
                Some(json!({"session": session})),
                Some(run_id),
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Battement de cœur du run courant (`run_id` : celui du worker ; `None` : n'importe lequel).
    /// `note` (ou `event`) écrit un événement `heartbeat`. `false` : la tâche n'est plus au worker.
    pub async fn kanban_heartbeat(
        &self,
        id: &str,
        run_id: Option<i64>,
        note: Option<&str>,
        event: bool,
    ) -> Result<bool> {
        let (id, note) = (id.to_owned(), note.map(|n| cut(n, 500)));
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            let run: Option<i64> = tx
                .query_row(
                    &format!(
                        "SELECT id FROM kanban_runs WHERE task_id = ?1 AND {LIVE_RUN} ORDER BY id DESC LIMIT 1"
                    ),
                    params![id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(run) = run.filter(|r| t.status == "running" && run_id.is_none_or(|w| w == *r))
            else {
                return Ok(false);
            };
            let now = now_s();
            tx.execute(
                "UPDATE kanban_tasks SET last_heartbeat_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            tx.execute(
                "UPDATE kanban_runs SET last_heartbeat_at = ?2 WHERE id = ?1",
                params![run, now],
            )?;
            if event || note.is_some() {
                emit(
                    &tx,
                    &t.board,
                    Some(&id),
                    "heartbeat",
                    note.map(|n| json!({"note": n})),
                    Some(run),
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Termine le run courant en passant la tâche à `to` (`done`, `blocked`, `review`, `scheduled`).
    /// `None` : le run n'est plus courant, rien n'a été écrit. Un refus des règles (`done` avec un
    /// parent ouvert) est l'erreur habituelle.
    pub async fn kanban_end_run_as(
        &self,
        id: &str,
        run_id: i64,
        to: &str,
        ch: StatusChange,
    ) -> Result<Option<KanbanTask>> {
        let (id, to) = (id.to_owned(), to.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !is_current(&tx, &id, run_id)? {
                return Ok(None);
            }
            set_status_in(&tx, &id, &to, &ch)?;
            let t = get_task_in(&tx, &id)?;
            tx.commit()?;
            Ok(Some(t))
        })
        .await
    }

    /// Enregistre l'échec du run courant. En dessous de `limit` échecs de suite la tâche redevient
    /// `ready` ; à `limit` elle est `blocked` (événement `gave_up`). `None` : run plus courant.
    pub async fn kanban_fail_run(
        &self,
        id: &str,
        run_id: i64,
        outcome: &str,
        error: &str,
        limit: i64,
    ) -> Result<Option<FailureVerdict>> {
        let (id, outcome, error) = (id.to_owned(), outcome.to_owned(), cut(error, MAX_ERROR));
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !is_current(&tx, &id, run_id)? {
                return Ok(None);
            }
            let t = get_task_in(&tx, &id)?;
            let failures = t.consecutive_failures + 1;
            let now = now_s();
            tx.execute(
                "UPDATE kanban_tasks SET worker_session = NULL, last_heartbeat_at = NULL, \
                   consecutive_failures = ?2, last_failure_error = ?3, updated_at = ?4 WHERE id = ?1",
                params![id, failures, error, now],
            )?;
            tx.execute(
                "UPDATE kanban_runs SET status = 'ended', outcome = ?2, error = ?3, ended_at = ?4 WHERE id = ?1",
                params![run_id, outcome, error, now],
            )?;
            let verdict = if failures >= limit {
                tx.execute(
                    "UPDATE kanban_tasks SET status = 'blocked', block_reason = ?2 WHERE id = ?1",
                    params![id, cut(&format!("gave up after {failures} failures: {error}"), MAX_ERROR)],
                )?;
                emit(
                    &tx,
                    &t.board,
                    Some(&id),
                    "gave_up",
                    Some(json!({"failures": failures, "limit": limit, "error": error, "trigger_outcome": outcome})),
                    Some(run_id),
                )?;
                FailureVerdict::GaveUp { failures }
            } else {
                let status = if open_parents(&tx, &id)?.is_empty() { "ready" } else { "todo" };
                tx.execute(
                    "UPDATE kanban_tasks SET status = ?2 WHERE id = ?1",
                    params![id, status],
                )?;
                emit(
                    &tx,
                    &t.board,
                    Some(&id),
                    &outcome,
                    Some(json!({"error": error, "failures": failures, "retry_status": status})),
                    Some(run_id),
                )?;
                FailureVerdict::Retry { failures }
            };
            tx.commit()?;
            Ok(Some(verdict))
        })
        .await
    }

    /// Rend la tâche sans compter un échec (arrêt du serveur…) : retour à `ready`, run `interrupted`.
    pub async fn kanban_release_run(&self, id: &str, run_id: i64, reason: &str) -> Result<bool> {
        let (id, reason) = (id.to_owned(), cut(reason, MAX_ERROR));
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !is_current(&tx, &id, run_id)? {
                return Ok(false);
            }
            let t = get_task_in(&tx, &id)?;
            requeue(&tx, &t, "interrupted", &reason)?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Reprise au démarrage : les tâches `running` dont aucun worker n'existe (hors `keep`) repartent
    /// `ready`, leur run est `interrupted`, sans compter un échec. Les runs vivants d'une tâche qui
    /// n'est plus `running` sont fermés. Rend les identifiants des tâches reprises.
    pub async fn kanban_recover_orphans(
        &self,
        reason: &str,
        keep: &[String],
    ) -> Result<Vec<String>> {
        let (reason, keep) = (cut(reason, MAX_ERROR), keep.to_vec());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let running: Vec<KanbanTask> = {
                let mut stmt = tx.prepare(&format!("{TASK_SELECT} WHERE t.status = 'running'"))?;
                let rows = stmt.query_map([], task_from_row)?;
                rows.collect::<crate::sql::Result<_>>()?
            };
            let mut out = Vec::new();
            for t in running {
                if keep.contains(&t.id) {
                    continue;
                }
                requeue(&tx, &t, "interrupted", &reason)?;
                out.push(t.id);
            }
            tx.execute(
                &format!(
                    "UPDATE kanban_runs SET status = 'ended', outcome = COALESCE(outcome, 'interrupted'), \
                       error = COALESCE(error, ?1), ended_at = ?2 \
                     WHERE {LIVE_RUN} AND task_id NOT IN (SELECT id FROM kanban_tasks WHERE status = 'running')"
                ),
                params![reason, now_s()],
            )?;
            tx.commit()?;
            Ok(out)
        })
        .await
    }

    /// Passe le run courant en attente d'une approbation (ou le remet en marche).
    pub async fn kanban_run_waiting(&self, run_id: i64, waiting: bool) -> Result<()> {
        self.write(move |conn| {
            conn.execute(
                "UPDATE kanban_runs SET status = ?2 WHERE id = ?1 AND status IN ('running','waiting_approval')",
                params![run_id, if waiting { "waiting_approval" } else { "running" }],
            )?;
            Ok(())
        })
        .await
    }

    /// The live run of a task, if any.
    pub async fn kanban_current_run(&self, task: &str) -> Result<Option<KanbanRun>> {
        let task = task.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!(
                        "{RUN_SELECT} WHERE task_id = ?1 AND {LIVE_RUN} ORDER BY id DESC LIMIT 1"
                    ),
                    params![task],
                    run_from_row,
                )
                .optional()?)
        })
        .await
    }

    /// Structured handoff facts of a run (`metadata`), at most 16 KiB of JSON.
    pub async fn kanban_set_run_metadata(&self, run_id: i64, metadata: Value) -> Result<()> {
        let text = metadata.to_string();
        if text.len() > 16 * 1024 {
            return Err(invalid("metadata is too large"));
        }
        self.write(move |conn| {
            conn.execute(
                "UPDATE kanban_runs SET metadata = ?2 WHERE id = ?1",
                params![run_id, text],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn kanban_run(&self, run_id: i64) -> Result<KanbanRun> {
        self.read(move |conn| {
            conn.query_row(
                &format!("{RUN_SELECT} WHERE id = ?1"),
                params![run_id],
                run_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("run {run_id}")))
        })
        .await
    }

    /// La tâche dont `session` est la session de worker (outils d'agent).
    pub async fn kanban_task_of_session(&self, session: &str) -> Result<Option<KanbanTask>> {
        let session = session.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!("{TASK_SELECT} WHERE t.worker_session = ?1 AND t.status = 'running'"),
                    params![session],
                    task_from_row,
                )
                .optional()?)
        })
        .await
    }

    /// Les runs vivants dont la tâche est `running`, avec leur tâche (`board` : un seul tableau).
    pub async fn kanban_active_runs(
        &self,
        board: Option<&str>,
    ) -> Result<Vec<(KanbanRun, KanbanTask)>> {
        let board = board.map(str::to_owned);
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "{RUN_SELECT} WHERE {LIVE_RUN} AND task_id IN \
                   (SELECT id FROM kanban_tasks WHERE status = 'running' AND (?1 IS NULL OR board = ?1)) \
                 ORDER BY started_at, id"
            ))?;
            let runs: Vec<KanbanRun> = stmt
                .query_map(params![board], run_from_row)?
                .collect::<crate::sql::Result<_>>()?;
            let mut out = Vec::new();
            for r in runs {
                let t = get_task_in(conn, &r.task_id)?;
                out.push((r, t));
            }
            Ok(out)
        })
        .await
    }

    /// Passe une tâche `triage`/`todo`… à un assignee (sans règle de statut), pour la boucle qui
    /// remplit l'assignee par défaut. `false` : déjà assignée ou plus `ready`.
    pub async fn kanban_fill_assignee(&self, id: &str, assignee: &str) -> Result<bool> {
        let (id, assignee) = (id.to_owned(), assignee.trim().to_owned());
        text("assignee", &assignee, MAX_ASSIGNEE)?;
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            if t.assignee.is_some() || t.status != "ready" || assignee.is_empty() {
                return Ok(false);
            }
            tx.execute(
                "UPDATE kanban_tasks SET assignee = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, assignee, now_s()],
            )?;
            emit(
                &tx,
                &t.board,
                Some(&id),
                "assigned",
                Some(json!({"assignee": assignee, "default": true})),
                None,
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    // ---------------------------------------------------- triage (LLM) steps

    /// Remplace titre, corps et (si donné) assignee d'une tâche `triage` et la passe `todo`
    /// (`ready` si aucun parent n'est ouvert et que `auto_promote_children` le permet).
    /// `false` : elle n'est pas (ou plus) en triage.
    pub async fn kanban_specify(
        &self,
        id: &str,
        title: Option<String>,
        body: Option<String>,
        assignee: Option<String>,
        author: &str,
    ) -> Result<bool> {
        if title.as_deref().is_some_and(|t| t.trim().is_empty()) {
            return Err(invalid("title cannot be blank"));
        }
        let (id, author) = (id.to_owned(), author.trim().to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            if t.status != "triage" {
                return Ok(false);
            }
            let mut changed: Vec<&str> = Vec::new();
            if let Some(title) = title.filter(|n| n.trim() != t.title) {
                text("title", &title, 500)?;
                tx.execute("UPDATE kanban_tasks SET title = ?2 WHERE id = ?1", params![id, title.trim()])?;
                changed.push("title");
            }
            if let Some(body) = body.filter(|b| Some(b.as_str()) != t.body.as_deref()) {
                text("body", &body, 64 * 1024)?;
                tx.execute("UPDATE kanban_tasks SET body = ?2 WHERE id = ?1", params![id, body])?;
                changed.push("body");
            }
            if let Some(a) = opt(&assignee).filter(|a| Some(a) != t.assignee.as_ref()) {
                text("assignee", &a, MAX_ASSIGNEE)?;
                tx.execute("UPDATE kanban_tasks SET assignee = ?2 WHERE id = ?1", params![id, a])?;
                changed.push("assignee");
            }
            let now = now_s();
            let promote = setting(&tx, "auto_promote_children")?.as_deref() != Some("0")
                && open_parents(&tx, &id)?.is_empty();
            let status = if promote { "ready" } else { "todo" };
            tx.execute(
                "UPDATE kanban_tasks SET status = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, status, now],
            )?;
            if !changed.is_empty() && !author.is_empty() {
                tx.execute(
                    "INSERT INTO kanban_comments (task_id, author, body, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![id, author, format!("Specified \u{2014} updated {} and promoted to {status}.", changed.join(", ")), now],
                )?;
            }
            emit(
                &tx,
                &t.board,
                Some(&id),
                "specified",
                Some(json!({"changed_fields": changed, "status": status})),
                None,
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Éclate une tâche `triage` en un graphe de filles (créées `todo`, liées entre elles puis sous
    /// la racine, qui passe `todo` et attend la fin du graphe). `None` : pas en triage ou déjà
    /// décomposée. Atomique : un graphe invalide (cycle, indice hors liste) n'écrit rien.
    pub async fn kanban_decompose(
        &self,
        id: &str,
        root_assignee: Option<String>,
        children: Vec<NewKanbanChild>,
        author: &str,
        auto_promote: bool,
    ) -> Result<Option<Vec<String>>> {
        if children.is_empty() || children.len() > MAX_CHILDREN {
            return Err(invalid(format!(
                "between 1 and {MAX_CHILDREN} children are expected"
            )));
        }
        validate_graph(&children)?;
        let (id, author) = (id.to_owned(), author.trim().to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let root = get_task_in(&tx, &id)?;
            let done: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM kanban_events WHERE task_id = ?1 AND kind = 'decomposed')",
                params![id],
                |r| r.get(0),
            )?;
            if root.status != "triage" || done {
                return Ok(None);
            }
            let now = now_s();
            let mut ids = Vec::new();
            for c in &children {
                let title = c.title.trim();
                if title.is_empty() {
                    return Err(invalid("a child has no title"));
                }
                text("title", title, 500)?;
                if let Some(b) = &c.body {
                    text("body", b, 64 * 1024)?;
                }
                let cid = fresh_task_id(&tx)?;
                tx.execute(
                    "INSERT INTO kanban_tasks (id, board, title, body, status, assignee, tenant, created_by, \
                       created_at, updated_at, workspace_kind, workspace_path, owner, results) \
                     VALUES (?1,?2,?3,?4,'todo',?5,?6,?7,?8,?8,?9,?10,?11,?12)",
                    params![
                        cid, root.board, title, c.body.as_deref().filter(|b| !b.trim().is_empty()),
                        opt(&c.assignee), root.tenant, if author.is_empty() { "decomposer" } else { &author },
                        now, root.workspace_kind, root.workspace_path, root.owner, root.results
                    ],
                )?;
                emit(&tx, &root.board, Some(&cid), "created", Some(json!({"status": "todo", "from_decompose_of": id})), None)?;
                ids.push(cid);
            }
            for (i, c) in children.iter().enumerate() {
                for p in &c.parents {
                    link_in(&tx, &ids[*p], &ids[i])?;
                }
            }
            for cid in &ids {
                link_in(&tx, cid, &id)?;
            }
            if let Some(a) = opt(&root_assignee) {
                text("assignee", &a, MAX_ASSIGNEE)?;
                tx.execute("UPDATE kanban_tasks SET assignee = ?2 WHERE id = ?1", params![id, a])?;
            }
            tx.execute(
                "UPDATE kanban_tasks SET status = 'todo', updated_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            if !author.is_empty() {
                tx.execute(
                    "INSERT INTO kanban_comments (task_id, author, body, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![id, author, format!("Decomposed into {}. Root will wake when all children complete.", ids.join(", ")), now],
                )?;
            }
            emit(&tx, &root.board, Some(&id), "decomposed", Some(json!({"child_ids": ids})), None)?;
            if auto_promote {
                for cid in &ids {
                    if open_parents(&tx, cid)?.is_empty() {
                        tx.execute(
                            "UPDATE kanban_tasks SET status = 'ready', updated_at = ?2 WHERE id = ?1",
                            params![cid, now],
                        )?;
                        emit(&tx, &root.board, Some(cid), "promoted", None, None)?;
                    }
                }
            }
            tx.commit()?;
            Ok(Some(ids))
        })
        .await
    }

    // ------------------------------------------------------------ attachments

    pub async fn kanban_attachments(&self, task: &str) -> Result<Vec<KanbanAttachment>> {
        let task = task.to_owned();
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "{ATTACHMENT_SELECT} WHERE task_id = ?1 ORDER BY id"
            ))?;
            let rows = stmt.query_map(params![task], attachment_from_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    pub async fn kanban_attachment(&self, id: i64) -> Result<KanbanAttachment> {
        self.read(move |conn| {
            conn.query_row(
                &format!("{ATTACHMENT_SELECT} WHERE id = ?1"),
                params![id],
                attachment_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("attachment {id}")))
        })
        .await
    }

    /// Enregistre une pièce jointe dont les octets sont déjà écrits sous `stored_name`.
    pub async fn kanban_add_attachment(
        &self,
        task: &str,
        filename: &str,
        stored_name: &str,
        content_type: Option<&str>,
        size: i64,
        uploaded_by: &str,
    ) -> Result<KanbanAttachment> {
        let (task, filename, stored) =
            (task.to_owned(), filename.to_owned(), stored_name.to_owned());
        let (ctype, by) = (
            content_type.map(|c| cut(c, 200)),
            cut(uploaded_by.trim(), MAX_ASSIGNEE),
        );
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &task)?;
            tx.execute(
                "INSERT INTO kanban_attachments (task_id, filename, stored_name, content_type, size, uploaded_by, created_at) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![task, filename, stored, ctype, size, by, now_s()],
            )?;
            let id = tx.last_insert_rowid();
            emit(&tx, &t.board, Some(&task), "attached", Some(json!({"filename": filename})), None)?;
            let a = tx.query_row(&format!("{ATTACHMENT_SELECT} WHERE id = ?1"), params![id], attachment_from_row)?;
            tx.commit()?;
            Ok(a)
        })
        .await
    }

    /// Supprime la ligne d'une pièce jointe ; rend ce qu'elle décrivait (l'appelant efface le fichier).
    pub async fn kanban_delete_attachment(&self, id: i64) -> Result<KanbanAttachment> {
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let a = tx
                .query_row(
                    &format!("{ATTACHMENT_SELECT} WHERE id = ?1"),
                    params![id],
                    attachment_from_row,
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound(format!("attachment {id}")))?;
            tx.execute("DELETE FROM kanban_attachments WHERE id = ?1", params![id])?;
            if let Ok(t) = get_task_in(&tx, &a.task_id) {
                emit(
                    &tx,
                    &t.board,
                    Some(&a.task_id),
                    "attachment_removed",
                    Some(json!({"filename": a.filename})),
                    None,
                )?;
            }
            tx.commit()?;
            Ok(a)
        })
        .await
    }

    // ------------------------------------------------- stats, runs, diagnostics

    pub async fn kanban_stats(&self, board: &str) -> Result<KanbanStats> {
        let board = board.to_owned();
        self.read(move |conn| {
            let by_status = {
                let mut s = conn.prepare(
                    "SELECT status, COUNT(*) FROM kanban_tasks WHERE board = ?1 AND status <> 'archived' \
                     GROUP BY status ORDER BY status",
                )?;
                let rows = s.query_map(params![board], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<crate::sql::Result<Vec<(String, i64)>>>()?
            };
            let mut by_assignee: Vec<(String, Vec<(String, i64)>)> = Vec::new();
            {
                let mut s = conn.prepare(
                    "SELECT assignee, status, COUNT(*) FROM kanban_tasks \
                     WHERE board = ?1 AND status <> 'archived' AND assignee IS NOT NULL \
                     GROUP BY assignee, status ORDER BY assignee, status",
                )?;
                let rows = s.query_map(params![board], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                })?;
                for row in rows {
                    let (a, st, n) = row?;
                    match by_assignee.last_mut() {
                        Some((last, v)) if *last == a => v.push((st, n)),
                        _ => by_assignee.push((a, vec![(st, n)])),
                    }
                }
            }
            let now = now_s();
            let oldest: Option<i64> = conn.query_row(
                "SELECT MIN(created_at) FROM kanban_tasks WHERE board = ?1 AND status = 'ready'",
                params![board],
                |r| r.get(0),
            )?;
            Ok(KanbanStats { by_status, by_assignee, oldest_ready_age_seconds: oldest.map(|t| now - t), now })
        })
        .await
    }

    /// Les tâches non terminées d'un tableau avec leurs événements récents et leurs runs.
    pub async fn kanban_diag_inputs(&self, board: &str) -> Result<Vec<KanbanDiagInput>> {
        let board = board.to_owned();
        self.read(move |conn| {
            let tasks: Vec<KanbanTask> = {
                let mut s = conn.prepare(&format!(
                    "{TASK_SELECT} WHERE t.board = ?1 AND t.status NOT IN ('done','archived') \
                     ORDER BY t.priority DESC, t.created_at LIMIT {MAX_DIAG_TASKS}"
                ))?;
                let rows = s.query_map(params![board], task_from_row)?;
                rows.collect::<crate::sql::Result<_>>()?
            };
            let mut out = Vec::new();
            for task in tasks {
                out.push(diag_input(conn, task)?);
            }
            Ok(out)
        })
        .await
    }

    pub async fn kanban_diag_input(&self, id: &str) -> Result<KanbanDiagInput> {
        let id = id.to_owned();
        self.read(move |conn| diag_input(conn, get_task_in(conn, &id)?))
            .await
    }

    /// Les commentaires les plus récents d'une tâche (contexte d'un worker), du plus ancien au plus récent.
    pub async fn kanban_recent_comments(&self, id: &str, n: u32) -> Result<Vec<KanbanComment>> {
        let id = id.to_owned();
        self.read(move |conn| {
            let mut s = conn.prepare(&format!(
                "SELECT id, task_id, author, body, created_at FROM kanban_comments WHERE task_id = ?1 \
                 ORDER BY id DESC LIMIT {n}"
            ))?;
            let rows = s.query_map(params![id], |r| {
                Ok(KanbanComment { id: r.get(0)?, task_id: r.get(1)?, author: r.get(2)?, body: r.get(3)?, created_at: r.get(4)? })
            })?;
            let mut v: Vec<KanbanComment> = rows.collect::<crate::sql::Result<_>>()?;
            v.reverse();
            Ok(v)
        })
        .await
    }

    // ----------------------------------------------------------- export/import

    /// Le tableau `slug` et tout ce qu'il contient, en JSON (pièces jointes : descriptions seulement).
    pub async fn kanban_export_board(&self, slug: &str) -> Result<Value> {
        let slug = slug.to_owned();
        self.read(move |conn| {
            let board = super::board_from_row_by_slug(conn, &slug)?;
            let rows = |sql: &str, p: &[&dyn crate::sql::ToSql]| -> Result<Vec<Value>> {
                Ok(conn.query_json_objects(sql, p)?)
            };
            let ids = "(SELECT id FROM kanban_tasks WHERE board = ?1)";
            let tasks = rows("SELECT id, title, body, status, assignee, priority, tenant, created_by, created_at, updated_at, \
                  started_at, completed_at, result, latest_summary, block_reason, model_override, provider_override, \
                  reasoning_effort, workspace_kind, workspace_path, branch_name, idempotency_key, max_runtime_seconds, \
                  consecutive_failures, last_failure_error FROM kanban_tasks WHERE board = ?1 ORDER BY created_at, id", &[&slug])?;
            let links = rows(&format!("SELECT parent_id, child_id FROM kanban_links WHERE child_id IN {ids}"), &[&slug])?;
            let comments = rows(&format!("SELECT task_id, author, body, created_at FROM kanban_comments WHERE task_id IN {ids} ORDER BY id"), &[&slug])?;
            let events = rows("SELECT task_id, kind, payload, created_at, run_id FROM kanban_events WHERE board = ?1 ORDER BY id", &[&slug])?;
            let runs = rows(&format!("SELECT id, task_id, profile, status, outcome, summary, error, started_at, ended_at FROM kanban_runs WHERE task_id IN {ids} ORDER BY id"), &[&slug])?;
            let attachments = rows(&format!("SELECT task_id, filename, content_type, size, uploaded_by, created_at FROM kanban_attachments WHERE task_id IN {ids} ORDER BY id"), &[&slug])?;
            Ok(json!({
                "format": "neo-kanban-board", "version": 1, "exported_at": now_s(),
                "board": {"slug": board.slug, "name": board.name, "description": board.description,
                          "icon": board.icon, "color": board.color, "default_workdir": board.default_workdir,
                          "default_workspace_kind": board.default_workspace_kind},
                "tasks": tasks, "links": links, "comments": comments, "events": events, "runs": runs,
                "attachments": attachments,
                "counts": {"tasks": tasks.len(), "links": links.len(), "comments": comments.len(),
                           "events": events.len(), "runs": runs.len(), "attachments": attachments.len()},
            }))
        })
        .await
    }

    /// Importe une archive de [`Store::kanban_export_board`] comme NOUVEAU tableau (`slug` ou celui de
    /// l'archive, suffixé `-2`… s'il existe). Les identifiants de tâches sont refaits ; une tâche qui
    /// tournait devient `blocked` (aucun worker ne la porte). Rend `(slug, tâches, tâches mises en pause)`.
    pub async fn kanban_import_board(
        &self,
        archive: Value,
        slug: Option<String>,
    ) -> Result<(String, usize, usize)> {
        self.write(move |conn| {
            // Exports made before the renaming carry the old name of the same format.
            let known = ["neo-kanban-board", "hermes-kanban-board"]
                .iter()
                .any(|f| archive["format"] == *f);
            if !known || archive["version"] != 1 {
                return Err(invalid("not a Kanban board archive"));
            }
            let tasks = archive["tasks"].as_array().ok_or_else(|| invalid("no tasks"))?;
            if tasks.len() > 20_000 {
                return Err(invalid("too many tasks"));
            }
            let want = slug
                .or_else(|| archive["board"]["slug"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "imported".into());
            if !crate::kanban_valid_slug(&want) {
                return Err(invalid("invalid board slug"));
            }
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut target = want.clone();
            let mut n = 2;
            while super::board_exists(&tx, &target, false)? {
                target = format!("{}-{n}", cut(&want, 58));
                n += 1;
            }
            let b = &archive["board"];
            let s = |v: &Value| v.as_str().map(str::to_owned);
            tx.execute(
                "INSERT INTO kanban_boards (slug, name, description, icon, color, default_workdir, default_workspace_kind, created_at) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    target, s(&b["name"]).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| target.clone()),
                    s(&b["description"]).unwrap_or_default(), s(&b["icon"]), s(&b["color"]),
                    s(&b["default_workdir"]), s(&b["default_workspace_kind"]), now_s()
                ],
            )?;
            let mut map = std::collections::HashMap::new();
            let mut parked = 0usize;
            for t in tasks {
                let old = t["id"].as_str().ok_or_else(|| invalid("a task has no id"))?.to_owned();
                let new = fresh_task_id(&tx)?;
                let title = t["title"].as_str().unwrap_or("(untitled)");
                text("title", title, 500)?;
                let status = t["status"].as_str().unwrap_or("todo");
                if !crate::kanban_statuses().contains(&status) {
                    return Err(invalid(format!("unknown status {status:?}")));
                }
                let (status, reason) = if status == "running" {
                    parked += 1;
                    ("blocked", Some("imported while running; nobody works on it".to_owned()))
                } else {
                    (status, s(&t["block_reason"]))
                };
                let i = |k: &str| t[k].as_i64();
                tx.execute(
                    "INSERT INTO kanban_tasks (id, board, title, body, status, assignee, priority, tenant, created_by, created_at, \
                       updated_at, started_at, completed_at, result, latest_summary, block_reason, model_override, provider_override, \
                       reasoning_effort, workspace_kind, workspace_path, branch_name, idempotency_key, max_runtime_seconds, \
                       consecutive_failures, last_failure_error) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26)",
                    params![
                        new, target, title, s(&t["body"]), status, s(&t["assignee"]), i("priority").unwrap_or(0), s(&t["tenant"]),
                        s(&t["created_by"]), i("created_at").unwrap_or_else(now_s), i("updated_at").unwrap_or_else(now_s),
                        i("started_at"), i("completed_at"), s(&t["result"]), s(&t["latest_summary"]), reason,
                        s(&t["model_override"]), s(&t["provider_override"]), s(&t["reasoning_effort"]),
                        s(&t["workspace_kind"]), s(&t["workspace_path"]), s(&t["branch_name"]), s(&t["idempotency_key"]),
                        i("max_runtime_seconds"), i("consecutive_failures").unwrap_or(0), s(&t["last_failure_error"])
                    ],
                )?;
                map.insert(old, new);
            }
            let mapped = |v: &Value, k: &str| v[k].as_str().and_then(|o| map.get(o)).cloned();
            for l in archive["links"].as_array().into_iter().flatten() {
                if let (Some(p), Some(c)) = (mapped(l, "parent_id"), mapped(l, "child_id")) {
                    tx.execute("INSERT OR IGNORE INTO kanban_links (parent_id, child_id) VALUES (?1, ?2)", params![p, c])?;
                }
            }
            for c in archive["comments"].as_array().into_iter().flatten() {
                if let Some(t) = mapped(c, "task_id") {
                    let body = c["body"].as_str().unwrap_or_default();
                    text("comment", body, 64 * 1024)?;
                    tx.execute(
                        "INSERT INTO kanban_comments (task_id, author, body, created_at) VALUES (?1,?2,?3,?4)",
                        params![t, c["author"].as_str().unwrap_or("user"), body, c["created_at"].as_i64().unwrap_or_else(now_s)],
                    )?;
                }
            }
            for r in archive["runs"].as_array().into_iter().flatten() {
                if let Some(t) = mapped(r, "task_id") {
                    let live = matches!(r["status"].as_str(), Some("running" | "waiting_approval"));
                    tx.execute(
                        "INSERT INTO kanban_runs (task_id, profile, status, outcome, summary, error, started_at, ended_at) \
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                        params![
                            t, s(&r["profile"]), if live { "ended" } else { r["status"].as_str().unwrap_or("ended") },
                            if live { Some("interrupted".to_owned()) } else { s(&r["outcome"]) },
                            s(&r["summary"]), s(&r["error"]), r["started_at"].as_i64().unwrap_or_else(now_s),
                            r["ended_at"].as_i64().or(live.then(now_s))
                        ],
                    )?;
                }
            }
            for e in archive["events"].as_array().into_iter().flatten() {
                let task = mapped(e, "task_id");
                if task.is_none() && !e["task_id"].is_null() {
                    continue;
                }
                tx.execute(
                    "INSERT INTO kanban_events (board, task_id, kind, payload, created_at, run_id) VALUES (?1,?2,?3,?4,?5,NULL)",
                    params![target, task, e["kind"].as_str().unwrap_or("event"), s(&e["payload"]), e["created_at"].as_i64().unwrap_or_else(now_s)],
                )?;
            }
            emit(&tx, &target, None, "imported", Some(json!({"tasks": map.len(), "parked": parked})), None)?;
            tx.commit()?;
            Ok((target, map.len(), parked))
        })
        .await
    }
}

fn diag_input(conn: &Connection, task: KanbanTask) -> Result<KanbanDiagInput> {
    let events = super::events_where(conn, "task_id = ?1", params![task.id], DIAG_EVENTS, true)?;
    let mut s = conn.prepare(&format!("{RUN_SELECT} WHERE task_id = ?1 ORDER BY id"))?;
    let runs = s
        .query_map(params![task.id], run_from_row)?
        .collect::<crate::sql::Result<_>>()?;
    let open_parents = open_parents(conn, &task.id)?
        .into_iter()
        .map(|(id, _, _)| id)
        .collect();
    Ok(KanbanDiagInput {
        task,
        events,
        runs,
        open_parents,
    })
}

/// Indices valides, pas d'auto-parent, pas de cycle (Kahn).
fn validate_graph(children: &[NewKanbanChild]) -> Result<()> {
    let n = children.len();
    let mut indeg = vec![0usize; n];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, c) in children.iter().enumerate() {
        for &p in &c.parents {
            if p >= n || p == i {
                return Err(invalid(format!("child {i}: parent index {p} is not valid")));
            }
            adj[p].push(i);
            indeg[i] += 1;
        }
    }
    let mut queue: Vec<usize> = (0..n).filter(|i| indeg[*i] == 0).collect();
    let mut seen = 0;
    while let Some(i) = queue.pop() {
        seen += 1;
        for &j in &adj[i] {
            indeg[j] -= 1;
            if indeg[j] == 0 {
                queue.push(j);
            }
        }
    }
    if seen != n {
        return Err(invalid("cyclic dependency in the children"));
    }
    Ok(())
}
