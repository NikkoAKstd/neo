//! `tools.roots` : défaut vide, validation stricte, plancher de l'outil `config`.
//!
//! Cas propres à neo (R:) ; les règles de chemin reprennent l'esprit des gardes d'upstream
//! (`test_web_server_files*`, `test_resolve_path`) : absolu, normalisé, sans `..`, sans racine `/`.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use neo_core::roots::{RootMode, MAX_ROOTS};
use neo_store::config::{Config, ConfigError, CONFIG_FILE};
use neo_store::config_edit::{apply, EditError, EditOp};
use serde_json::json;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

fn roots_yaml(body: &str) -> String {
    format!("tools:\n  roots:\n{body}")
}

fn invalid(yaml: &str) -> String {
    match load_yaml(yaml) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected a refusal for:\n{yaml}"),
    }
}

#[test]
fn r_default_is_an_empty_list() {
    assert!(Config::default().tools.roots.is_empty());
    assert!(load_yaml("tools:\n  enabled: true\n")
        .unwrap()
        .tools
        .roots
        .is_empty());
}

#[test]
fn r_a_valid_list_parses_and_mode_defaults_to_ro() {
    let cfg = load_yaml(&roots_yaml(
        "    - {name: projects, path: /srv/projects}\n    - {name: scratch, path: /srv/scratch, mode: rw}\n",
    ))
    .unwrap();
    assert_eq!(cfg.tools.roots.len(), 2);
    assert_eq!(cfg.tools.roots[0].mode, RootMode::Ro);
    assert_eq!(cfg.tools.roots[1].mode, RootMode::Rw);
}

#[test]
fn r_bad_paths_are_refused() {
    for path in [
        "srv/projects",
        "/",
        "/srv/projects/",
        "/srv//projects",
        "/srv/./projects",
        "/srv/../etc",
        "/etc",
        "/etc/ssh",
        "/proc",
        "/home",
        "/var/lib/neo",
        "/var/lib/neo-tools/workspaces",
        "/root/x",
    ] {
        let e = invalid(&roots_yaml(&format!(
            "    - {{name: p, path: \"{path}\"}}\n"
        )));
        assert!(e.contains("tools.roots"), "{path}: {e}");
    }
}

#[test]
fn r_bad_names_modes_and_fields_are_refused() {
    for body in [
        "    - {name: Projects, path: /srv/p}\n",
        "    - {name: workspace, path: /srv/p}\n",
        "    - {name: \"\", path: /srv/p}\n",
        "    - {name: p, path: /srv/p, mode: rwx}\n",
        "    - {name: p, path: /srv/p, extra: 1}\n",
        "    - {name: p}\n",
    ] {
        assert!(load_yaml(&roots_yaml(body)).is_err(), "{body}");
    }
}

#[test]
fn r_duplicates_and_nesting_are_refused() {
    let dup_name = "    - {name: a, path: /srv/a}\n    - {name: a, path: /srv/b}\n";
    let dup_path = "    - {name: a, path: /srv/a}\n    - {name: b, path: /srv/a}\n";
    let inner = "    - {name: a, path: /srv/a}\n    - {name: b, path: /srv/a/b}\n";
    let outer = "    - {name: a, path: /srv/a/b}\n    - {name: b, path: /srv/a}\n";
    for body in [dup_name, dup_path, inner, outer] {
        assert!(load_yaml(&roots_yaml(body)).is_err(), "{body}");
    }
    // Segments entiers : `/srv/ab` n'est pas sous `/srv/a`.
    assert!(load_yaml(&roots_yaml(
        "    - {name: a, path: /srv/a}\n    - {name: b, path: /srv/ab}\n"
    ))
    .is_ok());
}

#[test]
fn r_the_number_of_roots_is_bounded() {
    let body: String = (0..=MAX_ROOTS)
        .map(|i| format!("    - {{name: r{i}, path: /srv/r{i}}}\n"))
        .collect();
    assert!(load_yaml(&roots_yaml(&body)).is_err());
    let ok: String = (0..MAX_ROOTS)
        .map(|i| format!("    - {{name: r{i}, path: /srv/r{i}}}\n"))
        .collect();
    assert!(load_yaml(&roots_yaml(&ok)).is_ok());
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
fn r_the_agent_can_never_open_itself_a_folder() {
    let d = home_with("tools:\n  enabled: true\n");
    let before = fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap();
    let new_root = json!([{"name": "mine", "path": "/srv/mine", "mode": "rw"}]);
    // Chemin direct, sous-arbre, casse, valeur JSON passée en chaîne : tout est refusé.
    for (key, value) in [
        ("tools.roots", new_root.clone()),
        ("TOOLS.Roots", new_root.clone()),
        ("tools", json!({"enabled": true, "roots": new_root})),
        ("tools.roots", json!(new_root.to_string())),
    ] {
        let m = refused(apply(d.path(), key, &EditOp::Set(value)));
        assert!(m.contains("protected"), "{key}: {m}");
    }
    assert_eq!(
        fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap(),
        before
    );
}

#[test]
fn r_the_agent_cannot_widen_or_drop_an_existing_root() {
    let yaml = "tools:\n  enabled: true\n  roots:\n    - {name: p, path: /srv/p, mode: ro}\n";
    let d = home_with(yaml);
    for key in ["tools.roots", "tools"] {
        refused(apply(d.path(), key, &EditOp::Unset));
    }
    refused(apply(
        d.path(),
        "tools.roots",
        &EditOp::Set(json!([{"name": "p", "path": "/srv/p", "mode": "rw"}])),
    ));
    assert_eq!(
        fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap(),
        yaml
    );
}
