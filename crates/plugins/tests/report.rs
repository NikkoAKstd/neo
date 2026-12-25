//! `neo plugins show` et `capabilities` : détails d'un plugin, déclaré contre accordé.

mod common;

use std::collections::BTreeSet;

use common::{world, write_plugin};
use neo_plugins::{
    capabilities_text, capability_rows, details_text, plugin_details, unknown_plugin_message,
    Status,
};
use serde_json::json;

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn show_prints_the_manifest_facts_and_declared_events() {
    let w = world();
    write_plugin(
        &w.user(),
        &["obs", "trace"],
        json!({
        "name": "trace-manifest", "version": "1.2.0", "description": "Traces things",
        "emits": ["started"], "listens": ["other:done"], "kind": "backend"}),
    );
    let e = w.entries();
    let d = plugin_details(&e[0], Status::NotEnabled);
    let t = details_text(&d);
    assert!(
        t.starts_with("trace-manifest v1.2.0\nTraces things\n"),
        "{t}"
    );
    for line in [
        "Status: not enabled",
        "Source: user",
        "Key: obs/trace",
        "Kind: backend",
        "Emits: started",
        "Listens: other:done",
    ] {
        assert!(t.lines().any(|l| l == line), "{line} dans {t}");
    }
}

#[test]
fn show_marks_missing_emits_and_listens_and_omits_an_empty_version_and_description() {
    let w = world();
    write_plugin(
        &w.user(),
        &["bare"],
        json!({"version": "", "description": ""}),
    );
    let t = details_text(&plugin_details(&w.entries()[0], Status::Enabled));
    assert!(t.starts_with("bare\nStatus: enabled\n"), "{t}");
    assert!(t.contains("Emits: (none)") && t.contains("Listens: (none)"));
}

#[test]
fn capabilities_report_declared_against_granted_and_legacy() {
    let w = world();
    write_plugin(
        &w.user(),
        &["capplug"],
        json!({"capabilities": ["tools.override", "llm.model_override", "llm.side_question"]}),
    );
    write_plugin(&w.user(), &["quiet"], json!({}));
    let doc: serde_json::Value = serde_saphyr::from_str(
        "plugins:\n  entries:\n    capplug:\n      granted_capabilities: [tools.override]\n      llm:\n        allow_model_override: true\n").unwrap();
    let rows = capability_rows(&w.entries(), &doc, None).unwrap();
    assert_eq!(
        rows.len(),
        1,
        "un plugin sans capacité déclarée ni détenue est omis"
    );
    let t = capabilities_text(&rows);
    assert!(t.starts_with("capplug (user)\n"), "{t}");
    assert!(t.contains("  tools.override: granted\n"));
    assert!(t.contains("  llm.model_override: granted (via legacy allow_* key — deprecated)\n"));
    assert!(t.contains("  llm.side_question: not granted\n"));
}

#[test]
fn capabilities_lists_a_grant_the_manifest_never_declared() {
    let w = world();
    write_plugin(&w.user(), &["drift"], json!({}));
    let doc: serde_json::Value = serde_saphyr::from_str(
        "plugins:\n  entries:\n    drift:\n      granted_capabilities: [tools.override]\n",
    )
    .unwrap();
    let t = capabilities_text(&capability_rows(&w.entries(), &doc, None).unwrap());
    assert!(
        t.contains("  declared: (none)\n")
            && t.contains("  tools.override: granted (not declared in manifest)\n"),
        "{t}"
    );
}

#[test]
fn capabilities_for_one_plugin_resolves_the_name_and_shows_it_even_when_empty() {
    let w = world();
    write_plugin(
        &w.user(),
        &["obs", "trace"],
        json!({"name": "trace-manifest"}),
    );
    write_plugin(
        &w.user(),
        &["other"],
        json!({"capabilities": ["tools.override"]}),
    );
    let doc = json!({});
    for q in ["trace", "trace-manifest", "obs/trace"] {
        let rows = capability_rows(&w.entries(), &doc, Some(q)).unwrap();
        assert_eq!(rows.len(), 1, "{q}");
        assert_eq!(rows[0].key, "obs/trace");
    }
    assert!(capability_rows(&w.entries(), &doc, Some("nope")).is_err());
    assert_eq!(
        capabilities_text(&[]),
        "No plugins declare or hold capabilities.\n"
    );
}

#[test]
fn rows_are_sorted_by_key() {
    let w = world();
    for n in ["zz", "aa", "mm"] {
        write_plugin(&w.user(), &[n], json!({"capabilities": ["tools.override"]}));
    }
    let keys: Vec<_> = capability_rows(&w.entries(), &json!({}), None)
        .unwrap()
        .into_iter()
        .map(|r| r.key)
        .collect();
    assert_eq!(keys, ["aa", "mm", "zz"]);
    let _ = set(&[]);
}

#[test]
fn the_unknown_plugin_message_names_the_remedies() {
    let m = unknown_plugin_message("ghost", false);
    assert!(m.starts_with("No plugin named 'ghost'."));
    assert!(
        m.contains("neo plugins list")
            && m.contains("web/firecrawl")
            && m.contains("Bundled plugins can only be enabled or disabled.")
    );
    assert!(unknown_plugin_message("ghost", true).contains("only works on downloaded plugins"));
}
