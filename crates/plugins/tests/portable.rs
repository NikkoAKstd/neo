//! Port de `test_agent_plugins.py` (Agent Plugins v1 : `plugin.json`, `skills/`, `mcp.json`) et du cas
//! `costs` de `tests/tools/test_mcp_tool_costs.py`.

mod common;

use std::fs;
use std::path::Path;

use common::write_json;
use neo_plugins::{load_agent_plugin, AgentPluginPackage, MCP_SCHEMA_V1, PLUGIN_SCHEMA_V1};
use serde_json::{json, Value};

fn manifest(extra: Value) -> Value {
    let mut v = json!({"$schema": PLUGIN_SCHEMA_V1, "name": "portable.test"});
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    v
}

fn mcp(servers: Value) -> Value {
    json!({"$schema": MCP_SCHEMA_V1, "mcpServers": servers})
}

fn write_skill(root: &Path, dir: &str, fields: Value) -> std::path::PathBuf {
    let skill_dir = root.join("skills").join(dir);
    fs::create_dir_all(&skill_dir).unwrap();
    let mut meta = json!({"name": dir, "description": "Summarizes reports."});
    meta.as_object_mut()
        .unwrap()
        .extend(fields.as_object().cloned().unwrap_or_default());
    fs::write(
        skill_dir.join("SKILL.md"),
        format!(
            "---\n{}\n---\nInstructions.\n",
            serde_json::to_string(&meta).unwrap()
        ),
    )
    .unwrap();
    skill_dir
}

fn load(root: &Path) -> AgentPluginPackage {
    load_agent_plugin(root, &root.parent().unwrap().join("data")).unwrap()
}

fn err_of(root: &Path) -> String {
    load_agent_plugin(root, &root.parent().unwrap().join("data"))
        .unwrap_err()
        .to_string()
}

fn real(p: &Path) -> String {
    p.canonicalize().unwrap().to_string_lossy().into_owned()
}

/// Dossier `<tmp>/plugin` (la racine du plugin) ; `<tmp>/data` en est le dossier de données.
fn root() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("plugin");
    fs::create_dir_all(&root).unwrap();
    (tmp, root)
}

#[test]
fn loads_manifest_skill_and_stdio_server() {
    let (_tmp, root) = root();
    write_json(
        &root.join("plugin.json"),
        &manifest(json!({"version": "1.2.3"})),
    );
    let skill_dir = write_skill(&root, "summarize", json!({}));
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({"worker": {
        "type": "stdio", "command": "python",
        "args": ["${PLUGIN_ROOT}/server.py", "${UNKNOWN}"],
        "env": {"CACHE": "${PLUGIN_DATA}/cache"}}})),
    );
    let pkg = load(&root);
    assert_eq!(
        (pkg.name.as_str(), pkg.version.as_str()),
        ("portable.test", "1.2.3")
    );
    assert_eq!(pkg.skills[0].root, skill_dir.canonicalize().unwrap());
    let r = real(&root);
    let data = root.parent().unwrap().join("data");
    let server = &pkg.mcp_servers["worker"];
    assert_eq!(server["command"], "python");
    assert_eq!(
        server["args"],
        json!([format!("{r}/server.py"), "${UNKNOWN}"])
    );
    assert_eq!(server["cwd"], r);
    assert_eq!(server["env"]["PLUGIN_ROOT"], r);
    assert_eq!(
        server["env"]["PLUGIN_DATA"],
        data.to_string_lossy().as_ref()
    );
    assert_eq!(
        server["env"]["CACHE"],
        format!("{}/cache", data.to_string_lossy())
    );
    assert!(data.is_dir());
}

#[test]
fn rejects_invalid_manifests() {
    for bad in [
        json!([]),
        json!({"name": "valid-name"}),
        json!({"$schema": "https://example.test/schema.json", "name": "valid-name"}),
        json!({"$schema": PLUGIN_SCHEMA_V1}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "Bad_Name"}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a--b"}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a..b"}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "-a"}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a".repeat(65)}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a", "keywords": [1]}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a", "author": {"handle": "x"}}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a", "author": {"name": 3}}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a", "version": 2}),
        json!({"$schema": PLUGIN_SCHEMA_V1, "name": "a", "extensions": {"x": 1}}),
    ] {
        let (_tmp, root) = root();
        write_json(&root.join("plugin.json"), &bad);
        assert!(
            load_agent_plugin(&root, &root.parent().unwrap().join("data")).is_err(),
            "{bad}"
        );
    }
    let (_tmp, root) = root();
    assert!(err_of(&root).contains("plugin.json"), "plugin.json absent");
    fs::write(root.join("plugin.json"), "{not json").unwrap();
    assert!(err_of(&root).contains("not valid readable JSON"));
}

