//! Port de `test_plugin_scanner_recursion.py` (récursion, profondeur, harnais étrangers),
//! `test_plugin_scan_dunder_dirs.py`, `TestBundledKeyShadowing` et `TestManifestParsingRobustness`.

mod common;

use std::fs;

use common::{write_json, write_plugin};
use neo_plugins::{
    collect_directory_manifests, project_plugins_enabled, resolve_manifest_winners, scan_directory,
    Diagnostics, DiscoveryRoots, Level, PluginManifest, Source, MCP_SCHEMA_V1, PLUGIN_SCHEMA_V1,
};
use serde_json::json;

fn keys(m: &[PluginManifest]) -> Vec<String> {
    m.iter().map(|p| p.key.clone()).collect()
}

#[test]
fn category_namespace_is_discovered_with_a_path_key() {
    let tmp = tempfile::tempdir().unwrap();
    write_plugin(tmp.path(), &["image_gen", "openai"], json!({}));
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    assert_eq!(keys(&found), ["image_gen/openai"]);
    assert_eq!(found[0].name, "openai");
}

#[test]
fn depth_cap_is_two_segments() {
    let tmp = tempfile::tempdir().unwrap();
    write_plugin(tmp.path(), &["a", "b", "c"], json!({}));
    let mut diag = Diagnostics::default();
    assert!(scan_directory(tmp.path(), Source::User, &mut diag).is_empty());
    assert!(diag.contains_at(Level::Debug, "depth cap"));
}

#[test]
fn flat_plugin_with_yml_extension_and_yaml_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("ymlp");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plugin.yml"), "name: from-yml\n").unwrap();
    let both = tmp.path().join("both");
    fs::create_dir_all(&both).unwrap();
    fs::write(both.join("plugin.yaml"), "name: from-yaml\n").unwrap();
    fs::write(both.join("plugin.yml"), "name: from-yml\n").unwrap();
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    let names: Vec<_> = found.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["from-yaml", "from-yml"]); // ordre des dossiers : both, ymlp
}

#[test]
fn foreign_harness_dirs_are_skipped_without_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let sp = tmp.path().join("superpowers");
    fs::create_dir_all(sp.join(".hermes-plugin")).unwrap();
    fs::write(
        sp.join(".hermes-plugin").join("plugin.yaml"),
        "name: superpowers\nversion: 6.3.0\ndescription: multi-harness plugin\n",
    )
    .unwrap();
    for harness in [
        ".claude-plugin",
        ".codex-plugin",
        ".cursor-plugin",
        ".devin-plugin",
        ".kimi-plugin",
    ] {
        write_json(
            &sp.join(harness).join("plugin.json"),
            &json!({"name": "superpowers", "version": "6.3.0"}),
        );
    }
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    assert_eq!(keys(&found), ["superpowers/.hermes-plugin"]);
    assert!(diag.warnings().next().is_none(), "{diag:?}");
}

#[test]
fn broken_portable_plugin_still_warns_with_its_path() {
    let tmp = tempfile::tempdir().unwrap();
    write_json(
        &tmp.path().join("broken-portable").join("plugin.json"),
        &json!({"name": "broken"}),
    );
    let mut diag = Diagnostics::default();
    assert!(scan_directory(tmp.path(), Source::User, &mut diag).is_empty());
    assert!(diag
        .warnings()
        .any(|d| d.message.contains("Failed to parse") && d.message.contains("broken-portable")));
}

#[test]
fn portable_plugin_gets_a_namespace_and_the_neo_extension_fields() {
    let tmp = tempfile::tempdir().unwrap();
    write_json(
        &tmp.path().join("pp").join("plugin.json"),
        &json!({
            "$schema": PLUGIN_SCHEMA_V1, "name": "pp", "version": "2.0.0", "description": "d",
            "author": {"name": "A", "url": "https://a.example"},
            "extensions": {"io.github.nikkoakstd.neo": {
                "config_schema": {"region": {"type": "str"}}, "config_keys": ["memory.pp", "bare"]}},
        }),
    );
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    let p = &found[0];
    assert!(
        p.portable && p.key == "pp" && p.version == "2.0.0" && p.author == "A, https://a.example"
    );
    assert!(
        p.data_namespace.starts_with("agent-plugin-pp-")
            && p.data_namespace.len() == "agent-plugin-pp-".len() + 8
    );
    assert!(p.config_schema.contains_key("region"));
    assert_eq!(p.config_keys, ["memory.pp"]);
    // clé stable : même clé, même espace ; autre clé, autre espace
    let mut diag = Diagnostics::default();
    let again = scan_directory(tmp.path(), Source::User, &mut diag);
    assert_eq!(again[0].data_namespace, p.data_namespace);
}

