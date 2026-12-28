//! The `tools.*` configuration section: defaults, ranges, unknown keys.

use neo_store::config::{Config, ConfigError};
use std::fs;
use std::path::PathBuf;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

#[test]
fn tools_default_to_disabled_with_documented_values() {
    let cfg = Config::default();
    assert!(!cfg.tools.enabled);
    assert_eq!(cfg.tools.socket, PathBuf::from("/run/neo/tools.sock"));
    assert_eq!(cfg.tools.approval_timeout_s, 300);
    assert_eq!(cfg.tools.shell.timeout_s, 60);
    assert!(cfg.tools.allow.always.is_empty());
}

#[test]
fn tools_section_parses_and_roundtrips() {
    let yaml = "tools:\n  enabled: true\n  socket: /run/x/t.sock\n  approval_timeout_s: 45\n  \
                shell:\n    timeout_s: 120\n  allow:\n    always:\n      - \"shell_exec:ls\"\n";
    let cfg = load_yaml(yaml).unwrap();
    assert!(cfg.tools.enabled);
    assert_eq!(cfg.tools.approval_timeout_s, 45);
    assert_eq!(cfg.tools.shell.timeout_s, 120);
    assert_eq!(cfg.tools.allow.always, vec!["shell_exec:ls".to_string()]);
    let dir = tempfile::tempdir().unwrap();
    cfg.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
}

#[test]
fn tools_out_of_range_values_are_refused() {
    for yaml in [
        "tools:\n  approval_timeout_s: 9\n",
        "tools:\n  approval_timeout_s: 601\n",
        "tools:\n  shell:\n    timeout_s: 0\n",
        "tools:\n  shell:\n    timeout_s: 301\n",
        "tools:\n  limits:\n    memory_mb: 63\n",
        "tools:\n  limits:\n    processes: 15\n",
        "tools:\n  limits:\n    cpu_percent: 9\n",
    ] {
        assert!(
            matches!(load_yaml(yaml), Err(ConfigError::Invalid(_))),
            "{yaml}"
        );
    }
    for yaml in [
        "tools:\n  approval_timeout_s: 10\n",
        "tools:\n  approval_timeout_s: 600\n",
        "tools:\n  shell:\n    timeout_s: 1\n",
        "tools:\n  shell:\n    timeout_s: 300\n",
        "tools:\n  limits:\n    memory_mb: 0\n",
        "tools:\n  limits: { memory_mb: 4096, processes: 512, cpu_percent: 400 }\n",
    ] {
        load_yaml(yaml).unwrap();
    }
}

#[test]
fn tools_unknown_keys_are_refused() {
    assert!(load_yaml("tools:\n  enable: true\n").is_err());
    assert!(load_yaml("tools:\n  shell:\n    timeout: 5\n").is_err());
    assert!(load_yaml("tools:\n  allow:\n    sometimes: []\n").is_err());
}

/// The workspace quota is a setting of the tool daemon (`--quota-bytes` in
/// its unit), which cannot read the server's configuration: the server
/// refuses the key like any unknown one instead of accepting a value that
/// nothing reads.
#[test]
fn tools_workspace_quota_is_not_a_server_setting() {
    for yaml in [
        "tools:\n  workspace_quota_mb: 64\n",
        "tools:\n  workspace_quota_mb: 200\n",
    ] {
        let err = load_yaml(yaml).unwrap_err();
        assert!(
            err.to_string().contains("workspace_quota_mb"),
            "{yaml}: {err}"
        );
    }
}

#[test]
fn tools_always_list_is_bounded() {
    let list = |n: usize| {
        let items: String = (0..n).map(|i| format!("      - \"k{i}\"\n")).collect();
        format!("tools:\n  allow:\n    always:\n{items}")
    };
    load_yaml(&list(64)).unwrap();
    assert!(matches!(load_yaml(&list(65)), Err(ConfigError::Invalid(_))));
    assert!(matches!(
        load_yaml("tools:\n  allow:\n    always:\n      - \"\"\n"),
        Err(ConfigError::Invalid(_))
    ));
}

/// An `always` entry longer than the 256 bytes a remembered `pattern_key`
/// may have would validate but never match: refused at load.
#[test]
fn tools_always_entries_fit_the_pattern_key_limit() {
    let entry = |n: usize| {
        format!(
            "tools:\n  allow:\n    always:\n      - \"{}\"\n",
            "k".repeat(n)
        )
    };
    assert_eq!(neo_core::MAX_PATTERN_KEY_BYTES, 256);
    load_yaml(&entry(256)).unwrap();
    for n in [257, 4096, 4097] {
        let err = load_yaml(&entry(n)).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)), "{n}: {err}");
        assert!(err.to_string().contains("256"), "{n}: {err}");
    }
}

#[test]
fn tools_socket_must_be_absolute_and_not_empty() {
    assert!(matches!(
        load_yaml("tools:\n  socket: \"\"\n"),
        Err(ConfigError::Invalid(_))
    ));
    assert!(matches!(
        load_yaml("tools:\n  socket: run/t.sock\n"),
        Err(ConfigError::Invalid(_))
    ));
}

/// Shortened command output (rtk) is on unless the file says otherwise.
#[test]
fn compact_output_is_on_by_default() {
    let on = |y: &str| load_yaml(y).unwrap().tools.shell.compact_output;
    assert!(on("tools:\n  enabled: true\n"));
    assert!(on("tools:\n  shell:\n    timeout_s: 30\n"));
    assert!(!on("tools:\n  shell:\n    compact_output: false\n"));
}
