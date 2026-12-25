//! `neo plugins show` et `capabilities` : détails d'un plugin, déclaré contre accordé.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::activation::find_plugin_entry;
use crate::capabilities::CAPABILITY_REGISTRY;
use crate::capstate::{granted_capabilities, plugin_capability_granted};
use crate::gate::Status;
use crate::manifest::PluginManifest;

/// `No plugin named '<nom>'` avec la règle du nom exact et les deux commandes qui le résolvent.
pub fn unknown_plugin_message(name: &str, downloaded_only: bool) -> String {
    let scope = if downloaded_only {
        " This command only works on downloaded plugins; bundled ones can only be enabled or disabled."
    } else {
        " Bundled plugins can only be enabled or disabled."
    };
    format!(
        "No plugin named '{name}'. Run `neo plugins list` to see the exact names (nested plugins use their full key, e.g. web/firecrawl).{scope} To add one: `neo plugins install <owner/repo>`."
    )
}

#[derive(Debug, Clone)]
pub struct PluginDetails {
    pub name: String,
    pub version: String,
    pub description: String,
    pub status: Status,
    pub source: String,
    pub key: String,
    pub kind: String,
    pub emits: Vec<String>,
    pub listens: Vec<String>,
    pub capabilities: Vec<String>,
}

pub fn plugin_details(m: &PluginManifest, status: Status) -> PluginDetails {
    PluginDetails {
        name: m.name.clone(),
        version: m.version.clone(),
        description: m.description.clone(),
        status,
        source: m.source.as_str().to_string(),
        key: m.key.clone(),
        kind: m.kind.as_str().to_string(),
        emits: m.emits.clone(),
        listens: m.listens.clone(),
        capabilities: m.capabilities.clone(),
    }
}

fn joined(v: &[String]) -> String {
    if v.is_empty() {
        "(none)".into()
    } else {
        v.join(", ")
    }
}

pub fn details_text(d: &PluginDetails) -> String {
    let mut out = d.name.clone();
    if !d.version.is_empty() {
        out.push_str(&format!(" v{}", d.version));
    }
    out.push('\n');
    if !d.description.is_empty() {
        out.push_str(&format!("{}\n", d.description));
    }
    out.push_str(&format!("Status: {}\n", d.status.as_str()));
    out.push_str(&format!("Source: {}\n", d.source));
    out.push_str(&format!("Key: {}\n", d.key));
    out.push_str(&format!("Kind: {}\n", d.kind));
    out.push_str(&format!("Emits: {}\n", joined(&d.emits)));
    out.push_str(&format!("Listens: {}\n", joined(&d.listens)));
    if !d.capabilities.is_empty() {
        out.push_str(&format!("Capabilities: {}\n", d.capabilities.join(", ")));
    }
    out
}

#[derive(Debug, Clone)]
pub struct CapabilityRow {
    pub key: String,
    pub source: String,
    pub declared: Vec<String>,
    pub granted: BTreeSet<String>,
    /// Vives, y compris par une clé héritée `allow_*`.
    pub effective: BTreeSet<String>,
}

/// Lignes de `neo plugins capabilities [<nom>]`. Sans nom : seulement les plugins qui déclarent ou
/// détiennent une capacité. Avec un nom : ce plugin, même vide ; inconnu : erreur.
pub fn capability_rows(
    entries: &[PluginManifest],
    doc: &Value,
    name: Option<&str>,
) -> Result<Vec<CapabilityRow>, String> {
    let wanted = match name {
        Some(n) => Some(
            find_plugin_entry(n, entries)
                .map(|m| m.key.clone())
                .ok_or_else(|| unknown_plugin_message(n, false))?,
        ),
        None => None,
    };
    let mut rows = Vec::new();
    for m in entries {
        if wanted.as_deref().is_some_and(|w| w != m.key && w != m.name) {
            continue;
        }
        let granted = granted_capabilities(doc, &m.key);
        let effective: BTreeSet<String> = CAPABILITY_REGISTRY
            .iter()
            .filter(|c| plugin_capability_granted(doc, &m.key, c.id))
            .map(|c| c.id.to_string())
            .collect();
        if m.capabilities.is_empty() && effective.is_empty() && wanted.is_none() {
            continue;
        }
        rows.push(CapabilityRow {
            key: m.key.clone(),
            source: m.source.as_str().to_string(),
            declared: m.capabilities.clone(),
            granted,
            effective,
        });
    }
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(rows)
}

pub fn capabilities_text(rows: &[CapabilityRow]) -> String {
    if rows.is_empty() {
        return "No plugins declare or hold capabilities.\n".into();
    }
    let mut out = String::new();
    for r in rows {
        out.push_str(&format!("{} ({})\n", r.key, r.source));
        if r.declared.is_empty() {
            out.push_str("  declared: (none)\n");
        }
        for cap in &r.declared {
            let mark = if !r.effective.contains(cap) {
                "not granted"
            } else if r.granted.contains(cap) {
                "granted"
            } else {
                "granted (via legacy allow_* key — deprecated)"
            };
            out.push_str(&format!("  {cap}: {mark}\n"));
        }
        for cap in r.effective.iter().filter(|c| !r.declared.contains(c)) {
            out.push_str(&format!("  {cap}: granted (not declared in manifest)\n"));
        }
    }
    out
}
