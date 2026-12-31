//! Spans of an agent run, in OpenTelemetry terms: one trace per turn, a span for each model call,
//! tool call, approval, retry, sub-agent and validation, with its parent.
//!
//! A span holds **no content** by construction: names (tool, model), counts, durations and outcomes.
//! Never a message, an argument, a result or an error text.
//!
//! The host gives the agent a [`TraceSource`]; a sub-agent is given the [`TraceScope`] of its parent's
//! span ([`current`] inside a tool call), so that its work hangs under the call that started it.

use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Longest name or text attribute kept, in characters.
const MAX_TEXT: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    Turn,
    Model,
    Tool,
    Approval,
    Retry,
    Subagent,
    Validation,
    Compaction,
    Workflow,
    FanOut,
}

impl SpanKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SpanKind::Turn => "turn",
            SpanKind::Model => "model",
            SpanKind::Tool => "tool",
            SpanKind::Approval => "approval",
            SpanKind::Retry => "retry",
            SpanKind::Subagent => "subagent",
            SpanKind::Validation => "validation",
            SpanKind::Compaction => "compaction",
            SpanKind::Workflow => "workflow",
            SpanKind::FanOut => "fan_out",
        }
    }

    /// Work with an id of its own, that may be cut short and taken up again.
    pub fn is_work(self) -> bool {
        matches!(
            self,
            SpanKind::Turn | SpanKind::Workflow | SpanKind::FanOut | SpanKind::Subagent
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanStatus {
    Ok,
    Error,
    Cancelled,
}

impl SpanStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SpanStatus::Ok => "ok",
            SpanStatus::Error => "error",
            SpanStatus::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attr {
    Int(u64),
    Bool(bool),
    Text(String),
}

impl From<u64> for Attr {
    fn from(v: u64) -> Attr {
        Attr::Int(v)
    }
}
impl From<u32> for Attr {
    fn from(v: u32) -> Attr {
        Attr::Int(u64::from(v))
    }
}
impl From<bool> for Attr {
    fn from(v: bool) -> Attr {
        Attr::Bool(v)
    }
}
impl From<&str> for Attr {
    fn from(v: &str) -> Attr {
        Attr::Text(v.chars().take(MAX_TEXT).collect())
    }
}

/// A finished span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// 32 hexadecimal digits.
    pub trace_id: String,
    /// 16 hexadecimal digits.
    pub span_id: String,
    pub parent_id: Option<String>,
    pub kind: SpanKind,
    pub name: String,
    pub start_ns: u64,
    pub end_ns: u64,
    pub status: SpanStatus,
    pub attrs: Vec<(&'static str, Attr)>,
}

/// Where finished spans go. Must not block.
pub trait SpanSink: Send + Sync {
    fn record(&self, span: Span);
}

/// Gives the agent the scope of the turn of a session (`None`: not traced).
pub trait TraceSource: Send + Sync {
    fn scope(&self, session: &str) -> Option<TraceScope>;
}

/// The place where new spans of one trace hang.
#[derive(Clone)]
pub struct TraceScope {
    trace_id: Arc<str>,
    parent: Option<Arc<str>>,
    sink: Arc<dyn SpanSink>,
    /// Spans the trace may still open.
    left: Arc<AtomicU32>,
}

impl std::fmt::Debug for TraceScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraceScope")
            .field("trace_id", &self.trace_id)
            .field("parent", &self.parent)
            .finish()
    }
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

impl TraceScope {
    /// The top of a new trace, of at most `max_spans` spans.
    pub fn root(trace_id: &str, sink: Arc<dyn SpanSink>, max_spans: u32) -> TraceScope {
        TraceScope {
            trace_id: trace_id.into(),
            parent: None,
            sink,
            left: Arc::new(AtomicU32::new(max_spans)),
        }
    }

    pub fn trace_id(&self) -> &str {
        &self.trace_id
    }

    /// The span new ones hang under.
    pub fn span_id(&self) -> Option<&str> {
        self.parent.as_deref()
    }

    /// Opens a span here. Past the bound of the trace, the span is not recorded.
    pub fn start(&self, kind: SpanKind, name: &str) -> ActiveSpan {
        let recorded = self
            .left
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok();
        let id = format!(
            "{:016x}",
            RandomState::new().hash_one((&*self.trace_id, kind.as_str())) | 1
        );
        ActiveSpan {
            span: recorded.then(|| Span {
                trace_id: self.trace_id.to_string(),
                span_id: id.clone(),
                parent_id: self.parent.as_ref().map(|p| p.to_string()),
                kind,
                name: name.chars().take(MAX_TEXT).collect(),
                start_ns: now_ns(),
                end_ns: 0,
                status: SpanStatus::Cancelled,
                attrs: Vec::new(),
            }),
            // Under an unrecorded span, the children hang under its parent.
            scope: TraceScope {
                parent: if recorded {
                    Some(id.into())
                } else {
                    self.parent.clone()
                },
                ..self.clone()
            },
            started: Instant::now(),
        }
    }
}

/// An open span. Dropped without [`ActiveSpan::end`] (the work was abandoned), it is recorded as
/// cancelled.
pub struct ActiveSpan {
    span: Option<Span>,
    scope: TraceScope,
    started: Instant,
}

impl ActiveSpan {
    /// Where the children of this span hang.
    pub fn scope(&self) -> TraceScope {
        self.scope.clone()
    }

    /// Its id; `None`: past the bound of the trace, it is not recorded.
    pub fn span_id(&self) -> Option<&str> {
        self.span.as_ref().map(|s| s.span_id.as_str())
    }

    /// Sets an attribute (the last value of a key wins).
    pub fn set(&mut self, key: &'static str, value: impl Into<Attr>) {
        if let Some(s) = &mut self.span {
            s.attrs.retain(|(k, _)| *k != key);
            s.attrs.push((key, value.into()));
        }
    }

    pub fn end(mut self, status: SpanStatus) {
        self.close(status);
    }

    fn close(&mut self, status: SpanStatus) {
        if let Some(mut s) = self.span.take() {
            s.status = status;
            // The wall clock gives the start, the monotonic one the duration.
            let took = u64::try_from(self.started.elapsed().as_nanos()).unwrap_or(u64::MAX);
            s.end_ns = s.start_ns.saturating_add(took);
            self.scope.sink.record(s);
        }
    }
}

impl Drop for ActiveSpan {
    fn drop(&mut self) {
        self.close(SpanStatus::Cancelled);
    }
}

tokio::task_local! {
    static CURRENT: TraceScope;
}

/// The scope of the tool call being run on this task.
pub fn current() -> Option<TraceScope> {
    CURRENT.try_with(Clone::clone).ok()
}

/// Runs `work` with `scope` as [`current`].
pub async fn within<F: std::future::Future>(scope: Option<TraceScope>, work: F) -> F::Output {
    match scope {
        Some(scope) => CURRENT.scope(scope, work).await,
        None => work.await,
    }
}
