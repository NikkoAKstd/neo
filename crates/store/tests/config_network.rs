//! `tools.network` et `tools.packages` : défauts qui ne changent rien, validation
//! stricte, plancher de l'outil `config` (l'agent ne peut jamais assouplir sa propre politique
//! réseau ni activer l'installation de paquets).

use std::fs;
use std::os::unix::fs::PermissionsExt;

use neo_core::netpolicy::NetMode;
use neo_core::PackagesMode;
use neo_store::config::{Config, ConfigError, CONFIG_FILE};
use neo_store::config_edit::{apply, EditError, EditOp};
use serde_json::json;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

fn invalid(yaml: &str) -> String {
    match load_yaml(yaml) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected a refusal for:\n{yaml}"),
    }
}

#[test]
fn defaults_keep_the_historical_behaviour() {
    let c = Config::default();
    assert_eq!(c.tools.network.mode, NetMode::Open);
    assert!(c.tools.network.allow.is_empty());
    assert_eq!(c.tools.packages, PackagesMode::Deny);
    // Un fichier sans ces clés donne les mêmes défauts.
    let c = load_yaml("tools:\n  enabled: true\n").unwrap();
    assert_eq!(c.tools.network.mode, NetMode::Open);
    assert_eq!(c.tools.packages, PackagesMode::Deny);
    assert_eq!(c.approval_policy().packages, PackagesMode::Deny);
}

#[test]
fn valid_policies_parse() {
    let c = load_yaml(
        "tools:\n  network:\n    mode: allowlist\n    allow: ['@registries', github.com, 'plain.example.com:80']\n  packages: approve\n",
    )
    .unwrap();
    assert_eq!(c.tools.network.mode, NetMode::Allowlist);
    assert_eq!(c.tools.network.rules().len(), 8);
    assert_eq!(c.tools.packages, PackagesMode::Approve);
    assert_eq!(c.approval_policy().packages, PackagesMode::Approve);
    let c = load_yaml("tools:\n  network: {mode: deny}\n").unwrap();
    assert_eq!(c.tools.network.mode, NetMode::Deny);
    let c = load_yaml("tools:\n  network: {mode: open}\n  packages: approve\n").unwrap();
    assert_eq!(c.tools.packages, PackagesMode::Approve);
}

#[test]
fn invalid_policies_are_refused_at_load() {
    for (yaml, needle) in [
        ("tools:\n  network: {mode: permit}\n", ""),
        ("tools:\n  network: {mode: OPEN}\n", ""),
        ("tools:\n  network: {mode: allowlist}\n", "tools.network"),
        (
            "tools:\n  network: {mode: allowlist, allow: []}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: open, allow: [pypi.org]}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: deny, allow: [pypi.org]}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: allowlist, allow: ['*.pypi.org']}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: allowlist, allow: ['127.0.0.1']}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: allowlist, allow: ['169.254.169.254']}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: allowlist, allow: ['localhost']}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: allowlist, allow: ['pypi.org:0']}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: allowlist, allow: ['@unknown']}\n",
            "tools.network",
        ),
        (
            "tools:\n  network: {mode: allowlist, allow: [pypi.org], extra: 1}\n",
            "",
        ),
        ("tools:\n  packages: yes\n", ""),
        ("tools:\n  packages: allow\n", ""),
        ("tools:\n  packages: APPROVE\n", ""),
        // approve sans registre joignable
        (
            "tools:\n  packages: approve\n  network: {mode: deny}\n",
            "tools.packages",
        ),
        (
            "tools:\n  packages: approve\n  network: {mode: allowlist, allow: [example.com]}\n",
            "tools.packages",
        ),
    ] {
        let m = invalid(yaml);
        assert!(m.contains(needle), "{yaml}: {m}");
    }
}

fn home_with(yaml: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(CONFIG_FILE);
    fs::write(&p, yaml).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    d
}

fn refused(r: Result<neo_store::config_edit::EditOutcome, EditError>) -> String {
    match r {
        Err(EditError::Refused(m)) => m,
        other => panic!("expected a floor refusal, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn the_agent_can_never_loosen_its_own_network_policy() {
    let yaml = "tools:\n  enabled: true\n  network: {mode: deny}\n";
    let d = home_with(yaml);
    // Chaque chemin vers la clé : direct, feuille, sous-arbre, casse, valeur JSON passée en chaîne.
    let open = json!({"mode": "open"});
    for (key, value) in [
        ("tools.network", open.clone()),
        ("tools.network.mode", json!("open")),
        ("tools.network.mode", json!("allowlist")),
        ("tools.network.allow", json!(["evil.example.com"])),
        ("TOOLS.Network.Mode", json!("open")),
        ("tools", json!({"enabled": true, "network": open})),
        ("tools.network", json!(open.to_string())),
        ("tools.packages", json!("approve")),
        ("Tools.PACKAGES", json!("approve")),
        ("tools", json!({"enabled": true, "packages": "approve"})),
    ] {
        let m = refused(apply(d.path(), key, &EditOp::Set(value)));
        assert!(m.contains("protected"), "{key}: {m}");
    }
    for key in [
        "tools.network",
        "tools.network.mode",
        "tools.packages",
        "tools",
    ] {
        refused(apply(d.path(), key, &EditOp::Unset));
    }
    assert_eq!(
        fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap(),
        yaml
    );
}

#[test]
fn a_human_edit_of_the_file_still_works() {
    // Le plancher ne bloque que l'outil `config` : le fichier édité à la main est pris en compte.
    let c =
        load_yaml("tools:\n  network: {mode: allowlist, allow: ['@pypi']}\n  packages: approve\n")
            .unwrap();
    assert_eq!(c.tools.network.rules().len(), 2);
}
