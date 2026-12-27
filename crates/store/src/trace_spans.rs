//! Spans of the agent runs (table `trace_spans`), written by `neo_server::tracing`.

use crate::sql::params;
use crate::{Result, SessionId, Store};

/// Spans of one trace read at most.
const MAX_SPANS_READ: i64 = 5000;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SpanRow {
    pub trace_id: String,
    pub span_id: String,
    pub parent_id: Option<String>,
    pub session_id: String,
    pub kind: String,
    pub name: String,
    pub start_us: i64,
    pub duration_us: i64,
    pub status: String,
    /// JSON object.
    pub attrs: String,
}

/// One trace of a session, summed up.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TraceSummary {
    pub trace_id: String,
    pub start_us: i64,
    pub spans: i64,
    pub errors: i64,
    /// Of its `turn` span; `None` while the turn runs.
    pub duration_us: Option<i64>,
    pub status: Option<String>,
}

impl Store {
    /// Writes spans in one transaction; those of a session that is gone are left out.
    pub async fn trace_insert(&self, spans: Vec<SpanRow>) -> Result<()> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            for s in spans {
                tx.execute(
                    "INSERT INTO trace_spans (trace_id, span_id, parent_id, session_id, kind, name, \
                     start_us, duration_us, status, attrs) \
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10 \
                     WHERE EXISTS (SELECT 1 FROM sessions WHERE id = ?4) \
                     ON CONFLICT (trace_id, span_id) DO NOTHING",
                    params![
                        s.trace_id,
                        s.span_id,
                        s.parent_id,
                        s.session_id,
                        s.kind,
                        s.name,
                        s.start_us,
                        s.duration_us,
                        s.status,
                        s.attrs
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The traces of a session, the newest first.
    pub async fn trace_list(&self, session: &SessionId, limit: u32) -> Result<Vec<TraceSummary>> {
        let session = session.0.clone();
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT trace_id, MIN(start_us) AS first, COUNT(*), \
                 SUM(CASE WHEN status = 'error' THEN 1 ELSE 0 END), \
                 MAX(CASE WHEN kind = 'turn' THEN duration_us END), \
                 MAX(CASE WHEN kind = 'turn' THEN status END) \
                 FROM trace_spans WHERE session_id = ?1 GROUP BY trace_id \
                 ORDER BY first DESC LIMIT ?2",
            )?;
            let rows = st
                .query_map(params![session, i64::from(limit)], |r| {
                    Ok(TraceSummary {
                        trace_id: r.get(0)?,
                        start_us: r.get(1)?,
                        spans: r.get(2)?,
                        errors: r.get(3)?,
                        duration_us: r.get(4)?,
                        status: r.get(5)?,
                    })
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// The spans of a trace of a session, in the order they started.
    pub async fn trace_get(&self, session: &SessionId, trace_id: &str) -> Result<Vec<SpanRow>> {
        let (session, trace_id) = (session.0.clone(), trace_id.to_owned());
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT trace_id, span_id, parent_id, session_id, kind, name, start_us, duration_us, \
                 status, attrs FROM trace_spans WHERE session_id = ?1 AND trace_id = ?2 \
                 ORDER BY start_us, span_id LIMIT ?3",
            )?;
            let rows = st
                .query_map(params![session, trace_id, MAX_SPANS_READ], |r| {
                    Ok(SpanRow {
                        trace_id: r.get(0)?,
                        span_id: r.get(1)?,
                        parent_id: r.get(2)?,
                        session_id: r.get(3)?,
                        kind: r.get(4)?,
                        name: r.get(5)?,
                        start_us: r.get(6)?,
                        duration_us: r.get(7)?,
                        status: r.get(8)?,
                        attrs: r.get(9)?,
                    })
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Removes the spans started before `before_us` (retention).
    pub async fn trace_prune(&self, before_us: i64) -> Result<usize> {
        self.write(move |conn| {
            Ok(conn.execute(
                "DELETE FROM trace_spans WHERE start_us < ?1",
                params![before_us],
            )?)
        })
        .await
    }
}
