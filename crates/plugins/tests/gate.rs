//! Port de `gate_manifest`, `plugins_in_both_lists` et `_plugin_status` (`test_plugins_cmd_activation_keys.py`,
//! `test_doctor_plugins_in_both_lists.py`). Les kinds `exclusive`/`platform` sont reconnus, jamais chargés.

mod common;

use std::collections::BTreeSet;

use common::{names, world, write_plugin};
use neo_plugins::{
    collect_directory_manifests, gate_manifest, plugin_status, plugins_in_both_lists,
    resolve_manifest_winners, Diagnostics, GateAction, Level, PluginManifest, Status,
    IN_BOTH_LISTS,
};
use serde_json::json;

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn manifest_of(extra: serde_json::Value, bundled: bool) -> PluginManifest {
    let w = world();
    let root = if bundled { w.bundled.clone() } else { w.user() };
    write_plugin(&root, &["obs", "intake"], extra);
    let mut diag = Diagnostics::default();
    let mut all = collect_directory_manifests(&w.roots(), &mut diag);
    all.pop().unwrap()
}

#[test]
fn explicit_disable_wins_and_is_a_quiet_debug_skip() {
    let m = manifest_of(json!({"name": "intake-probe"}), false);
    let g = gate_manifest(
        &m,
        &set(&["obs/intake"]),
        Some(&set(&["other/plugin"])),
        None,
    );
    assert_eq!(
        (g.action, g.error.as_deref()),
        (GateAction::Placeholder, Some("disabled via config"))
    );
    assert_eq!(g.log.as_ref().unwrap().0, Level::Debug);
    assert!(!g.enabled);
}

#[test]
fn plugin_in_both_lists_warns_instead_of_silent_debug_skip() {
    let m = manifest_of(json!({"name": "intake-probe"}), false);
    let g = gate_manifest(&m, &set(&["obs/intake"]), Some(&set(&["obs/intake"])), None);
    assert_eq!(g.error.as_deref(), Some(IN_BOTH_LISTS));
    assert_eq!(
        IN_BOTH_LISTS,
        "listed in both plugins.enabled and plugins.disabled — disabled wins"
    );
    let (level, msg) = g.log.unwrap();
    assert_eq!(level, Level::Warning);
    assert!(msg.contains("plugins.enabled") && msg.contains("plugins.disabled"));
    // contradiction entre formes : clé de chemin d'un côté, nom du manifest de l'autre
    let cross = gate_manifest(
        &m,
        &set(&["obs/intake"]),
        Some(&set(&["intake-probe"])),
        None,
    );
    assert_eq!(cross.log.unwrap().0, Level::Warning);
}

#[test]
fn opt_in_a_user_plugin_needs_an_enabled_entry_under_key_or_name() {
    let m = manifest_of(json!({"name": "intake-probe"}), false);
    for enabled in [None, Some(set(&[])), Some(set(&["unrelated"]))] {
        let g = gate_manifest(&m, &set(&[]), enabled.as_ref(), None);
        assert_eq!(g.action, GateAction::Placeholder);
        assert_eq!(
            g.error.as_deref(),
            Some("not enabled in config (run `neo plugins enable obs/intake` to activate)")
        );
    }
    for listed in ["obs/intake", "intake-probe"] {
        let g = gate_manifest(&m, &set(&[]), Some(&set(&[listed])), None);
        assert_eq!(g.action, GateAction::Load, "{listed}");
    }
}

#[test]
fn exclusive_and_model_provider_are_recorded_not_loaded() {
    let ex = manifest_of(json!({"kind": "exclusive"}), false);
    let g = gate_manifest(&ex, &set(&[]), Some(&set(&["obs/intake"])), None);
    assert_eq!(g.action, GateAction::Placeholder);
    assert_eq!(
        g.error.as_deref(),
        Some("exclusive plugin — activate via <category>.provider config")
    );
    let mp = manifest_of(json!({"kind": "model-provider"}), false);
    let g = gate_manifest(&mp, &set(&[]), None, None);
    assert_eq!(
        (g.action, g.enabled, g.error),
        (GateAction::Placeholder, true, None)
    );
    // un disable explicite passe avant le kind
    let g = gate_manifest(&ex, &set(&["obs/intake"]), None, None);
    assert_eq!(g.error.as_deref(), Some("disabled via config"));
}

#[test]
fn bundled_backends_autoload_platforms_defer_user_ones_stay_gated() {
    assert_eq!(
        gate_manifest(
            &manifest_of(json!({"kind": "backend"}), true),
            &set(&[]),
            None,
            None
        )
        .action,
        GateAction::LoadNow
    );
    assert_eq!(
        gate_manifest(
            &manifest_of(json!({"kind": "platform"}), true),
            &set(&[]),
            None,
            None
        )
        .action,
        GateAction::Defer
    );
    // user-installed backend / platform : jamais de chargement automatique
    for kind in ["backend", "platform"] {
        let g = gate_manifest(
            &manifest_of(json!({ "kind": kind }), false),
            &set(&[]),
            None,
            None,
        );
        assert_eq!(g.action, GateAction::Placeholder, "{kind}");
    }
}

