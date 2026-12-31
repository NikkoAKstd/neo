//! Tracing of the agent runs (`telemetry.*`, see `docs/tracing.md`): one trace per turn, a span for
//! each model call, tool call, approval, retry, sub-agent and validation (see `neo_core::trace`).
//!
//! The spans go to the local database (`telemetry.traces`, pruned after `retention_days`) and, only
//! when `telemetry.otlp_endpoint` is set, to that collector. They hold no content. Nothing here blocks
//! a turn: a bounded queue, one writer, and a span too many is dropped and counted.
//!
//! Each piece of work with an id of its own (a turn, a workflow, a Matrix run, a sub-agent) is also
//! written down as a **segment** before it starts ([`neo_store::SegmentRow`]). The scopes of a trace live
//! in this process only: after a restart, or in a later turn, the work goes on in another trace, and its
//! segment names the one before ([`Why`]). What is not known of an earlier trace is said, never made up.
//!
//! This is operational tracing, not the security audit log: it is sampled, bounded and may lose spans.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::trace::{
    ActiveSpan, Attr, Span, SpanKind, SpanSink, SpanStatus, TraceScope, TraceSource,
};
use neo_store::config::{Config, TelemetrySettings};
use neo_store::{SegmentRow, SessionId, SpanRow, Store};
use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot};

use crate::log::Logger;
use crate::runs::Owners;
use crate::telemetry::Telemetry;

/// Sessions whose last trace is remembered.
const LAST_MAX: usize = 1024;
/// Spans waiting to be written.
const QUEUE: usize = 2048;
/// Spans written in one transaction.
const BATCH: usize = 200;
/// How often the old spans are removed.
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

/// The attributes that name the span this one goes on with; an OTLP link too (see `crate::telemetry`).
pub const LINK_TRACE: &str = "neo.link.trace_id";
pub const LINK_SPAN: &str = "neo.link.span_id";
/// `neo.outcome` of a piece of work the end of the process cut short.
pub const STOPPING: &str = "server_stopping";

/// Why a piece of work starts, and what it takes up.
#[derive(Debug, Clone, Default)]
pub struct Why {
    /// `resume`, `report`, `schedule`...; empty: a message.
    pub cause: &'static str,
    /// The durable id of the work it follows. Without a trace of it, that is said.
    pub follows: Option<String>,
    /// When that work was created (milliseconds): older than what is kept, its trace has expired.
    pub since_ms: Option<i64>,
    /// Its own durable id, when it is not the one of the run.
    pub work: Option<String>,
}

impl Why {
    pub fn of(cause: &'static str) -> Why {
        Why {
            cause,
            ..Why::default()
        }
    }

    pub fn after(cause: &'static str, follows: impl Into<String>) -> Why {
        Why {
            cause,
            follows: Some(follows.into()),
            ..Why::default()
        }
    }

    pub fn since(mut self, ms: i64) -> Why {
        self.since_ms = Some(ms);
        self
    }

    fn cause(&self) -> &'static str {
        match self.cause {
            "" => "message",
            other => other,
        }
    }
}

/// What the segment before is known to be.
enum Origin {
    None,
    Linked(Box<SegmentRow>),
    Missing,
    Expired,
}

impl Origin {
    fn as_str(&self) -> &'static str {
        match self {
            Origin::None => "none",
            Origin::Linked(_) => "linked",
            Origin::Missing => "missing",
            Origin::Expired => "expired",
        }
    }
}

fn now_us() -> i64 {
    i64::try_from(crate::telemetry::now_ns() / 1000).unwrap_or(i64::MAX)
}

fn days_us(days: u32) -> i64 {
    i64::from(days) * 86_400 * 1_000_000
}

/// Several conversations share the ids of the jobs and of the tasks (`cron:…`, `kanban:…`); the others
/// belong to one, and are looked for there only.
fn shared_id(id: &str) -> bool {
    id.contains(':')
}

/// The tool call going on hands `work` over for later (a job, a task): what will do it can name it.
/// Nothing when that call is not traced.
pub async fn handed_over(store: &Store, session: &str, work: &str) {
    let Some(scope) = neo_core::trace::current() else {
        return;
    };
    let now = now_us();
    let _ = store
        .segment_begin(SegmentRow {
            trace_id: scope.trace_id().to_owned(),
            span_id: scope.span_id().unwrap_or_default().to_owned(),
            work_id: work.to_owned(),
            session_id: session.to_owned(),
            kind: "job".into(),
            cause: "handed_over".into(),
            origin: "none".into(),
            start_us: now,
            end_us: Some(now),
            status: "ok".into(),
            ..Default::default()
        })
        .await;
}

