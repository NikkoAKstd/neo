//! Port de `test_plugin_capabilities.py` (côté LECTURE : `granted_capabilities`, `plugin_capability_granted`,
//! `pending_capabilities`, `declared_set_changed`, échec fermé, clés `allow_*` héritées).

mod common;

use neo_plugins::{
    capability_set_hash, consent_hash, declared_set_changed, granted_capabilities,
    pending_capabilities, plugin_capability_granted, CAPABILITY_REGISTRY,
};
use serde_json::{json, Value};

fn cfg(yaml: &str) -> Value {
    serde_saphyr::from_str(yaml).unwrap()
}

fn caps(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn every_capability_has_a_description_and_the_ids_are_unique() {
    let mut ids: Vec<_> = CAPABILITY_REGISTRY.iter().map(|c| c.id).collect();
    assert!(CAPABILITY_REGISTRY
        .iter()
        .all(|c| !c.description.is_empty()));
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), CAPABILITY_REGISTRY.len());
}

#[test]
fn a_recorded_grant_is_live() {
    let c =
        cfg("plugins:\n  entries:\n    capplug:\n      granted_capabilities: [tools.override]\n");
    assert!(plugin_capability_granted(&c, "capplug", "tools.override"));
    assert!(!plugin_capability_granted(
        &c,
        "capplug",
        "llm.model_override"
    ));
    assert_eq!(
        granted_capabilities(&c, "capplug")
            .into_iter()
            .collect::<Vec<_>>(),
        ["tools.override"]
    );
}

#[test]
fn nothing_is_granted_without_a_config_or_with_a_corrupt_one() {
    assert!(!plugin_capability_granted(
        &Value::Null,
        "capplug",
        "tools.override"
    ));
    assert!(granted_capabilities(&Value::Null, "capplug").is_empty());
    for bad in [
        "plugins:\n  entries:\n    capplug:\n      granted_capabilities: not-a-list\n",
        "plugins:\n  entries:\n    capplug: 42\n",
        "plugins:\n  entries: [1]\n",
        "plugins: 3\n",
    ] {
        assert!(
            !plugin_capability_granted(&cfg(bad), "capplug", "tools.override"),
            "{bad}"
        );
    }
}

#[test]
fn unknown_capabilities_are_denied_and_unknown_ids_in_the_list_ignored() {
    let c = cfg("plugins:\n  entries:\n    capplug:\n      granted_capabilities: [root.everything, 42, tools.override]\n");
    assert!(!plugin_capability_granted(&c, "capplug", "root.everything"));
    assert_eq!(
        granted_capabilities(&c, "capplug")
            .into_iter()
            .collect::<Vec<_>>(),
        ["tools.override"]
    );
}

#[test]
fn legacy_allow_keys_still_open_their_capability() {
    let flat = cfg("plugins:\n  entries:\n    oldplug:\n      allow_tool_override: true\n");
    assert!(plugin_capability_granted(
        &flat,
        "oldplug",
        "tools.override"
    ));
    let nested =
        cfg("plugins:\n  entries:\n    oldplug:\n      llm:\n        allow_model_override: true\n");
    assert!(plugin_capability_granted(
        &nested,
        "oldplug",
        "llm.model_override"
    ));
    assert!(!plugin_capability_granted(
        &nested,
        "oldplug",
        "llm.provider_override"
    ));
    let off = cfg("plugins:\n  entries:\n    oldplug:\n      allow_tool_override: false\n");
    assert!(!plugin_capability_granted(
        &off,
        "oldplug",
        "tools.override"
    ));
}

#[test]
fn a_consent_only_capability_ignores_allow_lookalikes() {
    let c =
        cfg("plugins:\n  entries:\n    newplug:\n      llm:\n        allow_side_question: true\n");
    assert!(!plugin_capability_granted(
        &c,
        "newplug",
        "llm.side_question"
    ));
}

#[test]
fn nested_plugin_keys_resolve_entries_by_their_full_key() {
    let c =
        cfg("plugins:\n  entries:\n    obs/trace:\n      granted_capabilities: [tools.override]\n");
    assert!(plugin_capability_granted(&c, "obs/trace", "tools.override"));
    assert!(!plugin_capability_granted(&c, "trace", "tools.override"));
}

#[test]
fn an_added_capability_is_pending_and_an_unchanged_set_is_not() {
    let c =
        cfg("plugins:\n  entries:\n    capplug:\n      granted_capabilities: [tools.override]\n");
    let declared = caps(&["tools.override", "llm.model_override", "bogus"]);
    assert_eq!(
        pending_capabilities(&c, "capplug", &declared),
        ["llm.model_override"]
    );
    assert!(pending_capabilities(&c, "capplug", &caps(&["tools.override"])).is_empty());
    // première demande : tout est en attente
    assert_eq!(
        pending_capabilities(&Value::Null, "x", &caps(&["tools.override"])),
        ["tools.override"]
    );
}

#[test]
fn the_set_hash_is_order_and_duplicate_insensitive() {
    assert_eq!(
        capability_set_hash(["a", "b"]),
        capability_set_hash(["b", "a", "a"])
    );
    assert_ne!(capability_set_hash(["a"]), capability_set_hash(["a", "b"]));
    assert_eq!(capability_set_hash([]).len(), 64);
}

#[test]
fn the_consent_hash_detects_a_changed_declaration_and_fails_closed_when_corrupt() {
    let declared = caps(&["tools.override"]);
    let good = json!({"plugins": {"entries": {"p": {"capabilities_consent": {"hash": capability_set_hash(["tools.override"])}}}}});
    assert!(!declared_set_changed(&good, "p", &declared));
    assert!(declared_set_changed(
        &good,
        "p",
        &caps(&["tools.override", "llm.task_override"])
    ));
    assert!(
        declared_set_changed(&Value::Null, "p", &declared),
        "jamais consenti : changé"
    );
    for bad in [
        "plugins:\n  entries:\n    p:\n      capabilities_consent: broken\n",
        "plugins:\n  entries:\n    p:\n      capabilities_consent: {hash: ''}\n",
        "plugins:\n  entries:\n    p:\n      capabilities_consent: {hash: 7}\n",
    ] {
        let c = cfg(bad);
        assert_eq!(consent_hash(&c, "p"), None, "{bad}");
        assert!(declared_set_changed(&c, "p", &declared), "{bad}");
    }
}
