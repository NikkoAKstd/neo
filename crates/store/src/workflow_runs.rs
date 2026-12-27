//! The graphs of dependent tasks (table `workflow_runs`). The spec and the state are opaque here;
//! `neo_server::workflow` writes and reads them.

use crate::sessions::now_ms;
use crate::sql::{params, Row};
use crate::{Result, SessionId, Store};

/// Runs a session keeps; the oldest ones that are over leave first.
const KEPT_PER_SESSION: i64 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRow {
    pub id: String,
    pub session: SessionId,
    pub status: String,
    pub spec: String,
    pub state: String,
    /// Milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
}

const SELECT: &str =
    "SELECT id, session_id, status, spec, state, created_at, updated_at FROM workflow_runs";

fn row(r: &Row<'_>) -> crate::sql::Result<WorkflowRow> {
    Ok(WorkflowRow {
        id: r.get(0)?,
        session: SessionId(r.get(1)?),
        status: r.get(2)?,
        spec: r.get(3)?,
        state: r.get(4)?,
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
    })
}

impl Store {
    /// Saves a run of `session` (new, or again: the spec and the creation date stay).
    pub async fn workflow_save(
        &self,
        id: &str,
        session: &SessionId,
        status: &str,
        spec: String,
        state: String,
    ) -> Result<()> {
        let (id, session, status) = (id.to_owned(), session.0.clone(), status.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute(
                "INSERT INTO workflow_runs (id, session_id, status, spec, state, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) \
                 ON CONFLICT(id) DO UPDATE SET status = excluded.status, state = excluded.state, \
                 updated_at = excluded.updated_at",
                params![id, session, status, spec, state, now],
            )?;
            tx.execute(
                "DELETE FROM workflow_runs WHERE session_id = ?1 AND status <> 'running' AND id NOT IN \
                 (SELECT id FROM workflow_runs WHERE session_id = ?1 ORDER BY created_at DESC, id LIMIT ?2)",
                params![session, KEPT_PER_SESSION],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// A run of `session`; one of another session does not exist.
    pub async fn workflow_get(&self, session: &SessionId, id: &str) -> Result<Option<WorkflowRow>> {
        let (session, id) = (session.0.clone(), id.to_owned());
        self.read(move |conn| {
            let mut st = conn.prepare(&format!("{SELECT} WHERE session_id = ?1 AND id = ?2"))?;
            let mut rows = st.query_map(params![session, id], row)?;
            Ok(rows.next().transpose()?)
        })
        .await
    }

    /// The runs of `session`, newest first.
    pub async fn workflow_list(&self, session: &SessionId) -> Result<Vec<WorkflowRow>> {
        let session = session.0.clone();
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "{SELECT} WHERE session_id = ?1 ORDER BY created_at DESC, id"
            ))?;
            let rows = st.query_map(params![session], row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The runs written as at work, of every session.
    pub async fn workflow_running(&self) -> Result<Vec<WorkflowRow>> {
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "{SELECT} WHERE status = 'running' ORDER BY created_at, id"
            ))?;
            let rows = st.query_map([], row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Nothing is at work on this run any more. `false`: it was not written as at work.
    pub async fn workflow_interrupt(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.write(move |conn| {
            Ok(conn.execute(
                "UPDATE workflow_runs SET status = 'interrupted', updated_at = ?1 \
                 WHERE id = ?2 AND status = 'running'",
                params![now_ms(), id],
            )? == 1)
        })
        .await
    }
}
