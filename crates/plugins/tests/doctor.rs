//! Port de `test_plugin_dev.py` (résolution du plugin visé, catégories) et des vérifications statiques de
//! `neo plugins doctor` (`plugin_dev.py`). Pas d'import ni de `register(ctx)` : aucun code de plugin n'est
//! exécuté (pas de niveau 3), donc pas de contrôle de signature des callbacks ni d'enregistrements réels.

mod common;

use std::fs;

use common::{world, write_json, write_plugin};
use neo_plugins::{doctor_plugin, resolve_plugin_path, PLUGIN_SCHEMA_V1};
use serde_json::json;

#[test]
fn an_explicit_path_holding_a_manifest_resolves_to_itself() {
    let w = world();
    let d = write_plugin(&w.user(), &["sample"], json!({}));
    assert_eq!(
        resolve_plugin_path(d.to_str().unwrap(), &w.home, &w.roots()).unwrap(),
        d.canonicalize().unwrap()
    );
}

#[test]
fn an_installed_id_wins_over_an_unrelated_local_directory() {
    let w = world();
    let installed = write_plugin(&w.user(), &["sample"], json!({}));
    let cwd = w.home.join("workdir");
    fs::create_dir_all(cwd.join("sample")).unwrap();
    assert_eq!(
        resolve_plugin_path("sample", &cwd, &w.roots()).unwrap(),
        installed.canonicalize().unwrap()
    );
    // un plugin fourni se résout aussi par son identifiant ; une catégorie par sa clé
    let bundled = write_plugin(&w.bundled, &["web", "exa"], json!({}));
    assert_eq!(
        resolve_plugin_path("web/exa", &cwd, &w.roots()).unwrap(),
        bundled.canonicalize().unwrap()
    );
}

#[test]
fn ids_cannot_escape_the_plugins_roots() {
    let w = world();
    write_plugin(&w.user(), &["sample"], json!({}));
    for bad in ["../sample", "a/../sample", ""] {
        assert!(
            resolve_plugin_path(bad, &w.home, &w.roots()).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn a_category_with_one_plugin_resolves_to_that_plugin_and_several_are_refused() {
    let w = world();
    let cat = w.home.join("image_gen");
    let only = write_plugin(&cat, &["openai"], json!({}));
    assert_eq!(
        resolve_plugin_path(cat.to_str().unwrap(), &w.home, &w.roots()).unwrap(),
        only.canonicalize().unwrap()
    );
    let multi = w.home.join("web");
    for n in ["a", "b"] {
        write_plugin(&multi, &[n], json!({}));
    }
    let e = resolve_plugin_path(multi.to_str().unwrap(), &w.home, &w.roots()).unwrap_err();
    assert!(e.contains("holds 2 plugins (a, b)"), "{e}");
}

#[test]
fn a_directory_that_is_not_a_category_names_the_plugin_inside_it() {
    let w = world();
    let repo = w.home.join("repo");
    fs::create_dir_all(repo.join("tests")).unwrap();
    write_plugin(&repo, &["myplugin"], json!({}));
    write_json(
        &repo.join(".claude-plugin").join("plugin.json"),
        &json!({"name": "x"}),
    );
    let e = resolve_plugin_path(repo.to_str().unwrap(), &w.home, &w.roots()).unwrap_err();
    assert!(
        e.contains("plugin directory inside it:")
            && e.contains("myplugin")
            && !e.contains(".claude-plugin"),
        "{e}"
    );
    let empty = w.home.join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(resolve_plugin_path(empty.to_str().unwrap(), &w.home, &w.roots()).is_err());
}

#[test]
fn a_clean_plugin_is_ok_and_the_text_report_says_what_was_checked() {
    let w = world();
    let d = write_plugin(&w.user(), &["obs", "trace"], json!({"version": "1.0.0"}));
    let r = doctor_plugin(d.to_str().unwrap(), "0.21.4", &w.home, &w.roots());
    assert!(r.ok(), "{}", r.format_text());
    let t = r.format_text();
    assert!(
        t.starts_with(&format!(
            "Plugin Doctor: {}\n",
            d.canonicalize().unwrap().display()
        )),
        "{t}"
    );
    assert!(t.contains("  manifest: trace 1.0.0 (standalone)\n"));
    assert!(t.contains("  OK: manifest parsing and static checks passed (no plugin code was run)"));
}

#[test]
fn manifest_problems_are_errors_and_advisories_are_warnings() {
    let w = world();
    let d = write_plugin(
        &w.user(),
        &["sloppy"],
        json!({
        "manifest_version": 9, "api_version": 0, "provides_tools": "not-a-list",
        "requires_plugins": [{"id": "dep", "version_range": ">=1"}, 3],
        "python_dependencies": ["requests", "ok>=1,<2"], "config_schema": {"k": {"type": "quaternion"}}}),
    );
    let r = doctor_plugin(d.to_str().unwrap(), "0.21.4", &w.home, &w.roots());
    assert!(!r.ok());
    let t = r.format_text();
    for needle in [
        "ERROR: provides_tools must be a list",
        "WARN: manifest_version 9 is newer than this Neo supports (2)",
        "WARN: api_version 0 is not a valid API generation (>= 1)",
        "WARN: requires plugin 'dep' (>=1) — version ranges are advisory; a missing dependency logs a warning at load",
        "WARN: python_dependencies entry 'requests' has no upper bound",
        "quaternion",
    ] {
        assert!(t.contains(needle), "{needle} absent de\n{t}");
    }
    assert!(!t.contains("python_dependencies entry 'ok>=1,<2'"));
}

#[test]
fn unreadable_manifests_and_missing_targets_are_errors_not_panics() {
    let w = world();
    let bad = w.user().join("bad");
    fs::create_dir_all(&bad).unwrap();
    fs::write(bad.join("plugin.yaml"), "- a\n").unwrap();
    let r = doctor_plugin(bad.to_str().unwrap(), "0.21.4", &w.home, &w.roots());
    assert!(
        !r.ok() && r.format_text().contains("top level must be a mapping"),
        "{}",
        r.format_text()
    );
    let r = doctor_plugin("does-not-exist", "0.21.4", &w.home, &w.roots());
    assert!(!r.ok());
}

#[test]
fn a_portable_package_is_checked_through_its_own_reader() {
    let w = world();
    let p = w.user().join("pp");
    write_json(
        &p.join("plugin.json"),
        &json!({"$schema": PLUGIN_SCHEMA_V1, "name": "pp", "version": "1.0.0"}),
    );
    let r = doctor_plugin(p.to_str().unwrap(), "0.21.4", &w.home, &w.roots());
    assert!(r.ok(), "{}", r.format_text());
    assert!(r.format_text().contains("manifest: pp 1.0.0"));
    write_json(&p.join("plugin.json"), &json!({"name": "pp"}));
    assert!(!doctor_plugin(p.to_str().unwrap(), "0.21.4", &w.home, &w.roots()).ok());
}
