//! Capacités accordées à un plugin : LECTURE de l'état de consentement, qui échoue fermé sur toute
//! erreur (état illisible = non accordé).
//!
//! Une capacité est vive si `plugins.entries.<id>.granted_capabilities` la liste, OU si la clé héritée
//! `allow_*` correspondante est vraie (dépréciée mais honorée). Une capacité née avec le
//! consentement n'a pas de clé héritée : seule une inscription l'ouvre.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::capabilities::{capability_set_hash, CapabilitySpec, CAPABILITY_REGISTRY};
use crate::pyval::truthy;

pub const GRANTED_KEY: &str = "granted_capabilities";
pub const CONSENT_KEY: &str = "capabilities_consent";

fn spec(id: &str) -> Option<&'static CapabilitySpec> {
    CAPABILITY_REGISTRY.iter().find(|c| c.id == id)
}

/// `plugins.entries.<id>` s'il est un mapping.
fn entry<'a>(doc: &'a Value, plugin_id: &str) -> Option<&'a Value> {
    doc.get("plugins")?
        .get("entries")?
        .get(plugin_id)
        .filter(|e| e.is_object())
}

/// Sous-ensemble connu (sans doublon, ordre gardé).
fn known(caps: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in caps {
        if spec(c).is_some() && !out.contains(c) {
            out.push(c.clone());
        }
    }
    out
}

/// Ensemble des capacités que l'utilisateur a accordées à ce plugin.
pub fn granted_capabilities(doc: &Value, plugin_id: &str) -> BTreeSet<String> {
    let Some(Value::Array(raw)) = entry(doc, plugin_id).and_then(|e| e.get(GRANTED_KEY)) else {
        return BTreeSet::new();
    };
    let strings: Vec<String> = raw
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
        .collect();
    known(&strings).into_iter().collect()
}

fn legacy_gate_set(entry: &Value, spec: &CapabilitySpec) -> bool {
    if spec.legacy_path.is_empty() {
        return false;
    }
    let mut node = entry;
    for part in spec.legacy_path {
        match node.get(part) {
            Some(n) => node = n,
            None => return false,
        }
    }
    truthy(node)
}

/// La vérification canonique : `capability` est-elle vive pour `plugin_id` ? Id inconnu ou état
/// illisible : non.
pub fn plugin_capability_granted(doc: &Value, plugin_id: &str, capability: &str) -> bool {
    let Some(spec) = spec(capability) else {
        return false;
    };
    if granted_capabilities(doc, plugin_id).contains(capability) {
        return true;
    }
    entry(doc, plugin_id).is_some_and(|e| legacy_gate_set(e, spec))
}

/// Le hash du consentement enregistré, ou `None` s'il est absent ou corrompu.
pub fn consent_hash(doc: &Value, plugin_id: &str) -> Option<String> {
    entry(doc, plugin_id)?
        .get(CONSENT_KEY)?
        .get("hash")?
        .as_str()
        .filter(|h| !h.is_empty())
        .map(String::from)
}

/// Déclarées mais non accordées : tout au premier consentement, seulement les ajouts à une mise à jour.
pub fn pending_capabilities(doc: &Value, plugin_id: &str, declared: &[String]) -> Vec<String> {
    let granted = granted_capabilities(doc, plugin_id);
    known(declared)
        .into_iter()
        .filter(|c| !granted.contains(c))
        .collect()
}

/// Vrai si l'ensemble déclaré diffère de celui consenti (ou n'a jamais été consenti).
pub fn declared_set_changed(doc: &Value, plugin_id: &str, declared: &[String]) -> bool {
    let known = known(declared);
    consent_hash(doc, plugin_id)
        .is_none_or(|h| h != capability_set_hash(known.iter().map(String::as_str)))
}
