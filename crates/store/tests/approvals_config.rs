//! Section `approvals:` de config.yaml : validation stricte, valeurs par défaut, et
//! plancher de l'outil `config` (l'agent ne modifie jamais lui-même ses règles de sécurité).
//!
//! Cas upstream portés : `test_cron_approval_mode.py::TestCronApprovalModeParsing` (défaut `deny`
//! upstream, `card` ici : voir la table de parité), `test_approval.py::TestApprovalModeParsing`,
//! `test_approval_hermes_config_set.py` (écriture des règles d'approbation par l'agent) et
//! `test_approval_config_readonly.py`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use neo_core::{ApprovalMode, CronMode};
use neo_store::config::{Config, ConfigError, CONFIG_FILE};
use neo_store::config_edit::{apply, get_value, EditError, EditOp, BACKUP_FILE};
use serde_json::{json, Value};
use tempfile::TempDir;

fn home_with(yaml: &str) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(CONFIG_FILE);
    fs::write(&p, yaml).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    d
}

fn load(yaml: &str) -> Result<Config, ConfigError> {
    let d = home_with(yaml);
    Config::load(d.path())
}

fn read(d: &Path) -> String {
    fs::read_to_string(d.join(CONFIG_FILE)).unwrap()
}

fn is_refused(r: Result<neo_store::config_edit::EditOutcome, EditError>) -> bool {
    matches!(r, Err(EditError::Refused(m)) if m.contains("protected") && m.contains("by hand"))
}

#[test]
fn defaults_are_manual_and_card() {
    // Comportement historique conservé : une carte pour chaque action, et pour les runs sans humain.
    let c = Config::load(tempfile::tempdir().unwrap().path()).unwrap();
    assert_eq!(c.approvals.mode, ApprovalMode::Manual);
    assert_eq!(c.approvals.cron_mode, CronMode::Card);
    assert!(c.approvals.deny.is_empty() && c.approvals.allow.is_empty());
    let p = c.approvals.policy();
    assert_eq!(p.mode, ApprovalMode::Manual);
}

#[test]
fn modes_parse_strictly() {
    for (word, mode) in [
        ("manual", ApprovalMode::Manual),
        ("smart", ApprovalMode::Smart),
        ("off", ApprovalMode::Off),
    ] {
        let c = load(&format!("approvals:\n  mode: {word}\n")).unwrap();
        assert_eq!(c.approvals.mode, mode, "{word}");
    }
    for (word, mode) in [
        ("card", CronMode::Card),
        ("smart", CronMode::Smart),
        ("deny", CronMode::Deny),
        ("approve", CronMode::Approve),
    ] {
        let c = load(&format!("approvals:\n  cron_mode: {word}\n")).unwrap();
        assert_eq!(c.approvals.cron_mode, mode, "{word}");
    }
    // Ni casse, ni alias, ni booléen YAML, ni valeur inconnue : un fichier ambigu ne démarre pas.
    for bad in [
        "MANUAL", "Smart", "auto", "on", "true", "false", "\"\"", "yolo", "0",
    ] {
        assert!(
            load(&format!("approvals:\n  mode: {bad}\n")).is_err(),
            "mode {bad}"
        );
    }
    for bad in ["off", "OFF", "yes", "false", "maybe", "\"\""] {
        assert!(
            load(&format!("approvals:\n  cron_mode: {bad}\n")).is_err(),
            "cron_mode {bad}"
        );
    }
}