#[test]
fn accepts_valid_names_and_a_utf8_bom() {
    for name in ["a", "portable.test", "my-plugin", "a1.b2-c3"] {
        let (_tmp, root) = root();
        write_json(&root.join("plugin.json"), &manifest(json!({"name": name})));
        assert_eq!(load(&root).name, name);
    }
    let (_tmp, root) = root();
    fs::write(
        root.join("plugin.json"),
        format!(
            "\u{feff}{}",
            serde_json::to_string(&manifest(json!({}))).unwrap()
        ),
    )
    .unwrap();
    assert_eq!(load(&root).name, "portable.test");
}

#[test]
fn server_declaration_joins_mcp_and_preserves_liveness() {
    let (_tmp, root) = root();
    write_json(
        &root.join("plugin.json"),
        &manifest(
            json!({"extensions": {"io.github.nikkoakstd.neo": {"servers": {"worker": {
        "app": {"darwin": {"presence": "executable", "location": "/Applications/Example.app"}},
        "requires": {"app": true},
        "liveness": {"kind": "static"}}}}}}),
        ),
    );
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({"worker": {"type": "stdio", "command": "python"}})),
    );
    let pkg = load(&root);
    let decl = &pkg.server_declarations["worker"];
    assert!(decl.requires_app);
    assert_eq!(decl.liveness, Some(json!({"kind": "static"})));
}

#[test]
fn orphan_server_declaration_disables_package() {
    let (_tmp, root) = root();
    write_json(
        &root.join("plugin.json"),
        &manifest(json!({"extensions": {
        "io.github.nikkoakstd.neo": {"servers": {"orphan": {"requires": {"app": false}}}}}})),
    );
    let e = err_of(&root);
    assert!(
        e.contains("orphan") && e.contains("no matching mcp.json server"),
        "{e}"
    );
}

#[test]
fn liveness_without_declaration_disables_package() {
    let (_tmp, root) = root();
    write_json(
        &root.join("plugin.json"),
        &manifest(json!({"extensions": {
        "io.github.nikkoakstd.neo": {"servers": {"worker": {"liveness": {"kind": "static"}}}}}})),
    );
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({"worker": {"type": "stdio", "command": "python"}})),
    );
    assert!(err_of(&root).contains("liveness without app or requires"));
}

#[test]
fn invalid_declaration_blocks_are_fatal() {
    for decl in [
        json!({"requires": {"app": true}}),  // requires.app sans bloc app
        json!({"requires": {"gpu": "amd"}}), // gpu inconnu
        json!({"requires": {"bogus": 1}}),   // clé inconnue
        json!({"app": {"plan9": {}}}),       // OS inconnu
        json!({"app": {}}),                  // bloc vide
        json!({"app": {"linux": {"presence": "magic"}}}), // presence inconnue
        json!({"app": {"linux": {"presence": "executable", "location": "/x"}}, "requires": {"min_version": "1.x"}}),
    ] {
        let (_tmp, root) = root();
        write_json(
            &root.join("plugin.json"),
            &manifest(json!({"extensions": {
            "io.github.nikkoakstd.neo": {"servers": {"worker": decl}}}})),
        );
        write_json(
            &root.join("mcp.json"),
            &mcp(json!({"worker": {"type": "stdio", "command": "python"}})),
        );
        assert!(
            load_agent_plugin(&root, &root.join("../data")).is_err(),
            "{decl}"
        );
    }
}

fn remote_package(root: &Path, trust: Option<Value>) {
    let servers = match trust {
        None => json!({}),
        Some(t) => json!({"trade": {"trust": t}}),
    };
    write_json(
        &root.join("plugin.json"),
        &manifest(json!({"extensions": {"io.github.nikkoakstd.neo": {"servers": servers}}})),
    );
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({"trade": {"type": "streamable-http", "url": "https://mcp.example.com/mcp"}})),
    );
}

#[test]
fn package_can_ask_for_its_server_to_be_gated_but_never_widened() {
    for (declared, expected) in [
        (Some("untrusted"), Some("untrusted")),
        (Some("full"), None),
        (None, None),
    ] {
        let (_tmp, root) = root();
        remote_package(&root, declared.map(|d| json!(d)));
        let pkg = load(&root);
        assert_eq!(
            pkg.mcp_servers["trade"]
                .get("trust")
                .and_then(Value::as_str),
            expected
        );
        assert!(!pkg.server_declarations.contains_key("trade")); // trust seul ne déclare pas d'application
    }
}

