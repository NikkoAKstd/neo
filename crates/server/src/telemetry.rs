//! Export OpenTelemetry (`telemetry.*`) : un span par tour et un span fils par appel d'outil, en OTLP/HTTP JSON
//! (`<otlp_endpoint>/v1/traces`).
//!
//! Aucun contenu n'est exporté (ni message, ni argument, ni résultat) : des noms d'outils, le modèle, des nombres de
//! jetons, des durées et l'issue. L'envoi ne bloque jamais un tour : une file bornée, un travailleur, et un span de
//! trop est abandonné. Les erreurs d'envoi ne sont comptées que (jamais le corps de la réponse, jamais les en-têtes).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use neo_store::config::{read_secret, Config};
use serde_json::{json, Value};
use tokio::sync::mpsc;

const QUEUE: usize = 256;

/// Un appel d'outil terminé.
pub struct ToolSpan {
    pub name: String,
    pub end_ns: u64,
    pub duration_s: f64,
    pub error: bool,
}

/// Un tour terminé.
pub struct TurnSpan {
    pub session: String,
    pub model: String,
    pub end_ns: u64,
    pub duration_s: f64,
    /// `ok`, `error` ou `interrupted`.
    pub outcome: &'static str,
    pub usage: Option<(u32, u32)>,
    pub tools: Vec<ToolSpan>,
}

pub struct Telemetry {
    tx: mpsc::Sender<TurnSpan>,
    dropped: AtomicU64,
}

pub fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

fn hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    if crate::auth::os_random(&mut b).is_err() {
        b.fill(1);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn attr(k: &str, v: Value) -> Value {
    json!({"key": k, "value": v})
}
fn s(v: &str) -> Value {
    json!({"stringValue": v})
}
fn i(v: u64) -> Value {
    json!({"intValue": v.to_string()})
}

/// Le document OTLP d'un tour.
pub fn document(service: &str, t: &TurnSpan) -> Value {
    let trace = hex(16);
    let root = hex(8);
    let dur = |sec: f64| (sec.max(0.0) * 1e9) as u64;
    let code = |err: bool| if err { 2 } else { 1 };
    let mut spans = vec![{
        let mut a = vec![
            attr("gen_ai.request.model", s(&t.model)),
            attr("neo.session", s(&t.session)),
            attr("neo.outcome", s(t.outcome)),
        ];
        if let Some((p, c)) = t.usage {
            a.push(attr("gen_ai.usage.input_tokens", i(p.into())));
            a.push(attr("gen_ai.usage.output_tokens", i(c.into())));
        }
        json!({
            "traceId": trace, "spanId": root, "name": "neo.turn", "kind": 1,
            "startTimeUnixNano": t.end_ns.saturating_sub(dur(t.duration_s)).to_string(),
            "endTimeUnixNano": t.end_ns.to_string(),
            "attributes": a,
            "status": {"code": code(t.outcome == "error")},
        })
    }];
    for tool in &t.tools {
        spans.push(json!({
            "traceId": trace, "spanId": hex(8), "parentSpanId": root,
            "name": format!("tool {}", tool.name), "kind": 1,
            "startTimeUnixNano": tool.end_ns.saturating_sub(dur(tool.duration_s)).to_string(),
            "endTimeUnixNano": tool.end_ns.to_string(),
            "attributes": [attr("gen_ai.tool.name", s(&tool.name))],
            "status": {"code": code(tool.error)},
        }));
    }
    json!({"resourceSpans": [{
        "resource": {"attributes": [
            attr("service.name", s(service)),
            attr("service.version", s(env!("CARGO_PKG_VERSION"))),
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
        let (tx, mut rx) = mpsc::channel::<TurnSpan>(QUEUE);
        let me = Arc::new(Telemetry {
            tx,
            dropped: AtomicU64::new(0),
        });
        let me2 = me.clone();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(u64::from(timeout)))
            .build()
            .ok()?;
        tokio::spawn(async move {
            let mut failures = 0u64;
            while let Some(span) = rx.recv().await {
                let mut req = http
                    .post(&url)
                    .header("content-type", "application/json")
                    .body(document(&service, &span).to_string());
                let mut complete = true;
                for (k, v) in &headers {
                    match neo_core::llm::expand_vars(v, &|n| read_secret(&home, n)) {
                        Some(v) => req = req.header(k, v),
                        None => complete = false,
                    }
                }
                let ok = complete && req.send().await.is_ok_and(|r| r.status().is_success());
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

    /// Met un tour en file ; ne bloque jamais (file pleine : abandonné).
    pub fn turn(&self, span: TurnSpan) {
        if self.tx.try_send(span).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_becomes_a_root_span_with_one_child_per_tool_and_no_content() {
        let d = document(
            "svc",
            &TurnSpan {
                session: "s1".into(),
                model: "m".into(),
                end_ns: 10_000_000_000,
                duration_s: 2.0,
                outcome: "error",
                usage: Some((10, 5)),
                tools: vec![ToolSpan {
                    name: "bash".into(),
                    end_ns: 9_000_000_000,
                    duration_s: 1.0,
                    error: false,
                }],
            },
        );
        let spans = d["resourceSpans"][0]["scopeSpans"][0]["spans"]
            .as_array()
            .unwrap();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0]["name"], "neo.turn");
        assert_eq!(spans[0]["status"]["code"], 2);
        assert_eq!(spans[0]["startTimeUnixNano"], "8000000000");
        assert_eq!(spans[1]["parentSpanId"], spans[0]["spanId"]);
        assert_eq!(spans[1]["traceId"], spans[0]["traceId"]);
        assert!(d.to_string().contains("\"gen_ai.usage.output_tokens\""));
    }
}
