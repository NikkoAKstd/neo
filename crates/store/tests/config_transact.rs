//! `config_edit::transact` : la transaction de configuration d'un HUMAIN (`neo plugins`, routes de
//! l'app). Propre à neo (R:) ; les garanties d'écriture sont celles de `apply`, sans plancher.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use neo_store::config::CONFIG_FILE;
use neo_store::config_edit::{apply, transact, transact_with_hook, EditError, EditOp, BACKUP_FILE};
use serde_json::{json, Value};

fn home(yaml: Option<&str>) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    if let Some(y) = yaml {
        fs::write(d.path().join(CONFIG_FILE), y).unwrap();
    }
    d
}

fn read(d: &Path) -> String {
    fs::read_to_string(d.join(CONFIG_FILE)).unwrap()
}

fn set_enabled(doc: &mut Value, names: &[&str]) {
    let plugins = doc
        .as_object_mut()
        .unwrap()
        .entry("plugins")
        .or_insert_with(|| json!({}));
    plugins["enabled"] = json!(names);
}

#[test]
fn writes_atomically_with_a_backup_and_0600() {
    let d = home(Some("plugins:\n  enabled: []\nmodel: x\n"));
    let out = transact(d.path(), |doc| {
        set_enabled(doc, &["acme"]);
        Ok(())
    })
    .unwrap();
    assert!(out.wrote && out.backup);
    assert!(out.changed_paths.iter().any(|p| p == "plugins.enabled"));
    assert!(read(d.path()).contains("acme"));
    assert!(fs::read_to_string(d.path().join(BACKUP_FILE))
        .unwrap()
        .contains("enabled: []"));
    let mode = fs::metadata(d.path().join(CONFIG_FILE))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o600);
}

#[test]
fn a_no_op_edit_writes_nothing_and_creates_no_backup() {
    let d = home(Some("plugins:\n  enabled: [acme]\n"));
    let before = read(d.path());
    let out = transact(d.path(), |_| Ok(())).unwrap();
    assert!(!out.wrote);
    assert_eq!(read(d.path()), before);
    assert!(!d.path().join(BACKUP_FILE).exists());
}

#[test]
fn creates_config_yaml_when_missing() {
    let d = home(None);
    let out = transact(d.path(), |doc| {
        set_enabled(doc, &["acme"]);
        Ok(())
    })
    .unwrap();
    assert!(out.wrote && !out.backup);
    assert!(read(d.path()).contains("acme"));
}

#[test]
fn an_edit_that_makes_the_config_invalid_is_refused_and_nothing_changes() {
    let d = home(Some("plugins:\n  enabled: [acme]\n"));
    let before = read(d.path());
    let r = transact(d.path(), |doc| {
        set_enabled(doc, &["../x"]);
        Ok(())
    });
    assert!(matches!(r, Err(EditError::Invalid(_))), "{r:?}");
    assert_eq!(read(d.path()), before);
    assert!(!d.path().join(BACKUP_FILE).exists());
}

#[test]
fn an_error_from_the_edit_is_reported_and_nothing_changes() {
    let d = home(Some("model: x\n"));
    let r = transact(d.path(), |_| Err("nope".into()));
    assert!(matches!(r, Err(EditError::Invalid(m)) if m == "nope"));
    assert_eq!(read(d.path()), "model: x\n");
}

#[test]
fn an_already_invalid_config_is_never_rewritten() {
    let d = home(Some("plugins:\n  enabled: [\"../x\"]\n"));
    let r = transact(d.path(), |doc| {
        set_enabled(doc, &["acme"]);
        Ok(())
    });
    assert!(matches!(r, Err(EditError::Invalid(_))), "{r:?}");
    assert!(read(d.path()).contains("../x"));
}

#[test]
fn a_concurrent_edit_between_read_and_rename_conflicts() {
    let d = home(Some("plugins:\n  enabled: []\n"));
    let p = d.path().join(CONFIG_FILE);
    let r = transact_with_hook(
        d.path(),
        |doc| {
            set_enabled(doc, &["acme"]);
            Ok(())
        },
        || fs::write(&p, "plugins:\n  enabled: []\nmodel: edited\n").unwrap(),
    );
    assert!(matches!(r, Err(EditError::Conflict)), "{r:?}");
    assert!(read(d.path()).contains("edited") && !read(d.path()).contains("acme"));
}

#[test]
fn refuses_a_symlinked_config() {
    let d = home(None);
    let target = d.path().join("real.yaml");
    fs::write(&target, "model: x\n").unwrap();
    std::os::unix::fs::symlink(&target, d.path().join(CONFIG_FILE)).unwrap();
    let r = transact(d.path(), |doc| {
        set_enabled(doc, &["acme"]);
        Ok(())
    });
    assert!(matches!(r, Err(EditError::Refused(_))), "{r:?}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "model: x\n");
}

#[test]
fn passes_where_the_agent_tool_is_refused_by_the_floor() {
    let d = home(Some("plugins:\n  enabled: []\n"));
    let agent = apply(d.path(), "plugins.enabled", &EditOp::Set(json!(["acme"])));
    assert!(matches!(agent, Err(EditError::Refused(_))), "{agent:?}");
    transact(d.path(), |doc| {
        set_enabled(doc, &["acme"]);
        Ok(())
    })
    .unwrap();
    assert!(read(d.path()).contains("acme"));
}
