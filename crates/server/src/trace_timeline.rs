//! What a piece of work went through, across the traces and the processes it ran in: `trace.timeline` and
//! `neo sessions trace --timeline`. Built from the segments (see [`crate::tracing`]) and nothing else: what is
//! not known is said, never filled in.

use std::collections::{HashMap, HashSet};

use neo_store::{SegmentRow, SessionId, Store, StoreError, TraceSummary};
use serde::Serialize;

/// What came before a piece.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Before {
    /// `linked`; `missing` (nothing was recorded of it); `expired` (it is no longer kept).
    pub state: String,
    pub session_id: Option<String>,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
}

/// One segment, as the clients see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Piece {
    pub kind: String,
    /// The durable id of the work.
    pub work_id: String,
    pub cause: String,
    pub trace_id: String,
    pub span_id: String,
    pub start_us: i64,
    /// `None`: at work, or cut short at a time nobody knows.
    pub duration_us: Option<i64>,
    pub status: String,
    /// Its spans: `complete`, `partial` (some are lost), `none` or `open` (it is at work).
    pub recorded: String,
    /// What it goes on with was done by another process: neo restarted in between.
    pub after_restart: bool,
    /// It started inside the piece that opened the trace.
    pub nested: bool,
    pub before: Option<Before>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Timeline {
    /// The durable id of the first work of the chain.
    pub flow: String,
    /// `running`, `interrupted` (cut short, and nothing went on with it) or `over`.
    pub status: String,
    /// Every span is there, and so is everything it follows.
    pub complete: bool,
    /// Processes it went through after the first.
    pub restarts: usize,
    pub segments: Vec<Piece>,
}

fn recorded(s: &SegmentRow, spans: i64, own: bool) -> &'static str {
    match (s.status.as_str(), spans) {
        ("running", _) => "open",
        (_, 0) => "none",
        ("interrupted", _) => "partial",
        _ if own => "complete",
        _ => "partial",
    }
}

/// The pieces of `rows`, in their order.
pub async fn pieces(store: &Store, rows: &[SegmentRow]) -> Result<Vec<Piece>, StoreError> {
    let own = rows
        .iter()
        .map(|s| (s.trace_id.clone(), s.span_id.clone()))
        .collect();
    let spans = store.segments_spans(own).await?;
    let origins = rows
        .iter()
        .map(|s| {
            (
                s.origin_trace.clone().unwrap_or_default(),
                s.origin_span.clone().unwrap_or_default(),
            )
        })
        .collect();
    let earlier = store.segments_instances(origins).await?;
    let mut opened: HashSet<&str> = HashSet::new();
    Ok(rows
        .iter()
        .zip(spans)
        .zip(earlier)
        .map(|((s, (count, own)), earlier)| {
            let state = match (s.origin.as_str(), &earlier) {
                ("linked", None) => "expired",
                (state, _) => state,
            };
            Piece {
                kind: s.kind.clone(),
                work_id: s.work_id.clone(),
                cause: s.cause.clone(),
                trace_id: s.trace_id.clone(),
                span_id: s.span_id.clone(),
                start_us: s.start_us,
                duration_us: s.end_us.map(|e| (e - s.start_us).max(0)),
                status: s.status.clone(),
                recorded: recorded(s, count, own).to_owned(),
                after_restart: earlier.is_some_and(|i| i != s.instance),
                nested: !opened.insert(&s.trace_id),
                before: (state != "none").then(|| Before {
                    state: state.to_owned(),
                    session_id: s.origin_session.clone(),
                    trace_id: s.origin_trace.clone(),
                    span_id: s.origin_span.clone(),
                }),
            }
        })
        .collect())
}

/// The chain that `id` belongs to in `session` (a trace, a run, a workflow, a Matrix run, a sub-agent, a job).
/// `None`: nothing is known of it.
pub async fn read(
    store: &Store,
    session: &SessionId,
    id: &str,
) -> Result<Option<Timeline>, StoreError> {
    let rows = store.segments_of_chain(session, id).await?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let segments = pieces(store, &rows).await?;
    // Cut short, and gone on with since.
    let taken_up: HashSet<(&str, &str)> = rows
        .iter()
        .filter_map(|s| Some((s.origin_trace.as_deref()?, s.origin_span.as_deref()?)))
        .collect();
    let left = rows.iter().any(|s| {
        s.status == "interrupted"
            && s.kind != "subagent"
            && !taken_up.contains(&(s.trace_id.as_str(), s.span_id.as_str()))
    });
    let status = if rows.iter().any(|s| s.status == "running") {
        "running"
    } else if left {
        "interrupted"
    } else {
        "over"
    };
    let instances: HashSet<&str> = rows.iter().map(|s| s.instance.as_str()).collect();
    Ok(Some(Timeline {
        flow: first.flow.clone(),
        status: status.to_owned(),
        complete: segments.iter().all(|p| {
            p.recorded == "complete" && p.before.as_ref().is_none_or(|b| b.state == "linked")
        }),
        restarts: instances.len() - 1,
        segments,
    }))
}

/// A trace of a session, with what its segments say of it.
#[derive(Debug, Clone, Serialize)]
pub struct Trace {
    #[serde(flatten)]
    pub sum: TraceSummary,
    /// Why it started (`message`, `resume`, `report`...); `None`: older than the segments.
    pub cause: Option<String>,
    pub kind: Option<String>,
    pub work_id: Option<String>,
    pub flow: Option<String>,
    /// `linked`, `missing` or `expired`: what it goes on with.
    pub origin: Option<String>,
}

/// The traces of `session`, the newest first; those of which no span was recorded too.
pub async fn traces(
    store: &Store,
    session: &SessionId,
    limit: u32,
) -> Result<Vec<Trace>, StoreError> {
    let mut opened: HashMap<String, SegmentRow> = store
        .segments_first(session, limit)
        .await?
        .into_iter()
        .map(|s| (s.trace_id.clone(), s))
        .collect();
    let with = |mut sum: TraceSummary, s: Option<SegmentRow>| {
        let Some(s) = s else {
            return Trace {
                sum,
                cause: None,
                kind: None,
                work_id: None,
                flow: None,
                origin: None,
            };
        };
        if s.status != "running" {
            sum.status.get_or_insert(s.status);
            sum.duration_us = sum
                .duration_us
                .or(s.end_us.map(|e| (e - s.start_us).max(0)));
        }
        sum.start_us = sum.start_us.min(s.start_us);
        Trace {
            sum,
            cause: Some(s.cause),
            kind: Some(s.kind),
            work_id: Some(s.work_id),
            flow: Some(s.flow),
            origin: Some(s.origin).filter(|o| o != "none"),
        }
    };
    let mut out: Vec<Trace> = store
        .trace_list(session, limit)
        .await?
        .into_iter()
        .map(|t| {
            let s = opened.remove(&t.trace_id);
            with(t, s)
        })
        .collect();
    // Older than the last trace listed, it may have spans this page leaves out.
    let full = out.len() >= limit as usize;
    let oldest = out.last().map_or(0, |t| t.sum.start_us);
    for s in opened.into_values() {
        if full && s.start_us < oldest {
            continue;
        }
        let sum = TraceSummary {
            trace_id: s.trace_id.clone(),
            start_us: s.start_us,
            spans: 0,
            errors: 0,
            duration_us: None,
            status: None,
        };
        out.push(with(sum, Some(s)));
    }
    out.sort_by_key(|t| std::cmp::Reverse(t.sum.start_us));
    out.truncate(limit as usize);
    Ok(out)
}
