//! `tools.process`, `tools.files`, `tools.checkpoints` : défauts qui ne changent
//! rien, validation stricte des plages, plancher de l'outil `config` (l'agent ne peut jamais
//! activer ses propres processus d'arrière-plan, ni retirer un garde-fou d'écriture).

use std::fs;
use std::os::unix::fs::PermissionsExt;

use neo_store::config::{Config, ConfigError, CONFIG_FILE};
use neo_store::config_edit::{apply, EditError, EditOp, EditOutcome};
use serde_json::json;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

fn home_with(yaml: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(CONFIG_FILE);
    fs::write(&p, yaml).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    d
}

fn refused(r: Result<EditOutcome, EditError>) -> String {
    match r {
        Err(EditError::Refused(m)) => m,
        other => panic!("expected a floor refusal, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn defaults_are_the_most_prudent_and_change_nothing() {
    let c = Config::default();
    assert!(!c.tools.process.enabled && !c.tools.process.pty);
    assert_eq!(
        (c.tools.process.max_per_session, c.tools.process.max_total),
        (4, 16)
    );
    assert_eq!(c.tools.process.max_lifetime_s, 3600);
    assert!(!c.tools.checkpoints.enabled);
    // The file guards are ON by default, as upstream.
    assert!(c.tools.files.read_before_write && c.tools.files.fuzzy_patch);
    assert!(c.tools.files.syntax_check && c.tools.files.multi_patch);
    assert!(c.tools.files.refuse_binary);
    // Un fichier sans ces clés donne les mêmes défauts.
    let c = load_yaml("tools:\n  enabled: true\n").unwrap();
    assert!(!c.tools.process.enabled && !c.tools.checkpoints.enabled);
}

#[test]
fn a_human_can_enable_everything_in_the_file() {
    let c = load_yaml(
        "tools:\n  process: {enabled: true, pty: true, max_per_session: 2, max_total: 8, \
         max_lifetime_s: 600}\n  files: {read_before_write: true, fuzzy_patch: true, \
         syntax_check: true, multi_patch: true}\n  checkpoints: {enabled: true, \
         max_per_session: 5, max_bytes: 2097152}\n",
    )
    .unwrap();
    assert!(c.tools.process.enabled && c.tools.process.pty);
    assert_eq!(c.tools.process.max_lifetime_s, 600);
    assert!(c.tools.files.read_before_write && c.tools.files.multi_patch);
    assert_eq!(c.tools.checkpoints.max_bytes, 2_097_152);
}

#[test]
fn out_of_range_values_and_unknown_keys_are_refused() {
    for (yaml, needle) in [
        (
            "tools:\n  process: {max_per_session: 0}\n",
            "max_per_session",
        ),
        (
            "tools:\n  process: {max_per_session: 17}\n",
            "max_per_session",
        ),
        ("tools:\n  process: {max_total: 0}\n", "max_total"),
        ("tools:\n  process: {max_total: 65}\n", "max_total"),
        (
            "tools:\n  process: {max_lifetime_s: 59}\n",
            "max_lifetime_s",
        ),
        (
            "tools:\n  process: {max_lifetime_s: 86401}\n",
            "max_lifetime_s",
        ),
        (
            "tools:\n  checkpoints: {max_per_session: 0}\n",
            "max_per_session",
        ),
        (
            "tools:\n  checkpoints: {max_per_session: 101}\n",
            "max_per_session",
        ),
        ("tools:\n  checkpoints: {max_bytes: 1000}\n", "max_bytes"),
        (
            "tools:\n  checkpoints: {max_bytes: 999999999999}\n",
            "max_bytes",
        ),
        ("tools:\n  process: {enable: true}\n", ""),
        ("tools:\n  files: {strict: true}\n", ""),
        ("tools:\n  checkpoints: {on: true}\n", ""),
        ("tools:\n  process: {enabled: maybe}\n", ""),
    ] {
        let e = load_yaml(yaml)
            .err()
            .unwrap_or_else(|| panic!("expected a refusal for:\n{yaml}"))
            .to_string();
        assert!(e.contains(needle), "{yaml}: {e}");
    }
}

#[test]
fn the_agent_can_never_change_these_settings_through_the_config_tool() {
    let yaml = "tools:\n  enabled: true\n  files: {read_before_write: true}\n";
    let d = home_with(yaml);
    for (key, value) in [
        ("tools.process.enabled", json!(true)),
        ("tools.process.pty", json!(true)),
        ("tools.process.max_total", json!(64)),
        ("tools.process", json!({"enabled": true})),
        ("TOOLS.Process.Enabled", json!(true)),
        ("tools.files.read_before_write", json!(false)),
        ("tools.files.refuse_binary", json!(false)),
        ("tools.files.multi_patch", json!(true)),
        ("tools.checkpoints.enabled", json!(true)),
        (
            "tools",
            json!({"enabled": true, "process": {"enabled": true}}),
        ),
        ("tools.process", json!(json!({"enabled": true}).to_string())),
    ] {
        let m = refused(apply(d.path(), key, &EditOp::Set(value)));
        assert!(m.contains("protected"), "{key}: {m}");
    }
    for key in [
        "tools.process",
        "tools.files.read_before_write",
        "tools.checkpoints",
    ] {
        refused(apply(d.path(), key, &EditOp::Unset));
    }
    assert_eq!(
        fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap(),
        yaml
    );
}
