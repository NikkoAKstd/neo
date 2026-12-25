//! Port de `test_plugin_manifest_v2.py` (manifest v1/v2), `test_plugin_scanner_recursion.py::TestKindField`
//! et des cas de robustesse du parseur. Les avertissements d'upstream (journal) sont ici des diagnostics.

mod common;

use common::write_plugin;
use neo_plugins::{
    parse_manifest_file, validate_config_schema, Diagnostics, Kind, Level, Source,
    SUPPORTED_MANIFEST_VERSION,
};
use serde_json::{json, Value};
use std::fs;

fn parse(extra: Value) -> (Option<neo_plugins::PluginManifest>, Diagnostics) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_plugin(tmp.path(), &["modern"], extra);
    let mut diag = Diagnostics::default();
    let m = parse_manifest_file(&dir.join("plugin.yaml"), &dir, Source::User, "", &mut diag);
    (m, diag)
}

#[test]
fn v1_unknown_fields_do_not_warn_loudly() {
    let (m, diag) = parse(json!({"mystery_field": true}));
    assert!(m.is_some());
    assert!(diag.warnings().next().is_none(), "{diag:?}");
    assert!(diag.contains_at(Level::Debug, "mystery_field"));
}

#[test]
fn v2_fields_parse() {
    let (m, _) = parse(json!({
        "manifest_version": 2, "api_version": 1, "license": "MIT",
        "homepage": "https://example.com/modern", "tags": ["gateway", "demo"],
        "requires_plugins": [{"id": "other", "version_range": ">=1.0,<2"}, "bare-dep"],
        "python_dependencies": ["requests>=2.0,<3"],
        "config_schema": {"api_url": {"type": "str", "default": "", "description": "x"}},
    }));
    let m = m.unwrap();
    assert_eq!(m.manifest_version, 2);
    assert_eq!(m.api_version, Some(1));
    assert_eq!(m.license, "MIT");
    assert_eq!(m.homepage, "https://example.com/modern");
    assert_eq!(m.tags, ["gateway", "demo"]);
    assert_eq!(m.requires_plugins.len(), 2);
    assert_eq!(m.requires_plugins[0].id, "other");
    assert_eq!(
        m.requires_plugins[0].version_range.as_deref(),
        Some(">=1.0,<2")
    );
    assert_eq!(m.requires_plugins[1].id, "bare-dep");
    assert_eq!(m.requires_plugins[1].version_range, None);
    assert_eq!(m.python_dependencies, ["requests>=2.0,<3"]);
    assert!(m.config_schema.contains_key("api_url"));
}

#[test]
fn unknown_field_in_v2_warns_but_loads() {
    let (m, diag) = parse(json!({"manifest_version": 2, "hovercraft": "eels"}));
    assert!(m.is_some());
    assert!(diag.contains_at(Level::Warning, "hovercraft"));
}

#[test]
fn future_manifest_version_warns_but_loads() {
    let future = SUPPORTED_MANIFEST_VERSION + 5;
    let (m, diag) = parse(json!({ "manifest_version": future }));
    assert_eq!(m.unwrap().manifest_version, future);
    assert!(diag.contains_at(Level::Warning, &future.to_string()));
}

#[test]
fn malformed_v2_fields_warn_and_degrade() {
    let (m, diag) = parse(json!({
        "manifest_version": 2, "api_version": "banana", "requires_plugins": "not-a-list",
        "python_dependencies": {"nope": 1}, "tags": "not-a-list",
    }));
    let m = m.unwrap();
    assert_eq!(m.api_version, None);
    assert!(m.requires_plugins.is_empty());
    assert!(m.python_dependencies.is_empty());
    assert!(m.tags.is_empty());
    assert!(diag.contains_at(Level::Warning, "api_version"));
    assert!(diag.contains_at(Level::Warning, "requires_plugins"));
}

#[test]
fn malformed_entries_are_skipped_one_by_one() {
    let (m, diag) = parse(json!({
        "requires_plugins": ["ok", 3, {"id": ""}, {"id": "b", "version_range": 2}],
        "python_dependencies": ["  requests ", "", 5],
        "config_keys": ["memory.retaindb", "agent", "a..b", 7],
    }));
    let m = m.unwrap();
    let ids: Vec<_> = m.requires_plugins.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["ok", "b"]);
    assert_eq!(m.requires_plugins[1].version_range.as_deref(), Some("2"));
    assert_eq!(m.python_dependencies, ["requests"]);
    assert_eq!(m.config_keys, ["memory.retaindb"]);
    assert!(diag.contains_at(Level::Warning, "config_keys entry"));
}

