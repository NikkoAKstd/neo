//! `neo plugins list` : lignes, filtres, sortie compacte et JSON.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::gate::{plugin_status, Status};
use crate::jsonout::to_python_json;
use crate::manifest::{PluginManifest, Source};
use crate::remove::INSTALL_METADATA_FILE;
use crate::selection::Selection;

#[derive(Debug, Clone, Copy, Default)]
pub struct ListFilters {
    /// `--enabled` : seulement les plugins actifs.
    pub enabled: bool,
    /// `--no-bundled` / `--user` : masque les plugins fournis.
    pub no_bundled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRow {
    pub name: String,
    pub key: String,
    pub status: Status,
    pub version: String,
    pub description: String,
    /// `bundled`, `user`, ou `git pinned@<sha8>` pour une installation épinglée (`--ref`).
    pub source: String,
    /// Raison du rappel du catalogue (versions retirées), sinon `None`.
    pub removed: Option<String>,
}

/// Les enregistrements d'installation du dossier des plugins. Absent : vide ; illisible ou mal formé :
/// erreur (jamais une liste vide qui cacherait les épinglages).
pub fn read_install_metadata(plugins_dir: &Path) -> Result<Map<String, Value>, String> {
    let path = plugins_dir.join(INSTALL_METADATA_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("Could not read plugin install metadata: {e}")),
    };
    match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => Err("Plugin install metadata must be a JSON object.".into()),
        Err(e) => Err(format!("Could not read plugin install metadata: {e}")),
    }
}

fn pin_annotation(name: &str, metadata: &Map<String, Value>) -> Option<String> {
    let e = metadata.get(name)?.as_object()?;
    if e.get("pinned") != Some(&Value::Bool(true)) {
        return None;
    }
    let sha = e.get("revision")?.as_str()?;
    Some(format!(
        "git pinned@{}",
        sha.chars().take(8).collect::<String>()
    ))
}

/// Les lignes à afficher, filtrées, dans l'ordre des `entries`.
pub fn list_rows(
    entries: &[PluginManifest],
    sel: &Selection,
    active: &BTreeSet<String>,
    user_root: &Path,
    metadata: &Map<String, Value>,
    filters: ListFilters,
) -> Vec<ListRow> {
    let empty = BTreeSet::new();
    let enabled = sel.enabled.as_ref().unwrap_or(&empty);
    entries
        .iter()
        .filter(|m| !(filters.no_bundled && m.source == Source::Bundled))
        .map(|m| {
            (
                m,
                plugin_status(m, enabled, &sel.disabled, active, user_root),
            )
        })
        .filter(|(_, st)| !filters.enabled || *st == Status::Enabled)
        .map(|(m, status)| ListRow {
            name: m.name.clone(),
            key: m.key.clone(),
            status,
            version: m.version.clone(),
            description: m.description.clone(),
            source: pin_annotation(&m.name, metadata)
                .unwrap_or_else(|| m.source.as_str().to_string()),
            removed: None,
        })
        .collect()
}

#[derive(Serialize)]
struct JsonRow<'a> {
    name: &'a str,
    status: &'a str,
    version: &'a str,
    description: &'a str,
    source: &'a str,
    removed: Option<&'a str>,
}

/// `neo plugins list --json` : `[{name, status, version, description, source, removed}]`, mêmes
/// champs et même ordre qu'upstream, mise en forme de `json.dumps(indent=2)`.
pub fn list_json(rows: &[ListRow]) -> String {
    let out: Vec<JsonRow<'_>> = rows
        .iter()
        .map(|r| JsonRow {
            name: &r.name,
            status: r.status.as_str(),
            version: &r.version,
            description: &r.description,
            source: &r.source,
            removed: r.removed.as_deref(),
        })
        .collect();
    to_python_json(&out)
}

/// `neo plugins list --plain` : `<statut:12> <source:8> <version:8> <nom>`.
pub fn plain_line(r: &ListRow) -> String {
    format!(
        "{:12} {:8} {:8} {}",
        r.status.as_str(),
        r.source,
        r.version,
        r.name
    )
}
