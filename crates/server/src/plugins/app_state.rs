//! État d'activation PAR L'APP : `<data_dir>/plugins/app-state.json`, 0600, écrit de
//! façon atomique et UNIQUEMENT par les routes authentifiées de l'app (`PluginService::app_set_enabled`).
//! Aucun outil d'agent, aucun réglage de `config.yaml`, aucune route non authentifiée ne l'écrit ;
//! le dossier d'état du serveur ne peut d'ailleurs pas être une racine des outils fichiers.
//!
//! Chaque entrée lie l'activation à l'EMPREINTE de l'arbre du plugin au moment de l'activation (celle
//! du verrou pour un plugin installé depuis une source) : si le contenu change ensuite, l'activation
//! ne vaut plus. Fichier absent : aucun plugin activé par l'app. Fichier illisible, corrompu, lien
//! symbolique ou accessible en écriture à d'autres : AUCUN plugin activé par l'app (échec fermé).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use neo_extensions::skills::fsutil::{read_state_file, write_state_file};
use neo_store::plugins_config::{valid_plugin_name, MAX_ENABLED_PLUGINS};
use serde::{Deserialize, Serialize};

pub const STATE_FILE: &str = "app-state.json";
const STATE_MAX_BYTES: usize = 65_536;

/// Ce que l'app a activé : l'empreinte liée et la date (secondes Unix).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    pub hash: String,
    pub activated_at: u64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppActivation {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub enabled: BTreeMap<String, AppEntry>,
}

fn valid_hash(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

impl AppActivation {
    pub fn path(root: &Path) -> PathBuf {
        root.join(STATE_FILE)
    }

    /// Absent : vide. Tout le reste qui n'est pas un fichier propre : erreur (texte fixe, sans
    /// contenu).
    pub fn read(root: &Path) -> Result<AppActivation, String> {
        let p = AppActivation::path(root);
        let Ok(md) = std::fs::symlink_metadata(&p) else {
            return Ok(AppActivation::default());
        };
        if !md.is_file() {
            return Err("app-state.json is not a regular file".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if md.permissions().mode() & 0o022 != 0 {
                return Err("app-state.json is writable by others".into());
            }
        }
        let text = read_state_file(&p, STATE_MAX_BYTES);
        if text.is_empty() {
            return Err("app-state.json is unreadable".into());
        }
        let mut s: AppActivation =
            serde_json::from_str(&text).map_err(|_| "app-state.json is corrupt".to_string())?;
        if s.enabled.len() > MAX_ENABLED_PLUGINS {
            return Err("app-state.json lists too many plugins".into());
        }
        // Une entrée mal formée ne s'active pas (jamais « devinée »).
        s.enabled
            .retain(|n, e| valid_plugin_name(n) && valid_hash(&e.hash));
        Ok(s)
    }

    pub fn write(&self, root: &Path) -> Result<(), String> {
        std::fs::create_dir_all(root).map_err(|_| "cannot prepare the plugins directory")?;
        let mut s = self.clone();
        s.version = 1;
        let text = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
        write_state_file(&AppActivation::path(root), &text)
            .map_err(|_| "cannot write app-state.json".to_string())
    }
}

static WARNED: AtomicBool = AtomicBool::new(false);

/// Ce que `load` prend de l'état : vide quand l'activation par l'app est fermée ou que l'état est
/// inutilisable (un avertissement sans contenu, une fois par épisode).
pub fn read_for_load(root: &Path, app_activation: bool) -> BTreeMap<String, AppEntry> {
    if !app_activation {
        return BTreeMap::new();
    }
    match AppActivation::read(root) {
        Ok(s) => {
            WARNED.store(false, Ordering::Relaxed);
            s.enabled
        }
        Err(_) => {
            if !WARNED.swap(true, Ordering::Relaxed) {
                crate::log::Logger::stderr().warn(
                    "plugins: the app activation state is unusable; no plugin is activated by the app",
                );
            }
            BTreeMap::new()
        }
    }
}
