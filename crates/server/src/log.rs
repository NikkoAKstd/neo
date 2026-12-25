//! Minimal runtime logging: whole lines on stderr, no timestamp (systemd adds
//! them to the journal), no dependency.
//!
//! Hard rule for every caller: a line carries FIXED texts and ids generated
//! by this server (runtime session ids) only, never prompt text, tokens, keys,
//! URLs, provider bodies, titles or paths taken from the wire. One exception,
//! `rest::access_log`: method, a cleaned path, query keys (values only for a
//! short allow-list of filters) and the status of each HTTP request.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_store::config::Config;

/// Where lines go. Cheap to clone; tests inject a capturing sink.
#[derive(Clone)]
pub struct Logger {
    sink: Arc<dyn Fn(&str) + Send + Sync>,
}

impl Logger {
    /// The real sink: stderr. A closed stderr (the terminal or the pipe is gone) loses the line; `eprintln!`
    /// would panic, and every request that logs would then get an empty answer.
    pub fn stderr() -> Logger {
        Logger::with_sink(|line| {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "{line}");
        })
    }

    /// A logger writing every finished line to `sink` (test seam).
    pub fn with_sink(sink: impl Fn(&str) + Send + Sync + 'static) -> Logger {
        Logger {
            sink: Arc::new(sink),
        }
    }

    // Safety net: a line is masked for secrets of known forms before it is written.
    pub fn info(&self, msg: &str) {
        (self.sink)(&format!("neo-server: {}", neo_core::redact::redact(msg)));
    }

    pub fn warn(&self, msg: &str) {
        (self.sink)(&format!(
            "neo-server: WARNING {}",
            neo_core::redact::redact(msg)
        ));
    }
}

impl Default for Logger {
    fn default() -> Logger {
        Logger::stderr()
    }
}

impl std::fmt::Debug for Logger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Logger")
    }
}

/// Rate-limited warnings: at most one printed line per `interval`; the lines
/// held back are counted and the count is appended to the NEXT printed line
/// (`... (N similar lines suppressed)`), so a burst of failures cannot flood
/// the journal.
pub struct RateLimitedWarn {
    interval: Duration,
    state: Mutex<(Option<Instant>, u64)>,
}

impl RateLimitedWarn {
    pub fn new(interval: Duration) -> RateLimitedWarn {
        RateLimitedWarn {
            interval,
            state: Mutex::new((None, 0)),
        }
    }

    /// [`RateLimitedWarn::warn_at`] with the real clock.
    pub fn warn(&self, log: &Logger, msg: &str) {
        self.warn_at(log, Instant::now(), msg);
    }

    /// Warns unless a line was printed less than `interval` before `now`
    /// (injectable clock, for tests).
    pub fn warn_at(&self, log: &Logger, now: Instant, msg: &str) {
        let suppressed = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st
                .0
                .is_some_and(|at| now.saturating_duration_since(at) < self.interval)
            {
                st.1 += 1;
                return;
            }
            st.0 = Some(now);
            std::mem::take(&mut st.1)
        };
        if suppressed == 0 {
            log.warn(msg);
        } else {
            log.warn(&format!("{msg} ({suppressed} similar lines suppressed)"));
        }
    }
}

/// Warns at startup about configuration that makes every turn fail. Names the
/// environment variable only, never a value.
pub fn log_startup_warnings(config: &Config, home: &Path, log: &Logger) {
    if let Some(h) = &config.auth.identity_header {
        log.info(&format!(
            "auth: identity from the header {h:?} of a single sign-on proxy (loopback peers only); \
             Tailscale identity is not used"
        ));
    }
    if config.llm_api_key(home).is_none() {
        log.warn(&format!(
            "no LLM API key: set {} in the environment or in the home .env; \
             turns will fail until it is set",
            config.llm.api_key_env
        ));
    }
}

#[cfg(test)]
mod redaction_tests {
    use super::*;

    #[test]
    fn a_log_line_never_carries_a_secret_of_a_known_form() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let log = Logger::with_sink(move |l| sink.lock().unwrap().push(l.to_owned()));
        log.info(
            "calling https://bob:hunter2xyz@host/x with ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
        );
        log.warn("Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345");
        log.info("tools: daemon reachable");
        let got = lines.lock().unwrap().join("\n");
        assert!(
            !got.contains("hunter2xyz")
                && !got.contains("Ab3dE5")
                && !got.contains("abcdefghijklmnop"),
            "{got}"
        );
        assert!(got.contains("tools: daemon reachable"));
    }
}
