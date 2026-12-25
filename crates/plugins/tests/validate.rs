//! Port des vérifications STATIQUES de `test_plugin_validate.py` (`neo plugins validate`). La sonde de
//! capacités (import et `register(ctx)` d'un plugin Python), les lints de surface bureau, de
//! remplacement du cœur et d'imports privés, et le scan de sécurité ne sont pas portés ici.

mod common;

use std::fs;
use std::path::Path;

use common::{write_json, write_plugin};
use neo_plugins::{validate_plugin_dir, MCP_SCHEMA_V1, PLUGIN_SCHEMA_V1};
use serde_json::{json, Value};

const VER: &str = "0.21.4";

fn plugin(extra: Value) -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_plugin(tmp.path(), &["fixture-plugin"], extra);
    (tmp, dir)
}

fn check<'a>(r: &'a neo_plugins::ValidationReport, name: &str) -> &'a (String, bool, String) {
    r.checks
        .iter()
        .find(|c| c.0 == name)
        .unwrap_or_else(|| panic!("check `{name}` absent de {:?}", r.checks))
}

#[test]
fn a_well_formed_plugin_passes_every_check() {
    let (_t, d) = plugin(json!({}));
    let r = validate_plugin_dir(&d, VER);
    assert!(r.ok(), "{:?}", r.failures());
    assert_eq!(r.exit_code(), 0);
    let names: Vec<_> = r.checks.iter().map(|c| c.0.as_str()).collect();
    assert_eq!(
        names,
        [
            "manifest",
            "manifest fields",
            "requires_neo",
            "config schema",
            "requires_env",
            "oauth",
            "loadable",
            "python dependencies"
        ]
    );
    assert_eq!(check(&r, "manifest").2, "plugin.yaml parses");
    assert_eq!(
        check(&r, "manifest fields").2,
        "name, version, description present"
    );
    assert_eq!(check(&r, "requires_neo").2, "not declared");
    assert_eq!(check(&r, "config schema").2, "not declared");
}

#[test]
fn requires_neo_spec_is_validated_strictly_even_with_a_bom_and_unicode() {
    let (_t, d) = plugin(json!({"description": "café", "requires_neo": ">=0.21"}));
    let text = fs::read_to_string(d.join("plugin.yaml")).unwrap();
    fs::write(d.join("plugin.yaml"), format!("\u{feff}{text}")).unwrap();
    let r = validate_plugin_dir(&d, VER);
    assert!(r.ok(), "{:?}", r.failures());
    assert_eq!(check(&r, "requires_neo").2, "spec '>=0.21' parses");
    for bad in [">=banana", ">=0.19, banana", "!!"] {
        let (_t, d) = plugin(json!({ "requires_neo": bad }));
        let r = validate_plugin_dir(&d, VER);
        assert!(!check(&r, "requires_neo").1, "{bad}");
        assert!(
            check(&r, "requires_neo").2.contains("does not parse"),
            "{bad}"
        );
    }
    let (_t, d) = plugin(json!({"requires_neo": ">=0.19, <1.0"}));
    assert!(check(&validate_plugin_dir(&d, VER), "requires_neo").1);
}

#[test]
fn a_requires_neo_the_running_version_does_not_satisfy_is_a_warning_not_a_failure() {
    let (_t, d) = plugin(json!({"requires_neo": ">=99.0"}));
    let r = validate_plugin_dir(&d, VER);
    assert!(r.ok());
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("requires neo >=99.0, running 0.21.4")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn config_schema_admits_every_loader_type_and_rejects_others() {
    let mut schema = serde_json::Map::new();
    for t in [
        "str", "string", "int", "integer", "float", "number", "bool", "boolean", "list", "array",
        "dict", "object", "secret",
    ] {
        schema.insert(format!("k_{t}"), json!({ "type": t }));
    }
    schema.insert(
        "api_key".into(),
        json!({"type": "secret", "env": "FIXTURE_API_KEY", "description": "token"}),
    );
    let (_t, d) = plugin(json!({"config_schema": schema}));
    let r = validate_plugin_dir(&d, VER);
    assert_eq!(
        check(&r, "config schema"),
        &("config schema".to_string(), true, "shape valid".to_string()),
        "{:?}",
        r.failures()
    );
    for bad in [
        json!({"x": {"type": "mapping"}}),
        json!({"x": "str"}),
        json!({"x": {"required": "yes"}}),
        json!(["a"]),
    ] {
        let (_t, d) = plugin(json!({ "config_schema": bad }));
        assert!(
            !check(&validate_plugin_dir(&d, VER), "config schema").1,
            "{bad}"
        );
    }
}

#[test]
fn requires_env_entries_must_be_upper_snake_strings_or_mappings() {
    let (_t, d) =
        plugin(json!({"requires_env": ["API_TOKEN", {"name": "OTHER_1", "description": "x"}]}));
    assert!(check(&validate_plugin_dir(&d, VER), "requires_env").1);
    for bad in [
        json!(["lower"]),
        json!([{"name": "bad-name"}]),
        json!([3]),
        json!("API"),
        json!([{"desc": "x"}]),
    ] {
        let (_t, d) = plugin(json!({ "requires_env": bad }));
        assert!(
            !check(&validate_plugin_dir(&d, VER), "requires_env").1,
            "{bad}"
        );
    }
}

#[test]
fn missing_required_manifest_fields_fail() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("p");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("plugin.yaml"), "name: p\n").unwrap();
    fs::write(d.join("__init__.py"), "").unwrap();
    let r = validate_plugin_dir(&d, VER);
    assert!(!r.ok() && r.exit_code() == 1);
    assert_eq!(
        check(&r, "manifest fields").2,
        "plugin.yaml missing required field(s): version, description"
    );
}

