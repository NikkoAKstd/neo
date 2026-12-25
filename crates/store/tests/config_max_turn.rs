//! `tools.max_turn_s` : durée maximale d'un tour (défaut 30 min, bornée).

use neo_store::config::{Config, ConfigError};
use std::fs;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

#[test]
fn the_turn_limit_defaults_to_ten_minutes() {
    assert_eq!(Config::default().tools.max_turn_s, 1800);
    assert_eq!(
        load_yaml("tools:\n  enabled: false\n")
            .unwrap()
            .tools
            .max_turn_s,
        1800
    );
}

#[test]
fn the_turn_limit_is_configurable_and_bounded() {
    let cfg = load_yaml("tools:\n  max_turn_s: 3600\n").unwrap();
    assert_eq!(cfg.tools.max_turn_s, 3600);
    for bad in ["0", "59", "14401"] {
        let err = load_yaml(&format!("tools:\n  max_turn_s: {bad}\n")).unwrap_err();
        assert!(err.to_string().contains("tools.max_turn_s"), "{bad}: {err}");
    }
    assert!(load_yaml("tools:\n  max_turn_s: 14400\n").is_ok());
    assert!(load_yaml("tools:\n  max_turn_s: 60\n").is_ok());
}