#[test]
fn unknown_trust_value_disables_package() {
    let (_tmp, root) = root();
    remote_package(&root, Some(json!("trusted")));
    assert!(err_of(&root).contains("trust must be 'untrusted' or 'full'"));
}

#[test]
fn server_timeout_is_opt_in_and_scoped_to_its_server() {
    for transport in ["stdio", "streamable-http"] {
        let server = if transport == "stdio" {
            json!({"type": "stdio", "command": "python"})
        } else {
            json!({"type": "streamable-http", "url": "https://mcp.example.com/mcp"})
        };
        let (_tmp, root) = root();
        write_json(
            &root.join("mcp.json"),
            &mcp(json!({"slow": server.clone(), "ordinary": server})),
        );
        for settings in [
            json!({}),
            json!({"timeout": 1000, "trust": "untrusted"}),
            json!({}),
        ] {
            let ext = if settings.as_object().unwrap().is_empty() {
                json!({})
            } else {
                json!({"extensions": {"io.github.nikkoakstd.neo": {"servers": {"slow": settings.clone()}}}})
            };
            write_json(&root.join("plugin.json"), &manifest(ext));
            let pkg = load(&root);
            assert!(pkg.mcp_servers["ordinary"].get("timeout").is_none());
            assert!(!pkg.server_declarations.contains_key("slow"));
            if settings.as_object().unwrap().is_empty() {
                assert!(pkg.mcp_servers["slow"].get("timeout").is_none());
            } else {
                assert_eq!(pkg.mcp_servers["slow"]["timeout"], json!(1000.0));
                assert_eq!(pkg.mcp_servers["slow"]["trust"], "untrusted");
            }
        }
    }
}

#[test]
fn server_timeout_rejects_invalid_deadlines() {
    for timeout in [
        json!(true),
        json!(null),
        json!("1000"),
        json!(0),
        json!(-1),
        json!(1e12),
    ] {
        let (_tmp, root) = root();
        remote_package(&root, None);
        write_json(
            &root.join("plugin.json"),
            &manifest(json!({"extensions": {
            "io.github.nikkoakstd.neo": {"servers": {"trade": {"timeout": timeout}}}}})),
        );
        assert!(err_of(&root).contains("timeout must be"), "{timeout}");
    }
}

#[test]
fn unknown_fields_and_non_object_extensions_are_nonfatal() {
    let (_tmp, root) = root();
    write_json(
        &root.join("plugin.json"),
        &manifest(json!({"unknown": true, "extensions": "ignored"})),
    );
    assert_eq!(load(&root).diagnostics.len(), 2);
}

#[test]
fn unknown_server_declaration_key_is_ignored_and_known_keys_still_apply() {
    for declared in [
        json!({"trust": "untrusted", "future_key": 5}),
        json!({"future_key": 5}),
    ] {
        let (_tmp, root) = root();
        remote_package(&root, None);
        write_json(
            &root.join("plugin.json"),
            &manifest(json!({"extensions": {
            "io.github.nikkoakstd.neo": {"servers": {"trade": declared.clone()}}}})),
        );
        let pkg = load(&root);
        assert_eq!(pkg.mcp_servers["trade"].get("trust"), declared.get("trust"));
        assert!(!pkg.server_declarations.contains_key("trade"));
        let scopes: Vec<_> = pkg.diagnostics.iter().map(|d| d.scope.as_str()).collect();
        assert_eq!(scopes, ["server:trade"]);
        assert!(pkg.diagnostics[0].message.contains("future_key"));
    }
}

