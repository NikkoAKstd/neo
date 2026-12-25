//! Port de `test_plugins_cmd_list.py` (filtres, sortie compacte, JSON) et du contrat JSON de
//! `neo plugins list --json` : `[{name, status, version, description, source, removed}]`.

mod common;

use std::collections::BTreeSet;

use common::{world, write_plugin};
use neo_plugins::{
    list_json, list_rows, plain_line, read_install_metadata, read_selection, ListFilters, Selection,
};
use serde_json::{json, Value};

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn rows(w: &common::World, sel: &Selection, filters: ListFilters) -> Vec<neo_plugins::ListRow> {
    let meta = read_install_metadata(&w.user()).unwrap();
    list_rows(&w.entries(), sel, &set(&[]), &w.user(), &meta, filters)
}

fn fixture() -> common::World {
    let w = world();
    write_plugin(
        &w.bundled,
        &["disk-cleanup"],
        json!({"version": "2.0.0", "description": "Bundled"}),
    );
    write_plugin(
        &w.user(),
        &["web-search-plus"],
        json!({"version": "2.2.0", "description": "Search"}),
    );
    write_plugin(
        &w.user(),
        &["old-plugin"],
        json!({"version": "1.0.0", "description": "Old"}),
    );
    w
}

#[test]
fn filter_enabled_only_keeps_the_active_ones() {
    let w = fixture();
    let sel = Selection {
        enabled: Some(set(&["disk-cleanup", "web-search-plus"])),
        disabled: set(&["old-plugin"]),
    };
    let r = rows(
        &w,
        &sel,
        ListFilters {
            enabled: true,
            ..Default::default()
        },
    );
    assert_eq!(
        r.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
        ["disk-cleanup", "web-search-plus"]
    );
}

#[test]
fn filter_no_bundled_hides_bundled_plugins() {
    let w = fixture();
    let sel = Selection {
        enabled: Some(set(&["web-search-plus"])),
        disabled: set(&[]),
    };
    let r = rows(
        &w,
        &sel,
        ListFilters {
            no_bundled: true,
            ..Default::default()
        },
    );
    assert_eq!(
        r.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
        ["old-plugin", "web-search-plus"]
    );
}

#[test]
fn plain_lines_are_compact_without_descriptions() {
    let w = fixture();
    let sel = Selection {
        enabled: Some(set(&["web-search-plus"])),
        disabled: set(&[]),
    };
    let r = rows(
        &w,
        &sel,
        ListFilters {
            no_bundled: true,
            ..Default::default()
        },
    );
    let line = plain_line(r.iter().find(|x| x.name == "web-search-plus").unwrap());
    assert_eq!(line, "enabled      user     2.2.0    web-search-plus");
    assert!(!line.contains("Search"));
}

#[test]
fn json_has_exactly_the_six_upstream_keys_in_order() {
    let w = fixture();
    let sel = Selection {
        enabled: Some(set(&["web-search-plus"])),
        disabled: set(&["old-plugin"]),
    };
    let text_all = list_json(&rows(&w, &sel, ListFilters::default()));
    let j: Value = serde_json::from_str(&text_all).unwrap();
    let arr = j.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    for row in arr {
        let keys: Vec<_> = row.as_object().unwrap().keys().cloned().collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            [
                "description",
                "name",
                "removed",
                "source",
                "status",
                "version"
            ]
        );
    }
    let by = |n: &str| arr.iter().find(|r| r["name"] == n).unwrap().clone();
    assert_eq!(
        by("web-search-plus"),
        json!({
        "name": "web-search-plus", "status": "enabled", "version": "2.2.0",
        "description": "Search", "source": "user", "removed": Value::Null})
    );
    assert_eq!(by("old-plugin")["status"], "disabled");
    assert_eq!(by("disk-cleanup")["status"], "not enabled");
    assert_eq!(by("disk-cleanup")["source"], "bundled");
    // le texte sérialisé ne contient que les 6 clés, dans l'ordre d'upstream
    // ordre des champs d'upstream et mise en forme de `json.dumps(indent=2)`
    let first = &text_all[..text_all.find("},").unwrap()];
    let pos: Vec<_> = [
        "\"name\"",
        "\"status\"",
        "\"version\"",
        "\"description\"",
        "\"source\"",
        "\"removed\"",
    ]
    .iter()
    .map(|k| first.find(k).unwrap())
    .collect();
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{text_all}");
    assert!(text_all.starts_with("[\n  {\n    \"name\": "), "{text_all}");
}

#[test]
fn a_pinned_install_shows_its_short_sha_in_the_source_column() {
    let w = fixture();
    let sha = "0123456789abcdef0123456789abcdef01234567";
    std::fs::write(
        w.user().join(".install-metadata.json"),
        json!({"web-search-plus": {"pinned": true, "revision": sha}, "old-plugin": {"pinned": false, "revision": sha}}).to_string(),
    )
    .unwrap();
    let r = rows(&w, &Selection::default(), ListFilters::default());
    let src = |n: &str| r.iter().find(|x| x.name == n).unwrap().source.clone();
    assert_eq!(src("web-search-plus"), "git pinned@01234567");
    assert_eq!(src("old-plugin"), "user");
}

#[test]
fn a_malformed_install_record_is_an_error_not_an_empty_list() {
    let w = fixture();
    std::fs::write(w.user().join(".install-metadata.json"), "[1]").unwrap();
    assert!(read_install_metadata(&w.user()).is_err());
    std::fs::write(w.user().join(".install-metadata.json"), "{not json").unwrap();
    assert!(read_install_metadata(&w.user()).is_err());
    std::fs::remove_file(w.user().join(".install-metadata.json")).unwrap();
    assert!(read_install_metadata(&w.user()).unwrap().is_empty());
}

#[test]
fn rows_follow_the_gate_with_the_selection_read_from_config() {
    let w = fixture();
    w.config("plugins:\n  enabled: [web-search-plus, old-plugin]\n  disabled: [old-plugin]\n");
    let sel = read_selection(&w.home);
    let r = rows(&w, &sel, ListFilters::default());
    let st = |n: &str| r.iter().find(|x| x.name == n).unwrap().status.as_str();
    assert_eq!(
        (st("web-search-plus"), st("old-plugin"), st("disk-cleanup")),
        ("enabled", "disabled", "not enabled")
    );
}

#[test]
fn json_escapes_non_ascii_like_python() {
    let w = world();
    write_plugin(&w.user(), &["cafe"], json!({"description": "café 😀"}));
    let t = list_json(&rows(&w, &Selection::default(), ListFilters::default()));
    assert!(
        t.contains("\"description\": \"caf\\u00e9 \\ud83d\\ude00\""),
        "{t}"
    );
    assert!(t.is_ascii());
    assert_eq!(
        serde_json::from_str::<Value>(&t).unwrap()[0]["description"],
        "café 😀"
    );
    assert_eq!(list_json(&[]), "[]");
}
