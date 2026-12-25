//! Ordre de chargement : B avant A quand A déclare `requires_plugins: [B]`.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::Diagnostics;
use crate::manifest::PluginManifest;

/// Clés dans l'ordre des dépendances, par vagues triées (départage alphabétique). Un cycle avertit
/// et retombe sur l'ordre alphabétique de tous ; une dépendance absente avertit sans retirer le
/// dépendant (les dépendances sont consultatives, un chargement n'échoue jamais pour elles).
pub fn resolve_plugin_load_order(
    manifests: &BTreeMap<String, PluginManifest>,
    diag: &mut Diagnostics,
) -> Vec<String> {
    let keys: Vec<String> = manifests.keys().cloned().collect();
    let mut by_name: BTreeMap<&str, &str> = BTreeMap::new();
    for (k, m) in manifests {
        if !m.name.is_empty() {
            by_name.entry(m.name.as_str()).or_insert(k.as_str());
        }
    }
    let mut edges: BTreeMap<&str, BTreeSet<&str>> =
        keys.iter().map(|k| (k.as_str(), BTreeSet::new())).collect();
    for (k, m) in manifests {
        for dep in &m.requires_plugins {
            if dep.id.is_empty() {
                continue;
            }
            let resolved = manifests
                .get_key_value(&dep.id)
                .map(|(key, _)| key.as_str())
                .or_else(|| by_name.get(dep.id.as_str()).copied());
            match resolved {
                None => diag.warn(format!(
                    "Plugin {k} requires plugin '{}' which is not enabled/installed; loading anyway \
                     (probe availability at runtime via ctx.has_plugin). Run `neo plugins enable {}` \
                     if it is installed.",
                    dep.id, dep.id
                )),
                Some(r) if r == k => {
                    diag.warn(format!("Plugin {k} declares a dependency on itself; ignoring"));
                }
                Some(r) => {
                    edges.get_mut(k.as_str()).expect("clé connue").insert(r);
                }
            }
        }
    }
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut ordered: Vec<String> = Vec::with_capacity(keys.len());
    while done.len() < keys.len() {
        let ready: Vec<&str> = edges
            .iter()
            .filter(|(k, deps)| !done.contains(*k) && deps.iter().all(|d| done.contains(d)))
            .map(|(k, _)| *k)
            .collect(); // déjà trié (BTreeMap)
        if ready.is_empty() {
            let remaining: Vec<&str> = edges
                .keys()
                .filter(|k| !done.contains(*k))
                .copied()
                .collect();
            diag.warn(format!(
                "Plugin dependency cycle detected ({}); falling back to alphabetical load order for all plugins",
                remaining.join(" -> ")
            ));
            return keys;
        }
        for k in ready {
            done.insert(k);
            ordered.push(k.to_string());
        }
    }
    ordered
}
