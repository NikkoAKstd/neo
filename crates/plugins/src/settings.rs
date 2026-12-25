//! Réglages d'un plugin : `plugins.entries.<id>.settings.<clé relative>`. UN écrivain, validé, partagé
//! par le plugin lui-même et par la CLI/l'app. La clé est relative au plugin (`endpoint`,
//! `retry.policy`) : jamais de chemin global, d'autre plugin, de traversée ni de racine du cœur.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use neo_store::config::CONFIG_FILE;
use neo_store::config_edit::{transact, EditError, MAX_CONFIG_BYTES};
use neo_store::plugins_config::valid_plugin_key;
use regex::Regex;
use serde_json::{Map, Value};
use thiserror::Error;

use crate::selection::plugins_section;

const RESERVED_ROOTS: [&str; 4] = ["model", "plugins", "security", "settings"];

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Config(#[from] EditError),
}

/// Valide et découpe une clé relative ; refuse avant toute lecture de la config.
pub fn plugin_relative_segments(key: &str) -> Result<Vec<String>, SettingsError> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$").expect("regex"));
    let segs: Vec<&str> = key.split('.').collect();
    let bad = key.is_empty()
        || key.contains(['/', '\\'])
        || RESERVED_ROOTS.contains(&segs[0].to_lowercase().as_str())
        || !segs.iter().all(|s| re.is_match(s));
    if bad {
        return Err(SettingsError::Invalid(
            "Expected a plugin-relative config key such as 'endpoint' or 'retry.policy'; global, cross-plugin, and traversal paths are forbidden".into(),
        ));
    }
    Ok(segs.into_iter().map(String::from).collect())
}

/// Écrit une valeur sous `plugins.entries.<id>.settings`. Les frères et le reste du fichier sont
/// gardés ; un non-mapping sur le chemin est remplacé ; un YAML mal formé refuse (jamais remis à zéro).
pub fn save_plugin_setting(
    home: &Path,
    plugin_id: &str,
    key: &str,
    value: Value,
) -> Result<(), SettingsError> {
    let segs = plugin_relative_segments(key)?;
    if !valid_plugin_key(plugin_id) {
        return Err(SettingsError::Invalid(format!(
            "'{plugin_id}' is not a plugin key"
        )));
    }
    transact(home, |doc| {
        let plugins = plugins_section(doc)?;
        let mut cur: &mut Value = plugins
            .entry("entries")
            .or_insert_with(|| Value::Object(Map::new()));
        let path = [plugin_id, "settings"]
            .into_iter()
            .map(String::from)
            .chain(segs.iter().cloned());
        let all: Vec<String> = path.collect();
        for (i, seg) in all.iter().enumerate() {
            if !cur.is_object() {
                *cur = Value::Object(Map::new());
            }
            let map = cur.as_object_mut().expect("objet");
            if i + 1 == all.len() {
                map.insert(seg.clone(), value.clone());
                return Ok(());
            }
            cur = map
                .entry(seg.clone())
                .or_insert_with(|| Value::Object(Map::new()));
        }
        Ok(())
    })?;
    Ok(())
}

/// La valeur d'un réglage, ou `default` (clé invalide, plugin ou valeur absents, config illisible).
pub fn get_plugin_setting(home: &Path, plugin_id: &str, key: &str, default: Value) -> Value {
    let Ok(segs) = plugin_relative_segments(key) else {
        return default;
    };
    let path = home.join(CONFIG_FILE);
    let Ok(text) = fs::metadata(&path).map_err(|_| ()).and_then(|m| {
        if m.len() <= MAX_CONFIG_BYTES {
            fs::read_to_string(&path).map_err(|_| ())
        } else {
            Err(())
        }
    }) else {
        return default;
    };
    let Ok(doc) = serde_saphyr::from_str::<Value>(&text) else {
        return default;
    };
    let mut cur = doc
        .get("plugins")
        .and_then(|p| p.get("entries"))
        .and_then(|e| e.get(plugin_id))
        .and_then(|e| e.get("settings"));
    for s in &segs {
        cur = cur.and_then(|c| c.get(s));
    }
    cur.cloned().unwrap_or(default)
}
