//! What every provider shares: running the scenarios, writing down how they went, and refusing to start against
//! anything but a place made for tests.
//!
//! What is written down names the provider, the scenario, the step that failed and the ids the provider gave to the
//! calls. Never a token, never the text of a message: a step is described by a sentence of this code.

use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use futures::FutureExt;
use serde_json::{json, Value};

/// `Err`: what was expected, in words of this code.
pub type Step<T = ()> = Result<T, String>;

pub fn check(ok: bool, what: &str) -> Step {
    if ok {
        Ok(())
    } else {
        Err(what.to_owned())
    }
}

/// Waits for `pred`; `what` names what never came.
pub async fn wait(what: &str, limit: Duration, pred: impl Fn() -> bool) -> Step {
    wait_for(what, limit, || pred().then_some(())).await
}

pub async fn wait_for<T>(what: &str, limit: Duration, get: impl Fn() -> Option<T>) -> Step<T> {
    let end = Instant::now() + limit;
    loop {
        if let Some(t) = get() {
            return Ok(t);
        }
        if Instant::now() > end {
            return Err(format!("never came: {what}"));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A call to a provider, as it may be shown.
#[derive(Clone, Debug)]
pub struct Call {
    pub method: String,
    pub status: u16,
    /// The name of the error, when there is one.
    pub error: String,
    /// The id the provider gave to the call, to look for it on their side.
    pub id: String,
    /// The relay answered by itself, or changed the answer.
    pub provoked: bool,
}

/// The calls, in order.
#[derive(Clone, Default)]
pub struct Calls(Arc<Mutex<Vec<Call>>>);

impl Calls {
    pub fn add(&self, call: Call) {
        self.0.lock().unwrap().push(call);
    }

    pub fn all(&self) -> Vec<Call> {
        self.0.lock().unwrap().clone()
    }

    pub fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

/// A name or an id of a provider: plain characters, and short. Anything else is not shown.
pub fn plain(s: &str) -> String {
    let ok = s.len() <= 80
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.+/=:".contains(c));
    if ok { s } else { "(not shown)" }.to_owned()
}

pub struct Suite {
    provider: &'static str,
    /// `contract` or `live`.
    coverage: &'static str,
    pub calls: Calls,
    failed: Mutex<Vec<String>>,
    /// Written down for the table of `scripts/connectors.mjs`.
    told: bool,
    /// Between two scenarios: Slack takes about one message a second in a conversation.
    pub pause: Duration,
}

impl Suite {
    pub fn new(provider: &'static str, coverage: &'static str) -> Suite {
        Suite {
            provider,
            coverage,
            calls: Calls::default(),
            failed: Mutex::default(),
            told: matches!(provider, "slack" | "teams" | "programs"),
            pause: Duration::ZERO,
        }
    }

    pub fn live(&self) -> bool {
        self.coverage == "live"
    }

    /// Runs a scenario to its end, whatever happens in it. `simulated`: what the relay did in place of a person.
    pub async fn run(
        &self,
        scenario: &str,
        simulated: &[&str],
        body: impl Future<Output = Step>,
    ) -> bool {
        tokio::time::sleep(self.pause).await;
        let (from, since) = (self.calls.len(), Instant::now());
        let limit = Duration::from_secs(300);
        let got = tokio::time::timeout(limit, AssertUnwindSafe(body).catch_unwind()).await;
        let why = match got {
            Ok(Ok(Ok(()))) => String::new(),
            Ok(Ok(Err(why))) => why,
            // The text of a panic may repeat a message: where it happened is said by the hook.
            Ok(Err(_)) => "the test stopped (its line is in the output)".into(),
            Err(_) => "not finished after 5 minutes".into(),
        };
        let calls = self.calls.all();
        let calls: Vec<Value> = calls[from.min(calls.len())..]
            .iter()
            .map(|c| json!({"method": plain(&c.method), "status": c.status, "error": plain(&c.error), "id": plain(&c.id), "provoked": c.provoked}))
            .collect();
        let ok = why.is_empty();
        self.write(json!({
            "scenario": scenario, "result": if ok { "passed" } else { "failed" }, "why": why,
            "simulated": simulated, "ms": since.elapsed().as_millis() as u64, "calls": calls,
        }));
        if !ok {
            self.failed.lock().unwrap().push(scenario.to_owned());
        }
        ok
    }

    pub fn skip(&self, scenario: &str, why: &str) {
        self.write(
            json!({"scenario": scenario, "result": "skipped", "why": why, "simulated": [], "ms": 0, "calls": []}),
        );
    }

    fn write(&self, mut row: Value) {
        row["provider"] = json!(self.provider);
        row["coverage"] = json!(self.coverage);
        let word = |k: &str| row[k].as_str().unwrap_or_default().to_owned();
        let mut line = format!(
            "{} {} · {}: {}",
            self.provider,
            self.coverage,
            word("scenario"),
            word("result")
        );
        if !word("why").is_empty() {
            line.push_str(&format!(" ({})", word("why")));
        }
        if row["result"] == "failed" {
            for c in row["calls"].as_array().into_iter().flatten() {
                line.push_str(&format!("\n    {c}"));
            }
        }
        eprintln!("{line}");
        let Some(dir) = std::env::var_os("NEO_CONNECTORS_REPORT").filter(|_| self.told) else {
            return;
        };
        let path = std::path::Path::new(&dir);
        std::fs::create_dir_all(path).unwrap();
        let name = format!("{}-{}.jsonl", self.provider, self.coverage);
        let mut open = std::fs::OpenOptions::new();
        let mut f = open
            .create(true)
            .append(true)
            .open(path.join(name))
            .unwrap();
        writeln!(f, "{row}").unwrap();
    }

    /// Fails the test if a scenario did.
    pub fn finish(&self) {
        let failed = self.failed.lock().unwrap();
        assert!(
            failed.is_empty(),
            "{} {}: {}",
            self.provider,
            self.coverage,
            failed.join(", ")
        );
    }
}

// ------------------------------------------------------------------ live

/// The settings of a live run. `None`, once written down why: it was not asked for, or something is missing.
pub fn settings(suite: &Suite, needed: &[&'static str]) -> Option<HashMap<&'static str, String>> {
    quiet_panics();
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    if get("NEO_LIVE").as_deref() != Some("1") {
        suite.skip("all", "NEO_LIVE=1 is not set");
        return None;
    }
    let missing: Vec<&str> = needed
        .iter()
        .copied()
        .filter(|k| get(k).is_none())
        .collect();
    if !missing.is_empty() {
        suite.skip("all", &format!("not set: {}", missing.join(", ")));
        return None;
    }
    Some(needed.iter().map(|k| (*k, get(k).unwrap())).collect())
}

pub fn asked(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

/// The text of a panic may hold what a provider or a person said: only its place is shown.
fn quiet_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|p| {
            let at = p.location().map(ToString::to_string).unwrap_or_default();
            eprintln!("stopped at {at}");
        }));
    });
}

/// Whether a place says by its name that it is made for tests: `test`, `tests` or `testing`, as a word.
pub fn made_for_tests(name: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w.to_lowercase().as_str(), "test" | "tests" | "testing"))
}