#[test]
fn yaml_manifest_wins_over_plugin_json() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = write_plugin(tmp.path(), &["native"], json!({}));
    write_json(
        &dir.join("plugin.json"),
        &json!({"$schema": PLUGIN_SCHEMA_V1, "name": "portable"}),
    );
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    assert_eq!(found.len(), 1);
    assert!(!found[0].portable && found[0].name == "native");
}

#[test]
fn scan_skips_dunder_dirs_and_still_loads_real_plugin() {
    let tmp = tempfile::tempdir().unwrap();
    let demo = tmp.path().join("demo");
    fs::create_dir_all(demo.join("__pycache__")).unwrap();
    fs::write(
        demo.join("plugin.yaml"),
        "name: demo\nversion: 0.1.0\ndescription: x\n",
    )
    .unwrap();
    fs::create_dir_all(tmp.path().join("__pycache__")).unwrap();
    fs::create_dir_all(tmp.path().join("__MACOSX__")).unwrap();
    fs::write(tmp.path().join("README.md"), "not a dir").unwrap();
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    assert_eq!(
        found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["demo"]
    );
}

#[test]
fn missing_root_is_empty_and_a_file_root_too() {
    let tmp = tempfile::tempdir().unwrap();
    let mut diag = Diagnostics::default();
    assert!(scan_directory(&tmp.path().join("nope"), Source::User, &mut diag).is_empty());
    fs::write(tmp.path().join("f"), "").unwrap();
    assert!(scan_directory(&tmp.path().join("f"), Source::User, &mut diag).is_empty());
}

#[cfg(unix)]
#[test]
fn unreadable_directories_do_not_abort_the_scan() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let demo = tmp.path().join("demo");
    fs::create_dir_all(&demo).unwrap();
    fs::write(demo.join("plugin.yaml"), "name: demo\n").unwrap();
    let locked = tmp.path().join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = fs::read_dir(&locked).is_ok(); // root : les droits sont sans effet
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["demo"]
    );
    if !readable_anyway {
        assert!(diag.warnings().next().is_some() || diag.contains_at(Level::Debug, "locked"));
    }
}

// ── sources, précédence, imposteur ──────────────────────────────────────────

#[test]
fn collect_follows_bundled_user_project_order_and_project_is_opt_in() {
    let tmp = tempfile::tempdir().unwrap();
    let (b, u, p) = (
        tmp.path().join("b"),
        tmp.path().join("u"),
        tmp.path().join("p"),
    );
    write_plugin(&b, &["one"], json!({}));
    write_plugin(&u, &["two"], json!({}));
    write_plugin(&p, &["three"], json!({}));
    let mut roots = DiscoveryRoots {
        bundled: Some(b),
        user: u,
        project: Some(p),
    };
    let mut diag = Diagnostics::default();
    let all = collect_directory_manifests(&roots, &mut diag);
    assert_eq!(
        all.iter()
            .map(|m| (m.key.as_str(), m.source))
            .collect::<Vec<_>>(),
        [
            ("one", Source::Bundled),
            ("two", Source::User),
            ("three", Source::Project)
        ]
    );
    roots.project = None; // NEO_ENABLE_PROJECT_PLUGINS absent : jamais scanné
    assert_eq!(
        keys(&collect_directory_manifests(&roots, &mut diag)),
        ["one", "two"]
    );
}

#[test]
fn bundled_excluded_categories_have_their_own_discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let b = tmp.path().join("b");
    for cat in [
        "memory",
        "context_engine",
        "model-providers",
        "cron_providers",
        "computer_use",
        "config_backends",
    ] {
        write_plugin(&b.join(cat), &["x"], json!({}));
    }
    write_plugin(&b, &["web", "firecrawl"], json!({}));
    let roots = DiscoveryRoots {
        bundled: Some(b),
        user: tmp.path().join("u"),
        project: None,
    };
    let mut diag = Diagnostics::default();
    assert_eq!(
        keys(&collect_directory_manifests(&roots, &mut diag)),
        ["web/firecrawl"]
    );
}

