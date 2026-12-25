//! Sonde de démarrage : la config active-t-elle un paquet portable qui apporte des serveurs MCP ?
//! Elle partage la collecte de manifests et le gate de la découverte complète (précédence et
//! activation ne peuvent pas diverger), ne charge rien et n'écrit rien (pas de dossier de données).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use crate::diag::Diagnostics;
use crate::discovery::{collect_directory_manifests, DiscoveryRoots};
use crate::manifest::manifest_key;
use crate::portable::discover_mcp;

fn name_set(v: Option<&Value>) -> BTreeSet<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// `safe_mode` (équivalent de `NEO_SAFE_MODE`) : aucun plugin, la réponse est `false`. Un paquet
/// illisible est sauté (la découverte complète le signalera).
pub fn has_enabled_portable_mcp(
    raw_config: &Value,
    roots: &DiscoveryRoots,
    home: &Path,
    safe_mode: bool,
) -> bool {
    if safe_mode {
        return false;
    }
    let Some(plugins) = raw_config.get("plugins").filter(|p| p.is_object()) else {
        return false;
    };
    let enabled = name_set(plugins.get("enabled"));
    let disabled = name_set(plugins.get("disabled"));
    if enabled.is_empty() {
        return false;
    }
    let mut diag = Diagnostics::default();
    let by_key: BTreeMap<String, _> = collect_directory_manifests(roots, &mut diag)
        .into_iter()
        .map(|m| (manifest_key(&m).to_string(), m))
        .collect();
    for (key, m) in &by_key {
        let hit = |s: &BTreeSet<String>| s.contains(key) || s.contains(&m.name);
        if !m.portable || hit(&disabled) || !hit(&enabled) {
            continue;
        }
        let Some(path) = m.path.as_deref() else {
            continue;
        };
        let ns = if m.data_namespace.is_empty() {
            key.as_str()
        } else {
            m.data_namespace.as_str()
        };
        let data_root = home.join("plugin-data").join(ns);
        let mut diags = Vec::new();
        if !discover_mcp(path, &data_root, false, &mut diags).is_empty() {
            return true;
        }
    }
    false
}
