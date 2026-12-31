//! Kanban: boards, tasks, parent/child links, comments, events and runs.
//!
//! The store owns the rules of a task's life (which status may follow which, parents that must be
//! done first, children promoted when their last parent is done) so that every caller (REST, the
//! dispatcher) shares them. Times are Unix SECONDS. A refused transition is `Conflict` (409), an
//! unknown task or board `NotFound`, a bad value `InvalidContent`.

mod ops;

use crate::sql::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use crate::{Result, Store, StoreError};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

pub use ops::{
    FailureVerdict, KanbanAttachment, KanbanClaim, KanbanDiagInput, KanbanStats, NewKanbanChild,
};

pub const STATUSES: [&str; 9] = [
    "triage",
    "todo",
    "scheduled",
    "ready",
    "running",
    "blocked",
    "review",
    "done",
    "archived",
];
pub const DEFAULT_BOARD: &str = "default";
const MAX_TITLE: usize = 500;
const MAX_BODY: usize = 64 * 1024;
const MAX_TEXT: usize = 8 * 1024;
const MAX_EVENTS: u32 = 500;
const ID_ATTEMPTS: usize = 16;

fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn invalid(m: impl Into<String>) -> StoreError {
    StoreError::InvalidContent(m.into())
}
fn conflict(m: impl Into<String>) -> StoreError {
    StoreError::Conflict(m.into())
}

#[derive(Debug, Clone, PartialEq)]
pub struct KanbanBoard {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub archived: bool,
    pub default_workdir: Option<String>,
    pub default_workspace_kind: Option<String>,
    pub project_id: Option<String>,
    pub created_at: i64,
    /// Tasks of the board that are not archived.
    pub total: i64,
}

#[derive(Debug, Clone, Default)]
pub struct NewKanbanBoard {
    pub slug: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub default_workdir: Option<String>,
    pub default_workspace_kind: Option<String>,
    pub project_id: Option<String>,
}

