//! La section `kanban` de config.yaml.

use neo_store::config::{Config, ConfigError};
use std::fs;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

#[test]
fn kanban_is_on_by_default_but_bounded() {
    let c = Config::default().kanban;
    assert!(c.dispatch);
    assert_eq!((c.max_concurrent, c.max_failures), (2, 2));
    assert_eq!(c.attachment_max_bytes, 25 * 1024 * 1024);
    assert_eq!(load_yaml("llm: {}\n").unwrap().kanban, c);
}

#[test]
fn kanban_parses_roundtrips_and_refuses_out_of_range_values() {
    let cfg = load_yaml(
        "kanban:\n  dispatch: false\n  max_concurrent: 4\n  max_failures: 5\n  tick_s: 5\n",
    )
    .unwrap();
    assert!(!cfg.kanban.dispatch);
    assert_eq!(
        (
            cfg.kanban.max_concurrent,
            cfg.kanban.max_failures,
            cfg.kanban.tick_s
        ),
        (4, 5, 5)
    );
    let dir = tempfile::tempdir().unwrap();
    cfg.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
    for bad in [
        "kanban:\n  max_concurrent: 0\n",
        "kanban:\n  max_concurrent: 17\n",
        "kanban:\n  max_failures: 0\n",
        "kanban:\n  tick_s: 0\n",
        "kanban:\n  heartbeat_s: 4\n",
        "kanban:\n  max_runtime_s: 10\n",
        "kanban:\n  approval_timeout_s: 59\n",
        "kanban:\n  attachment_max_bytes: 10\n",
    ] {
        assert!(
            matches!(load_yaml(bad), Err(ConfigError::Invalid(m)) if m.contains("kanban.")),
            "{bad}"
        );
    }
    assert!(
        load_yaml("kanban:\n  spawn: true\n").is_err(),
        "unknown key"
    );
}
