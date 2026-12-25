//! Réglages d'un plugin sous `plugins.entries.<id>.settings` (`plugins_state.py::save_plugin_setting`,
//! `_plugin_relative_segments`). Un seul écrivain, validé, partagé par le plugin et la CLI.

mod common;

use common::world;
use neo_plugins::{
    get_plugin_setting, plugin_relative_segments, save_plugin_setting, SettingsError,
};
use serde_json::json;

#[test]
fn relative_keys_are_validated_before_any_read() {
    assert_eq!(plugin_relative_segments("endpoint").unwrap(), ["endpoint"]);
    assert_eq!(
        plugin_relative_segments("retry.policy").unwrap(),
        ["retry", "policy"]
    );
    for bad in [
        "",
        ".",
        "a..b",
        "a.",
        ".a",
        "a/b",
        "a\\b",
        "../x",
        "-a",
        "a b",
        "é",
        "model.x",
        "Plugins.x",
        "security",
        "settings.a",
        &format!("a.{}", "x".repeat(129)),
    ] {
        assert!(plugin_relative_segments(bad).is_err(), "{bad:?}");
    }
    assert!(plugin_relative_segments(&"x".repeat(128)).is_ok());
}

#[test]
fn save_writes_nested_values_and_keeps_siblings_and_other_sections() {
    let w = world();
    w.config("model: keep\nplugins:\n  enabled: [acme]\n  entries:\n    acme:\n      granted_capabilities: [tools.override]\n      settings: {a: 1, retry: {max: 3}}\n    other: {settings: {z: 1}}\n");
    save_plugin_setting(&w.home, "acme", "retry.policy", json!("fast")).unwrap();
    save_plugin_setting(&w.home, "acme", "endpoint", json!({"url": "https://x"})).unwrap();
    let d = w.config_doc();
    assert_eq!(d["model"], "keep");
    let acme = &d["plugins"]["entries"]["acme"];
    assert_eq!(acme["granted_capabilities"], json!(["tools.override"]));
    assert_eq!(
        acme["settings"],
        json!({"a": 1, "retry": {"max": 3, "policy": "fast"}, "endpoint": {"url": "https://x"}})
    );
    assert_eq!(
        d["plugins"]["entries"]["other"]["settings"],
        json!({"z": 1})
    );
    assert_eq!(d["plugins"]["enabled"], json!(["acme"]));
}

#[test]
fn save_creates_the_path_and_replaces_a_non_mapping_in_the_way() {
    let w = world();
    save_plugin_setting(&w.home, "obs/trace", "a.b", json!(1)).unwrap();
    assert_eq!(
        w.config_doc()["plugins"]["entries"]["obs/trace"]["settings"],
        json!({"a": {"b": 1}})
    );
    save_plugin_setting(&w.home, "obs/trace", "a", json!("flat")).unwrap();
    save_plugin_setting(&w.home, "obs/trace", "a.b", json!(2)).unwrap();
    assert_eq!(
        w.config_doc()["plugins"]["entries"]["obs/trace"]["settings"],
        json!({"a": {"b": 2}})
    );
}

#[test]
fn save_refuses_bad_ids_bad_keys_and_never_writes() {
    let w = world();
    w.config("model: keep\n");
    for (id, key) in [
        ("../x", "a"),
        ("a/b/c", "a"),
        ("", "a"),
        ("acme", "model.x"),
        ("acme", "a/b"),
    ] {
        assert!(
            save_plugin_setting(&w.home, id, key, json!(1)).is_err(),
            "{id} {key}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(w.home.join("config.yaml")).unwrap(),
        "model: keep\n"
    );
}

#[test]
fn save_fails_closed_on_malformed_yaml_instead_of_resetting_the_file() {
    let w = world();
    w.config("plugins: [unterminated\n");
    let r = save_plugin_setting(&w.home, "acme", "a", json!(1));
    assert!(matches!(r, Err(SettingsError::Config(_))), "{r:?}");
    assert_eq!(
        std::fs::read_to_string(w.home.join("config.yaml")).unwrap(),
        "plugins: [unterminated\n"
    );
}

#[test]
fn get_returns_the_value_or_the_default() {
    let w = world();
    w.config("plugins:\n  entries:\n    acme:\n      settings: {a: {b: 2}, flag: false}\n");
    assert_eq!(
        get_plugin_setting(&w.home, "acme", "a.b", json!(null)),
        json!(2)
    );
    assert_eq!(
        get_plugin_setting(&w.home, "acme", "flag", json!(true)),
        json!(false)
    );
    assert_eq!(
        get_plugin_setting(&w.home, "acme", "nope", json!("d")),
        json!("d")
    );
    assert_eq!(
        get_plugin_setting(&w.home, "ghost", "a", json!("d")),
        json!("d")
    );
    assert_eq!(
        get_plugin_setting(&w.home, "acme", "../bad", json!("d")),
        json!("d")
    );
}
