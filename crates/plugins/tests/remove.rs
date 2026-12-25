//! Port de `test_plugins_cmd_remove_bookkeeping.py` : `remove` ne laisse aucun résidu de config
//! et ne suit jamais un lien symbolique.

mod common;

use std::fs;

use common::{names, world, write_plugin};
use neo_plugins::{forget_plugin_config, remove_user_plugin};
use serde_json::{json, Value};

#[test]
fn remove_forgets_every_config_trace_and_resets_the_memory_provider() {
    let w = world();
    let target = write_plugin(&w.user(), &["fakemem"], json!({"kind": "exclusive"}));
    w.config(
        "plugins:\n  enabled: [fakemem, keep-me]\n  disabled: [other]\n  entries:\n    fakemem: {allow_tool_override: true}\n    keep-me: {}\nmemory:\n  provider: local\n",
    );
    let entries = w.entries();
    let r = remove_user_plugin(&w.home, &w.user(), "fakemem", &target, &entries).unwrap();
    // `memory.provider` ne vaut que ""/local/http ici, jamais un nom de plugin : il reste intact
    // (la remise à zéro d'upstream est vérifiée sur le document seul, plus bas).
    assert_eq!(
        (r.name.as_str(), r.cleared_memory_provider),
        ("fakemem", false)
    );
    assert!(!target.exists());
    let d = w.config_doc();
    assert_eq!(names(&d["plugins"]["enabled"]), ["keep-me"]);
    assert_eq!(names(&d["plugins"]["disabled"]), ["other"]);
    assert_eq!(d["plugins"]["entries"], json!({"keep-me": {}}));
    assert_eq!(d["memory"]["provider"], "local");
}

#[test]
fn remove_purges_every_alias_of_a_nested_plugin() {
    let w = world();
    let target = write_plugin(
        &w.user(),
        &["observability", "trace-leaf"],
        json!({"name": "trace-manifest"}),
    );
    w.config("plugins:\n  enabled: [observability/trace-leaf, trace-manifest]\n  disabled: [trace-leaf]\n  entries:\n    trace-manifest: {}\n    observability/trace-leaf: {}\n");
    let entries = w.entries();
    remove_user_plugin(
        &w.home,
        &w.user(),
        "observability/trace-leaf",
        &target,
        &entries,
    )
    .unwrap();
    let d = w.config_doc();
    assert!(
        names(&d["plugins"]["enabled"]).is_empty() && names(&d["plugins"]["disabled"]).is_empty()
    );
    assert_eq!(d["plugins"]["entries"], json!({}));
    assert!(!target.exists());
    assert!(
        w.user().join("observability").exists(),
        "la catégorie reste"
    );
}

#[cfg(unix)]
#[test]
fn remove_of_a_symlink_inside_the_plugins_dir_unlinks_only_the_link() {
    let w = world();
    let victim = write_plugin(&w.user(), &["victim"], json!({}));
    std::os::unix::fs::symlink(&victim, w.user().join("alias")).unwrap();
    let meta = w.user().join(".install-metadata.json");
    fs::write(
        &meta,
        format!("{{\"victim\": {{\"pinned_sha\": \"{}\"}}}}", "a".repeat(40)),
    )
    .unwrap();
    w.config("plugins:\n  enabled: [victim]\n");
    let entries = w.entries();
    let r = remove_user_plugin(
        &w.home,
        &w.user(),
        "alias",
        &w.user().join("alias"),
        &entries,
    )
    .unwrap();
    assert_eq!(r.name, "alias");
    assert!(!w.user().join("alias").is_symlink());
    assert!(victim.join("plugin.yaml").exists());
    assert!(fs::read_to_string(&meta).unwrap().contains("victim"));
    assert_eq!(names(&w.config_doc()["plugins"]["enabled"]), ["victim"]);
}

#[test]
fn remove_prunes_only_its_own_install_record() {
    let w = world();
    let target = write_plugin(&w.user(), &["gone"], json!({}));
    write_plugin(&w.user(), &["stay"], json!({}));
    let meta = w.user().join(".install-metadata.json");
    fs::write(
        &meta,
        r#"{"gone": {"revision": "1"}, "stay": {"revision": "2"}}"#,
    )
    .unwrap();
    let entries = w.entries();
    remove_user_plugin(&w.home, &w.user(), "gone", &target, &entries).unwrap();
    let m: Value = serde_json::from_str(&fs::read_to_string(&meta).unwrap()).unwrap();
    assert_eq!(m, json!({"stay": {"revision": "2"}}));
}

#[test]
fn a_malformed_install_record_stops_the_removal_before_anything_is_deleted() {
    let w = world();
    let target = write_plugin(&w.user(), &["gone"], json!({}));
    fs::write(w.user().join(".install-metadata.json"), "{not json").unwrap();
    w.config("plugins:\n  enabled: [gone]\n");
    let entries = w.entries();
    assert!(remove_user_plugin(&w.home, &w.user(), "gone", &target, &entries).is_err());
    assert!(target.exists());
    assert_eq!(names(&w.config_doc()["plugins"]["enabled"]), ["gone"]);
}

#[test]
fn removal_refuses_a_target_outside_the_plugins_dir_or_the_dir_itself() {
    let w = world();
    let outside = w.home.join("elsewhere");
    fs::create_dir_all(&outside).unwrap();
    let entries = w.entries();
    assert!(remove_user_plugin(&w.home, &w.user(), "x", &outside, &entries).is_err());
    assert!(remove_user_plugin(&w.home, &w.user(), "x", &w.user(), &entries).is_err());
    assert!(remove_user_plugin(
        &w.home,
        &w.user(),
        "x",
        &w.user().join("../elsewhere"),
        &entries
    )
    .is_err());
    assert!(outside.exists() && w.user().exists());
}

#[test]
fn forget_plugin_config_is_a_pure_document_edit() {
    let mut doc = json!({
        "plugins": {"enabled": ["a", "b"], "disabled": ["a"], "entries": {"a": {}, "b": {}}},
        "memory": {"provider": "a"}});
    let aliases = ["a".to_string()].into_iter().collect();
    let r = forget_plugin_config(&mut doc, &aliases);
    assert!(r.changed && r.cleared_memory_provider);
    assert_eq!(doc["plugins"]["enabled"], json!(["b"]));
    assert_eq!(doc["plugins"]["disabled"], json!([]));
    assert_eq!(doc["plugins"]["entries"], json!({"b": {}}));
    assert_eq!(doc["memory"]["provider"], "");
    let again = forget_plugin_config(&mut doc, &aliases);
    assert!(!again.changed && !again.cleared_memory_provider);
}