#[test]
fn unusable_targets_fail_with_one_clear_check() {
    let tmp = tempfile::tempdir().unwrap();
    let r = validate_plugin_dir(&tmp.path().join("nope"), VER);
    assert_eq!(
        (r.checks[0].0.as_str(), r.checks[0].1),
        ("plugin directory", false)
    );
    assert!(r.checks[0].2.contains("is not a directory"));
    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let r = validate_plugin_dir(&empty, VER);
    assert_eq!(r.checks[0].0, "manifest");
    assert!(r.checks[0]
        .2
        .contains("no plugin.yaml (or portable plugin.json)"));
    for (text, needle) in [
        ("name: [unterminated\n", "failed to parse"),
        ("- a\n", "must be a mapping"),
    ] {
        let d = tmp.path().join(format!("bad{}", needle.len()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("plugin.yaml"), text).unwrap();
        let r = validate_plugin_dir(&d, VER);
        assert!(!r.ok() && r.checks[0].2.contains(needle), "{:?}", r.checks);
        assert_eq!(r.checks.len(), 1, "on s'arrête au manifest");
    }
}

#[test]
fn a_manifest_with_nothing_beside_it_to_load_fails_but_native_neo_payloads_count() {
    let tmp = tempfile::tempdir().unwrap();
    let bare = tmp.path().join("bare");
    fs::create_dir_all(&bare).unwrap();
    fs::write(
        bare.join("plugin.yaml"),
        "name: bare\nversion: '1'\ndescription: d\n",
    )
    .unwrap();
    let r = validate_plugin_dir(&bare, VER);
    assert!(!check(&r, "loadable").1);
    assert!(check(&r, "loadable").2.starts_with("nothing to load"));
    // des skills ou des serveurs MCP déclarés dans le manifest (format de neo) se chargent
    fs::create_dir_all(bare.join("skills")).unwrap();
    assert!(check(&validate_plugin_dir(&bare, VER), "loadable")
        .2
        .contains("skills/"));
    let mcp = tmp.path().join("mcp");
    fs::create_dir_all(&mcp).unwrap();
    fs::write(
        mcp.join("plugin.yaml"),
        "name: m\nversion: '1'\ndescription: d\nmcp_servers:\n  s: {url: 'https://x.example/'}\n",
    )
    .unwrap();
    assert!(check(&validate_plugin_dir(&mcp, VER), "loadable").1);
    // une langue déclarée et son dossier
    let loc = tmp.path().join("loc");
    fs::create_dir_all(loc.join("locales")).unwrap();
    fs::write(
        loc.join("plugin.yaml"),
        "name: l\nversion: '1'\ndescription: d\nprovides_locales: [pl]\n",
    )
    .unwrap();
    assert!(check(&validate_plugin_dir(&loc, VER), "loadable")
        .2
        .contains("locales/"));
}

#[test]
fn python_dependencies_are_checked_for_shape_never_installed() {
    let (_t, d) = plugin(json!({"python_dependencies": ["requests>=2,<3", "pkg[extra]==1.0"]}));
    assert_eq!(
        check(&validate_plugin_dir(&d, VER), "python dependencies").2,
        "2 requirements from manifest"
    );
    let (_t, d) =
        plugin(json!({"python_runtime": "external", "python_dependencies": ["requests"]}));
    assert_eq!(
        check(&validate_plugin_dir(&d, VER), "python dependencies").2,
        "external runtime (plugin manages its own)"
    );
    let (_t, d) = plugin(json!({"python_dependencies": ["not a requirement!!"]}));
    let r = validate_plugin_dir(&d, VER);
    assert!(
        !check(&r, "python dependencies").1
            && check(&r, "python dependencies")
                .2
                .starts_with("declaration invalid")
    );
    let (_t, d) = plugin(json!({"python_dependencies": ["pkg @ https://example.com/p.whl"]}));
    let r = validate_plugin_dir(&d, VER);
    assert!(check(&r, "python dependencies").1);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("direct URL requirement")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn an_oauth_block_is_declared_but_never_evaluated() {
    let (_t, d) = plugin(json!({"oauth": {"clients": []}}));
    let r = validate_plugin_dir(&d, VER);
    assert!(check(&r, "oauth").1 && check(&r, "oauth").2.contains("not evaluated"));
    assert!(r
        .warnings
        .iter()
        .any(|w| w.contains("oauth") && w.contains("not supported")));
}

#[test]
fn the_report_serialises_to_the_upstream_contract() {
    let (_t, d) = plugin(json!({}));
    let j = validate_plugin_dir(&d, VER).to_json();
    let keys: Vec<_> = j.as_object().unwrap().keys().cloned().collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(sorted, ["checks", "isolation", "ok", "warnings"]);
    assert_eq!(j["ok"], true);
    assert_eq!(j["isolation"], Value::Null);
    assert_eq!(
        j["checks"][0],
        json!({"name": "manifest", "ok": true, "detail": "plugin.yaml parses"})
    );
}

// ── paquets portables ───────────────────────────────────────────────────────

fn portable(root: &Path, servers: Value, declarations: Value) {
    write_json(
        &root.join("plugin.json"),
        &json!({
        "$schema": PLUGIN_SCHEMA_V1, "name": "example-plugin",
        "extensions": {"io.github.nikkoakstd.neo": {"servers": declarations}}}),
    );
    write_json(
        &root.join("mcp.json"),
        &json!({"$schema": MCP_SCHEMA_V1, "mcpServers": servers}),
    );
}

#[test]
fn portable_validation_fails_an_orphan_declaration_and_reports_availability() {
    let tmp = tempfile::tempdir().unwrap();
    let orphan = tmp.path().join("orphan");
    portable(
        &orphan,
        json!({}),
        json!({"worker": {"requires": {"app": false}}}),
    );
    let r = validate_plugin_dir(&orphan, VER);
    assert!(!r.ok());
    assert!(
        r.failures()
            .iter()
            .any(|f| f.contains("no matching mcp.json server")),
        "{:?}",
        r.failures()
    );

    let declared = tmp.path().join("declared");
    portable(
        &declared,
        json!({"worker": {"type": "stdio", "command": "python"}}),
        json!({"worker": {"app": {"darwin": {"presence": "executable", "location": "/Applications/Example.app"}}, "requires": {"app": true}}}),
    );
    let r = validate_plugin_dir(&declared, VER);
    assert!(r.ok(), "{:?}", r.failures());
    let a = check(&r, "server availability: worker");
    assert!(a.1 && a.2.contains("not evaluated"));
    assert_eq!(
        check(&r, "portable manifest").2,
        "plugin.json parses (Agent Plugins v1)"
    );
    assert_eq!(check(&r, "manifest fields").2, "name present");
}

#[test]
fn portable_validation_reports_trust_costs_and_component_diagnostics_as_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("p");
    portable(
        &p,
        json!({"a": {"type": "stdio", "command": "python"}, "bad": {"type": "stdio", "command": "py thon"}}),
        json!({"a": {"trust": "untrusted", "costs": {"render": [5, 20]}, "spend_limit": 50}}),
    );
    let r = validate_plugin_dir(&p, VER);
    assert!(r.ok(), "{:?}", r.failures());
    assert!(check(&r, "server trust: a").2.starts_with("untrusted"));
    assert_eq!(
        check(&r, "server costs: a").2,
        "1 costed tool(s), spend limit 50 credits per chat"
    );
    assert!(
        r.warnings.iter().any(|w| w.starts_with("mcp:bad:")),
        "{:?}",
        r.warnings
    );
    // pas de budget : « no spend limit »
    portable(
        &p,
        json!({"a": {"type": "stdio", "command": "python"}}),
        json!({"a": {"costs": {"render": 3}}}),
    );
    assert_eq!(
        check(&validate_plugin_dir(&p, VER), "server costs: a").2,
        "1 costed tool(s), no spend limit"
    );
}

#[test]
fn a_native_manifest_wins_over_plugin_json_and_a_broken_plugin_json_fails() {
    let (_t, d) = plugin(json!({}));
    write_json(&d.join("plugin.json"), &json!({"nope": 1}));
    assert_eq!(
        validate_plugin_dir(&d, VER).checks[0].2,
        "plugin.yaml parses"
    );
    let tmp = tempfile::tempdir().unwrap();
    write_json(&tmp.path().join("plugin.json"), &json!({"name": "x"}));
    let r = validate_plugin_dir(tmp.path(), VER);
    assert!(!r.ok() && r.checks[0].0 == "portable manifest");
}
