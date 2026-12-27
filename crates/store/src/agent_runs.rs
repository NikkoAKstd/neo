//! The journal of agent turns (tables `agent_runs` and `agent_run_steps`): what `neo_server::runs`
//! writes so that a turn cut short can be inspected and gone on with. No argument, no result and no
//! secret is kept here: the conversation is in `messages`, a step keeps a digest of its arguments.

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension};
use crate::{Result, SessionId, Store};

/// Runs kept per session; the oldest finished ones go first.
const KEPT_PER_SESSION: i64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Completed,
    Failed,
    /// Stopped by the person.
    Cancelled,
    /// Cut short by the server (stop, crash), every call of it having a known fate.
    Interrupted,
    /// Cut short with at least one call whose outcome is unknown.
    NeedsReconciliation,
    /// Gone on with: a later run points to it.
    Resumed,
    /// The person gave it up.
    Abandoned,
    /// The conversation went on without it.
    Superseded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    /// Announced by the model, not started.
    Pending,
    /// Started: the tool was invoked.
    Dispatched,
    Succeeded,
    Failed,
    /// Never started.
    NotRun,
    /// Started and cut short; it only reads, so calling it again changes nothing.
    Interrupted,
    /// Started and cut short: nothing says whether its effect happened.
    UnknownOutcome,
    /// The person checked: it happened.
    ReconciledDone,
    /// The person checked: it did not happen.
    ReconciledNotDone,
}

macro_rules! text_enum {
    ($t:ident { $($v:ident => $s:literal),+ $(,)? }) => {
        impl $t {
            pub fn as_str(self) -> &'static str {
                match self { $($t::$v => $s),+ }
            }

            fn parse(s: &str) -> Option<$t> {
                match s { $($s => Some($t::$v),)+ _ => None }
            }
        }
    };
}

text_enum!(RunStatus {
    Running => "running",
    Completed => "completed",
    Failed => "failed",
    Cancelled => "cancelled",
    Interrupted => "interrupted",
    NeedsReconciliation => "needs_reconciliation",
    Resumed => "resumed",
    Abandoned => "abandoned",
    Superseded => "superseded",
});