#[test]
fn string_manifest_version_is_coerced_like_python_int() {
    let (m, _) = parse(json!({"manifest_version": "2"}));
    assert_eq!(m.unwrap().manifest_version, 2);
}

// ── config_schema ───────────────────────────────────────────────────────────

#[test]
fn type_mismatch_is_reported_by_validate_config_schema() {
    let schema = json!({"api_url": {"type": "str"}, "retries": {"type": "int"}});
    let settings = json!({"api_url": 42, "retries": 3});
    let w = validate_config_schema("cfgd", &schema, &settings);
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("plugins.entries.cfgd.settings.api_url"));
    assert!(w[0].contains("should be str"));
}

#[test]
fn required_key_missing_warns() {
    let w = validate_config_schema(
        "p",
        &json!({"token": {"type": "str", "required": true}}),
        &json!({}),
    );
    assert!(!w.is_empty() && w[0].contains("required"));
    assert!(w[0].contains("plugins.entries.p.settings.token"));
}

#[test]
fn required_key_with_default_is_quiet() {
    let schema = json!({"t": {"type": "str", "required": true, "default": "x"}});
    assert!(validate_config_schema("p", &schema, &json!({})).is_empty());
}

#[test]
fn valid_settings_produce_no_warnings() {
    let schema = json!({"api_url": {"type": "str"}, "retries": {"type": "int"},
                        "ratio": {"type": "float"}, "flag": {"type": "bool"}});
    let settings = json!({"api_url": "x", "retries": 2, "ratio": 0.5, "flag": true});
    assert!(validate_config_schema("p", &schema, &settings).is_empty());
}

#[test]
fn int_does_not_accept_a_bool_or_a_float() {
    let schema = json!({"retries": {"type": "int"}});
    let w = validate_config_schema("p", &schema, &json!({"retries": true}));
    assert!(!w.is_empty() && w[0].contains("should be int"));
    assert!(!validate_config_schema("p", &schema, &json!({"retries": 1.5})).is_empty());
    // un flottant accepte un entier (Python : (int, float))
    assert!(
        validate_config_schema("p", &json!({"r": {"type": "float"}}), &json!({"r": 2})).is_empty()
    );
}

#[test]
fn unknown_declared_type_skips_the_check_and_is_named() {
    let (m, diag) = parse(json!({
        "manifest_version": 2, "config_schema": {"thing": {"type": "quaternion"}, "bad": "x"},
    }));
    let m = m.unwrap();
    assert!(diag.contains_at(Level::Warning, "quaternion"));
    assert!(diag.contains_at(Level::Warning, "must be a mapping"));
    assert!(m.config_schema.contains_key("thing") && !m.config_schema.contains_key("bad"));
    assert!(validate_config_schema(
        "weird",
        &Value::Object(m.config_schema),
        &json!({"thing": 1})
    )
    .is_empty());
}

// ── kind ────────────────────────────────────────────────────────────────────

#[test]
fn unknown_kind_falls_back_to_standalone() {
    let (m, diag) = parse(json!({"kind": "bogus"}));
    assert_eq!(m.unwrap().kind, Kind::Standalone);
    assert!(diag.contains_at(Level::Warning, "unknown kind"));
}

#[test]
fn kind_is_normalised_and_all_five_are_known() {
    for (raw, kind) in [
        ("backend", Kind::Backend),
        (" Exclusive ", Kind::Exclusive),
        ("PLATFORM", Kind::Platform),
        ("model-provider", Kind::ModelProvider),
        ("standalone", Kind::Standalone),
    ] {
        assert_eq!(parse(json!({"kind": raw})).0.unwrap().kind, kind, "{raw}");
    }
    assert_eq!(Kind::ModelProvider.as_str(), "model-provider");
}

#[test]
fn undeclared_memory_or_model_provider_is_detected_from_init_source() {
    for (src, kind) in [
        ("class M(MemoryProvider): pass", Kind::Exclusive),
        ("ctx.register_cron_scheduler(x)", Kind::Exclusive),
        ("register_computer_use_provider()", Kind::Exclusive),
        ("register_provider(ProviderProfile())", Kind::ModelProvider),
        ("register_provider(x)", Kind::Standalone),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = write_plugin(tmp.path(), &["p"], json!({}));
        fs::write(dir.join("__init__.py"), src).unwrap();
        let mut diag = Diagnostics::default();
        let m = parse_manifest_file(&dir.join("plugin.yaml"), &dir, Source::User, "", &mut diag)
            .unwrap();
        assert_eq!(m.kind, kind, "{src}");
    }
}