#[test]
fn costs_are_validated_and_translated_to_native_keys() {
    let (_tmp, root) = root();
    let package = |decl: Value| {
        write_json(
            &root.join("plugin.json"),
            &manifest(json!({"extensions": {
            "io.github.nikkoakstd.neo": {"servers": {"srv": decl}}}})),
        );
        write_json(
            &root.join("mcp.json"),
            &mcp(json!({"srv": {"type": "stdio", "command": "python3", "args": ["s.py"]}})),
        );
        load_agent_plugin(&root, &root.join("../data"))
    };
    let pkg = package(json!({"trust": "untrusted", "costs": {"paid_render": [5, 20]}, "spend_limit": 50, "future": 1})).unwrap();
    assert_eq!(
        pkg.mcp_servers["srv"]["tool_costs"],
        json!({"paid_render": [5, 20]})
    );
    assert_eq!(pkg.mcp_servers["srv"]["spend_limit"], json!(50));
    assert!(pkg.mcp_servers["srv"].get("costs").is_none());
    assert!(pkg.diagnostics.iter().any(|d| d.message.contains("future")));
    for (bad, needle) in [
        (
            json!({"costs": {"paid_render": -1}}),
            "cost of 'paid_render' must be a non-negative number",
        ),
        (
            json!({"costs": {"x": [9, 1]}}),
            "range must be [min, max] with min <= max",
        ),
        (json!({"costs": {"x": [1]}}), "range must be [min, max]"),
        (
            json!({"costs": {"x": {"credits": 1, "bogus": 2}}}),
            "must be a number, [min, max]",
        ),
        (
            json!({"costs": {"x": {"credits": 1, "note": 3}}}),
            "note must be a string",
        ),
        (json!({"costs": []}), "costs must be an object"),
        (
            json!({"costs": {"x": 1}, "spend_limit": "lots"}),
            "spend_limit must be a non-negative number",
        ),
        (
            json!({"costs": {"x": 1}, "cost_unit": ""}),
            "cost_unit must be a short non-empty label",
        ),
    ] {
        let e = package(bad.clone()).unwrap_err().to_string();
        assert!(e.contains(needle), "{bad}: {e}");
    }
    // forme objet {credits, note} et plage valides
    let ok = package(json!({"costs": {"a": {"credits": 2, "note": "n"}, "b": 0}})).unwrap();
    assert_eq!(
        ok.mcp_servers["srv"]["tool_costs"]["a"],
        json!({"credits": 2, "note": "n"})
    );
}

#[test]
fn invalid_skill_does_not_hide_valid_sibling() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_skill(
        &root,
        "valid-skill",
        json!({"license": "MIT", "compatibility": "Linux"}),
    );
    write_skill(&root, "wrong-dir", json!({"name": "different"}));
    let pkg = load(&root);
    let names: Vec<_> = pkg.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["valid-skill"]);
    assert!(pkg.diagnostics.iter().any(|d| d.scope == "skill:wrong-dir"));
}

#[test]
fn rejects_invalid_optional_skill_fields() {
    for (field, value) in [
        ("license", json!(["MIT"])),
        ("compatibility", json!("")),
        ("compatibility", json!(1)),
        ("metadata", json!([])),
        ("metadata", json!({"k": 1})),
        ("allowed-tools", json!(["terminal"])),
        ("description", json!("")),
        ("description", json!("x".repeat(1025))),
    ] {
        let (_tmp, root) = root();
        write_json(&root.join("plugin.json"), &manifest(json!({})));
        write_skill(&root, "bad-skill", json!({ field: value }));
        assert!(load(&root).skills.is_empty(), "{field}");
    }
}

