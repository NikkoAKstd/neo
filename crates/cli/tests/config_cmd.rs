//! `neo config get|set|unset|validate` : le binaire réel sur un dossier de données temporaire.
#![cfg(unix)]

use std::process::Command;

fn neo(home: &std::path::Path, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_neo"))
        .args(args)
        .env("NEO_HOME", home)
        .output()
        .expect("run neo");
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn set_get_unset_and_validate_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let h = dir.path();
    // A first write creates the file from the defaults.
    let (ok, out, err) = neo(h, &["config", "set", "tools.max_rounds", "40"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("set"), "{out}");
    let (ok, out, _) = neo(h, &["config", "get", "tools.max_rounds"]);
    assert!(ok);
    assert_eq!(out.trim(), "40");
    // A boolean and a list are typed, not strings.
    let (ok, _, err) = neo(h, &["config", "set", "skills.agent_create", "false"]);
    assert!(ok, "{err}");
    let (_, out, _) = neo(h, &["config", "get", "skills.agent_create"]);
    assert_eq!(out.trim(), "false");
    // A whole section lists its leaves.
    let (ok, out, _) = neo(h, &["config", "get", "skills"]);
    assert!(ok);
    assert!(out.contains("skills.agent_create = false"), "{out}");
    // Unset falls back to the default.
    let (ok, _, _) = neo(h, &["config", "unset", "skills.agent_create"]);
    assert!(ok);
    let (_, out, _) = neo(h, &["config", "get", "skills.agent_create"]);
    assert_eq!(out.trim(), "true");
    let (ok, out, _) = neo(h, &["config", "validate"]);
    assert!(ok && out.contains("valid"), "{out}");
}

#[test]
fn a_key_can_be_set_before_the_first_launch() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let h = dir.path().join("not-there-yet");
    let (ok, out, err) = neo(&h, &["config", "set", "tools.enabled", "true"]);
    assert!(ok, "{out}{err}");
    let (_, out, _) = neo(&h, &["config", "get", "tools.enabled"]);
    assert_eq!(out.trim(), "true");
    let mode = std::fs::metadata(&h).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "the data folder is private");
}

#[test]
fn an_unknown_key_or_a_bad_value_is_refused_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let h = dir.path();
    let (ok, _, err) = neo(h, &["config", "set", "tools.no_such_key", "1"]);
    assert!(!ok);
    assert!(!err.is_empty());
    let (ok, _, _) = neo(h, &["config", "set", "tools.max_rounds", "100000"]);
    assert!(!ok, "out of range");
    assert!(
        !h.join("config.yaml").exists() || {
            let (_, out, _) = neo(h, &["config", "get", "tools.max_rounds"]);
            out.trim() != "100000"
        }
    );
}
