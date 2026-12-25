//! Port de `TestDependencyOrder` : ordre de chargement par dépendances (`requires_plugins`).

use std::collections::BTreeMap;

use neo_plugins::{resolve_plugin_load_order, Dependency, Diagnostics, Level, PluginManifest};

fn m(name: &str, key: &str, deps: &[&str]) -> PluginManifest {
    let mut p = PluginManifest::new(name);
    p.key = key.into();
    p.requires_plugins = deps
        .iter()
        .map(|d| Dependency {
            id: (*d).into(),
            version_range: None,
        })
        .collect();
    p
}

fn order(items: Vec<PluginManifest>) -> (Vec<String>, Diagnostics) {
    let map: BTreeMap<_, _> = items.into_iter().map(|p| (p.key.clone(), p)).collect();
    let mut diag = Diagnostics::default();
    (resolve_plugin_load_order(&map, &mut diag), diag)
}

#[test]
fn resolve_order_pure_function() {
    let (o, _) = order(vec![
        m("b", "b", &["c"]),
        m("a", "a", &["b"]),
        m("c", "c", &[]),
    ]);
    assert_eq!(o, ["c", "b", "a"]);
}

#[test]
fn resolve_order_matches_by_manifest_name() {
    let (o, _) = order(vec![
        m("impl-name", "cat/impl", &[]),
        m("user", "user", &["impl-name"]),
    ]);
    assert_eq!(o, ["cat/impl", "user"]);
}

#[test]
fn independent_plugins_are_alphabetical_and_stable_by_waves() {
    let (o, _) = order(vec![
        m("z", "z", &[]),
        m("a", "a", &["z"]),
        m("m", "m", &[]),
        m("b", "b", &[]),
    ]);
    // vague 1 triée : b, m, z ; vague 2 : a
    assert_eq!(o, ["b", "m", "z", "a"]);
}

#[test]
fn missing_dep_warns_but_keeps_the_dependent() {
    let (o, diag) = order(vec![m("a", "a", &["ghost"])]);
    assert_eq!(o, ["a"]);
    assert!(diag.contains_at(Level::Warning, "requires plugin 'ghost'"));
    assert!(diag.contains_at(Level::Warning, "neo plugins enable ghost"));
}

#[test]
fn self_dependency_is_ignored_with_a_warning() {
    let (o, diag) = order(vec![m("a", "a", &["a"])]);
    assert_eq!(o, ["a"]);
    assert!(diag.contains_at(Level::Warning, "dependency on itself"));
}

#[test]
fn cycle_warns_and_falls_back_to_alphabetical_for_all() {
    let (o, diag) = order(vec![
        m("c", "c", &[]),
        m("b", "b", &["a"]),
        m("a", "a", &["b"]),
    ]);
    assert_eq!(o, ["a", "b", "c"]);
    assert!(diag.contains_at(Level::Warning, "dependency cycle"));
}

#[test]
fn dependency_without_id_is_ignored() {
    let mut p = m("a", "a", &[]);
    p.requires_plugins.push(Dependency {
        id: String::new(),
        version_range: None,
    });
    let (o, diag) = order(vec![p]);
    assert_eq!(o, ["a"]);
    assert!(diag.warnings().next().is_none());
}