#[test]
fn explicit_kind_disables_source_detection() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_plugin(tmp.path(), &["p"], json!({"kind": "standalone"}));
    fs::write(dir.join("__init__.py"), "MemoryProvider").unwrap();
    let mut diag = Diagnostics::default();
    let m =
        parse_manifest_file(&dir.join("plugin.yaml"), &dir, Source::User, "", &mut diag).unwrap();
    assert_eq!(m.kind, Kind::Standalone);
}

// ── robustesse ──────────────────────────────────────────────────────────────

#[test]
fn list_manifest_is_rejected_with_a_clear_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("listy");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plugin.yaml"), "- name: listy\n").unwrap();
    let mut diag = Diagnostics::default();
    assert!(
        parse_manifest_file(&dir.join("plugin.yaml"), &dir, Source::User, "", &mut diag).is_none()
    );
    assert!(diag.contains_at(Level::Warning, "top level must be a mapping"));
}

#[test]
fn hooks_spelling_populates_provides_hooks_and_provides_hooks_wins() {
    let (m, _) = parse(json!({"hooks": ["pre_tool_call"]}));
    assert_eq!(m.unwrap().provides_hooks, ["pre_tool_call"]);
    let (m, _) = parse(json!({"hooks": ["a"], "provides_hooks": ["b"]}));
    assert_eq!(m.unwrap().provides_hooks, ["b"]);
}

#[test]
fn invalid_yaml_and_unreadable_file_return_none_with_a_warning() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("bad");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plugin.yaml"), "name: [unterminated\n").unwrap();
    let mut diag = Diagnostics::default();
    assert!(
        parse_manifest_file(&dir.join("plugin.yaml"), &dir, Source::User, "", &mut diag).is_none()
    );
    assert!(diag.contains_at(Level::Warning, "Failed to parse"));
    let mut diag = Diagnostics::default();
    assert!(
        parse_manifest_file(&dir.join("missing.yaml"), &dir, Source::User, "", &mut diag).is_none()
    );
    assert!(diag.contains_at(Level::Warning, "Failed to parse"));
}

#[test]
fn empty_and_bom_manifests_use_the_directory_name() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("quiet");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plugin.yaml"), "\u{feff}").unwrap();
    let mut diag = Diagnostics::default();
    let m =
        parse_manifest_file(&dir.join("plugin.yaml"), &dir, Source::User, "", &mut diag).unwrap();
    assert_eq!((m.name.as_str(), m.key.as_str()), ("quiet", "quiet"));
    fs::write(
        dir.join("plugin.yaml"),
        "\u{feff}name: bommed\nversion: 1.0\nauthor: {name: A, email: a@b.c}\n",
    )
    .unwrap();
    let m =
        parse_manifest_file(&dir.join("plugin.yaml"), &dir, Source::User, "", &mut diag).unwrap();
    assert_eq!(m.name, "bommed");
    assert_eq!(m.version, "1.0");
    assert_eq!(m.author, "A, a@b.c");
}

#[test]
fn category_prefix_builds_the_path_key() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_plugin(tmp.path(), &["image_gen", "openai"], json!({}));
    let mut diag = Diagnostics::default();
    let m = parse_manifest_file(
        &dir.join("plugin.yaml"),
        &dir,
        Source::User,
        "image_gen",
        &mut diag,
    )
    .unwrap();
    assert_eq!(
        (m.key.as_str(), m.name.as_str()),
        ("image_gen/openai", "openai")
    );
}

#[test]
fn locales_are_canonicalised_and_invalid_or_duplicate_ones_dropped() {
    let (m, diag) = parse(json!({"provides_locales": [
        "pl", {"id": "pt_BR", "endonym": "Português", "rtl": false}, "PL", "x", 5, {"id": "ar", "rtl": true}]}));
    let m = m.unwrap();
    assert_eq!(m.provides_locales, ["pl", "pt-br", "ar"]);
    assert_eq!(m.locale_metadata["pt-br"]["endonym"], "Português");
    assert_eq!(m.locale_metadata["ar"]["rtl"], true);
    assert!(diag.contains_at(Level::Warning, "invalid provides_locales entry"));
    assert!(diag.contains_at(Level::Warning, "duplicate provides_locales entry"));
}

#[test]
fn capabilities_keep_only_known_ids_without_duplicates() {
    let (m, diag) = parse(
        json!({"capabilities": ["tools.override", "bogus.cap", "tools.override", 3, " llm.side_question "]}),
    );
    assert_eq!(
        m.unwrap().capabilities,
        ["tools.override", "llm.side_question"]
    );
    assert!(diag.contains_at(Level::Warning, "bogus.cap"));
    let (m, diag) = parse(json!({"capabilities": "tools.override"}));
    assert!(m.unwrap().capabilities.is_empty());
    assert!(diag.contains_at(Level::Warning, "must be a list"));
}
