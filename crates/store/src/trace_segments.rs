//! Where each piece of traced work comes from (table `trace_segments`), written before it starts by
//! `neo_server::tracing`. Identifiers, times and outcomes; never any content.

use crate::sql::{params, Row};
use crate::{Result, SessionId, Store};

/// Segments of one timeline read at most.
const MAX_SEGMENTS_READ: i64 = 2000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegmentRow {
    pub trace_id: String,
    /// The span this work is recorded as, in its trace.
    pub span_id: String,
    /// The durable id of the work: the same each time it is taken up again.
    pub work_id: String,
    pub session_id: String,
    pub kind: String,
    /// The first work of the chain.
    pub flow: String,
    pub cause: String,
    /// `none`, `linked`, `missing` or `expired`.
    pub origin: String,
    pub origin_session: Option<String>,
    pub origin_trace: Option<String>,
    pub origin_span: Option<String>,
    /// Microseconds.
    pub start_us: i64,
    /// `None`: at work, or cut short.
    pub end_us: Option<i64>,
    /// `running`, `ok`, `error`, `cancelled` or `interrupted`.
    pub status: String,
    /// The start of neo it ran in.
    pub instance: String,
    /// The process it ran in, when that was not the server.
    pub process: Option<String>,
}

const COLS: &str = "trace_id, span_id, work_id, session_id, kind, flow, cause, origin, \
     origin_session, origin_trace, origin_span, start_us, end_us, status, instance, process";

fn row(r: &Row<'_>) -> crate::sql::Result<SegmentRow> {
    Ok(SegmentRow {
        trace_id: r.get(0)?,
        span_id: r.get(1)?,
        work_id: r.get(2)?,
        session_id: r.get(3)?,
        kind: r.get(4)?,
        flow: r.get(5)?,
        cause: r.get(6)?,
        origin: r.get(7)?,
        origin_session: r.get(8)?,
        origin_trace: r.get(9)?,
        origin_span: r.get(10)?,
        start_us: r.get(11)?,
        end_us: r.get(12)?,
        status: r.get(13)?,
        instance: r.get(14)?,
        process: r.get(15)?,
    })
}

