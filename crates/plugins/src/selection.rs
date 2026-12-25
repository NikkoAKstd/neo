//! La transaction d'écriture de `plugins.enabled` / `plugins.disabled` : UNE implémentation, partagée par
//! la CLI, les routes REST et le RPC. Elle passe par [`neo_store::config_edit::transact`] :
//! verrou, validation par le chargeur du serveur, écriture atomique 0600, `config.yaml.bak`, refus si
//! le fichier a changé entre la lecture et le rename. Rien n'est écrit si rien ne change.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use neo_store::config::CONFIG_FILE;
use neo_store::config_edit::{transact, EditError, MAX_CONFIG_BYTES};
use serde_json::{Map, Value};

use crate::activation::{apply_activation, forget_plugin_config, ForgetResult};

pub type SelectionError = EditError;

/// La sélection lue : `enabled` absent (`None`) n'est PAS `enabled` vide (`Some(∅)`) ; `disabled`
/// gagne toujours sur `enabled`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub enabled: Option<BTreeSet<String>>,
    pub disabled: BTreeSet<String>,
}

fn string_set(v: &Value) -> Option<BTreeSet<String>> {
    v.as_array().map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    })
}

/// Le document `config.yaml` brut, lecture tolérante : absent, illisible, trop gros ou mal formé donne
/// `Null`. Jamais d'erreur (l'écriture, elle, est stricte).
pub fn read_config_doc(home: &Path) -> Value {
    let path = home.join(CONFIG_FILE);
    let text = match fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= MAX_CONFIG_BYTES => {
            fs::read_to_string(&path).unwrap_or_default()
        }
        _ => return Value::Null,
    };
    serde_saphyr::from_str::<Value>(&text).unwrap_or(Value::Null)
}

/// Lecture tolérante pour le chargeur et l'affichage : un fichier absent, illisible, trop gros ou
/// mal formé donne « rien d'activé » (jamais une erreur).
pub fn read_selection(home: &Path) -> Selection {
    let path = home.join(CONFIG_FILE);
    let text = match fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= MAX_CONFIG_BYTES => {
            fs::read_to_string(&path).unwrap_or_default()
        }
        _ => return Selection::default(),
    };
    let Ok(doc) = serde_saphyr::from_str::<Value>(&text) else {
        return Selection::default();
    };
    let plugins = doc.get("plugins");
    Selection {
        enabled: plugins.and_then(|p| p.get("enabled")).and_then(string_set),
        disabled: plugins
            .and_then(|p| p.get("disabled"))
            .and_then(string_set)
            .unwrap_or_default(),
    }
}

/// Liste de chaînes d'un document, strictement : tout autre contenu refuse (la réécriture triée
/// perdrait ce qu'elle ne comprend pas).
fn strict_list(plugins: &Map<String, Value>, list: &str) -> Result<BTreeSet<String>, String> {
    match plugins.get(list) {
        None | Some(Value::Null) => Ok(BTreeSet::new()),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(String::from))
            .collect::<Option<_>>()
            .ok_or_else(|| {
                format!("plugins.{list} must be a list of plugin keys; fix config.yaml by hand")
            }),
        Some(_) => Err(format!(
            "plugins.{list} must be a list of plugin keys; fix config.yaml by hand"
        )),
    }
}

/// Le dictionnaire `plugins` d'un document, créé au besoin.
pub(crate) fn plugins_section(doc: &mut Value) -> Result<&mut Map<String, Value>, String> {
    let root = doc.as_object_mut().ok_or("config.yaml is not a mapping")?;
    let section = root
        .entry("plugins")
        .or_insert_with(|| Value::Object(Map::new()));
    if section.is_null() {
        *section = Value::Object(Map::new());
    }
    section
        .as_object_mut()
        .ok_or_else(|| "plugins must be a mapping; fix config.yaml by hand".to_string())
}

fn sorted(set: &BTreeSet<String>) -> Value {
    Value::Array(set.iter().cloned().map(Value::String).collect())
}

/// Persiste la clé canonique `key` dans la liste voulue et en purge les alias de l'autre. `Ok(false)` :
/// les listes le disaient déjà, rien n'a été écrit. Les deux listes sont écrites triées, `enabled`
/// explicitement même vide.
pub fn activate_key(
    home: &Path,
    key: &str,
    aliases: &BTreeSet<String>,
    enable: bool,
) -> Result<bool, SelectionError> {
    let mut changed = false;
    let outcome = transact(home, |doc| {
        let plugins = plugins_section(doc)?;
        let mut enabled = strict_list(plugins, "enabled")?;
        let mut disabled = strict_list(plugins, "disabled")?;
        let (target, other) = if enable {
            (&enabled, &disabled)
        } else {
            (&disabled, &enabled)
        };
        if target.contains(key) && !aliases.iter().any(|a| other.contains(a)) {
            return Ok(());
        }
        changed = true;
        apply_activation(&mut enabled, &mut disabled, key, aliases, enable);
        plugins.insert("enabled".into(), sorted(&enabled));
        plugins.insert("disabled".into(), sorted(&disabled));
        Ok(())
    })?;
    Ok(changed && outcome.wrote)
}

/// Retire de `config.yaml` toute trace d'un plugin retiré ([`forget_plugin_config`]), dans la même
/// transaction.
pub fn forget_plugin(
    home: &Path,
    aliases: &BTreeSet<String>,
) -> Result<ForgetResult, SelectionError> {
    let mut result = ForgetResult::default();
    transact(home, |doc| {
        result = forget_plugin_config(doc, aliases);
        Ok(())
    })?;
    Ok(result)
}