#[test]
fn unknown_keys_and_bad_lists_are_refused() {
    assert!(load("approvals:\n  yolo: true\n").is_err());
    assert!(
        load("approvals:\n  deny: sudo *\n").is_err(),
        "a list, not a string"
    );
    assert!(load("approvals:\n  deny: [\"\"]\n").is_err());
    assert!(load("approvals:\n  allow: [\"   \"]\n").is_err());
    assert!(
        load("approvals:\n  deny: [\"a\\nb\"]\n").is_err(),
        "control characters"
    );
    let long = "x".repeat(300);
    assert!(load(&format!("approvals:\n  allow: [\"{long}\"]\n")).is_err());
    let many: Vec<String> = (0..65).map(|i| format!("\"c{i}\"")).collect();
    assert!(load(&format!("approvals:\n  deny: [{}]\n", many.join(","))).is_err());
    let ok = load("approvals:\n  mode: smart\n  deny: [\"git push --force*\", \"sudo *\"]\n  allow: [\"cargo *\"]\n  cron_mode: deny\n").unwrap();
    assert_eq!(ok.approvals.deny.len(), 2);
    assert_eq!(ok.approvals.allow, ["cargo *"]);
}

const BASE: &str =
    "# mine\napprovals:\n  mode: manual\n  deny:\n  - sudo *\nkanban:\n  max_concurrent: 2\n";

/// Upstream `test_approval_hermes_config_set` : l'agent ne réécrit pas `approvals.*` (la variante
/// upstream est « une commande à approuver », ici l'outil refuse même approuvé).
#[test]
fn the_agent_cannot_edit_approvals_by_any_spelling() {
    let d = home_with(BASE);
    let cases: [(&str, Value); 12] = [
        ("approvals.mode", json!("off")),
        ("approvals.mode", json!("smart")),
        ("approvals.deny", json!([])),
        ("approvals.deny", json!("[]")),
        ("approvals.allow", json!(["*"])),
        ("approvals.cron_mode", json!("approve")),
        ("approvals", json!({"mode": "off"})),
        ("Approvals.Mode", json!("off")),
        ("APPROVALS.DENY", json!([])),
        ("approvals.deny", json!(null)),
        ("approvals.mode", json!("{\"a\":1}")),
        ("approvals.unknown", json!(1)),
    ];
    for (k, v) in cases {
        assert!(
            is_refused(apply(d.path(), k, &EditOp::Set(v.clone()))),
            "set {k} {v}"
        );
        assert!(is_refused(apply(d.path(), k, &EditOp::Unset)), "unset {k}");
    }
    assert_eq!(read(d.path()), BASE, "the file is untouched");
    assert!(!d.path().join(BACKUP_FILE).exists());
}

/// Un sous-arbre qui contient `approvals` (ou une valeur JSON passée en chaîne) ne passe pas non plus.
#[test]
fn a_parent_or_nested_value_cannot_smuggle_approvals() {
    let d = home_with(BASE);
    // Aucune clé de premier niveau n'est modifiable en bloc (inconnue ou plancher) ; ici le plancher.
    for (k, v) in [
        ("approvals", json!("{\"mode\":\"off\"}")),
        ("kanban", json!({"approvals": {"mode": "off"}})),
    ] {
        assert!(apply(d.path(), k, &EditOp::Set(v)).is_err(), "{k}");
    }
    assert_eq!(read(d.path()), BASE);
    // Une écriture ordinaire à côté laisse `approvals` intacte.
    apply(d.path(), "kanban.max_concurrent", &EditOp::Set(json!(3))).unwrap();
    let c = Config::load(d.path()).unwrap();
    assert_eq!(c.kanban.max_concurrent, 3);
    assert_eq!(c.approvals.deny, ["sudo *"]);
    assert_eq!(c.approvals.mode, ApprovalMode::Manual);
}

#[test]
fn approvals_can_be_read() {
    let d = home_with(BASE);
    let c = Config::load(d.path()).unwrap();
    assert_eq!(
        get_value(&c, "approvals.mode").unwrap(),
        Some(json!("manual"))
    );
    assert_eq!(
        get_value(&c, "approvals.cron_mode").unwrap(),
        Some(json!("card"))
    );
    assert_eq!(
        get_value(&c, "approvals.deny").unwrap(),
        Some(json!(["sudo *"]))
    );
}