text_enum!(StepStatus {
    Pending => "pending",
    Dispatched => "dispatched",
    Succeeded => "succeeded",
    Failed => "failed",
    NotRun => "not_run",
    Interrupted => "interrupted",
    UnknownOutcome => "unknown_outcome",
    ReconciledDone => "reconciled_done",
    ReconciledNotDone => "reconciled_not_done",
});

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RunRecord {
    pub id: String,
    pub session_id: String,
    pub status: RunStatus,
    pub resumable: bool,
    /// JSON written by `neo_server::runs`.
    pub context: String,
    pub user_row_id: i64,
    pub tail_row_id: Option<i64>,
    pub resumed_from: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StepRecord {
    pub seq: i64,
    pub call_id: String,
    pub tool: String,
    pub args_digest: Option<String>,
    pub replay_safe: bool,
    pub status: StepStatus,
    pub note: Option<String>,
    pub created_at: i64,
    pub dispatched_at: Option<i64>,
    pub finished_at: Option<i64>,
}

/// A run about to start.
#[derive(Debug, Clone)]
pub struct NewRun {
    pub id: String,
    pub session: SessionId,
    pub resumable: bool,
    pub context: String,
    pub user_row_id: i64,
    pub resumed_from: Option<String>,
}

const RUN_COLUMNS: &str = "id, session_id, status, resumable, context, user_row_id, tail_row_id, \
                           resumed_from, created_at, updated_at, finished_at";
const STEP_COLUMNS: &str =
    "seq, call_id, tool, args_digest, replay_safe, status, note, created_at, \
                            dispatched_at, finished_at";

fn run_of(r: &crate::sql::Row<'_>) -> crate::sql::Result<RunRecord> {
    let status: String = r.get(2)?;
    Ok(RunRecord {
        id: r.get(0)?,
        session_id: r.get(1)?,
        // A status of a newer version reads as "superseded": nothing is resumed on a guess.
        status: RunStatus::parse(&status).unwrap_or(RunStatus::Superseded),
        resumable: r.get::<_, i64>(3)? != 0,
        context: r.get(4)?,
        user_row_id: r.get(5)?,
        tail_row_id: r.get(6)?,
        resumed_from: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        finished_at: r.get(10)?,
    })
}

fn step_of(r: &crate::sql::Row<'_>) -> crate::sql::Result<StepRecord> {
    let status: String = r.get(5)?;
    Ok(StepRecord {
        seq: r.get(0)?,
        call_id: r.get(1)?,
        tool: r.get(2)?,
        args_digest: r.get(3)?,
        replay_safe: r.get::<_, i64>(4)? != 0,
        status: StepStatus::parse(&status).unwrap_or(StepStatus::UnknownOutcome),
        note: r.get(6)?,
        created_at: r.get(7)?,
        dispatched_at: r.get(8)?,
        finished_at: r.get(9)?,
    })
}

impl Store {
    /// Starts a run. The runs of the session that could still be resumed are superseded: its
    /// conversation goes on. Old finished runs past [`KEPT_PER_SESSION`] are removed.
    pub async fn run_begin(&self, run: NewRun) -> Result<()> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute(
                "UPDATE agent_runs SET status = 'superseded', updated_at = ?2 WHERE session_id = ?1 \
                 AND status IN ('interrupted', 'needs_reconciliation')",
                params![run.session.0, now],
            )?;
            tx.execute(
                "INSERT INTO agent_runs (id, session_id, status, resumable, context, user_row_id, \
                 resumed_from, created_at, updated_at) VALUES (?1, ?2, 'running', ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    run.id,
                    run.session.0,
                    i64::from(run.resumable),
                    run.context,
                    run.user_row_id,
                    run.resumed_from,
                    now
                ],
            )?;
            tx.execute(
                "DELETE FROM agent_runs WHERE session_id = ?1 AND status <> 'running' AND id NOT IN \
                 (SELECT id FROM agent_runs WHERE session_id = ?1 ORDER BY created_at DESC, id DESC LIMIT ?2)",
                params![run.session.0, KEPT_PER_SESSION],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Writes down the calls of one reply, all or none.
    pub async fn run_add_steps(&self, run: &str, calls: Vec<(String, String, bool)>) -> Result<()> {
        let run = run.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let mut seq: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM agent_run_steps WHERE run_id = ?1",
                params![run],
                |r| r.get(0),
            )?;
            let now = now_ms();
            for (call_id, tool, replay_safe) in calls {
                seq += 1;
                tx.execute(
                    "INSERT INTO agent_run_steps (run_id, seq, call_id, tool, replay_safe, status, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6)",
                    params![run, seq, call_id, tool, i64::from(replay_safe), now],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Marks the latest pending step `call_id` as dispatched. `false`: there is none.
    pub async fn run_dispatch_step(
        &self,
        run: &str,
        call_id: &str,
        tool: &str,
        args_digest: &str,
        replay_safe: bool,
    ) -> Result<bool> {
        let (run, call_id, tool, digest) = (
            run.to_owned(),
            call_id.to_owned(),
            tool.to_owned(),
            args_digest.to_owned(),
        );
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE agent_run_steps SET status = 'dispatched', tool = ?3, args_digest = ?4, \
                 replay_safe = ?5, dispatched_at = ?6 WHERE run_id = ?1 AND status = 'pending' AND seq = \
                 (SELECT MAX(seq) FROM agent_run_steps WHERE run_id = ?1 AND call_id = ?2)",
                params![run, call_id, tool, digest, i64::from(replay_safe), now_ms()],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// The call is over: a step never dispatched did not run; a dispatched one took `outcome`
    /// (`None`: cut short, which is unknown unless it only reads).
    pub async fn run_settle_step(
        &self,
        run: &str,
        call_id: &str,
        outcome: Option<StepStatus>,
    ) -> Result<()> {
        let (run, call_id) = (run.to_owned(), call_id.to_owned());
        let outcome = outcome.map(StepStatus::as_str);
        self.write(move |conn| {
            conn.execute(
                "UPDATE agent_run_steps SET finished_at = ?4, status = CASE \
                 WHEN status = 'pending' THEN 'not_run' \
                 WHEN ?3 IS NOT NULL THEN ?3 \
                 WHEN replay_safe <> 0 THEN 'interrupted' \
                 ELSE 'unknown_outcome' END \
                 WHERE run_id = ?1 AND status IN ('pending', 'dispatched') AND seq = \
                 (SELECT MAX(seq) FROM agent_run_steps WHERE run_id = ?1 AND call_id = ?2)",
                params![run, call_id, outcome, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    /// Sets the status of one step that is still `from`.
    pub async fn run_set_step(
        &self,
        run: &str,
        seq: i64,
        from: StepStatus,
        to: StepStatus,
        note: Option<String>,
    ) -> Result<bool> {
        let run = run.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE agent_run_steps SET status = ?4, note = COALESCE(?5, note), finished_at = ?6 \
                 WHERE run_id = ?1 AND seq = ?2 AND status = ?3",
                params![run, seq, from.as_str(), to.as_str(), note, now_ms()],
            )?;
            Ok(n == 1)
        })
        .await
    }

    /// Moves a run from `from` to `to` (compare and set). `tail`: the last row of its session.
    pub async fn run_set_status(
        &self,
        run: &str,
        from: RunStatus,
        to: RunStatus,
        tail: Option<i64>,
    ) -> Result<bool> {
        let run = run.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE agent_runs SET status = ?3, tail_row_id = COALESCE(?4, tail_row_id), \
                 updated_at = ?5, finished_at = COALESCE(finished_at, ?5) WHERE id = ?1 AND status = ?2",
                params![run, from.as_str(), to.as_str(), tail, now_ms()],
            )?;
            Ok(n == 1)
        })
        .await
    }

    pub async fn run_get(&self, run: &str) -> Result<Option<(RunRecord, Vec<StepRecord>)>> {
        let run = run.to_owned();
        self.read(move |conn| {
            let record = conn
                .query_row(
                    &format!("SELECT {RUN_COLUMNS} FROM agent_runs WHERE id = ?1"),
                    params![run],
                    run_of,
                )
                .optional()?;
            let Some(record) = record else {
                return Ok(None);
            };
            let mut st = conn.prepare(&format!(
                "SELECT {STEP_COLUMNS} FROM agent_run_steps WHERE run_id = ?1 ORDER BY seq"
            ))?;
            let steps = st
                .query_map(params![run], step_of)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(Some((record, steps)))
        })
        .await
    }

    /// The runs of a session, the newest first.
    pub async fn runs_of_session(&self, session: &SessionId, limit: u32) -> Result<Vec<RunRecord>> {
        let session = session.0.clone();
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {RUN_COLUMNS} FROM agent_runs WHERE session_id = ?1 \
                 ORDER BY created_at DESC, id DESC LIMIT ?2"
            ))?;
            let rows = st
                .query_map(params![session, i64::from(limit)], run_of)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// The runs a previous server left as `running`, the oldest first.
    /// The runs marked `resumed` that no later run points to: the program stopped, or the database
    /// failed, between the claim and the turn. They wait to be gone on with again. Returns how many.
    pub async fn runs_reopen_unresumed(&self) -> Result<usize> {
        self.write(move |conn| {
            Ok(conn.execute(
                "UPDATE agent_runs SET status = 'interrupted', updated_at = ?1 WHERE status = 'resumed' \
                 AND NOT EXISTS (SELECT 1 FROM agent_runs n WHERE n.resumed_from = agent_runs.id)",
                params![now_ms()],
            )?)
        })
        .await
    }

    pub async fn runs_left_running(&self) -> Result<Vec<RunRecord>> {
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {RUN_COLUMNS} FROM agent_runs WHERE status = 'running' ORDER BY created_at, id"
            ))?;
            let rows = st
                .query_map([], run_of)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }
}