/// Fields to change on a board; `Some("")` clears an optional text field.
#[derive(Debug, Clone, Default)]
pub struct KanbanBoardPatch {
    pub name: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub default_workdir: Option<String>,
    pub default_workspace_kind: Option<String>,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KanbanTask {
    pub id: String,
    pub board: String,
    pub title: String,
    pub body: Option<String>,
    pub status: String,
    pub assignee: Option<String>,
    pub priority: i64,
    pub tenant: Option<String>,
    pub created_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub result: Option<String>,
    pub latest_summary: Option<String>,
    pub block_reason: Option<String>,
    pub model_override: Option<String>,
    pub provider_override: Option<String>,
    pub reasoning_effort: Option<String>,
    pub workspace_kind: Option<String>,
    pub workspace_path: Option<String>,
    pub branch_name: Option<String>,
    pub max_runtime_seconds: Option<i64>,
    pub consecutive_failures: i64,
    pub last_failure_error: Option<String>,
    pub worker_session: Option<String>,
    pub last_heartbeat_at: Option<i64>,
    pub comment_count: i64,
    pub parents: i64,
    pub children: i64,
    pub children_done: i64,
    /// On whose behalf the worker runs; `None`: a task of the team.
    pub owner: Option<String>,
    /// Who may read what the task produces: `owner` or `team`.
    pub results: String,
    /// The login the task is being handed over to, until they accept.
    pub pending_owner: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewKanbanTask {
    pub board: String,
    pub title: String,
    pub body: Option<String>,
    pub assignee: Option<String>,
    pub tenant: Option<String>,
    pub priority: i64,
    pub workspace_kind: Option<String>,
    pub workspace_path: Option<String>,
    pub parents: Vec<String>,
    pub triage: bool,
    /// Kept in `todo`: nobody works on it until a person makes it ready.
    pub hold: bool,
    pub idempotency_key: Option<String>,
    pub max_runtime_seconds: Option<i64>,
    pub model_override: Option<String>,
    pub provider_override: Option<String>,
    pub reasoning_effort: Option<String>,
    pub created_by: Option<String>,
    /// Who the task works for; `None`: the team.
    pub owner: Option<String>,
    /// Who may read the results; `None`: the team.
    pub results: Option<String>,
}

/// What a status verb carries (`done`: result and summary; `blocked`/`scheduled`: reason).
#[derive(Debug, Clone, Default)]
pub struct StatusChange {
    pub result: Option<String>,
    pub summary: Option<String>,
    pub reason: Option<String>,
}

/// Field edits of a task; `Some("")` clears `assignee` and the overrides.
#[derive(Debug, Clone, Default)]
pub struct KanbanTaskEdit {
    pub title: Option<String>,
    pub body: Option<String>,
    pub priority: Option<i64>,
    pub assignee: Option<String>,
    pub model_override: Option<String>,
    pub provider_override: Option<String>,
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KanbanEvent {
    pub id: i64,
    pub board: String,
    pub task_id: Option<String>,
    pub kind: String,
    pub payload: Option<Value>,
    pub created_at: i64,
    pub run_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KanbanComment {
    pub id: i64,
    pub task_id: String,
    pub author: String,
    pub body: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KanbanRun {
    pub id: i64,
    pub task_id: String,
    pub profile: Option<String>,
    pub status: String,
    pub outcome: Option<String>,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub session_id: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub last_heartbeat_at: Option<i64>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KanbanSettings {
    pub orchestrator_profile: String,
    pub default_assignee: String,
    pub auto_decompose: bool,
    pub auto_promote_children: bool,
}

/// Everything the detail view shows about a task besides the task itself.
#[derive(Debug, Clone)]
pub struct KanbanDetail {
    pub task: KanbanTask,
    pub comments: Vec<KanbanComment>,
    pub events: Vec<KanbanEvent>,
    pub parents: Vec<String>,
    pub children: Vec<String>,
    pub child_tasks: Vec<KanbanTask>,
    pub runs: Vec<KanbanRun>,
}

pub(crate) const RUN_SELECT: &str =
    "SELECT id, task_id, profile, status, outcome, summary, error, session_id, \
    started_at, ended_at, last_heartbeat_at, metadata FROM kanban_runs";

pub(crate) fn run_from_row(r: &Row<'_>) -> crate::sql::Result<KanbanRun> {
    let metadata: Option<String> = r.get(11)?;
    Ok(KanbanRun {
        id: r.get(0)?,
        task_id: r.get(1)?,
        profile: r.get(2)?,
        status: r.get(3)?,
        outcome: r.get(4)?,
        summary: r.get(5)?,
        error: r.get(6)?,
        session_id: r.get(7)?,
        started_at: r.get(8)?,
        ended_at: r.get(9)?,
        last_heartbeat_at: r.get(10)?,
        metadata: metadata.and_then(|m| serde_json::from_str(&m).ok()),
    })
}

const TASK_SELECT: &str = "SELECT t.id, t.board, t.title, t.body, t.status, t.assignee, t.priority, t.tenant, \
    t.created_by, t.created_at, t.updated_at, t.started_at, t.completed_at, t.result, t.latest_summary, \
    t.block_reason, t.model_override, t.provider_override, t.reasoning_effort, t.workspace_kind, \
    t.workspace_path, t.branch_name, t.max_runtime_seconds, t.consecutive_failures, t.last_failure_error, \
    t.worker_session, t.last_heartbeat_at, \
    (SELECT COUNT(*) FROM kanban_comments c WHERE c.task_id = t.id), \
    (SELECT COUNT(*) FROM kanban_links l WHERE l.child_id = t.id), \
    (SELECT COUNT(*) FROM kanban_links l WHERE l.parent_id = t.id), \
    (SELECT COUNT(*) FROM kanban_links l JOIN kanban_tasks k ON k.id = l.child_id \
       WHERE l.parent_id = t.id AND k.status IN ('done','archived')), \
    t.owner, t.results, t.pending_owner \
    FROM kanban_tasks t";

fn task_from_row(r: &Row<'_>) -> crate::sql::Result<KanbanTask> {
    Ok(KanbanTask {
        id: r.get(0)?,
        board: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        status: r.get(4)?,
        assignee: r.get(5)?,
        priority: r.get(6)?,
        tenant: r.get(7)?,
        created_by: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
        started_at: r.get(11)?,
        completed_at: r.get(12)?,
        result: r.get(13)?,
        latest_summary: r.get(14)?,
        block_reason: r.get(15)?,
        model_override: r.get(16)?,
        provider_override: r.get(17)?,
        reasoning_effort: r.get(18)?,
        workspace_kind: r.get(19)?,
        workspace_path: r.get(20)?,
        branch_name: r.get(21)?,
        max_runtime_seconds: r.get(22)?,
        consecutive_failures: r.get(23)?,
        last_failure_error: r.get(24)?,
        worker_session: r.get(25)?,
        last_heartbeat_at: r.get(26)?,
        comment_count: r.get(27)?,
        parents: r.get(28)?,
        children: r.get(29)?,
        children_done: r.get(30)?,
        owner: r.get(31)?,
        results: r.get(32)?,
        pending_owner: r.get(33)?,
    })
}

fn get_task_in(conn: &Connection, id: &str) -> Result<KanbanTask> {
    conn.query_row(
        &format!("{TASK_SELECT} WHERE t.id = ?1"),
        params![id],
        task_from_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("task {id}")))
}

fn emit(
    conn: &Connection,
    board: &str,
    task: Option<&str>,
    kind: &str,
    payload: Option<Value>,
    run_id: Option<i64>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO kanban_events (board, task_id, kind, payload, created_at, run_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            board,
            task,
            kind,
            payload.map(|p| p.to_string()),
            now_s(),
            run_id
        ],
    )?;
    Ok(())
}

fn setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM kanban_settings WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?)
}

fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO kanban_settings (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = ?2",
        params![key, value],
    )?;
    Ok(())
}

fn text(what: &str, v: &str, max: usize) -> Result<()> {
    if v.len() > max || v.contains('\0') {
        return Err(invalid(format!("{what} is too long or contains NUL")));
    }
    Ok(())
}

fn opt(v: &Option<String>) -> Option<String> {
    v.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub fn valid_slug(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

fn board_exists(conn: &Connection, slug: &str, live_only: bool) -> Result<bool> {
    let sql = if live_only {
        "SELECT 1 FROM kanban_boards WHERE slug = ?1 AND archived = 0"
    } else {
        "SELECT 1 FROM kanban_boards WHERE slug = ?1"
    };
    Ok(conn
        .query_row(sql, params![slug], |_| Ok(()))
        .optional()?
        .is_some())
}

fn board_from_row_by_slug(conn: &Connection, slug: &str) -> Result<KanbanBoard> {
    conn.query_row(
        &format!("{BOARD_SELECT} WHERE b.slug = ?1"),
        params![slug],
        board_from_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("board {slug}")))
}

fn board_from_row(r: &Row<'_>) -> crate::sql::Result<KanbanBoard> {
    Ok(KanbanBoard {
        slug: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        icon: r.get(3)?,
        color: r.get(4)?,
        archived: r.get(5)?,
        default_workdir: r.get(6)?,
        default_workspace_kind: r.get(7)?,
        project_id: r.get(8)?,
        created_at: r.get(9)?,
        total: r.get(10)?,
    })
}

const BOARD_SELECT: &str = "SELECT b.slug, b.name, b.description, b.icon, b.color, b.archived, \
    b.default_workdir, b.default_workspace_kind, b.project_id, b.created_at, \
    (SELECT COUNT(*) FROM kanban_tasks t WHERE t.board = b.slug AND t.status <> 'archived') \
    FROM kanban_boards b";

/// Parents of `id` that are neither done nor archived: `(id, status, title)`.
fn open_parents(conn: &Connection, id: &str) -> Result<Vec<(String, String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.status, p.title FROM kanban_links l JOIN kanban_tasks p ON p.id = l.parent_id \
         WHERE l.child_id = ?1 AND p.status NOT IN ('done','archived') ORDER BY p.id",
    )?;
    let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<crate::sql::Result<_>>()?)
}