/// Notes the work of the processes that are gone as interrupted. `servers`: also that of the server
/// before this one, which only the server may say, at its start. `session`: those of one conversation.
pub async fn settle(store: &Store, owners: &Owners, session: Option<&str>, servers: bool) -> usize {
    let session = session.map(|s| SessionId(s.to_owned()));
    let running = store
        .segments_running(session.as_ref())
        .await
        .unwrap_or_default();
    let mut gone: HashMap<String, bool> = HashMap::new();
    let cut: Vec<SegmentRow> = running
        .into_iter()
        .filter(|s| s.instance != owners.instance())
        .filter(|s| match &s.process {
            None => servers,
            Some(p) => *gone
                .entry(p.clone())
                .or_insert_with(|| owners.is_gone(Some(p))),
        })
        .collect();
    let n = cut.len();
    if n > 0 {
        let _ = store.segments_interrupt(cut).await;
    }
    n
}

enum Message {
    Span(String, Box<Span>),
    Flush(oneshot::Sender<()>),
}

pub struct Tracing {
    settings: TelemetrySettings,
    store: Store,
    export: Option<Arc<Telemetry>>,
    /// Started on the first traced turn: a state is also built outside a runtime (tests, CLI).
    writer: Mutex<Option<mpsc::Sender<Message>>>,
    /// The trace of the last turn of each session: what follows a turn (its title, a review) joins it.
    last: Mutex<HashMap<String, TraceScope>>,
    /// The scope of the turn going on in each session.
    turns: Mutex<HashMap<String, TraceScope>>,
    dropped: Arc<AtomicU64>,
    owners: Arc<Owners>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct SessionSink {
    session: String,
    tx: mpsc::Sender<Message>,
    dropped: Arc<AtomicU64>,
}

impl SpanSink for SessionSink {
    fn record(&self, span: Span) {
        let work = span.kind.is_work();
        let message = Message::Span(self.session.clone(), Box::new(span));
        let Err(refused) = self.tx.try_send(message) else {
            return;
        };
        // The end of a piece of work is not lost: it would be taken for cut short.
        if let (true, mpsc::error::TrySendError::Full(m), Ok(rt)) =
            (work, refused, tokio::runtime::Handle::try_current())
        {
            let tx = self.tx.clone();
            rt.spawn(async move {
                let _ = tx.send(m).await;
            });
            return;
        }
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

/// The attributes of a span as a JSON object.
pub fn attrs_json(attrs: &[(&'static str, Attr)]) -> Value {
    let mut out = Map::new();
    for (k, v) in attrs {
        let v = match v {
            Attr::Int(n) => Value::from(*n),
            Attr::Bool(b) => Value::from(*b),
            Attr::Text(t) => Value::from(t.as_str()),
        };
        out.insert((*k).to_owned(), v);
    }
    Value::Object(out)
}

fn row(session: String, s: &Span) -> SpanRow {
    let us = |ns: u64| i64::try_from(ns / 1000).unwrap_or(i64::MAX);
    SpanRow {
        trace_id: s.trace_id.clone(),
        span_id: s.span_id.clone(),
        parent_id: s.parent_id.clone(),
        session_id: session,
        kind: s.kind.as_str().to_owned(),
        name: s.name.clone(),
        start_us: us(s.start_ns),
        duration_us: us(s.end_ns.saturating_sub(s.start_ns)),
        status: s.status.as_str().to_owned(),
        attrs: attrs_json(&s.attrs).to_string(),
    }
}

/// Is the trace `id` among the `percent` % traced? The same answer for the same id.
fn sampled(id: &str, percent: u32) -> bool {
    let n = id
        .get(..8)
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .unwrap_or(0);
    n % 100 < percent
}

fn random_trace_id() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        b.fill(1);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Tracing {
    /// `None` when nothing would receive a span.
    pub fn new(
        store: Store,
        config: &Config,
        export: Option<Arc<Telemetry>>,
        owners: Arc<Owners>,
    ) -> Option<Arc<Tracing>> {
        let settings = config.telemetry.clone();
        (settings.sample_percent > 0 && (settings.traces || export.is_some())).then(|| {
            Arc::new(Tracing {
                settings,
                store,
                export,
                writer: Mutex::new(None),
                last: Mutex::new(HashMap::new()),
                turns: Mutex::new(HashMap::new()),
                dropped: Arc::new(AtomicU64::new(0)),
                owners,
            })
        })
    }

    fn writer(&self) -> Option<mpsc::Sender<Message>> {
        let mut writer = lock(&self.writer);
        if writer.is_none() {
            let handle = tokio::runtime::Handle::try_current().ok()?;
            let (tx, rx) = mpsc::channel(QUEUE);
            handle.spawn(write(
                rx,
                self.store.clone(),
                self.settings.clone(),
                self.export.clone(),
                self.dropped.clone(),
            ));
            *writer = Some(tx);
        }
        writer.clone()
    }

    /// Opens the trace of a turn of `session`; `trace_id` (32 hex digits) is the id of its run when
    /// it has one. `None`: this turn is not sampled. End it with [`Tracing::end_turn`].
    pub async fn begin_turn(
        &self,
        session: &str,
        trace_id: Option<&str>,
        why: &Why,
    ) -> Option<ActiveSpan> {
        let id = trace_id.map_or_else(random_trace_id, str::to_owned);
        let origin = self.origin(session, why).await;
        let mut root = self
            .root(session, &id, &origin)?
            .start(SpanKind::Turn, "neo.turn");
        root.set("neo.session", session);
        let work = why.work.as_deref().unwrap_or(&id);
        self.segment(&mut root, SpanKind::Turn, session, work, why, origin)
            .await;
        lock(&self.turns).insert(session.to_owned(), root.scope());
        let mut last = lock(&self.last);
        if last.len() >= LAST_MAX && !last.contains_key(session) {
            last.clear();
        }
        last.insert(session.to_owned(), root.scope());
        Some(root)
    }

    /// Opens the span of a piece of work of `session` whose durable id is `work`, under the call that
    /// started it. Taken up again outside any traced call (after a restart, by a person), it gets a trace
    /// of its own; anything else outside a traced call is not traced.
    pub async fn begin_work(
        &self,
        kind: SpanKind,
        name: &str,
        session: &str,
        work: &str,
        why: &Why,
        under: Option<TraceScope>,
    ) -> Option<ActiveSpan> {
        if under.is_none() && why.follows.is_none() {
            return None;
        }
        let origin = self.origin(session, why).await;
        let scope = match under {
            Some(scope) => scope,
            None => self.root(session, &random_trace_id(), &origin)?,
        };
        let mut span = scope.start(kind, name);
        self.segment(&mut span, kind, session, work, why, origin)
            .await;
        Some(span)
    }

    /// The top of a new trace, when it is among those traced. One that goes on with a traced one always is.
    fn root(&self, session: &str, id: &str, origin: &Origin) -> Option<TraceScope> {
        if !matches!(origin, Origin::Linked(_)) && !sampled(id, self.settings.sample_percent) {
            return None;
        }
        let sink = Arc::new(SessionSink {
            session: session.to_owned(),
            tx: self.writer()?,
            dropped: self.dropped.clone(),
        });
        Some(TraceScope::root(
            id,
            sink,
            self.settings.max_spans_per_trace,
        ))
    }

    /// The segment before the one that starts.
    async fn origin(&self, session: &str, why: &Why) -> Origin {
        let Some(work) = &why.follows else {
            return Origin::None;
        };
        let own = SessionId(session.to_owned());
        let here = (!shared_id(work)).then_some(&own);
        match self.store.segment_last(here, work).await {
            Ok(Some(s)) => Origin::Linked(Box::new(s)),
            _ if why.since_ms.is_some_and(|ms| {
                ms.saturating_mul(1000) < now_us() - days_us(self.settings.retention_days)
            }) =>
            {
                Origin::Expired
            }
            _ => Origin::Missing,
        }
    }

    /// Writes the segment of a span that starts, and says on the span where it comes from.
    async fn segment(
        &self,
        span: &mut ActiveSpan,
        kind: SpanKind,
        session: &str,
        work: &str,
        why: &Why,
        origin: Origin,
    ) {
        // Past the bound of the trace: its end would never come.
        let Some(span_id) = span.span_id().map(str::to_owned) else {
            return;
        };
        let trace_id = span.scope().trace_id().to_owned();
        let state = origin.as_str();
        let before = match origin {
            Origin::Linked(s) => Some(s),
            _ => None,
        };
        let written = self
            .store
            .segment_begin(SegmentRow {
                trace_id: trace_id.clone(),
                span_id,
                work_id: work.to_owned(),
                session_id: session.to_owned(),
                kind: kind.as_str().to_owned(),
                flow: before.as_ref().map(|s| s.flow.clone()).unwrap_or_default(),
                cause: why.cause().to_owned(),
                origin: state.to_owned(),
                origin_session: before.as_ref().map(|s| s.session_id.clone()),
                origin_trace: before.as_ref().map(|s| s.trace_id.clone()),
                origin_span: before.as_ref().map(|s| s.span_id.clone()),
                start_us: now_us(),
                end_us: None,
                status: "running".to_owned(),
                instance: self.owners.instance().to_owned(),
                process: self.owners.mine(),
            })
            .await;
        match written {
            Ok(flow) if flow != trace_id => span.set("neo.flow", flow.as_str()),
            Ok(_) => {}
            Err(e) => Logger::stderr().warn(&format!("tracing: cannot write a segment ({e})")),
        }
        if work != trace_id {
            span.set("neo.work_id", work);
        }
        if why.cause() != "message" {
            span.set("neo.cause", why.cause());
        }
        if state != "none" {
            span.set("neo.origin", state);
        }
        if let Some(s) = before {
            span.set(LINK_TRACE, s.trace_id.as_str());
            span.set(LINK_SPAN, s.span_id.as_str());
            span.set("neo.after_restart", s.instance != self.owners.instance());
        }
    }

    /// The trace of the running turn of `session`, or of its last one.
    pub fn latest(&self, session: &str) -> Option<TraceScope> {
        lock(&self.last).get(session).cloned()
    }

    /// The turn of `session` is over. Its sub-agents may still add spans to its trace.
    pub fn end_turn(&self, session: &str) {
        lock(&self.turns).remove(session);
    }

    /// Waits until the spans recorded so far are written.
    pub async fn flush(&self) {
        let Some(tx) = lock(&self.writer).clone() else {
            return;
        };
        let (done, wait) = oneshot::channel();
        if tx.send(Message::Flush(done)).await.is_ok() {
            let _ = wait.await;
        }
        // Then what was handed to the collector, when there is one.
        if let Some(export) = &self.export {
            export.flush().await;
        }
    }
}

impl TraceSource for Tracing {
    fn scope(&self, session: &str) -> Option<TraceScope> {
        lock(&self.turns).get(session).cloned()
    }
}

/// What the end of a span says of its segment: `(trace, span, status, end)`.
fn ended(s: &Span) -> Option<(String, String, String, i64)> {
    if !s.kind.is_work() {
        return None;
    }
    let stopping = s
        .attrs
        .iter()
        .any(|(k, v)| *k == "neo.outcome" && *v == Attr::Text(STOPPING.to_owned()));
    let status = match s.status {
        SpanStatus::Cancelled if stopping => "interrupted",
        other => other.as_str(),
    };
    let end = i64::try_from(s.end_ns / 1000).unwrap_or(i64::MAX);
    Some((
        s.trace_id.clone(),
        s.span_id.clone(),
        status.to_owned(),
        end,
    ))
}

async fn write(
    mut rx: mpsc::Receiver<Message>,
    store: Store,
    settings: TelemetrySettings,
    export: Option<Arc<Telemetry>>,
    dropped: Arc<AtomicU64>,
) {
    let log = Logger::stderr();
    let mut pruned_at: Option<tokio::time::Instant> = None;
    let mut reported = 0u64;
    let mut batch: Vec<Message> = Vec::new();
    while rx.recv_many(&mut batch, BATCH).await > 0 {
        let mut spans: Vec<(String, Span)> = Vec::new();
        let mut waiting = Vec::new();
        for m in batch.drain(..) {
            match m {
                Message::Span(session, span) => spans.push((session, *span)),
                Message::Flush(done) => waiting.push(done),
            }
        }
        if settings.traces {
            let rows: Vec<SpanRow> = spans.iter().map(|(s, p)| row(s.clone(), p)).collect();
            if !rows.is_empty() {
                if let Err(e) = store.trace_insert(rows).await {
                    log.warn(&format!("tracing: cannot write spans ({e})"));
                }
            }
        }
        let over: Vec<_> = spans.iter().filter_map(|(_, s)| ended(s)).collect();
        if !over.is_empty() {
            if let Err(e) = store.segments_end(over).await {
                log.warn(&format!("tracing: cannot close segments ({e})"));
            }
        }
        if pruned_at.is_none_or(|t| t.elapsed() >= PRUNE_EVERY) {
            pruned_at = Some(tokio::time::Instant::now());
            let before = now_us() - days_us(settings.retention_days);
            let _ = store.trace_prune(before).await;
            let _ = store.segments_prune(before).await;
        }
        if let Some(export) = &export {
            if !spans.is_empty() {
                export.spans(spans);
            }
        }
        let lost = dropped.load(Ordering::Relaxed);
        if lost > reported {
            log.warn(&format!("tracing: {lost} span(s) dropped (queue full)"));
            reported = lost;
        }
        for done in waiting {
            let _ = done.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_is_stable_and_bounded() {
        let id = "0000003fabcdef00abcdef00abcdef00"; // 63 % 100
        assert!(sampled(id, 100) && sampled(id, 64));
        assert!(!sampled(id, 63) && !sampled(id, 0));
    }
}