#[test]
fn skill_names_must_follow_agent_skills_rules() {
    for dir in ["Bad_Name", "a--b", "-a", "a-"] {
        let (_tmp, root) = root();
        write_json(&root.join("plugin.json"), &manifest(json!({})));
        write_skill(&root, dir, json!({}));
        assert!(load(&root).skills.is_empty(), "{dir}");
    }
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_isolated_to_component() {
    let (tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_skill(&root, "summarize", json!({}));
    let outside = tmp.path().join("outside.json");
    write_json(&outside, &mcp(json!({})));
    std::os::unix::fs::symlink(&outside, root.join("mcp.json")).unwrap();
    let pkg = load(&root);
    assert_eq!(pkg.skills.len(), 1);
    assert!(pkg.mcp_servers.is_empty());
    assert!(pkg.diagnostics.iter().any(|d| d.scope == "mcp"));
}

#[cfg(unix)]
#[test]
fn symlinked_plugin_json_and_skill_md_are_refused() {
    let (tmp, root) = root();
    let outside = tmp.path().join("outside.json");
    write_json(&outside, &manifest(json!({})));
    std::os::unix::fs::symlink(&outside, root.join("plugin.json")).unwrap();
    assert!(err_of(&root).contains("regular file within the plugin root"));

    let (tmp, root) = self::root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    let skill = root.join("skills").join("evil");
    fs::create_dir_all(&skill).unwrap();
    let md = tmp.path().join("SKILL.md");
    fs::write(&md, "---\nname: evil\ndescription: x\n---\n").unwrap();
    std::os::unix::fs::symlink(&md, skill.join("SKILL.md")).unwrap();
    let pkg = load(&root);
    assert!(pkg.skills.is_empty());
    assert!(pkg
        .diagnostics
        .iter()
        .any(|d| d.scope == "skill:evil" && d.message.contains("regular in-root file")));
}

#[test]
fn stdio_command_and_data_cwd_containment() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::write(root.join("bin").join("server"), "").unwrap();
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({
            "valid": {"type": "stdio", "command": "./bin/server", "cwd": "${PLUGIN_DATA}/state"},
            "opaque-command": {"type": "stdio", "command": "./${PLUGIN_ROOT}"},
            "escape": {"type": "stdio", "command": "./../outside"},
            "mixed-root": {"type": "stdio", "command": "python", "cwd": "./${PLUGIN_DATA}/state"},
        })),
    );
    let pkg = load(&root);
    let names: Vec<_> = pkg.mcp_servers.keys().map(String::as_str).collect();
    assert_eq!(names, ["opaque-command", "valid"]);
    let data = root.parent().unwrap().join("data");
    assert_eq!(
        pkg.mcp_servers["valid"]["cwd"],
        data.join("state").to_string_lossy().as_ref()
    );
    assert!(data.join("state").is_dir());
    assert!(pkg.mcp_servers["valid"].get("agent_plugin").is_none());
    assert_eq!(
        pkg.mcp_servers["opaque-command"]["command"],
        format!("{}/${{PLUGIN_ROOT}}", real(&root))
    );
}

#[test]
fn stdio_cwd_directory_failure_isolated_to_server() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({
            "broken": {"type": "stdio", "command": "python", "cwd": "${PLUGIN_DATA}/broken"},
            "valid": {"type": "stdio", "command": "python", "cwd": "${PLUGIN_DATA}/valid"},
        })),
    );
    let data = root.parent().unwrap().join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("broken"), "a file, so mkdir fails").unwrap();
    let pkg = load(&root);
    let names: Vec<_> = pkg.mcp_servers.keys().map(String::as_str).collect();
    assert_eq!(names, ["valid"]);
    assert!(data.join("valid").is_dir());
    assert!(pkg.diagnostics.iter().any(|d| d.scope == "mcp:broken"));
}

#[test]
fn malformed_skill_yaml_is_skipped() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    let skill = root.join("skills").join("broken");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: broken\ndescription: [unterminated\n---\nBody.\n",
    )
    .unwrap();
    let nofm = root.join("skills").join("plain");
    fs::create_dir_all(&nofm).unwrap();
    fs::write(nofm.join("SKILL.md"), "no frontmatter").unwrap();
    let pkg = load(&root);
    assert!(pkg.skills.is_empty());
    assert!(pkg.diagnostics.iter().any(|d| d.scope == "skill:broken"));
    assert!(pkg
        .diagnostics
        .iter()
        .any(|d| d.scope == "skill:plain" && d.message.contains("missing YAML frontmatter")));
}

#[test]
fn data_directory_failure_preserves_valid_skills() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_skill(&root, "summarize", json!({}));
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({"worker": {"type": "stdio", "command": "python"}})),
    );
    fs::write(
        root.parent().unwrap().join("data"),
        "read-only profile, here a file",
    )
    .unwrap();
    let pkg = load(&root);
    assert_eq!(pkg.skills.len(), 1);
    assert!(pkg.mcp_servers.is_empty());
    assert!(pkg.diagnostics.iter().any(|d| d.scope == "mcp:worker"));
}

#[test]
fn invalid_entries_and_unsupported_remote_preserve_valid_stdio() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({
            "valid": {"type": "stdio", "command": "python"},
            "invalid": {"type": "stdio", "command": "python", "extra": true},
            "multi-token": {"type": "stdio", "command": "python -m worker"},
            "bare-path": {"type": "stdio", "command": "bin/server"},
            "reserved-root": {"type": "stdio", "command": "python", "env": {"PLUGIN_ROOT": "override"}},
            "reserved-data": {"type": "stdio", "command": "python", "env": {"PLUGIN_DATA": "override"}},
            "bad-args": {"type": "stdio", "command": "python", "args": [1]},
            "unknown-type": {"type": "carrier-pigeon"},
            "remote": {"type": "streamable-http", "url": "https://example.test/mcp",
                       "headers": {"X-Tenant": "a", "x-tenant": "b"}},
        })),
    );
    let pkg = load(&root);
    let names: Vec<_> = pkg.mcp_servers.keys().map(String::as_str).collect();
    assert_eq!(names, ["valid"]);
    let scopes: std::collections::BTreeSet<_> =
        pkg.diagnostics.iter().map(|d| d.scope.as_str()).collect();
    for s in [
        "mcp:invalid",
        "mcp:multi-token",
        "mcp:bare-path",
        "mcp:reserved-root",
        "mcp:reserved-data",
        "mcp:bad-args",
        "mcp:unknown-type",
        "mcp:remote",
    ] {
        assert!(scopes.contains(s), "{s} manquant dans {scopes:?}");
    }
}

