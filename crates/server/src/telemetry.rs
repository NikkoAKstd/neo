//! Export OpenTelemetry (`telemetry.otlp_endpoint`) : les spans des tours (voir `crate::tracing`), en OTLP/HTTP JSON
//! (`<otlp_endpoint>/v1/traces`).
//!
//! Aucun contenu n'est exporté (ni message, ni argument, ni résultat) : des noms d'outils et de modèles, des nombres,
//! des durées et des issues. L'envoi ne bloque jamais un tour : une file bornée, un travailleur, et un lot de trop est
//! abandonné. Les erreurs d'envoi ne sont que comptées (jamais le corps de la réponse, jamais les en-têtes).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use neo_core::trace::{Attr, Span, SpanStatus};
use neo_store::config::{read_secret, Config};
use serde_json::{json, Value};
use tokio::sync::mpsc;

const QUEUE: usize = 256;

pub struct Telemetry {
    tx: mpsc::Sender<Vec<(String, Span)>>,
    dropped: AtomicU64,
    /// Batches taken and not sent yet.
    queued: AtomicU64,
}

pub fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

fn attr(k: &str, v: Value) -> Value {
    json!({"key": k, "value": v})
}
fn s(v: &str) -> Value {
    json!({"stringValue": v})
}

fn value(v: &Attr) -> Value {
    match v {
        Attr::Int(n) => json!({"intValue": n.to_string()}),
        Attr::Bool(b) => json!({"boolValue": b}),
        Attr::Text(t) => s(t),
    }
}

/// Le document OTLP d'un lot de spans (`(session, span)`).
pub fn document(service: &str, spans: &[(String, Span)]) -> Value {
    let spans: Vec<Value> = spans
        .iter()
        .map(|(session, span)| {
            let mut a: Vec<Value> = span.attrs.iter().map(|(k, v)| attr(k, value(v))).collect();
            a.push(attr("neo.kind", s(span.kind.as_str())));
            a.push(attr("neo.session", s(session)));
            a.retain({
                let mut seen = std::collections::HashSet::new();
                move |x| seen.insert(x["key"].as_str().unwrap_or("").to_owned())
            });
            let mut out = json!({
                "traceId": span.trace_id, "spanId": span.span_id, "name": span.name, "kind": 1,
                "startTimeUnixNano": span.start_ns.to_string(),
                "endTimeUnixNano": span.end_ns.to_string(),
                "attributes": a,
                // OTLP n'a pas d'état « annulé » : ni succès ni échec.
                "status": {"code": match span.status {
                    SpanStatus::Ok => 1,
                    SpanStatus::Error => 2,
                    SpanStatus::Cancelled => 0,
                }},
            });
            if let Some(p) = &span.parent_id {
                out["parentSpanId"] = json!(p);
            }
            link(&mut out);
            out
        })
        .collect();
    envelope(service, spans)
}

/// Le document OTLP d'une trace relue de la base (`neo sessions trace --otlp`).
pub fn document_of_rows(service: &str, rows: &[neo_store::SpanRow]) -> Value {
    let spans: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut a = vec![
                attr("neo.kind", s(&r.kind)),
                attr("neo.session", s(&r.session_id)),
            ];
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&r.attrs) {
                for (k, v) in m.iter().filter(|(k, _)| *k != "neo.session") {
                    let v = match v {
                        Value::Bool(b) => json!({"boolValue": b}),
                        Value::Number(n) => json!({"intValue": n.to_string()}),
                        other => s(other.as_str().unwrap_or_default()),
                    };
                    a.push(attr(k, v));
                }
            }
            let start = r.start_us.saturating_mul(1000);
            let mut out = json!({
                "traceId": r.trace_id, "spanId": r.span_id, "name": r.name, "kind": 1,
                "startTimeUnixNano": start.to_string(),
                "endTimeUnixNano": start.saturating_add(r.duration_us.saturating_mul(1000)).to_string(),
                "attributes": a,
                "status": {"code": match r.status.as_str() { "ok" => 1, "error" => 2, _ => 0 }},
            });
            if let Some(p) = &r.parent_id {
                out["parentSpanId"] = json!(p);
            }
            link(&mut out);
            out
        })
        .collect();
    envelope(service, spans)
}

