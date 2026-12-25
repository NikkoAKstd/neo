//! `tools.root_socket` / `tools.root_profiles` (phase de développement) : fermé par défaut, validation stricte,
//! et l'agent ne peut jamais l'ouvrir (plancher de l'outil `config`).

use std::fs;

use neo_store::config::{Config, ConfigError};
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
fn closed_by_default() {
    let c = Config::default();
    assert!(c.tools.root_socket.is_none());
    assert!(c.tools.root_profiles.is_empty());
    let c = load_yaml("tools:\n  enabled: true\n").unwrap();
    assert!(c.tools.root_profiles.is_empty());
}

#[test]
fn a_valid_declaration_loads() {
    let c = load_yaml("tools:\n  enabled: true\n  root_socket: /run/neo-tools-root/root.sock\n  root_profiles: [default]\n").unwrap();
    assert_eq!(c.tools.root_profiles, vec!["default".to_string()]);
}

#[test]
fn profiles_without_a_socket_are_refused() {
    assert!(invalid("tools:\n  root_profiles: [default]\n").contains("root_socket"));
}

#[test]
fn bad_sockets_and_names_are_refused() {
    assert!(invalid("tools:\n  root_socket: relatif.sock\n").contains("absolute"));
    // Le socket du démon ordinaire n'est pas celui du démon root.
    assert!(
        invalid("tools:\n  socket: /run/a.sock\n  root_socket: /run/a.sock\n")
            .contains("root_socket")
    );
    let base = "tools:\n  root_socket: /run/r/root.sock\n";
    assert!(invalid(&format!("{base}  root_profiles: [Default]\n")).contains("profile id"));
    assert!(invalid(&format!("{base}  root_profiles: ['../x']\n")).contains("profile id"));
    assert!(invalid(&format!("{base}  root_profiles: [default, default]\n")).contains("twice"));
    assert!(invalid(&format!(
        "{base}  root_profiles: [a1,a2,a3,a4,a5,a6,a7,a8,a9]\n"
    ))
    .contains("8 profiles"));
    // Pas dans le dossier des sockets de profils.
    assert!(invalid("tools:\n  profile_socket: /run/neo-tools/{profile}.sock\n  root_socket: /run/neo-tools/root.sock\n").contains("profile sockets"));
}

#[test]
fn the_agent_cannot_open_it() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), "tools:\n  enabled: true\n").unwrap();
    for key in ["tools.root_profiles", "tools.root_socket"] {
        let r = apply(dir.path(), key, &EditOp::Set(json!(["default"])));
        assert!(matches!(r, Err(EditError::Refused(_))), "{key}: {r:?}");
    }
    assert!(!fs::read_to_string(dir.path().join("config.yaml"))
        .unwrap()
        .contains("root_"));
}