impl Store {
    /// Writes a segment. One without a `flow` takes that of the trace it is in, else its own work id; one
    /// without an `instance`, that of the trace.
    /// Returns the flow; that of a session that is gone is not written.
    pub async fn segment_begin(&self, s: SegmentRow) -> Result<String> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let (mut flow, mut instance) = (s.flow, s.instance);
            if flow.is_empty() || instance.is_empty() {
                let mut st = tx.prepare(
                    "SELECT flow, instance FROM trace_segments WHERE trace_id = ?1 ORDER BY start_us LIMIT 1",
                )?;
                let mut rows = st.query_map(params![s.trace_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                let (f, i) = rows
                    .next()
                    .transpose()?
                    .unwrap_or_else(|| (s.work_id.clone(), String::new()));
                if flow.is_empty() {
                    flow = f;
                }
                if instance.is_empty() {
                    instance = i;
                }
            }
            tx.execute(
                &format!(
                    "INSERT INTO trace_segments ({COLS}) \
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16 \
                     WHERE EXISTS (SELECT 1 FROM sessions WHERE id = ?4) \
                     ON CONFLICT (trace_id, span_id, work_id) DO NOTHING"
                ),
                params![
                    s.trace_id,
                    s.span_id,
                    s.work_id,
                    s.session_id,
                    s.kind,
                    flow,
                    s.cause,
                    s.origin,
                    s.origin_session,
                    s.origin_trace,
                    s.origin_span,
                    s.start_us,
                    s.end_us,
                    s.status,
                    instance,
                    s.process
                ],
            )?;
            tx.commit()?;
            Ok(flow)
        })
        .await
    }

    /// The segments recorded as these spans are over: `(trace, span, status, end)`.
    pub async fn segments_end(&self, ended: Vec<(String, String, String, i64)>) -> Result<()> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            for (trace, span, status, end) in ended {
                tx.execute(
                    "UPDATE trace_segments SET status = ?3, end_us = ?4 \
                     WHERE trace_id = ?1 AND span_id = ?2 AND status = 'running'",
                    params![trace, span, status, end],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The last segment of a piece of work: in `session`, or in any (`None`), for the ids that several
    /// conversations share (a job, a task).
    pub async fn segment_last(
        &self,
        session: Option<&SessionId>,
        work_id: &str,
    ) -> Result<Option<SegmentRow>> {
        let (session, work_id) = (session.map(|s| s.0.clone()), work_id.to_owned());
        self.read(move |conn| {
            let find = |clause: &str, session: &str| {
                let mut st = conn.prepare(&format!(
                    "SELECT {COLS} FROM trace_segments WHERE work_id = ?1 AND {clause} \
                     ORDER BY start_us DESC LIMIT 1"
                ))?;
                let mut rows = st.query_map(params![work_id, session], row)?;
                rows.next().transpose()
            };
            Ok(match &session {
                Some(s) => find("session_id = ?2", s)?,
                None => find("session_id <> ?2", "")?,
            })
        })
        .await
    }

    /// The segments written as at work, of one session or of all.
    pub async fn segments_running(&self, session: Option<&SessionId>) -> Result<Vec<SegmentRow>> {
        let session = session.map(|s| s.0.clone());
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {COLS} FROM trace_segments WHERE status = 'running' ORDER BY start_us"
            ))?;
            let rows = st
                .query_map([], row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter(|r| session.as_ref().is_none_or(|s| *s == r.session_id))
                .collect())
        })
        .await
    }

    /// The process that worked on these is gone: they were cut short, nobody knows when.
    pub async fn segments_interrupt(&self, cut: Vec<SegmentRow>) -> Result<()> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            for s in cut {
                tx.execute(
                    "UPDATE trace_segments SET status = 'interrupted' WHERE trace_id = ?1 AND \
                     span_id = ?2 AND work_id = ?3 AND status = 'running'",
                    params![s.trace_id, s.span_id, s.work_id],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The segments of a trace of `session`, in the order they started.
    pub async fn segments_of_trace(
        &self,
        session: &SessionId,
        trace: &str,
    ) -> Result<Vec<SegmentRow>> {
        self.segments_where("trace_id = ?2", session, trace).await
    }

    /// Every segment of `session` in the chain `id` belongs to (`id`: a trace, a run, a workflow, a
    /// Matrix run, a sub-agent, a job), with what else ran in the same traces. In the order they started;
    /// empty: nothing is known of `id`.
    pub async fn segments_of_chain(
        &self,
        session: &SessionId,
        id: &str,
    ) -> Result<Vec<SegmentRow>> {
        let (own, wanted) = (session.0.clone(), id.to_owned());
        let flow = self
            .read(move |conn| {
                let mut st = conn.prepare(
                    "SELECT flow FROM trace_segments \
                     WHERE session_id = ?1 AND (work_id = ?2 OR trace_id = ?2 OR flow = ?2) \
                     ORDER BY CASE WHEN work_id = ?2 THEN 0 WHEN trace_id = ?2 THEN 1 ELSE 2 END, \
                     start_us LIMIT 1",
                )?;
                let mut rows = st.query_map(params![own, wanted], |r| r.get::<_, String>(0))?;
                Ok(rows.next().transpose()?)
            })
            .await?;
        let Some(flow) = flow else {
            return Ok(Vec::new());
        };
        self.segments_where(
            "trace_id IN (SELECT trace_id FROM trace_segments WHERE session_id = ?1 AND flow = ?2)",
            session,
            &flow,
        )
        .await
    }

    /// The first segment of each trace of `session`, the newest first.
    pub async fn segments_first(&self, session: &SessionId, limit: u32) -> Result<Vec<SegmentRow>> {
        let session = session.0.clone();
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {COLS} FROM trace_segments s WHERE session_id = ?1 AND kind <> 'job' AND \
                 NOT EXISTS (SELECT 1 FROM trace_segments e WHERE e.trace_id = s.trace_id AND \
                 e.kind <> 'job' AND (e.start_us < s.start_us OR \
                 (e.start_us = s.start_us AND e.span_id < s.span_id))) \
                 ORDER BY start_us DESC LIMIT ?2"
            ))?;
            let rows = st
                .query_map(params![session, i64::from(limit)], row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    async fn segments_where(
        &self,
        clause: &'static str,
        session: &SessionId,
        id: &str,
    ) -> Result<Vec<SegmentRow>> {
        let (session, id) = (session.0.clone(), id.to_owned());
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {COLS} FROM trace_segments WHERE session_id = ?1 AND {clause} \
                 ORDER BY start_us, span_id LIMIT ?3"
            ))?;
            let rows = st
                .query_map(params![session, id, MAX_SEGMENTS_READ], row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Which start of neo each of these segments ran in, in any session: `(trace, span)`. `None`: it is not
    /// there any more.
    pub async fn segments_instances(
        &self,
        ids: Vec<(String, String)>,
    ) -> Result<Vec<Option<String>>> {
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT instance FROM trace_segments WHERE trace_id = ?1 AND span_id = ?2 LIMIT 1",
            )?;
            let mut out = Vec::with_capacity(ids.len());
            for (trace, span) in ids {
                let mut rows = st.query_map(params![trace, span], |r| r.get::<_, String>(0))?;
                out.push(rows.next().transpose()?);
            }
            Ok(out)
        })
        .await
    }

    /// For each `(trace, span)`: the spans kept of the trace, and whether that one is among them.
    pub async fn segments_spans(&self, ids: Vec<(String, String)>) -> Result<Vec<(i64, bool)>> {
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN span_id = ?2 THEN 1 ELSE 0 END), 0) \
                 FROM trace_spans WHERE trace_id = ?1",
            )?;
            let mut out = Vec::with_capacity(ids.len());
            for (trace, span) in ids {
                let mut rows = st.query_map(params![trace, span], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? > 0))
                })?;
                out.push(rows.next().transpose()?.unwrap_or((0, false)));
            }
            Ok(out)
        })
        .await
    }

    /// Removes the segments that ended (or, cut short, started) before `before_us`. Work still going on
    /// stays.
    pub async fn segments_prune(&self, before_us: i64) -> Result<usize> {
        self.write(move |conn| {
            Ok(conn.execute(
                "DELETE FROM trace_segments \
                 WHERE status <> 'running' AND COALESCE(end_us, start_us) < ?1",
                params![before_us],
            )?)
        })
        .await
    }
}