/// Tells this run from the others.
pub fn tag() -> String {
    let mut b = [0u8; 4];
    neo_server::auth::os_random(&mut b).unwrap();
    b.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn only_a_place_named_for_tests_is_one() {
    for yes in ["neo test", "Test-neo", "neo_tests", "ACME (testing)"] {
        assert!(made_for_tests(yes), "{yes}");
    }
    for no in ["ACME", "Contest", "latest", "attestation", ""] {
        assert!(!made_for_tests(no), "{no}");
    }
}

#[test]
fn what_is_shown_of_a_provider_is_a_name_or_an_id() {
    assert_eq!(plain("missing_scope"), "missing_scope");
    assert_eq!(plain("hello, my salary is"), "(not shown)");
    assert_eq!(plain(&"a".repeat(81)), "(not shown)");
}

/// A failing scenario, whatever it holds, says nothing but the words of this code.
#[tokio::test]
async fn a_failure_never_repeats_what_was_said() {
    let suite = Suite::new("nobody", "contract");
    assert!(
        !suite
            .run("step", &[], async { check(false, "the answer") })
            .await
    );
    let boom = async {
        // What an `unwrap` does with an error that holds a secret.
        panic!("{}", "xoxb-secret".to_owned());
    };
    assert!(!suite.run("panic", &[], boom).await);
    let told = std::panic::catch_unwind(AssertUnwindSafe(|| suite.finish())).unwrap_err();
    let told = told.downcast_ref::<String>().unwrap();
    assert_eq!(told, "nobody contract: step, panic");
}