#[test]
fn project_plugins_flag_follows_upstream_env_truthiness() {
    for (v, on) in [
        ("1", true),
        ("true", true),
        ("YES", true),
        ("on", true),
        ("0", false),
        ("", false),
        ("no", false),
    ] {
        assert_eq!(project_plugins_enabled(Some(v)), on, "{v:?}");
    }
    assert!(!project_plugins_enabled(None));
}

#[test]
fn impostor_dir_cannot_claim_a_bundled_key_but_a_same_named_copy_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let (b, u) = (tmp.path().join("bundled"), tmp.path().join("user"));
    write_plugin(&b, &["genuine"], json!({}));
    write_plugin(&b, &["overridable"], json!({}));
    write_plugin(&u, &["impostor_dir"], json!({"name": "genuine"}));
    write_plugin(&u, &["overridable"], json!({}));
    let roots = DiscoveryRoots {
        bundled: Some(b),
        user: u,
        project: None,
    };
    let mut diag = Diagnostics::default();
    let winners =
        resolve_manifest_winners(collect_directory_manifests(&roots, &mut diag), &mut diag);
    assert_eq!(winners["genuine"].source, Source::Bundled);
    assert!(diag
        .warnings()
        .any(|d| d.message.contains("impostor_dir") && d.message.contains("rename the directory")));
    assert_eq!(winners["overridable"].source, Source::User);
    assert!(diag.contains_at(Level::Info, "shadows the bundled copy"));
}

#[test]
fn later_sources_win_user_over_bundled_project_over_user() {
    let tmp = tempfile::tempdir().unwrap();
    let (b, u, p) = (
        tmp.path().join("b"),
        tmp.path().join("u"),
        tmp.path().join("p"),
    );
    for r in [&b, &u, &p] {
        write_plugin(r, &["same"], json!({}));
    }
    let roots = DiscoveryRoots {
        bundled: Some(b),
        user: u,
        project: Some(p),
    };
    let mut diag = Diagnostics::default();
    let winners =
        resolve_manifest_winners(collect_directory_manifests(&roots, &mut diag), &mut diag);
    assert_eq!(winners.len(), 1);
    assert_eq!(winners["same"].source, Source::Project);
}

#[test]
fn list_manifest_does_not_block_its_neighbours_and_hooks_alias_survives() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("listy");
    fs::create_dir_all(&bad).unwrap();
    fs::write(bad.join("plugin.yaml"), "- name: listy\n").unwrap();
    let good = write_plugin(tmp.path(), &["hooky"], json!({"hooks": ["pre_tool_call"]}));
    let mut diag = Diagnostics::default();
    let found = scan_directory(tmp.path(), Source::User, &mut diag);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].provides_hooks, ["pre_tool_call"]);
    assert_eq!(found[0].path.as_deref(), Some(good.as_path()));
    assert!(diag.contains_at(Level::Warning, "top level must be a mapping"));
}

#[test]
fn valid_mcp_schema_constant_is_published() {
    assert!(
        MCP_SCHEMA_V1.ends_with("mcp.schema.json")
            && PLUGIN_SCHEMA_V1.ends_with("plugin.schema.json")
    );
}

#[test]
fn installer_scratch_directories_are_never_plugins() {
    let tmp = tempfile::tempdir().unwrap();
    write_plugin(tmp.path(), &[".neo-install-1-0", "plugin"], json!({}));
    write_plugin(tmp.path(), &[".neo-replaced-1-0", "old"], json!({}));
    write_plugin(tmp.path(), &["real"], json!({}));
    let mut diag = Diagnostics::default();
    assert_eq!(
        keys(&scan_directory(tmp.path(), Source::User, &mut diag)),
        ["real"]
    );
    assert!(
        neo_plugins::is_skipped_plugin_dir(".neo-install-9-9")
            && !neo_plugins::is_skipped_plugin_dir(".hermes-plugin")
    );
}
