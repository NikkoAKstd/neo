//! `PluginState` : état durable propre à un plugin, `plugin-data/<espace>/state.json`, JSON, atomique,
//! borné (10 Mio), 0600, sous verrou (fil et processus). Une écriture refusée laisse l'état intact.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use regex::Regex;
use serde_json::{Map, Value};
use thiserror::Error;

use crate::fsutil::{write_atomic_private, FileLock};
use crate::portable::portable_data_namespace;

pub const STATE_QUOTA_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum StateError {
    #[error("Plugin state keys must be 1-128 characters using letters, numbers, '_', '-', '.', or ':' (without '..')")]
    InvalidKey,
    #[error("Plugin state quota exceeded: {size} bytes is greater than the {quota}-byte per-plugin quota")]
    QuotaExceeded { size: usize, quota: usize },
    #[error("Cannot parse plugin state {0}")]
    Corrupt(String),
    #[error("plugin state I/O error: {0}")]
    Io(String),
}

fn io(e: std::io::Error) -> StateError {
    StateError::Io(e.to_string())
}

fn key_ok(key: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$").expect("regex"))
        .is_match(key)
        && !key.contains("..")
}

/// Un seul composant de chemin sûr : l'espace de noms d'un portable est gardé tel quel, tout le reste
/// reçoit un préfixe fixe (noms réservés de Windows) et une empreinte (pas de collision de casse).
fn data_namespace(plugin_id: &str, data_namespace: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let candidate = if data_namespace.is_empty() {
        plugin_id
    } else {
        data_namespace
    };
    let portable = !data_namespace.is_empty() && candidate.starts_with("agent-plugin-");
    if portable
        && RE
            .get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,191}$").expect("regex"))
            .is_match(candidate)
    {
        return candidate.to_string();
    }
    portable_data_namespace(candidate)
}

fn thread_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut map = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    map.entry(path.to_path_buf()).or_default().clone()
}

#[derive(Debug, Clone)]
pub struct PluginState {
    data_dir: PathBuf,
}

impl PluginState {
    pub fn new(home: &Path, plugin_id: &str, data_namespace_hint: &str) -> Self {
        Self {
            data_dir: home
                .join("plugin-data")
                .join(data_namespace(plugin_id, data_namespace_hint)),
        }
    }

    /// Dossier propre au profil, celui que reçoit un plugin portable en `PLUGIN_DATA`.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn path(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }

    fn read_unlocked(&self) -> Result<Map<String, Value>, StateError> {
        let path = self.path();
        let mut buf = Vec::new();
        match fs::File::open(&path) {
            Ok(f) => {
                f.take(STATE_QUOTA_BYTES as u64 + 1)
                    .read_to_end(&mut buf)
                    .map_err(io)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(e) => return Err(io(e)),
        }
        let text = String::from_utf8(buf)
            .map_err(|e| StateError::Corrupt(format!("{}: {e}", path.display())))?;
        match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
            Ok(Value::Object(o)) => Ok(o),
            Ok(_) => Err(StateError::Corrupt(format!(
                "{}: root must be an object",
                path.display()
            ))),
            Err(e) => Err(StateError::Corrupt(format!("{}: {e}", path.display()))),
        }
    }

    fn locked<T>(&self, f: impl FnOnce() -> Result<T, StateError>) -> Result<T, StateError> {
        let path = self.path();
        let tl = thread_lock(&path);
        let _t = tl.lock().unwrap_or_else(|p| p.into_inner());
        let _f = FileLock::acquire(&path).map_err(io)?;
        f()
    }

    /// La valeur de `key`, ou `None` si absente.
    pub fn get(&self, key: &str) -> Result<Option<Value>, StateError> {
        if !key_ok(key) {
            return Err(StateError::InvalidKey);
        }
        self.locked(|| Ok(self.read_unlocked()?.remove(key)))
    }

    /// Fixe une valeur, atomiquement, sans perdre les écritures concurrentes.
    pub fn set(&self, key: &str, value: Value) -> Result<(), StateError> {
        if !key_ok(key) {
            return Err(StateError::InvalidKey);
        }
        self.locked(|| {
            let mut data = self.read_unlocked()?;
            data.insert(key.to_string(), value);
            let encoded = serde_json::to_vec_pretty(&Value::Object(data))
                .map_err(|e| StateError::Io(e.to_string()))?;
            if encoded.len() > STATE_QUOTA_BYTES {
                return Err(StateError::QuotaExceeded {
                    size: encoded.len(),
                    quota: STATE_QUOTA_BYTES,
                });
            }
            write_atomic_private(&self.path(), &encoded).map_err(io)
        })
    }
}
