//! Runs of Matrix mode still at work (tables `fan_out_runs` and `fan_out_agents`): what a restarted server needs to
//! go on. The states are opaque here; `neo_server::fan_out` writes and reads them.

use crate::sessions::now_ms;
use crate::sql::params;
use crate::{Result, SessionId, Store};

/// An unfinished run, as it was last saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanOutRow {
    pub id: String,
    pub session: SessionId,
    pub state: String,
    /// Milliseconds: the last time it moved forward.
    pub updated_at: i64,
    /// In the order of the phases, then of their items.
    pub agents: Vec<FanOutAgentRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanOutAgentRow {
    pub phase: i64,
    pub idx: i64,
    pub state: String,
}

impl Store {
    /// Saves a run of `session` (new, or again).
    pub async fn fan_out_save(&self, id: &str, session: &SessionId, state: String) -> Result<()> {
        let (id, session) = (id.to_owned(), session.0.clone());
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO fan_out_runs (id, session_id, state, updated_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
                params![id, session, state, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    /// Saves agents of a run, all or none. Nothing happens when the run is gone (its session was deleted).
    pub async fn fan_out_save_agents(&self, id: &str, agents: Vec<FanOutAgentRow>) -> Result<()> {
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let known = tx.execute(
                "UPDATE fan_out_runs SET updated_at = ?2 WHERE id = ?1",
                params![id, now_ms()],
            )?;
            if known == 0 {
                return Ok(());
            }
            for a in agents {
                tx.execute(
                    "INSERT INTO fan_out_agents (run_id, phase, idx, state) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT(run_id, phase, idx) DO UPDATE SET state = excluded.state",
                    params![id, a.phase, a.idx, a.state],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Forgets a run: its report was delivered, or nobody waits for it.
    pub async fn fan_out_delete(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.write(move |conn| {
            conn.execute("DELETE FROM fan_out_runs WHERE id = ?1", params![id])?;
            Ok(())
        })
        .await
    }

    /// The runs a previous server left unfinished, the oldest first.
    pub async fn fan_out_unfinished(&self) -> Result<Vec<FanOutRow>> {
        self.read(move |conn| {
            let mut runs = {
                let mut st = conn.prepare(
                    "SELECT id, session_id, state, updated_at FROM fan_out_runs ORDER BY updated_at, id",
                )?;
                let rows = st.query_map([], |r| {
                    Ok(FanOutRow {
                        id: r.get(0)?,
                        session: SessionId(r.get(1)?),
                        state: r.get(2)?,
                        updated_at: r.get(3)?,
                        agents: Vec::new(),
                    })
                })?;
                rows.collect::<crate::sql::Result<Vec<_>>>()?
            };
            let mut st = conn.prepare(
                "SELECT phase, idx, state FROM fan_out_agents WHERE run_id = ?1 ORDER BY phase, idx",
            )?;
            for run in &mut runs {
                let rows = st.query_map(params![run.id], |r| {
                    Ok(FanOutAgentRow {
                        phase: r.get(0)?,
                        idx: r.get(1)?,
                        state: r.get(2)?,
                    })
                })?;
                run.agents = rows.collect::<crate::sql::Result<Vec<_>>>()?;
            }
            Ok(runs)
        })
        .await
    }
}
