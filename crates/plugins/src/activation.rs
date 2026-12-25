//! Résolution des noms et édition des listes d'activation (parties pures, sans fichier).
//!
//! Une seule clé canonique (`web/firecrawl`) est écrite ; le chargeur reconnaît aussi le nom du
//! manifest (`web-firecrawl`) et la feuille nue (`firecrawl`, ancien format). Une entrée périmée
//! sous n'importe quelle forme poserait un veto (« disabled gagne ») : activer ou désactiver purge
//! donc tous les alias de la liste opposée.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::diag::Diagnostics;
use crate::discovery::{collect_directory_manifests, resolve_manifest_winners, DiscoveryRoots};
use crate::manifest::PluginManifest;

fn leaf(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

/// Tous les plugins que le chargeur voit (hors projet, jamais listé), plugins fournis puis
/// utilisateur, un par clé (la source la plus forte gagne, règle de l'imposteur comprise).
pub fn discover_all_plugins(roots: &DiscoveryRoots, diag: &mut Diagnostics) -> Vec<PluginManifest> {
    let roots = DiscoveryRoots {
        project: None,
        ..roots.clone()
    };
    resolve_manifest_winners(collect_directory_manifests(&roots, diag), diag)
        .into_values()
        .collect()
}

/// Toutes les écritures qu'une liste peut contenir pour `key` : la clé, sa feuille nue et le nom du
/// manifest des entrées de cette clé.
pub fn plugin_aliases(key: &str, entries: &[PluginManifest]) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = [key.to_string(), leaf(key).to_string()].into();
    names.extend(
        entries
            .iter()
            .filter(|e| e.key == key)
            .map(|e| e.name.clone()),
    );
    names
}

pub(crate) fn discard_key_and_leaf(names: &mut BTreeSet<String>, key: &str) {
    names.remove(key);
    names.remove(leaf(key));
}

/// Ajoute la clé canonique à la liste cible et la purge, avec sa feuille et ses alias, de l'autre.
pub fn apply_activation(
    enabled: &mut BTreeSet<String>,
    disabled: &mut BTreeSet<String>,
    key: &str,
    aliases: &BTreeSet<String>,
    enable: bool,
) {
    let (target, other) = if enable {
        (enabled, disabled)
    } else {
        (disabled, enabled)
    };
    discard_key_and_leaf(other, key);
    for a in aliases {
        other.remove(a);
    }
    target.insert(key.to_string());
}

/// LE résolveur de noms de tous les verbes (enable, disable, show, remove, update…) : une clé
/// canonique ou un nom de manifest ; sinon une feuille nue, seulement si elle est unique. Ne devine
/// jamais entre deux candidats.
pub fn find_plugin_entry<'a>(
    name: &str,
    entries: &'a [PluginManifest],
) -> Option<&'a PluginManifest> {
    if let Some(exact) = entries.iter().find(|e| e.name == name || e.key == name) {
        return Some(exact);
    }
    let mut leaves = entries.iter().filter(|e| leaf(&e.key) == name);
    let first = leaves.next()?;
    leaves.next().is_none().then_some(first)
}

/// Résultat de [`forget_plugin_config`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ForgetResult {
    pub changed: bool,
    /// `memory.provider` nommait ce plugin et a été remis à `""`.
    pub cleared_memory_provider: bool,
}

/// Efface toute trace d'un plugin retiré (ses alias, pris AVANT la disparition de l'arbre) :
/// entrées des listes, `plugins.entries.<id>` (un plugin réinstallé sous le même nom repart de la
/// décision « activer ? », sans hériter d'un enable ou d'un consentement périmés) et un
/// `memory.provider` qui le désigne.
pub fn forget_plugin_config(doc: &mut Value, aliases: &BTreeSet<String>) -> ForgetResult {
    let mut out = ForgetResult::default();
    if let Some(plugins) = doc.get_mut("plugins").and_then(Value::as_object_mut) {
        for list in ["enabled", "disabled"] {
            if let Some(Value::Array(items)) = plugins.get_mut(list) {
                let kept: Vec<Value> = items
                    .iter()
                    .filter(|v| !v.as_str().is_some_and(|s| aliases.contains(s)))
                    .cloned()
                    .collect();
                if kept.len() != items.len() {
                    let mut names: Vec<String> = kept
                        .iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect();
                    names.sort();
                    names.dedup();
                    *items = names.into_iter().map(Value::String).collect();
                    out.changed = true;
                }
            }
        }
        if let Some(Value::Object(entries)) = plugins.get_mut("entries") {
            let before = entries.len();
            entries.retain(|k, _| !aliases.contains(k));
            out.changed |= entries.len() != before;
        }
    }
    if let Some(memory) = doc.get_mut("memory").and_then(Value::as_object_mut) {
        let names_it = memory
            .get("provider")
            .and_then(Value::as_str)
            .is_some_and(|p| aliases.contains(p.trim()));
        if names_it {
            memory.insert("provider".into(), Value::String(String::new()));
            out.changed = true;
            out.cleared_memory_provider = true;
        }
    }
    out
}
