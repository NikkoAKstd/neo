//! Port de `test_plugins_cmd_enable_disable_nested.py` (résolution de nom, clé canonique, alias) et de
//! `test_plugins_cmd_activation_keys.py` (la clé écrite est celle que lit le chargeur).

mod common;

use std::collections::BTreeSet;
use std::fs;

use common::{names, world, write_plugin};
use neo_plugins::{
    activate_key, apply_activation, collect_directory_manifests, find_plugin_entry, gate_manifest,
    plugin_aliases, read_selection, resolve_manifest_winners, Diagnostics, GateAction,
};
use serde_json::json;

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn aliases_are_the_key_its_leaf_and_every_manifest_name() {
    let w = world();
    write_plugin(
        &w.user(),
        &["observability", "trace-leaf"],
        json!({"name": "trace-manifest"}),
    );
    let e = w.entries();
    assert_eq!(
        plugin_aliases("observability/trace-leaf", &e),
        set(&["observability/trace-leaf", "trace-leaf", "trace-manifest"])
    );
    assert_eq!(plugin_aliases("flat", &e), set(&["flat"]));
}

#[test]
fn nested_query_forms_resolve_to_the_canonical_key() {
    let w = world();
    write_plugin(
        &w.user(),
        &["observability", "trace-leaf"],
        json!({"name": "trace-manifest"}),
    );
    let e = w.entries();
    for q in ["trace-leaf", "trace-manifest", "observability/trace-leaf"] {
        assert_eq!(
            find_plugin_entry(q, &e).map(|m| m.key.as_str()),
            Some("observability/trace-leaf"),
            "{q}"
        );
    }
}

#[test]
fn ambiguous_and_unknown_names_resolve_to_nothing() {
    let w = world();
    for category in ["image_gen", "model-providers"] {
        write_plugin(
            &w.user(),
            &[category, "same-leaf"],
            json!({"name": format!("{category}-fixture")}),
        );
    }
    let e = w.entries();
    assert!(
        find_plugin_entry("same-leaf", &e).is_none(),
        "deux feuilles identiques : jamais de choix"
    );
    assert!(find_plugin_entry("not-installed", &e).is_none());
    assert_eq!(
        find_plugin_entry("image_gen/same-leaf", &e).map(|m| m.key.as_str()),
        Some("image_gen/same-leaf")
    );
}

#[test]
fn apply_activation_writes_the_canonical_key_and_purges_every_alias_from_the_other_list() {
    let key = "observability/trace-leaf";
    let aliases = set(&[key, "trace-leaf", "trace-manifest"]);
    let (mut enabled, mut disabled) = (
        set(&[]),
        set(&[key, "trace-leaf", "trace-manifest", "other"]),
    );
    apply_activation(&mut enabled, &mut disabled, key, &aliases, true);
    assert_eq!(enabled, set(&[key]));
    assert_eq!(disabled, set(&["other"]));
    apply_activation(&mut enabled, &mut disabled, key, &aliases, false);
    assert_eq!((enabled, disabled), (set(&[]), set(&["other", key])));
}

#[test]
fn apply_activation_also_drops_the_bare_leaf_of_a_legacy_entry() {
    let (mut enabled, mut disabled) = (set(&["exa"]), set(&[]));
    apply_activation(
        &mut enabled,
        &mut disabled,
        "web/exa",
        &set(&["web/exa"]),
        false,
    );
    assert_eq!((enabled, disabled), (set(&[]), set(&["web/exa"])));
}

fn gate_of(w: &common::World, name_in_manifest: &str) -> GateAction {
    let mut diag = Diagnostics::default();
    let winners = resolve_manifest_winners(
        collect_directory_manifests(&w.roots(), &mut diag),
        &mut diag,
    );
    let m = winners
        .values()
        .find(|m| m.name == name_in_manifest)
        .unwrap();
    let sel = read_selection(&w.home);
    gate_manifest(m, &sel.disabled, sel.enabled.as_ref(), None).action
}

#[test]
fn enable_by_leaf_or_manifest_name_lands_on_the_key_the_loader_gates_on() {
    let w = world();
    write_plugin(
        &w.user(),
        &["obs", "zzprobe"],
        json!({"name": "zz-probe-manifest"}),
    );
    w.config("plugins:\n  enabled: []\n  disabled: [obs/zzprobe, zzprobe, zz-probe-manifest]\n");
    let entries = w.entries();
    for q in ["zzprobe", "zz-probe-manifest"] {
        let key = find_plugin_entry(q, &entries).unwrap().key.clone();
        let aliases = plugin_aliases(&key, &entries);
        let first = activate_key(&w.home, &key, &aliases, true).unwrap();
        // la première fois écrit ; la même demande ensuite : rien à écrire
        assert_eq!(first, q == "zzprobe", "{q}");
        assert!(!activate_key(&w.home, &key, &aliases, true).unwrap(), "{q}");
    }
    let doc = w.config_doc();
    assert_eq!(names(&doc["plugins"]["enabled"]), ["obs/zzprobe"]);
    assert!(names(&doc["plugins"]["disabled"]).is_empty());
    assert_eq!(gate_of(&w, "zz-probe-manifest"), GateAction::Load);
}

