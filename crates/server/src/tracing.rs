//! Tracing of the agent runs (`telemetry.*`, see `docs/tracing.md`): one trace per turn, a span for
//! each model call, tool call, approval, retry, sub-agent and validation (see `neo_core::trace`).
//!
//! The spans go to the local database (`telemetry.traces`, pruned after `retention_days`) and, only
//! when `telemetry.otlp_endpoint` is set, to that collector. They hold no content. Nothing here blocks
//! a turn: a bounded queue, one writer, and a span too many is dropped and counted.
//!
//! This is operational tracing, not the security audit log: it is sampled, bounded and may lose spans.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::trace::{ActiveSpan, Attr, Span, SpanKind, SpanSink, TraceScope, TraceSource};
use neo_store::config::{Config, TelemetrySettings};
use neo_store::{SpanRow, Store};
use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot};

use crate::log::Logger;
use crate::telemetry::Telemetry;

/// Sessions whose last trace is remembered.
const LAST_MAX: usize = 1024;
/// Spans waiting to be written.
const QUEUE: usize = 2048;
/// Spans written in one transaction.
const BATCH: usize = 200;
/// How often the old spans are removed.
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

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
    /// The scope of the turn going on in each session.
    /// The trace of the last turn of each session: what follows a turn (its title, a review) joins it.
    last: Mutex<HashMap<String, TraceScope>>,
    turns: Mutex<HashMap<String, TraceScope>>,
    dropped: Arc<AtomicU64>,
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
        if self
            .tx
            .try_send(Message::Span(self.session.clone(), Box::new(span)))
            .is_err()
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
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
            })
        })
    }

    fn writer(&self) -> Option<mpsc::Sender<Message>> {
        let mut writer = lock(&self.writer);
        if writer.is_none() {
            let handle = tokio::runtime::Handle::try_current().ok()?;
            let (tx, rx) = mpsc::channel(QUEUE);
            let keep = self
                .settings
                .traces
                .then(|| (self.store.clone(), self.settings.retention_days));
            handle.spawn(write(rx, keep, self.export.clone(), self.dropped.clone()));
            *writer = Some(tx);
        }
        writer.clone()
    }

    /// Opens the trace of a turn of `session`; `trace_id` (32 hex digits) is the id of its run when
    /// it has one. `None`: this turn is not sampled. End it with [`Tracing::end_turn`].
    pub fn begin_turn(&self, session: &str, trace_id: Option<&str>) -> Option<ActiveSpan> {
        let id = trace_id.map_or_else(random_trace_id, str::to_owned);
        if !sampled(&id, self.settings.sample_percent) {
            return None;
        }
        let sink = Arc::new(SessionSink {
            session: session.to_owned(),
            tx: self.writer()?,
            dropped: self.dropped.clone(),
        });
        let mut root = TraceScope::root(&id, sink, self.settings.max_spans_per_trace)
            .start(SpanKind::Turn, "neo.turn");
        root.set("neo.session", session);
        lock(&self.turns).insert(session.to_owned(), root.scope());
        let mut last = lock(&self.last);
        if last.len() >= LAST_MAX && !last.contains_key(session) {
            last.clear();
        }
        last.insert(session.to_owned(), root.scope());
        Some(root)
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

async fn write(
    mut rx: mpsc::Receiver<Message>,
    keep: Option<(Store, u32)>,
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
        if let Some((store, days)) = &keep {
            let rows: Vec<SpanRow> = spans.iter().map(|(s, p)| row(s.clone(), p)).collect();
            if !rows.is_empty() {
                if let Err(e) = store.trace_insert(rows).await {
                    log.warn(&format!("tracing: cannot write spans ({e})"));
                }
            }
            if pruned_at.is_none_or(|t| t.elapsed() >= PRUNE_EVERY) {
                pruned_at = Some(tokio::time::Instant::now());
                let age = i64::from(*days) * 86_400 * 1_000_000;
                let now = i64::try_from(crate::telemetry::now_ns() / 1000).unwrap_or(i64::MAX);
                let _ = store.trace_prune(now - age).await;
            }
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
