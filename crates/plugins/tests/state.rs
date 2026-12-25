//! `PluginState` (`plugins_state.py`) : état durable d'un plugin, atomique, borné, 0600, sous verrou.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use common::world;
use neo_plugins::{PluginState, StateError, STATE_QUOTA_BYTES};
use serde_json::json;

#[test]
fn set_then_get_round_trips_json_values_and_defaults_to_none() {
    let w = world();
    let s = PluginState::new(&w.home, "acme", "");
    assert_eq!(s.get("missing").unwrap(), None);
    s.set("count", json!(3)).unwrap();
    s.set("nested", json!({"a": [1, "é", null]})).unwrap();
    assert_eq!(s.get("count").unwrap(), Some(json!(3)));
    assert_eq!(s.get("nested").unwrap(), Some(json!({"a": [1, "é", null]})));
    assert_eq!(STATE_QUOTA_BYTES, 10 * 1024 * 1024);
}

#[test]
fn the_file_is_private_and_lives_under_plugin_data() {
    let w = world();
    let s = PluginState::new(&w.home, "acme", "");
    s.set("k", json!(1)).unwrap();
    assert!(s.path().starts_with(w.home.join("plugin-data")));
    assert!(s.path().ends_with("state.json"));
    assert_eq!(
        fs::metadata(s.path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(s.data_dir(), s.path().parent().unwrap());
    let leftovers: Vec<_> = fs::read_dir(s.data_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        leftovers.iter().all(|n| !n.contains(".tmp.")),
        "{leftovers:?}"
    );
}

#[test]
fn keys_are_validated() {
    let w = world();
    let s = PluginState::new(&w.home, "acme", "");
    let long = "a".repeat(129);
    for bad in ["", "a b", "../x", "a..b", "/x", "x/y", ".x", long.as_str()] {
        assert!(
            matches!(s.set(bad, json!(1)), Err(StateError::InvalidKey)),
            "{bad:?}"
        );
        assert!(matches!(s.get(bad), Err(StateError::InvalidKey)), "{bad:?}");
    }
    for ok in ["a", "A1", "a_b-c.d:e", &"a".repeat(128)] {
        s.set(ok, json!(0)).unwrap();
    }
}

#[test]
fn the_quota_is_enforced_and_a_refused_write_leaves_the_state_intact() {
    let w = world();
    let s = PluginState::new(&w.home, "acme", "");
    s.set("small", json!("keep")).unwrap();
    let huge = "x".repeat(STATE_QUOTA_BYTES);
    assert!(matches!(
        s.set("big", json!(huge)),
        Err(StateError::QuotaExceeded { .. })
    ));
    assert_eq!(s.get("small").unwrap(), Some(json!("keep")));
    assert_eq!(s.get("big").unwrap(), None);
}

#[test]
fn a_corrupt_state_file_is_an_error_never_silently_replaced() {
    let w = world();
    let s = PluginState::new(&w.home, "acme", "");
    s.set("k", json!(1)).unwrap();
    for bad in ["{not json", "[1, 2]", "\"s\""] {
        fs::write(s.path(), bad).unwrap();
        assert!(matches!(s.get("k"), Err(StateError::Corrupt(_))), "{bad}");
        assert!(
            matches!(s.set("k", json!(2)), Err(StateError::Corrupt(_))),
            "{bad}"
        );
        assert_eq!(fs::read_to_string(s.path()).unwrap(), bad);
    }
}

#[test]
fn a_utf8_bom_is_tolerated_on_read() {
    let w = world();
    let s = PluginState::new(&w.home, "acme", "");
    s.set("k", json!(1)).unwrap();
    fs::write(s.path(), "\u{feff}{\"k\": 7}").unwrap();
    assert_eq!(s.get("k").unwrap(), Some(json!(7)));
}

#[test]
fn concurrent_writers_never_lose_an_update() {
    let w = Arc::new(world());
    let mut handles = Vec::new();
    for t in 0..8 {
        let w = w.clone();
        handles.push(std::thread::spawn(move || {
            let s = PluginState::new(&w.home, "acme", "");
            for i in 0..10 {
                s.set(&format!("t{t}-{i}"), json!(i)).unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let s = PluginState::new(&w.home, "acme", "");
    for t in 0..8 {
        for i in 0..10 {
            assert_eq!(
                s.get(&format!("t{t}-{i}")).unwrap(),
                Some(json!(i)),
                "t{t}-{i}"
            );
        }
    }
}

#[test]
fn namespaces_are_one_safe_directory_component_and_portable_ones_are_kept() {
    let w = world();
    let dir = |id: &str, ns: &str| {
        PluginState::new(&w.home, id, ns)
            .data_dir()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    // plugin natif : préfixe fixe + empreinte (pas de collision, pas de nom réservé)
    let a = dir("web/exa", "");
    assert!(
        a.starts_with("agent-plugin-web-exa-") && a.len() == "agent-plugin-web-exa-".len() + 8,
        "{a}"
    );
    assert_ne!(dir("web/exa", ""), dir("web_exa", ""));
    // plugin portable : son PLUGIN_DATA exact, sans re-hachage
    assert_eq!(
        dir("pp", "agent-plugin-pp-0123abcd"),
        "agent-plugin-pp-0123abcd"
    );
    // un espace de noms qui ne ressemble pas à celui d'un portable est ré-haché
    assert!(dir("pp", "../evil").starts_with("agent-plugin-evil-"));
    assert!(!dir("CON", "").contains('/'));
}