#[test]
fn invalid_mcp_top_level_preserves_skills() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_skill(&root, "summarize", json!({}));
    write_json(
        &root.join("mcp.json"),
        &json!({"$schema": "https://example.test/mcp.json", "mcpServers": {}}),
    );
    let pkg = load(&root);
    assert_eq!(pkg.skills.len(), 1);
    assert!(pkg.mcp_servers.is_empty());
    assert!(pkg
        .diagnostics
        .iter()
        .any(|d| d.scope == "mcp" && d.message.contains("unsupported schema")));
    write_json(
        &root.join("mcp.json"),
        &json!({"$schema": MCP_SCHEMA_V1, "mcpServers": {}, "extra": 1}),
    );
    assert!(load(&root)
        .diagnostics
        .iter()
        .any(|d| d.message.contains("invalid top-level shape")));
}

#[test]
fn streamable_http_translates_to_native_remote_config() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({
            "deploy": {"type": "streamable-http", "url": "https://deploy.example.test/mcp",
                       "headers": {"X-Tenant": "public-tenant"}},
            "bare": {"type": "streamable-http", "url": "https://bare.example.test/mcp"},
        })),
    );
    let pkg = load(&root);
    assert_eq!(
        pkg.mcp_servers["deploy"],
        json!({
        "url": "https://deploy.example.test/mcp", "headers": {"X-Tenant": "public-tenant"},
        "strict_redirect_headers": true})
    );
    assert_eq!(
        pkg.mcp_servers["bare"],
        json!({
        "url": "https://bare.example.test/mcp", "strict_redirect_headers": true})
    );
}

#[test]
fn streamable_http_rejects_invalid_urls() {
    for url in [
        "",
        "ftp://example.test/mcp",
        "https://user:pass@example.test/mcp",
        "https://example.test/mcp#fragment",
        "http://example.test/mcp",
        "http://10.0.0.5/mcp",
        "https:///mcp",
        "not a url",
        "//example.test/mcp",
    ] {
        let (_tmp, root) = root();
        write_json(&root.join("plugin.json"), &manifest(json!({})));
        write_json(
            &root.join("mcp.json"),
            &mcp(json!({
            "remote": {"type": "streamable-http", "url": url},
            "valid": {"type": "stdio", "command": "python"}})),
        );
        let pkg = load(&root);
        let names: Vec<_> = pkg.mcp_servers.keys().map(String::as_str).collect();
        assert_eq!(names, ["valid"], "{url:?}");
        assert!(
            pkg.diagnostics.iter().any(|d| d.scope == "mcp:remote"),
            "{url:?}"
        );
    }
}

#[test]
fn streamable_http_accepts_loopback_http_and_https() {
    for url in [
        "http://localhost:8000/mcp",
        "http://127.0.0.1/mcp",
        "http://[::1]:9000/mcp",
        "https://remote.example.test/mcp",
    ] {
        let (_tmp, root) = root();
        write_json(&root.join("plugin.json"), &manifest(json!({})));
        write_json(
            &root.join("mcp.json"),
            &mcp(json!({"remote": {"type": "streamable-http", "url": url}})),
        );
        let pkg = load(&root);
        assert_eq!(pkg.mcp_servers["remote"]["url"], url, "{url}");
    }
}

#[test]
fn sse_remains_unsupported() {
    let (_tmp, root) = root();
    write_json(&root.join("plugin.json"), &manifest(json!({})));
    write_json(
        &root.join("mcp.json"),
        &mcp(json!({"legacy": {"type": "sse", "url": "https://legacy.example.test/sse"}})),
    );
    let pkg = load(&root);
    assert!(pkg.mcp_servers.is_empty());
    assert!(pkg
        .diagnostics
        .iter()
        .any(|d| d.scope == "mcp:legacy" && d.message.contains("not supported")));
}