#[test]
fn disable_writes_the_loader_key_not_the_query_and_the_gate_agrees() {
    let w = world();
    write_plugin(
        &w.bundled,
        &["platforms", "photon"],
        json!({"name": "photon-platform", "kind": "platform"}),
    );
    let entries = w.entries();
    let key = find_plugin_entry("photon-platform", &entries)
        .unwrap()
        .key
        .clone();
    assert_eq!(key, "platforms/photon");
    assert!(activate_key(&w.home, &key, &plugin_aliases(&key, &entries), false).unwrap());
    assert!(names(&w.config_doc()["plugins"]["disabled"]).contains(&key));
    assert_eq!(gate_of(&w, "photon-platform"), GateAction::Placeholder);
}

#[test]
fn enable_on_a_missing_config_creates_it_and_keeps_other_sections() {
    let w = world();
    assert!(activate_key(&w.home, "acme", &set(&["acme"]), true).unwrap());
    assert_eq!(names(&w.config_doc()["plugins"]["enabled"]), ["acme"]);
    w.config("model: keep-me\nplugins:\n  entries:\n    acme: {settings: {a: 1}}\n");
    assert!(activate_key(&w.home, "acme", &set(&["acme"]), false).unwrap());
    let d = w.config_doc();
    assert_eq!(d["model"], "keep-me");
    assert_eq!(d["plugins"]["entries"]["acme"]["settings"]["a"], 1);
    assert_eq!(names(&d["plugins"]["disabled"]), ["acme"]);
    // enabled est écrite explicitement vide : « absent » et « vide » ne sont pas la même chose
    assert_eq!(d["plugins"]["enabled"], json!([]));
}

#[test]
fn lists_are_written_sorted_and_deduplicated() {
    let w = world();
    w.config("plugins:\n  enabled: [zeta, alpha]\n");
    assert!(activate_key(&w.home, "mid", &set(&["mid"]), true).unwrap());
    assert_eq!(
        names(&w.config_doc()["plugins"]["enabled"]),
        ["alpha", "mid", "zeta"]
    );
}

#[test]
fn an_unchanged_activation_does_not_rewrite_the_file() {
    let w = world();
    w.config("# commentaire\nplugins:\n  enabled: [b, a]\n  disabled: []\n");
    let before = fs::read_to_string(w.home.join("config.yaml")).unwrap();
    assert!(!activate_key(&w.home, "a", &set(&["a"]), true).unwrap());
    assert_eq!(
        fs::read_to_string(w.home.join("config.yaml")).unwrap(),
        before
    );
    assert!(!w.home.join("config.yaml.bak").exists());
}

#[test]
fn a_malformed_selection_fails_closed_without_touching_the_file() {
    let w = world();
    for bad in [
        "plugins:\n  enabled: acme\n",
        "plugins:\n  enabled: [1, 2]\n",
        "plugins: 3\n",
    ] {
        w.config(bad);
        let r = activate_key(&w.home, "acme", &set(&["acme"]), true);
        assert!(r.is_err(), "{bad}");
        assert_eq!(fs::read_to_string(w.home.join("config.yaml")).unwrap(), bad);
    }
}

#[test]
fn read_selection_distinguishes_absent_from_empty_and_is_tolerant() {
    let w = world();
    assert!(read_selection(&w.home).enabled.is_none());
    w.config("plugins:\n  enabled: []\n");
    assert_eq!(read_selection(&w.home).enabled, Some(set(&[])));
    w.config("plugins:\n  enabled: a\n  disabled: b\n");
    let s = read_selection(&w.home);
    assert!(s.enabled.is_none() && s.disabled.is_empty());
    w.config("{not yaml");
    let s = read_selection(&w.home);
    assert!(s.enabled.is_none() && s.disabled.is_empty());
}

#[test]
fn a_stale_alias_in_the_opposing_list_is_purged_even_when_the_key_is_already_listed() {
    // « disabled gagne » : un alias périmé (feuille nue) dans `disabled` annulerait un `enable` déjà
    // inscrit ; l'activation doit donc écrire pour le purger, pas répondre « déjà activé ».
    let w = world();
    w.config("plugins:\n  enabled: [web/exa]\n  disabled: [exa]\n");
    let aliases = set(&["web/exa", "exa"]);
    assert!(activate_key(&w.home, "web/exa", &aliases, true).unwrap());
    let d = w.config_doc();
    assert_eq!(names(&d["plugins"]["enabled"]), ["web/exa"]);
    assert!(names(&d["plugins"]["disabled"]).is_empty());
    assert!(!activate_key(&w.home, "web/exa", &aliases, true).unwrap());
}
