//! The `delegation.*` configuration section (sub-agents).

use neo_store::config::{Config, ConfigError, MAX_CHILDREN_RANGE};
use std::fs;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

#[test]
fn delegation_defaults_to_three_children() {
    assert_eq!(Config::default().delegation.max_children, 3);
    assert_eq!(MAX_CHILDREN_RANGE, 1..=5);
    assert_eq!(load_yaml("llm: {}\n").unwrap().delegation.max_children, 3);
}

#[test]
fn delegation_parses_roundtrips_and_is_bounded() {
    let cfg = load_yaml("delegation:\n  max_children: 5\n").unwrap();
    assert_eq!(cfg.delegation.max_children, 5);
    let dir = tempfile::tempdir().unwrap();
    cfg.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
    for bad in ["0", "6"] {
        assert!(matches!(
            load_yaml(&format!("delegation:\n  max_children: {bad}\n")),
            Err(ConfigError::Invalid(m)) if m.contains("delegation.max_children")
        ));
    }
    assert!(
        load_yaml("delegation:\n  depth: 2\n").is_err(),
        "unknown key"
    );
}

#[test]
fn child_timeout_defaults_to_ten_minutes_and_is_bounded() {
    assert_eq!(Config::default().delegation.child_timeout_s, 600);
    let cfg = load_yaml("delegation:\n  child_timeout_s: 3600\n").unwrap();
    assert_eq!(cfg.delegation.child_timeout_s, 3600);
    for bad in ["59", "14401"] {
        assert!(matches!(
            load_yaml(&format!("delegation:\n  child_timeout_s: {bad}\n")),
            Err(ConfigError::Invalid(m)) if m.contains("delegation.child_timeout_s")
        ));
    }
}

#[test]
fn the_limits_of_turns_sub_agents_and_rate_limits_are_settings() {
    let d = Config::default();
    assert_eq!(d.tools.max_concurrent_turns, 2);
    assert_eq!(d.tools.max_waiting_turns, 100);
    assert_eq!(d.delegation.llm_concurrency, 2);
    assert_eq!(d.delegation.explore_rounds, 25);
    assert_eq!(d.fallback.rate_limit_retries, 2);
    assert_eq!(d.fallback.rate_limit_max_wait_secs, 30);
    let cfg = load_yaml(
        "tools:\n  max_concurrent_turns: 6\ndelegation:\n  llm_concurrency: 8\n  explore_rounds: 60\n\
         fallback:\n  rate_limit_retries: 5\n  rate_limit_max_wait_secs: 120\n",
    )
    .unwrap();
    assert_eq!(cfg.tools.max_concurrent_turns, 6);
    assert_eq!(cfg.delegation.llm_concurrency, 8);
    assert_eq!(cfg.delegation.explore_rounds, 60);
    assert_eq!(cfg.fallback.rate_limit_retries, 5);
    assert_eq!(cfg.fallback.rate_limit_max_wait_secs, 120);
    for (section, key, bad) in [
        ("tools", "max_concurrent_turns", "65"),
        ("tools", "max_waiting_turns", "0"),
        ("delegation", "llm_concurrency", "0"),
        ("delegation", "explore_rounds", "201"),
        ("fallback", "rate_limit_retries", "11"),
        ("fallback", "rate_limit_max_wait_secs", "0"),
        ("fallback", "transient_retries", "6"),
        ("fallback", "order", "random"),
    ] {
        let name = format!("{section}.{key}");
        assert!(
            matches!(
                load_yaml(&format!("{section}:\n  {key}: {bad}\n")),
                Err(ConfigError::Invalid(m)) if m.contains(&name)
            ),
            "{name}"
        );
    }
}