/// Le lien OTLP d'un span vers celui dont il reprend le travail, dans une autre trace, d'après ses attributs.
fn link(out: &mut Value) {
    let named = |key: &str| {
        out["attributes"]
            .as_array()?
            .iter()
            .find(|a| a["key"] == key)?["value"]["stringValue"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    if let (Some(trace), Some(span)) = (
        named(crate::tracing::LINK_TRACE),
        named(crate::tracing::LINK_SPAN),
    ) {
        out["links"] = json!([{"traceId": trace, "spanId": span}]);
    }
}

fn envelope(service: &str, spans: Vec<Value>) -> Value {
    json!({"resourceSpans": [{
        "resource": {"attributes": [
            attr("service.name", s(service)),
            attr("service.version", s(crate::VERSION)),
        ]},
        "scopeSpans": [{"scope": {"name": "neo"}, "spans": spans}],
    }]})
}

impl Telemetry {
    /// Démarre le travailleur ; `None` sans `telemetry.otlp_endpoint`.
    pub fn start(config: &Config, home: PathBuf) -> Option<Arc<Telemetry>> {
        let t = &config.telemetry;
        let url = format!(
            "{}/v1/traces",
            t.otlp_endpoint.as_ref()?.trim_end_matches('/')
        );
        let (service, headers, timeout) = (t.service_name.clone(), t.headers.clone(), t.timeout_s);
        let (tx, mut rx) = mpsc::channel::<Vec<(String, Span)>>(QUEUE);
        let me = Arc::new(Telemetry {
            tx,
            queued: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        });
        let me2 = me.clone();
        let http = neo_core::outbound::client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(u64::from(timeout)))
            .build()
            .ok()?;
        tokio::spawn(async move {
            let mut failures = 0u64;
            while let Some(spans) = rx.recv().await {
                let mut req = http
                    .post(&url)
                    .header("content-type", "application/json")
                    .body(document(&service, &spans).to_string());
                let mut complete = true;
                for (k, v) in &headers {
                    match neo_core::llm::expand_vars(v, &|n| read_secret(&home, n)) {
                        Some(v) => req = req.header(k, v),
                        None => complete = false,
                    }
                }
                let ok = complete && req.send().await.is_ok_and(|r| r.status().is_success());
                me2.queued.fetch_sub(1, Ordering::Relaxed);
                if !ok {
                    failures += 1;
                    // First failure and then every 50th: a line, never the answer.
                    if failures == 1 || failures.is_multiple_of(50) {
                        crate::log::Logger::stderr().warn(&format!(
                            "telemetry export failed ({failures} so far, {} dropped)",
                            me2.dropped.load(Ordering::Relaxed)
                        ));
                    }
                }
            }
        });
        Some(me)
    }

    /// Met un lot en file ; ne bloque jamais (file pleine : abandonné).
    pub fn spans(&self, spans: Vec<(String, Span)>) {
        self.queued.fetch_add(1, Ordering::Relaxed);
        if self.tx.try_send(spans).is_err() {
            self.queued.fetch_sub(1, Ordering::Relaxed);
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Waits, a few seconds at most, until what was taken has been sent: a command about to end.
    pub async fn flush(&self) {
        let until = tokio::time::Instant::now() + Duration::from_secs(3);
        while self.queued.load(Ordering::Relaxed) > 0 && tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neo_core::trace::SpanKind;

    #[test]
    fn what_a_span_goes_on_with_is_a_link_not_its_parent() {
        use crate::tracing::{LINK_SPAN, LINK_TRACE};
        let span = Span {
            trace_id: "cd".repeat(16),
            span_id: "2".repeat(16),
            parent_id: None,
            kind: SpanKind::Workflow,
            name: "workflow".into(),
            start_ns: 1,
            end_ns: 2,
            status: SpanStatus::Ok,
            attrs: vec![
                (LINK_TRACE, Attr::Text("ab".repeat(16))),
                (LINK_SPAN, Attr::Text("1".repeat(16))),
            ],
        };
        let d = document("svc", &[("s1".to_owned(), span)]);
        let sent = &d["resourceSpans"][0]["scopeSpans"][0]["spans"][0];
        let link = json!([{"traceId": "ab".repeat(16), "spanId": "1".repeat(16)}]);
        assert_eq!(sent["links"], link, "{d}");
        assert!(sent.get("parentSpanId").is_none());
    }

    #[test]
    fn spans_keep_their_tree_and_their_status() {
        let span = |id: &str, parent: Option<&str>, status| {
            (
                "s1".to_owned(),
                Span {
                    trace_id: "ab".repeat(16),
                    span_id: id.into(),
                    parent_id: parent.map(str::to_owned),
                    kind: SpanKind::Tool,
                    name: "tool bash".into(),
                    start_ns: 8_000_000_000,
                    end_ns: 10_000_000_000,
                    status,
                    attrs: vec![("gen_ai.usage.output_tokens", Attr::Int(5))],
                },
            )
        };
        let d = document(
            "svc",
            &[
                span("a", None, SpanStatus::Error),
                span("b", Some("a"), SpanStatus::Cancelled),
            ],
        );
        let spans = d["resourceSpans"][0]["scopeSpans"][0]["spans"]
            .as_array()
            .unwrap();
        assert_eq!(spans[0]["status"]["code"], 2);
        assert!(spans[0].get("parentSpanId").is_none());
        assert_eq!(spans[1]["status"]["code"], 0);
        assert_eq!(spans[1]["parentSpanId"], "a");
        assert_eq!(spans[0]["startTimeUnixNano"], "8000000000");
        assert!(d.to_string().contains("\"intValue\":\"5\""));
    }
}