#[test]
fn a_plugin_recalled_after_install_is_refused_but_a_bundled_one_is_not_checked() {
    let m = manifest_of(json!({"name": "recalled"}), false);
    let removal =
        |_: &PluginManifest| Some("removed from the Neo plugin catalog: bad actor".to_string());
    let g = gate_manifest(&m, &set(&[]), Some(&set(&["obs/intake"])), Some(&removal));
    assert_eq!(g.action, GateAction::Placeholder);
    assert_eq!(
        g.error.as_deref(),
        Some("removed from the Neo plugin catalog: bad actor")
    );
    assert_eq!(g.log.unwrap().0, Level::Warning);
    let b = manifest_of(json!({}), true);
    let g = gate_manifest(&b, &set(&[]), Some(&set(&["obs/intake"])), Some(&removal));
    assert_eq!(g.action, GateAction::Load);
}

#[test]
fn plugins_in_both_lists_sees_what_the_loader_skips_under_any_spelling() {
    let w = world();
    for (rel, name) in [
        (["obs", "intake"], "intake-probe"),
        (["kept", ""], "kept"),
        (["parked", ""], "parked"),
    ] {
        let segs: Vec<&str> = rel.iter().copied().filter(|s| !s.is_empty()).collect();
        write_plugin(&w.user(), &segs, json!({ "name": name }));
    }
    let mut diag = Diagnostics::default();
    let winners = resolve_manifest_winners(
        collect_directory_manifests(&w.roots(), &mut diag),
        &mut diag,
    );
    let enabled = set(&["kept", "intake-probe"]);
    let disabled = set(&["obs/intake", "parked"]);
    assert_eq!(
        plugins_in_both_lists(&winners, &disabled, Some(&enabled)),
        ["obs/intake"]
    );
    assert!(plugins_in_both_lists(&winners, &disabled, None).is_empty());
    let _ = names(&json!([]));
}

// ── statut affiché ──────────────────────────────────────────────────────────

#[test]
fn status_reports_bundled_defaults_and_category_selected_providers() {
    let w = world();
    write_plugin(
        &w.bundled,
        &["web", "firecrawl"],
        json!({"kind": "backend"}),
    );
    write_plugin(&w.user(), &["fakemem"], json!({"kind": "exclusive"}));
    let entries = w.entries();
    let by_key = |k: &str| entries.iter().find(|e| e.key == k).unwrap();
    let active = set(&["fakemem"]);
    for key in ["web/firecrawl", "fakemem"] {
        assert_eq!(
            plugin_status(by_key(key), &set(&[]), &set(&[]), &active, &w.user()),
            Status::Enabled,
            "{key}"
        );
    }
    // un disable explicite l'emporte sur les deux défauts
    assert_eq!(
        plugin_status(
            by_key("fakemem"),
            &set(&[]),
            &set(&["fakemem"]),
            &active,
            &w.user()
        ),
        Status::Disabled
    );
    assert_eq!(
        plugin_status(
            by_key("web/firecrawl"),
            &set(&[]),
            &set(&["web/firecrawl"]),
            &active,
            &w.user()
        ),
        Status::Disabled
    );
}

#[test]
fn status_matches_the_loader_for_a_user_installed_model_provider() {
    let w = world();
    write_plugin(&w.user(), &["fakeprov"], json!({"kind": "model-provider"}));
    write_plugin(&w.user(), &["fakestand"], json!({}));
    let e = w.entries();
    let find = |k: &str| e.iter().find(|m| m.key == k).unwrap().clone();
    let none = set(&[]);
    assert_eq!(
        plugin_status(&find("fakeprov"), &none, &none, &none, &w.user()),
        Status::Enabled
    );
    assert_eq!(
        plugin_status(&find("fakestand"), &none, &none, &none, &w.user()),
        Status::NotEnabled
    );
    assert_eq!(
        plugin_status(
            &find("fakeprov"),
            &none,
            &set(&["fakeprov"]),
            &none,
            &w.user()
        ),
        Status::Disabled
    );
    assert_eq!(
        plugin_status(
            &find("fakestand"),
            &set(&["fakestand"]),
            &none,
            &none,
            &w.user()
        ),
        Status::Enabled
    );
    assert_eq!(Status::NotEnabled.as_str(), "not enabled");
}

#[test]
fn status_enables_a_user_model_provider_only_where_provider_discovery_imports_it() {
    let w = world();
    for (rel, kind) in [
        (vec!["flatprov"], "model-provider"),
        (vec!["model-providers", "subprov"], "model-provider"),
        (vec!["model-providers", "subcaps"], "MODEL-PROVIDER"),
        (vec!["custom", "nestedprov"], "model-provider"),
        (vec!["model-providers", "substand"], "standalone"),
        (vec!["capsprov"], "MODEL-PROVIDER"),
    ] {
        write_plugin(&w.user(), &rel, json!({ "kind": kind }));
    }
    let none = set(&[]);
    let status: std::collections::BTreeMap<String, bool> = w
        .entries()
        .iter()
        .map(|m| {
            (
                m.key.clone(),
                plugin_status(m, &none, &none, &none, &w.user()) == Status::Enabled,
            )
        })
        .collect();
    let expect = [
        ("flatprov", true),
        ("model-providers/subprov", true),
        ("model-providers/subcaps", true),
        ("custom/nestedprov", false),
        ("model-providers/substand", false),
        ("capsprov", false),
    ];
    for (k, v) in expect {
        assert_eq!(status[k], v, "{k}");
    }
}

#[test]
fn portable_packages_are_never_on_by_default() {
    let w = world();
    common::write_json(
        &w.user().join("pp").join("plugin.json"),
        &json!({
        "$schema": neo_plugins::PLUGIN_SCHEMA_V1, "name": "pp"}),
    );
    let m = w.entries().pop().unwrap();
    let none = set(&[]);
    assert_eq!(
        plugin_status(&m, &none, &none, &none, &w.user()),
        Status::NotEnabled
    );
}