fn blocked_by(conn: &Connection, id: &str, verb: &str) -> Result<()> {
    let open = open_parents(conn, id)?;
    if open.is_empty() {
        return Ok(());
    }
    let names = open
        .iter()
        .map(|(i, s, t)| format!("{t:?} ({i}, status={s})"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(conflict(format!(
        "Cannot move to '{verb}': blocked by parent(s) not done: {names}"
    )))
}

/// Children in `todo` whose parents are all done become `ready` (when the setting allows).
fn promote_children(conn: &Connection, parent: &str, board: &str) -> Result<()> {
    if setting(conn, "auto_promote_children")?.as_deref() == Some("0") {
        return Ok(());
    }
    let kids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT k.id FROM kanban_links l JOIN kanban_tasks k ON k.id = l.child_id \
             WHERE l.parent_id = ?1 AND k.status = 'todo'",
        )?;
        let rows = stmt.query_map(params![parent], |r| r.get(0))?;
        rows.collect::<crate::sql::Result<_>>()?
    };
    for k in kids {
        if open_parents(conn, &k)?.is_empty() {
            conn.execute(
                "UPDATE kanban_tasks SET status = 'ready', updated_at = ?2 WHERE id = ?1",
                params![k, now_s()],
            )?;
            emit(conn, board, Some(&k), "promoted", None, None)?;
        }
    }
    Ok(())
}

/// Statuses of a run that has not ended (`waiting_approval`: a worker parked on an approval card).
pub(crate) const LIVE_RUN: &str = "status IN ('running','waiting_approval')";

/// Detaches the worker from the task and ends its live runs with `outcome`.
fn clear_worker(
    conn: &Connection,
    id: &str,
    outcome: &str,
    summary: Option<&str>,
    error: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE kanban_tasks SET worker_session = NULL, last_heartbeat_at = NULL WHERE id = ?1",
        params![id],
    )?;
    conn.execute(
        &format!(
            "UPDATE kanban_runs SET status = 'ended', outcome = COALESCE(outcome, ?3), \
               summary = COALESCE(?4, summary), error = COALESCE(?5, error), ended_at = ?2 \
             WHERE task_id = ?1 AND {LIVE_RUN}"
        ),
        params![id, now_s(), outcome, summary, error],
    )?;
    Ok(())
}

