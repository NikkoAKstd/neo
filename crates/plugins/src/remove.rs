//! Retrait d'un plugin installé par l'utilisateur : arbre, enregistrement d'installation et traces de
//! config. Reste commun à la CLI, aux routes REST et au RPC.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use thiserror::Error;

use crate::activation::plugin_aliases;
use crate::fsutil::write_atomic_private;
use crate::manifest::PluginManifest;
use crate::selection::{forget_plugin, SelectionError};

/// Fichier des enregistrements d'installation, à la racine du dossier des plugins.
pub const INSTALL_METADATA_FILE: &str = ".install-metadata.json";

#[derive(Debug, Error)]
pub enum RemoveError {
    #[error("{0}")]
    Refused(String),
    #[error("could not remove the plugin: {0}")]
    Io(String),
    #[error("{0}")]
    Config(#[from] SelectionError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveResult {
    pub name: String,
    pub cleared_memory_provider: bool,
}

fn io_err(e: std::io::Error) -> RemoveError {
    RemoveError::Io(e.to_string())
}

/// Les enregistrements d'installation ; un fichier illisible ou mal formé arrête tout (on ne devine
/// pas ce qui a été vérifié à l'installation).
fn read_metadata(plugins_dir: &Path) -> Result<serde_json::Map<String, Value>, RemoveError> {
    let path = plugins_dir.join(INSTALL_METADATA_FILE);
    match fs::read_to_string(&path) {
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(Value::Object(o)) => Ok(o),
            _ => Err(RemoveError::Refused(format!(
                "{INSTALL_METADATA_FILE} is not a JSON object; fix or delete it first"
            ))),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(io_err(e)),
    }
}

fn clean_name(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name.trim_matches('/'));
    let ok = !p.as_os_str().is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
    ok.then_some(p)
}

/// Retire `target` (le dossier résolu du plugin `name`). Un lien symbolique n'est JAMAIS suivi : seul le
/// lien disparaît (il peut désigner un autre plugin installé, p. ex. une copie de développement).
/// `entries` : les plugins découverts, pour retrouver la clé canonique et ses alias AVANT que l'arbre
/// disparaisse.
pub fn remove_user_plugin(
    home: &Path,
    plugins_dir: &Path,
    name: &str,
    target: &Path,
    entries: &[PluginManifest],
) -> Result<RemoveResult, RemoveError> {
    let root = fs::canonicalize(plugins_dir).map_err(io_err)?;
    // 1. Un lien (désigné par le nom ou par le chemin) : on ne retire que le lien.
    let by_name = clean_name(name).map(|n| root.join(n));
    let link = [by_name, Some(target.to_path_buf())]
        .into_iter()
        .flatten()
        .find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()));
    if let Some(link) = link {
        let parent = link.parent().and_then(|p| fs::canonicalize(p).ok());
        if !parent.is_some_and(|p| p.starts_with(&root)) {
            return Err(RemoveError::Refused(
                "refusing to remove a link outside the plugins directory".into(),
            ));
        }
        let link_name = link
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        fs::remove_file(&link).map_err(io_err)?;
        let aliases: BTreeSet<String> = [link_name].into();
        let r = forget_plugin(home, &aliases)?;
        return Ok(RemoveResult {
            name: name.to_string(),
            cleared_memory_provider: r.cleared_memory_provider,
        });
    }
    // 2. Un arbre : strictement sous le dossier des plugins, jamais ce dossier lui-même.
    let real = fs::canonicalize(target).map_err(io_err)?;
    if real == root || !real.starts_with(&root) {
        return Err(RemoveError::Refused(
            "refusing to remove a path outside the plugins directory".into(),
        ));
    }
    let rel = real
        .strip_prefix(&root)
        .map(|r| {
            r.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default();
    let dir_name = real
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let entry = entries.iter().find(|e| {
        e.path
            .as_deref()
            .and_then(|p| fs::canonicalize(p).ok())
            .is_some_and(|p| p == real)
    });
    let key = entry
        .map(|e| e.key.clone())
        .unwrap_or_else(|| dir_name.clone());
    let mut aliases = plugin_aliases(&key, entries);
    aliases.insert(dir_name);
    let mut metadata = read_metadata(&root)?;
    fs::remove_dir_all(&real).map_err(io_err)?;
    if metadata.remove(&rel).is_some() {
        let text = serde_json::to_vec_pretty(&Value::Object(metadata))
            .map_err(|e| RemoveError::Io(e.to_string()))?;
        write_atomic_private(&root.join(INSTALL_METADATA_FILE), &text).map_err(io_err)?;
    }
    let r = forget_plugin(home, &aliases)?;
    Ok(RemoveResult {
        name: name.to_string(),
        cleared_memory_provider: r.cleared_memory_provider,
    })
}

/// Efface les seules traces d'un plugin dont l'arbre n'existe plus (ou jamais) : son enregistrement
/// d'installation et ses mentions dans `config.yaml`. Renvoie vrai si un enregistrement existait.
pub fn purge_plugin_records(
    home: &Path,
    plugins_dir: &Path,
    name: &str,
) -> Result<bool, RemoveError> {
    let key = clean_name(name)
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| RemoveError::Refused("invalid plugin name".into()))?;
    let mut metadata = read_metadata(plugins_dir)?;
    let had = metadata.remove(&key).is_some();
    if had {
        let text = serde_json::to_vec_pretty(&Value::Object(metadata))
            .map_err(|e| RemoveError::Io(e.to_string()))?;
        write_atomic_private(&plugins_dir.join(INSTALL_METADATA_FILE), &text).map_err(io_err)?;
    }
    forget_plugin(home, &BTreeSet::from([name.to_string()]))?;
    Ok(had)
}
