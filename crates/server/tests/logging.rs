//! Runtime log lines that do not need a running server.

use std::sync::{Arc, Mutex};

use neo_server::log::{log_startup_warnings, Logger};
use neo_store::config::{write_secret, Config};

const KEY_ENV: &str = "NEO_TEST_NO_SUCH_API_KEY_8731";

fn capture() -> (Logger, Arc<Mutex<Vec<String>>>) {
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = lines.clone();
    (
        Logger::with_sink(move |l| sink.lock().unwrap().push(l.to_owned())),
        lines,
    )
}

#[test]
fn missing_api_key_is_warned_naming_only_the_variable() {
    let home = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(home.path());
    cfg.llm.api_key_env = KEY_ENV.into();
    let (log, lines) = capture();
    log_startup_warnings(&cfg, home.path(), &log);
    let got = lines.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].starts_with("neo-server: WARNING "), "{}", got[0]);
    assert!(got[0].contains(KEY_ENV));
    assert!(!got[0].contains(home.path().to_str().unwrap()));
}

#[test]
fn present_api_key_is_not_warned_and_never_logged() {
    let home = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(home.path());
    cfg.llm.api_key_env = KEY_ENV.into();
    write_secret(home.path(), KEY_ENV, "sk-very-secret-value").unwrap();
    let (log, lines) = capture();
    log_startup_warnings(&cfg, home.path(), &log);
    assert!(lines.lock().unwrap().is_empty());
}

#[test]
fn info_and_warn_lines_are_prefixed_and_timestamp_free() {
    let (log, lines) = capture();
    log.info("listening on 127.0.0.1:9119");
    log.warn("something");
    assert_eq!(
        *lines.lock().unwrap(),
        vec![
            "neo-server: listening on 127.0.0.1:9119".to_owned(),
            "neo-server: WARNING something".to_owned(),
        ]
    );
}

#[test]
fn failed_turn_log_is_rate_limited_to_one_per_second() {
    use neo_server::log::RateLimitedWarn;
    use std::time::{Duration, Instant};

    let (log, lines) = capture();
    let limiter = RateLimitedWarn::new(Duration::from_secs(1));
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    limiter.warn_at(&log, at(0), "turn failed session=a class=x");
    // Three more inside the second: held back and counted.
    for ms in [100, 500, 999] {
        limiter.warn_at(&log, at(ms), "turn failed session=b class=x");
    }
    assert_eq!(lines.lock().unwrap().len(), 1);
    // The second elapsed: printed, with the suppressed count appended.
    limiter.warn_at(&log, at(1000), "turn failed session=c class=x");
    // And the counter was reset.
    limiter.warn_at(&log, at(2500), "turn failed session=d class=x");
    assert_eq!(
        *lines.lock().unwrap(),
        vec![
            "neo-server: WARNING turn failed session=a class=x".to_owned(),
            "neo-server: WARNING turn failed session=c class=x (3 similar lines suppressed)"
                .to_owned(),
            "neo-server: WARNING turn failed session=d class=x".to_owned(),
        ]
    );
}
