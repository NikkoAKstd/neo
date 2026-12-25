//! The `cron.*` configuration section.

use neo_store::config::{Config, ConfigError, CRON_APPROVAL_TIMEOUT_RANGE};
use std::fs;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

#[test]
fn cron_defaults_to_disabled_30_minutes_30_days() {
    let c = Config::default().cron;
    assert!(!c.enabled);
    assert_eq!((c.approval_timeout_s, c.retention_days), (1800, 30));
    assert_eq!(CRON_APPROVAL_TIMEOUT_RANGE, 60..=21600);
    assert_eq!(load_yaml("llm: {}\n").unwrap().cron, c);
}

#[test]
fn cron_parses_roundtrips_and_is_bounded() {
    let cfg = load_yaml("cron:\n  enabled: true\n  approval_timeout_s: 60\n  retention_days: 7\n")
        .unwrap();
    assert!(cfg.cron.enabled);
    assert_eq!(cfg.cron.approval_timeout_s, 60);
    let dir = tempfile::tempdir().unwrap();
    cfg.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
    load_yaml("cron:\n  approval_timeout_s: 21600\n").unwrap();
    for bad in [
        "cron:\n  approval_timeout_s: 59\n",
        "cron:\n  approval_timeout_s: 21601\n",
        "cron:\n  retention_days: 0\n",
    ] {
        assert!(
            matches!(load_yaml(bad), Err(ConfigError::Invalid(m)) if m.contains("cron.")),
            "{bad}"
        );
    }
    assert!(load_yaml("cron:\n  tick: 2\n").is_err(), "unknown key");
}