fn set_status_in(conn: &Connection, id: &str, to: &str, ch: &StatusChange) -> Result<()> {
    if !STATUSES.contains(&to) {
        return Err(invalid(format!("unknown status: {to}")));
    }
    if to == "running" {
        return Err(invalid(
            "Cannot set status to 'running' directly; use the dispatcher/claim path",
        ));
    }
    let t = get_task_in(conn, id)?;
    if t.status == "archived" && to != "archived" {
        return Err(conflict("the task is archived"));
    }
    for (what, v) in [
        ("result", &ch.result),
        ("summary", &ch.summary),
        ("reason", &ch.reason),
    ] {
        if let Some(v) = v {
            text(what, v, MAX_BODY)?;
        }
    }
    let now = now_s();
    match to {
        "done" => {
            blocked_by(conn, id, "done").map_err(|_| {
                let open = open_parents(conn, id).unwrap_or_default();
                let list = open.iter().map(|(i, s, _)| format!("{i} ({s})")).collect::<Vec<_>>().join(", ");
                conflict(format!("cannot move {id} to 'done': unsatisfied parent dependencies: {list}; complete the parents first (done or archived)"))
            })?;
            clear_worker(
                conn,
                id,
                "completed",
                opt(&ch.summary).or_else(|| opt(&ch.result)).as_deref(),
                None,
            )?;
            conn.execute(
                "UPDATE kanban_tasks SET status = 'done', completed_at = ?2, updated_at = ?2, \
                   result = COALESCE(?3, result), latest_summary = COALESCE(?4, latest_summary), \
                   block_reason = NULL, consecutive_failures = 0 WHERE id = ?1",
                params![id, now, opt(&ch.result), opt(&ch.summary)],
            )?;
            emit(conn, &t.board, Some(id), "completed", None, None)?;
            promote_children(conn, id, &t.board)?;
        }
        "review" => {
            blocked_by(conn, id, "review")?;
            clear_worker(
                conn,
                id,
                "review_requested",
                opt(&ch.summary).as_deref(),
                None,
            )?;
            conn.execute(
                "UPDATE kanban_tasks SET status = 'review', updated_at = ?2, \
                   latest_summary = COALESCE(?3, latest_summary) WHERE id = ?1",
                params![id, now, opt(&ch.summary)],
            )?;
            emit(conn, &t.board, Some(id), "review_requested", None, None)?;
        }
        "blocked" | "scheduled" => {
            clear_worker(conn, id, to, opt(&ch.reason).as_deref(), None)?;
            conn.execute(
                "UPDATE kanban_tasks SET status = ?3, updated_at = ?2, block_reason = ?4 WHERE id = ?1",
                params![id, now, to, opt(&ch.reason)],
            )?;
            let kind = if to == "blocked" {
                "blocked"
            } else {
                "scheduled"
            };
            emit(
                conn,
                &t.board,
                Some(id),
                kind,
                opt(&ch.reason).map(|r| serde_json::json!({"reason": r})),
                None,
            )?;
        }
        "ready" => {
            blocked_by(conn, id, "ready")?;
            clear_worker(conn, id, "reclaimed", None, None)?;
            conn.execute(
                "UPDATE kanban_tasks SET status = 'ready', updated_at = ?2, block_reason = NULL, \
                   completed_at = NULL WHERE id = ?1",
                params![id, now],
            )?;
            let kind = match t.status.as_str() {
                "blocked" | "scheduled" => "unblocked",
                "review" => "review_reopened",
                _ => "status",
            };
            emit(
                conn,
                &t.board,
                Some(id),
                kind,
                Some(serde_json::json!({"status": "ready"})),
                None,
            )?;
        }
        "todo" | "triage" => {
            clear_worker(conn, id, "reclaimed", None, None)?;
            conn.execute(
                "UPDATE kanban_tasks SET status = ?3, updated_at = ?2, block_reason = NULL, \
                   completed_at = NULL WHERE id = ?1",
                params![id, now, to],
            )?;
            emit(
                conn,
                &t.board,
                Some(id),
                "status",
                Some(serde_json::json!({"status": to})),
                None,
            )?;
        }
        "archived" => {
            clear_worker(conn, id, "reclaimed", None, None)?;
            conn.execute(
                "UPDATE kanban_tasks SET status = 'archived', updated_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            emit(conn, &t.board, Some(id), "archived", None, None)?;
            promote_children(conn, id, &t.board)?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn would_cycle(conn: &Connection, parent: &str, child: &str) -> Result<bool> {
    // `parent` depends (transitively) on `child`?
    let mut stack = vec![parent.to_owned()];
    let mut seen: Vec<String> = Vec::new();
    while let Some(cur) = stack.pop() {
        if cur == child {
            return Ok(true);
        }
        if seen.contains(&cur) {
            continue;
        }
        seen.push(cur.clone());
        let mut stmt = conn.prepare("SELECT parent_id FROM kanban_links WHERE child_id = ?1")?;
        let ps: Vec<String> = stmt
            .query_map(params![cur], |r| r.get(0))?
            .collect::<crate::sql::Result<_>>()?;
        stack.extend(ps);
    }
    Ok(false)
}

fn link_in(conn: &Connection, parent: &str, child: &str) -> Result<()> {
    if parent == child {
        return Err(invalid("a task cannot depend on itself"));
    }
    let p = get_task_in(conn, parent)?;
    let c = get_task_in(conn, child)?;
    if p.board != c.board {
        return Err(invalid("tasks of two boards cannot be linked"));
    }
    if would_cycle(conn, parent, child)? {
        return Err(conflict("this link would create a cycle"));
    }
    conn.execute(
        "INSERT OR IGNORE INTO kanban_links (parent_id, child_id) VALUES (?1, ?2)",
        params![parent, child],
    )?;
    // A ready child with an open parent waits again.
    if c.status == "ready" && !open_parents(conn, child)?.is_empty() {
        conn.execute(
            "UPDATE kanban_tasks SET status = 'todo', updated_at = ?2 WHERE id = ?1",
            params![child, now_s()],
        )?;
    }
    emit(
        conn,
        &c.board,
        Some(child),
        "linked",
        Some(serde_json::json!({"parent": parent})),
        None,
    )?;
    Ok(())
}

impl Store {
    // ---------------------------------------------------------------- boards

    pub async fn kanban_boards(
        &self,
        include_archived: bool,
    ) -> Result<(Vec<KanbanBoard>, String)> {
        self.read(move |conn| {
            let sql = format!(
                "{BOARD_SELECT} {} ORDER BY b.created_at, b.slug",
                if include_archived {
                    ""
                } else {
                    "WHERE b.archived = 0"
                }
            );
            let mut stmt = conn.prepare(&sql)?;
            let boards = stmt
                .query_map([], board_from_row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            let current = setting(conn, "current_board")?
                .filter(|c| boards.iter().any(|b| &b.slug == c && !b.archived))
                .unwrap_or_else(|| DEFAULT_BOARD.to_owned());
            Ok((boards, current))
        })
        .await
    }

    pub async fn kanban_board(&self, slug: &str) -> Result<KanbanBoard> {
        let slug = slug.to_owned();
        self.read(move |conn| {
            conn.query_row(
                &format!("{BOARD_SELECT} WHERE b.slug = ?1"),
                params![slug],
                board_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("board {slug}")))
        })
        .await
    }

    pub async fn kanban_create_board(&self, new: NewKanbanBoard) -> Result<KanbanBoard> {
        if !valid_slug(&new.slug) {
            return Err(invalid(
                "a board slug is 1-64 characters of a-z, 0-9, - and _",
            ));
        }
        let name = opt(&new.name).unwrap_or_else(|| new.slug.clone());
        text("name", &name, 200)?;
        let desc = new.description.clone().unwrap_or_default();
        text("description", &desc, MAX_TEXT)?;
        self.write(move |conn| {
            if board_exists(conn, &new.slug, false)? {
                return Err(conflict(format!("board {} already exists", new.slug)));
            }
            conn.execute(
                "INSERT INTO kanban_boards (slug, name, description, icon, color, default_workdir, \
                   default_workspace_kind, project_id, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    new.slug, name, desc, opt(&new.icon), opt(&new.color), opt(&new.default_workdir),
                    opt(&new.default_workspace_kind), opt(&new.project_id), now_s()
                ],
            )?;
            emit(conn, &new.slug, None, "board_created", None, None)?;
            conn.query_row(&format!("{BOARD_SELECT} WHERE b.slug = ?1"), params![new.slug], board_from_row)
                .map_err(Into::into)
        })
        .await
    }

    pub async fn kanban_update_board(
        &self,
        slug: &str,
        p: KanbanBoardPatch,
    ) -> Result<KanbanBoard> {
        let slug = slug.to_owned();
        for (w, v, m) in [
            ("name", &p.name, 200),
            ("description", &p.description, MAX_TEXT),
        ] {
            if let Some(v) = v {
                text(w, v, m)?;
            }
        }
        if p.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
            return Err(invalid("a board name cannot be empty"));
        }
        self.write(move |conn| {
            if !board_exists(conn, &slug, false)? {
                return Err(StoreError::NotFound(format!("board {slug}")));
            }
            // Optional text: `None` keeps, `Some("")` clears.
            let apply = |col: &str, v: &Option<String>| -> Result<()> {
                if let Some(v) = v {
                    let val = (!v.trim().is_empty()).then(|| v.trim().to_owned());
                    conn.execute(
                        &format!("UPDATE kanban_boards SET {col} = ?2 WHERE slug = ?1"),
                        params![slug, val],
                    )?;
                }
                Ok(())
            };
            if let Some(n) = &p.name {
                conn.execute(
                    "UPDATE kanban_boards SET name = ?2 WHERE slug = ?1",
                    params![slug, n.trim()],
                )?;
            }
            if let Some(d) = &p.description {
                conn.execute(
                    "UPDATE kanban_boards SET description = ?2 WHERE slug = ?1",
                    params![slug, d],
                )?;
            }
            apply("icon", &p.icon)?;
            apply("color", &p.color)?;
            apply("default_workdir", &p.default_workdir)?;
            apply("default_workspace_kind", &p.default_workspace_kind)?;
            apply("project_id", &p.project_id)?;
            emit(conn, &slug, None, "board_updated", None, None)?;
            conn.query_row(
                &format!("{BOARD_SELECT} WHERE b.slug = ?1"),
                params![slug],
                board_from_row,
            )
            .map_err(Into::into)
        })
        .await
    }

    /// Archives a board (its tasks stay); the default board cannot be archived.
    pub async fn kanban_archive_board(&self, slug: &str) -> Result<()> {
        let slug = slug.to_owned();
        if slug == DEFAULT_BOARD {
            return Err(conflict("the default board cannot be archived"));
        }
        self.write(move |conn| {
            if !board_exists(conn, &slug, true)? {
                return Err(StoreError::NotFound(format!("board {slug}")));
            }
            conn.execute(
                "UPDATE kanban_boards SET archived = 1 WHERE slug = ?1",
                params![slug],
            )?;
            if setting(conn, "current_board")?.as_deref() == Some(slug.as_str()) {
                set_setting(conn, "current_board", DEFAULT_BOARD)?;
            }
            emit(conn, &slug, None, "board_archived", None, None)?;
            Ok(())
        })
        .await
    }

    pub async fn kanban_switch_board(&self, slug: &str) -> Result<()> {
        let slug = slug.to_owned();
        self.write(move |conn| {
            if !board_exists(conn, &slug, true)? {
                return Err(StoreError::NotFound(format!("board {slug}")));
            }
            set_setting(conn, "current_board", &slug)
        })
        .await
    }

    /// Is `slug` a live (not archived) board?
    pub async fn kanban_board_is_live(&self, slug: &str) -> Result<bool> {
        let slug = slug.to_owned();
        self.read(move |conn| board_exists(conn, &slug, true)).await
    }

    // ----------------------------------------------------------------- tasks

    /// Tasks of a board with `assignees` and `tenants` seen on them; archived ones only on request.
    pub async fn kanban_list_tasks(
        &self,
        board: &str,
        include_archived: bool,
        tenant: Option<&str>,
    ) -> Result<Vec<KanbanTask>> {
        let (board, tenant) = (board.to_owned(), tenant.map(str::to_owned));
        self.read(move |conn| {
            if !board_exists(conn, &board, false)? {
                return Err(StoreError::NotFound(format!("board {board}")));
            }
            let sql = format!(
                "{TASK_SELECT} WHERE t.board = ?1 AND (?2 OR t.status <> 'archived') \
                   AND (?3 IS NULL OR t.tenant = ?3) ORDER BY t.priority DESC, t.created_at, t.id"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![board, include_archived, tenant], task_from_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    pub async fn kanban_get_task(&self, id: &str) -> Result<KanbanTask> {
        let id = id.to_owned();
        self.read(move |conn| get_task_in(conn, &id)).await
    }

    pub async fn kanban_create_task(&self, new: NewKanbanTask) -> Result<KanbanTask> {
        let title = new.title.trim().to_owned();
        if title.is_empty() {
            return Err(invalid("title cannot be empty"));
        }
        if title.len() > MAX_TITLE || title.contains('\0') {
            return Err(invalid("title is too long"));
        }
        if let Some(b) = &new.body {
            text("body", b, MAX_BODY)?;
        }
        for (w, v) in [
            ("tenant", &new.tenant),
            ("workspace_path", &new.workspace_path),
            ("model", &new.model_override),
        ] {
            if let Some(v) = v {
                text(w, v, MAX_TEXT)?;
            }
        }
        if new.parents.len() > 64 {
            return Err(invalid("too many parents"));
        }
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !board_exists(&tx, &new.board, true)? {
                return Err(StoreError::NotFound(format!("board {}", new.board)));
            }
            if let Some(key) = opt(&new.idempotency_key) {
                let existing: Option<String> = tx
                    .query_row(
                        "SELECT id FROM kanban_tasks WHERE board = ?1 AND idempotency_key = ?2",
                        params![new.board, key],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(id) = existing {
                    return get_task_in(&tx, &id);
                }
            }
            for p in &new.parents {
                let parent = get_task_in(&tx, p)?;
                if parent.board != new.board {
                    return Err(invalid("a parent belongs to another board"));
                }
            }
            let now = now_s();
            let mut id = String::new();
            for _ in 0..ID_ATTEMPTS {
                let hex: String = tx.query_row("SELECT lower(hex(randomblob(4)))", [], |r| r.get(0))?;
                let cand = format!("t_{hex}");
                let taken = tx
                    .query_row("SELECT 1 FROM kanban_tasks WHERE id = ?1", params![cand], |_| Ok(()))
                    .optional()?
                    .is_some();
                if !taken {
                    id = cand;
                    break;
                }
            }
            if id.is_empty() {
                return Err(conflict("no free task id"));
            }
            let open = new.parents.iter().any(|p| {
                get_task_in(&tx, p).is_ok_and(|t| !matches!(t.status.as_str(), "done" | "archived"))
            });
            let status = if new.triage {
                "triage"
            } else if open || new.hold {
                "todo"
            } else {
                "ready"
            };
            tx.execute(
                "INSERT INTO kanban_tasks (id, board, title, body, status, assignee, priority, tenant, created_by, \
                   created_at, updated_at, model_override, provider_override, reasoning_effort, workspace_kind, \
                   workspace_path, idempotency_key, max_runtime_seconds, owner, results) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
                params![
                    id, new.board, title, new.body, status, opt(&new.assignee), new.priority, opt(&new.tenant),
                    opt(&new.created_by), now, opt(&new.model_override), opt(&new.provider_override),
                    opt(&new.reasoning_effort), opt(&new.workspace_kind), opt(&new.workspace_path),
                    opt(&new.idempotency_key), new.max_runtime_seconds, opt(&new.owner),
                    // A task of the team is read by the team.
                    match (opt(&new.owner), new.results.as_deref()) {
                        (Some(_), Some(crate::cron::RESULTS_OWNER)) => crate::cron::RESULTS_OWNER,
                        _ => crate::cron::RESULTS_TEAM,
                    }
                ],
            )?;
            for p in &new.parents {
                link_in(&tx, p, &id)?;
            }
            emit(&tx, &new.board, Some(&id), "created", Some(serde_json::json!({"status": status})), None)?;
            let t = get_task_in(&tx, &id)?;
            tx.commit()?;
            Ok(t)
        })
        .await
    }

    /// Who the task works for and who reads its results; ends any handover.
    pub async fn kanban_set_owner(
        &self,
        id: &str,
        owner: Option<String>,
        results: Option<String>,
    ) -> Result<KanbanTask> {
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            let results =
                crate::cron::results_of(owner.as_deref(), results.as_deref().or(Some(&t.results)));
            tx.execute(
                "UPDATE kanban_tasks SET owner = ?2, results = ?3, pending_owner = NULL, updated_at = ?4 WHERE id = ?1",
                params![id, owner, results, now_s()],
            )?;
            emit(&tx, &t.board, Some(&id), "owner", Some(serde_json::json!({"owner": owner})), None)?;
            let t = get_task_in(&tx, &id)?;
            tx.commit()?;
            Ok(t)
        })
        .await
    }

    /// Offers the task to `to` (`None`: the offer is withdrawn or declined).
    pub async fn kanban_offer_task(&self, id: &str, to: Option<String>) -> Result<KanbanTask> {
        let id = id.to_owned();
        self.write(move |conn| {
            conn.execute(
                "UPDATE kanban_tasks SET pending_owner = ?2 WHERE id = ?1",
                params![id, to],
            )?;
            get_task_in(conn, &id)
        })
        .await
    }

    /// The tasks of `owner` that are not finished.
    pub async fn kanban_tasks_of(&self, owner: &str) -> Result<Vec<KanbanTask>> {
        let owner = owner.to_owned();
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "{TASK_SELECT} WHERE t.owner = ?1 COLLATE NOCASE AND t.status NOT IN ('done','archived')"
            ))?;
            let rows = stmt
                .query_map(params![owner], task_from_row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Applies field edits; one `edited` event names the fields.
    pub async fn kanban_edit_task(&self, id: &str, e: KanbanTaskEdit) -> Result<KanbanTask> {
        if let Some(t) = &e.title {
            if t.trim().is_empty() || t.len() > MAX_TITLE || t.contains('\0') {
                return Err(invalid("title cannot be empty or too long"));
            }
        }
        if let Some(b) = &e.body {
            text("body", b, MAX_BODY)?;
        }
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            let mut fields: Vec<&str> = Vec::new();
            let clearable = |v: &Option<String>| {
                v.as_ref()
                    .map(|s| (!s.trim().is_empty()).then(|| s.trim().to_owned()))
            };
            if let Some(title) = &e.title {
                tx.execute(
                    "UPDATE kanban_tasks SET title = ?2 WHERE id = ?1",
                    params![id, title.trim()],
                )?;
                fields.push("title");
            }
            if let Some(body) = &e.body {
                tx.execute(
                    "UPDATE kanban_tasks SET body = ?2 WHERE id = ?1",
                    params![id, body],
                )?;
                fields.push("body");
            }
            if let Some(p) = e.priority {
                tx.execute(
                    "UPDATE kanban_tasks SET priority = ?2 WHERE id = ?1",
                    params![id, p],
                )?;
                fields.push("priority");
            }
            for (col, v) in [
                ("assignee", clearable(&e.assignee)),
                ("model_override", clearable(&e.model_override)),
                ("provider_override", clearable(&e.provider_override)),
                ("reasoning_effort", clearable(&e.reasoning_effort)),
            ] {
                if let Some(val) = v {
                    if col == "assignee" && t.status == "running" {
                        return Err(conflict("reassign a running task with reclaim first"));
                    }
                    tx.execute(
                        &format!("UPDATE kanban_tasks SET {col} = ?2 WHERE id = ?1"),
                        params![id, val],
                    )?;
                    fields.push(col);
                }
            }
            if !fields.is_empty() {
                tx.execute(
                    "UPDATE kanban_tasks SET updated_at = ?2 WHERE id = ?1",
                    params![id, now_s()],
                )?;
                let kind = if fields == ["assignee"] {
                    "assigned"
                } else {
                    "edited"
                };
                emit(
                    &tx,
                    &t.board,
                    Some(&id),
                    kind,
                    Some(serde_json::json!({"fields": fields})),
                    None,
                )?;
            }
            let out = get_task_in(&tx, &id)?;
            tx.commit()?;
            Ok(out)
        })
        .await
    }

    pub async fn kanban_set_status(
        &self,
        id: &str,
        to: &str,
        ch: StatusChange,
    ) -> Result<KanbanTask> {
        let (id, to) = (id.to_owned(), to.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            set_status_in(&tx, &id, &to, &ch)?;
            let t = get_task_in(&tx, &id)?;
            tx.commit()?;
            Ok(t)
        })
        .await
    }

    /// Applies one status to several tasks; each result is `Ok` or the reason it was refused.
    pub async fn kanban_bulk_status(
        &self,
        ids: &[String],
        to: &str,
        ch: StatusChange,
    ) -> Result<Vec<(String, std::result::Result<(), String>)>> {
        let (ids, to) = (ids.to_vec(), to.to_owned());
        self.write(move |conn| {
            let mut out = Vec::new();
            for id in ids {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let r = set_status_in(&tx, &id, &to, &ch);
                match r {
                    Ok(()) => {
                        tx.commit()?;
                        out.push((id, Ok(())));
                    }
                    Err(StoreError::Sqlite(e)) => return Err(StoreError::Sqlite(e)),
                    Err(e) => out.push((id, Err(e.to_string()))),
                }
            }
            Ok(out)
        })
        .await
    }

    pub async fn kanban_delete_task(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            if t.status == "running" {
                return Err(conflict("reclaim the running task before deleting it"));
            }
            for sql in [
                "DELETE FROM kanban_links WHERE parent_id = ?1 OR child_id = ?1",
                "DELETE FROM kanban_comments WHERE task_id = ?1",
                "DELETE FROM kanban_attachments WHERE task_id = ?1",
                "DELETE FROM kanban_runs WHERE task_id = ?1",
                "DELETE FROM kanban_tasks WHERE id = ?1",
            ] {
                tx.execute(sql, params![id])?;
            }
            emit(&tx, &t.board, Some(&id), "deleted", None, None)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Takes a running task back: it goes to `ready` (or `todo` when a parent is open).
    pub async fn kanban_reclaim(&self, id: &str, reason: Option<&str>) -> Result<KanbanTask> {
        let (id, reason) = (id.to_owned(), reason.map(str::to_owned));
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            if t.status != "running" {
                return Err(conflict("only a running task can be reclaimed"));
            }
            clear_worker(&tx, &id, "reclaimed", reason.as_deref(), None)?;
            let status = if open_parents(&tx, &id)?.is_empty() {
                "ready"
            } else {
                "todo"
            };
            tx.execute(
                "UPDATE kanban_tasks SET status = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, status, now_s()],
            )?;
            emit(
                &tx,
                &t.board,
                Some(&id),
                "reclaimed",
                reason.map(|r| serde_json::json!({"reason": r})),
                None,
            )?;
            let out = get_task_in(&tx, &id)?;
            tx.commit()?;
            Ok(out)
        })
        .await
    }

    pub async fn kanban_add_comment(
        &self,
        id: &str,
        author: &str,
        body: &str,
    ) -> Result<KanbanComment> {
        let (id, author, body) = (id.to_owned(), author.trim().to_owned(), body.to_owned());
        if body.trim().is_empty() {
            return Err(invalid("a comment cannot be empty"));
        }
        text("comment", &body, MAX_BODY)?;
        text("author", &author, 100)?;
        let author = if author.is_empty() {
            "user".to_owned()
        } else {
            author
        };
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let t = get_task_in(&tx, &id)?;
            let now = now_s();
            tx.execute(
                "INSERT INTO kanban_comments (task_id, author, body, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, author, body, now],
            )?;
            let cid = tx.last_insert_rowid();
            emit(&tx, &t.board, Some(&id), "commented", Some(serde_json::json!({"author": author})), None)?;
            tx.commit()?;
            Ok(KanbanComment { id: cid, task_id: id, author, body, created_at: now })
        })
        .await
    }

    pub async fn kanban_link(&self, parent: &str, child: &str) -> Result<()> {
        let (p, c) = (parent.to_owned(), child.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            link_in(&tx, &p, &c)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn kanban_unlink(&self, parent: &str, child: &str) -> Result<bool> {
        let (p, c) = (parent.to_owned(), child.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let n = tx.execute(
                "DELETE FROM kanban_links WHERE parent_id = ?1 AND child_id = ?2",
                params![p, c],
            )?;
            if n > 0 {
                let child = get_task_in(&tx, &c)?;
                emit(
                    &tx,
                    &child.board,
                    Some(&c),
                    "unlinked",
                    Some(serde_json::json!({"parent": p})),
                    None,
                )?;
                if child.status == "todo" && open_parents(&tx, &c)?.is_empty() {
                    tx.execute(
                        "UPDATE kanban_tasks SET status = 'ready', updated_at = ?2 WHERE id = ?1",
                        params![c, now_s()],
                    )?;
                    emit(&tx, &child.board, Some(&c), "promoted", None, None)?;
                }
            }
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }

    // ------------------------------------------------------- detail & events

    pub async fn kanban_detail(&self, id: &str) -> Result<KanbanDetail> {
        let id = id.to_owned();
        self.read(move |conn| {
            // The events first: what one of them announces was written with it, so the reads that follow see it.
            let events = events_where(conn, "task_id = ?1", params![id], 200, true)?;
            let task = get_task_in(conn, &id)?;
            let comments = {
                let mut s = conn.prepare(
                    "SELECT id, task_id, author, body, created_at FROM kanban_comments WHERE task_id = ?1 ORDER BY id",
                )?;
                let rows = s.query_map(params![id], |r| {
                    Ok(KanbanComment { id: r.get(0)?, task_id: r.get(1)?, author: r.get(2)?, body: r.get(3)?, created_at: r.get(4)? })
                })?;
                rows.collect::<crate::sql::Result<Vec<_>>>()?
            };
            let ids = |sql: &str| -> Result<Vec<String>> {
                let mut s = conn.prepare(sql)?;
                let rows = s.query_map(params![id], |r| r.get(0))?;
                Ok(rows.collect::<crate::sql::Result<_>>()?)
            };
            let parents = ids("SELECT parent_id FROM kanban_links WHERE child_id = ?1 ORDER BY parent_id")?;
            let children = ids("SELECT child_id FROM kanban_links WHERE parent_id = ?1 ORDER BY child_id")?;
            let mut child_tasks = Vec::new();
            for c in &children {
                child_tasks.push(get_task_in(conn, c)?);
            }
            let runs = {
                let mut s = conn.prepare(
                    &format!("{RUN_SELECT} WHERE task_id = ?1 ORDER BY id"),
                )?;
                let rows = s.query_map(params![id], run_from_row)?;
                rows.collect::<crate::sql::Result<Vec<_>>>()?
            };
            Ok(KanbanDetail { task, comments, events, parents, children, child_tasks, runs })
        })
        .await
    }

    /// Distinct assignees and tenants seen on a board's tasks.
    pub async fn kanban_facets(&self, board: &str) -> Result<(Vec<String>, Vec<String>)> {
        let board = board.to_owned();
        self.read(move |conn| {
            let col = |c: &str| -> Result<Vec<String>> {
                let mut s = conn.prepare(&format!(
                    "SELECT DISTINCT {c} FROM kanban_tasks WHERE board = ?1 AND {c} IS NOT NULL ORDER BY {c}"
                ))?;
                let rows = s.query_map(params![board], |r| r.get(0))?;
                Ok(rows.collect::<crate::sql::Result<_>>()?)
            };
            Ok((col("assignee")?, col("tenant")?))
        })
        .await
    }

    /// Id of the newest event of a board (0 when none).
    pub async fn kanban_latest_event(&self, board: &str) -> Result<i64> {
        let board = board.to_owned();
        self.read(move |conn| {
            Ok(conn.query_row(
                "SELECT COALESCE(MAX(id), 0) FROM kanban_events WHERE board = ?1",
                params![board],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// Events of a board after `since`, oldest first (at most 500).
    pub async fn kanban_events_since(&self, board: &str, since: i64) -> Result<Vec<KanbanEvent>> {
        let board = board.to_owned();
        self.read(move |conn| {
            events_where(
                conn,
                "board = ?1 AND id > ?2",
                params![board, since],
                MAX_EVENTS,
                false,
            )
        })
        .await
    }

    // -------------------------------------------------------------- settings

    pub async fn kanban_settings(&self) -> Result<KanbanSettings> {
        self.read(|conn| {
            Ok(KanbanSettings {
                orchestrator_profile: setting(conn, "orchestrator_profile")?.unwrap_or_default(),
                default_assignee: setting(conn, "default_assignee")?.unwrap_or_default(),
                auto_decompose: setting(conn, "auto_decompose")?.as_deref() != Some("0"),
                auto_promote_children: setting(conn, "auto_promote_children")?.as_deref()
                    != Some("0"),
            })
        })
        .await
    }

    pub async fn kanban_update_settings(
        &self,
        orchestrator_profile: Option<String>,
        default_assignee: Option<String>,
        auto_decompose: Option<bool>,
        auto_promote_children: Option<bool>,
    ) -> Result<KanbanSettings> {
        for v in [&orchestrator_profile, &default_assignee]
            .into_iter()
            .flatten()
        {
            text("profile", v, 100)?;
        }
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(v) = orchestrator_profile {
                set_setting(&tx, "orchestrator_profile", v.trim())?;
            }
            if let Some(v) = default_assignee {
                set_setting(&tx, "default_assignee", v.trim())?;
            }
            if let Some(v) = auto_decompose {
                set_setting(&tx, "auto_decompose", if v { "1" } else { "0" })?;
            }
            if let Some(v) = auto_promote_children {
                set_setting(&tx, "auto_promote_children", if v { "1" } else { "0" })?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
        self.kanban_settings().await
    }
}

fn events_where(
    conn: &Connection,
    cond: &str,
    args: impl crate::sql::Params,
    limit: u32,
    newest_first_then_reverse: bool,
) -> Result<Vec<KanbanEvent>> {
    let order = if newest_first_then_reverse {
        "DESC"
    } else {
        "ASC"
    };
    let sql = format!(
        "SELECT id, board, task_id, kind, payload, created_at, run_id FROM kanban_events \
         WHERE {cond} ORDER BY id {order} LIMIT {limit}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(args, |r| {
        let payload: Option<String> = r.get(4)?;
        Ok(KanbanEvent {
            id: r.get(0)?,
            board: r.get(1)?,
            task_id: r.get(2)?,
            kind: r.get(3)?,
            payload: payload.and_then(|p| serde_json::from_str(&p).ok()),
            created_at: r.get(5)?,
            run_id: r.get(6)?,
        })
    })?;
    let mut out: Vec<KanbanEvent> = rows.collect::<crate::sql::Result<_>>()?;
    if newest_first_then_reverse {
        out.reverse();
    }
    Ok(out)
}

/// Échéance (secondes Unix) et étiquettes d'une tâche.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KanbanMeta {
    pub due: Option<i64>,
    pub labels: Vec<String>,
}

/// Nettoie des étiquettes : sans `#`, ni espaces, ni virgules, en minuscules, 30 caractères, dix au plus, sans doublon.
pub fn clean_labels<I: IntoIterator<Item = String>>(raw: I) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in raw {
        let l: String = l
            .trim()
            .trim_start_matches('#')
            .chars()
            .filter(|c| !c.is_whitespace() && *c != ',')
            .take(30)
            .collect::<String>()
            .to_lowercase();
        if !l.is_empty() && !out.contains(&l) && out.len() < 10 {
            out.push(l);
        }
    }
    out
}

impl Store {
    /// Fixe l'échéance (`Some(None)` l'efface) et/ou les étiquettes d'une tâche ; `None` laisse inchangé.
    pub async fn kanban_set_meta(
        &self,
        id: &str,
        due: Option<Option<i64>>,
        labels: Option<Vec<String>>,
    ) -> Result<()> {
        if due.is_none() && labels.is_none() {
            return Ok(());
        }
        let id = id.to_owned();
        let labels = labels.map(clean_labels);
        self.write(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO kanban_task_meta (task_id) VALUES (?1)",
                params![id],
            )?;
            if let Some(d) = due {
                conn.execute(
                    "UPDATE kanban_task_meta SET due = ?2 WHERE task_id = ?1",
                    params![id, d],
                )?;
            }
            if let Some(l) = labels {
                let json = serde_json::to_string(&l).unwrap_or_else(|_| "[]".into());
                conn.execute(
                    "UPDATE kanban_task_meta SET labels = ?2 WHERE task_id = ?1",
                    params![id, json],
                )?;
            }
            Ok(())
        })
        .await
    }

    /// Échéances et étiquettes des tâches d'un tableau (celles qui en ont).
    pub async fn kanban_meta(
        &self,
        board: &str,
    ) -> Result<std::collections::HashMap<String, KanbanMeta>> {
        let board = board.to_owned();
        self.read(move |conn| {
            let mut s = conn.prepare(
                "SELECT m.task_id, m.due, m.labels FROM kanban_task_meta m \
                 JOIN kanban_tasks t ON t.id = m.task_id WHERE t.board = ?1",
            )?;
            let rows = s.query_map(params![board], |r| {
                let labels: String = r.get(2)?;
                Ok((
                    r.get::<_, String>(0)?,
                    KanbanMeta {
                        due: r.get(1)?,
                        labels: serde_json::from_str(&labels).unwrap_or_default(),
                    },
                ))
            })?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Échéance et étiquettes d'une tâche (vides sans entrée).
    pub async fn kanban_meta_one(&self, id: &str) -> Result<KanbanMeta> {
        let id = id.to_owned();
        self.read(move |conn| {
            let row = conn.query_row(
                "SELECT due, labels FROM kanban_task_meta WHERE task_id = ?1",
                params![id],
                |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?)),
            );
            Ok(match row {
                Ok((due, l)) => KanbanMeta {
                    due,
                    labels: serde_json::from_str(&l).unwrap_or_default(),
                },
                Err(crate::sql::Error::QueryReturnedNoRows) => KanbanMeta::default(),
                Err(e) => return Err(e.into()),
            })
        })
        .await
    }
}
