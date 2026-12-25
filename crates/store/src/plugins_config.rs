//! Réglages de la section `plugins` : quels plugins sont ACTIFS (`enabled`, plugins « épinglés »
//! par un humain), si l'app peut en activer d'autres (`app_activation`) et l'installation depuis
//! une source (`install`, fermée par défaut).
//!
//! Un plugin est un dossier `<data_dir>/plugins/<nom>/` avec un manifeste `plugin.yaml`. Il apporte
//! des skills et des serveurs MCP, jamais du code chargé dans le serveur. Toute la section est AU
//! PLANCHER de l'outil `config` : l'agent ne peut ni activer un plugin, ni ouvrir l'activation par l'app,
//! ni ouvrir l'installation. L'état d'activation de l'app est un fichier séparé que seules les routes
//! authentifiées de l'app écrivent (`crates/server/src/plugins/app_state.rs`).

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;
use crate::skills_config::{HubSource, SkillsHub, HUB_FIXED_HOSTS};

/// Entrées de chaque liste (`enabled`, `disabled`), au plus.
pub const MAX_ENABLED_PLUGINS: usize = 256;
/// Entrées de `plugins.entries`, au plus.
pub const MAX_PLUGIN_ENTRIES: usize = 256;
/// Taille JSON maximale d'une entrée de `plugins.entries`.
pub const MAX_PLUGIN_ENTRY_BYTES: usize = 64 * 1024;
pub const PLUGIN_INSTALL_MAX_SOURCES: usize = 8;
/// Délai par défaut d'une étape réseau de Git, et son maximum (une heure).
pub const DEFAULT_CLONE_TIMEOUT_SECONDS: u64 = 300;
pub const MAX_CLONE_TIMEOUT_SECONDS: u64 = 3600;

/// Nom d'un plugin : `[a-z0-9][a-z0-9-]{0,14}`. Le nom d'un serveur MCP du plugin devient
/// `<plugin>_<serveur>` (32 caractères au plus) : de là cette borne.
pub fn valid_plugin_name(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=15).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Nom d'un plugin tel qu'il apparaît dans une route ou comme dossier : une clé de plugin sans `/`
/// (64 caractères au plus par segment). Plus large que [`valid_plugin_name`] (15 caractères, les noms
/// du hub de skills) : un plugin installé depuis Git porte le nom de son dépôt.
pub fn valid_plugin_slug(s: &str) -> bool {
    !s.contains('/') && valid_plugin_key(s)
}

/// Clé de plugin des listes `enabled`/`disabled` et de `entries` (modèle upstream) : un nom plat
/// (`disk-cleanup`, `portable.test`) ou `catégorie/nom`, deux segments au plus, chacun
/// `[A-Za-z0-9][A-Za-z0-9._-]{0,63}`, 128 caractères au plus. Ni `..`, ni `/` initial ou final.
pub fn valid_plugin_key(s: &str) -> bool {
    if s.len() > 128 || s.contains("..") {
        return false;
    }
    let segs: Vec<&str> = s.split('/').collect();
    (1..=2).contains(&segs.len())
        && segs.iter().all(|seg| {
            let b = seg.as_bytes();
            (1..=64).contains(&b.len())
                && b[0].is_ascii_alphanumeric()
                && b.iter()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(*c, b'.' | b'_' | b'-'))
        })
}

/// La section `plugins` de `config.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginsSettings {
    /// Plugins « épinglés », par nom : toujours actifs, et que l'app ne peut pas désactiver. Vide
    /// par défaut : un plugin présent sur le disque n'apporte rien tant qu'un humain ne l'a pas
    /// listé ici ou activé depuis l'app.
    pub enabled: Vec<String>,
    /// Liste de refus (modèle upstream) : un plugin listé ici n'est JAMAIS actif, qu'il soit épinglé
    /// par `enabled` ou activé par l'app ; `disabled` gagne toujours. Écrite par `neo plugins`.
    pub disabled: Vec<String>,
    /// `plugins.entries.<clé>` : réglages (`settings`), consentement (`granted_capabilities`,
    /// `capabilities_consent`) et gates hérités d'un plugin. Les valeurs sont des objets libres :
    /// le plugin et `neo plugins` en définissent le contenu, la forme est validée par leur code.
    pub entries: std::collections::BTreeMap<String, serde_json::Value>,
    /// Délai de CHAQUE étape réseau de Git (clone, fetch d'un commit épinglé) à l'installation, en secondes.
    pub clone_timeout_seconds: u64,
    /// L'app (jeton authentifié) peut activer et désactiver un plugin installé, en dehors de
    /// `enabled`. À `false`, les routes `enable`/`disable` répondent 403 et l'état déjà enregistré
    /// par l'app est ignoré. L'agent ne peut pas changer ce réglage (plancher de l'outil `config`).
    pub app_activation: bool,
    pub install: PluginsInstall,
}

impl Default for PluginsSettings {
    fn default() -> Self {
        Self {
            enabled: Vec::new(),
            disabled: Vec::new(),
            entries: std::collections::BTreeMap::new(),
            clone_timeout_seconds: DEFAULT_CLONE_TIMEOUT_SECONDS,
            app_activation: true,
            install: PluginsInstall::default(),
        }
    }
}

/// L'installation depuis une source (routes de l'app, hub de plugins).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginsInstall {
    /// Recherche, aperçu, scan, installation, mise à jour, désinstallation par l'app. Fermé par
    /// défaut : un plugin installé n'est de toute façon JAMAIS activé par l'installation.
    pub enabled: bool,
    /// Sources : mêmes règles que `skills.hub.sources` ; l'index par défaut d'une source `repo`
    /// est `plugins-index.json`.
    pub sources: Vec<HubSource>,
    pub timeout_s: u64,
    /// Fichiers d'un plugin téléchargé, au plus.
    pub max_files: usize,
    pub max_file_bytes: usize,
    pub max_total_bytes: usize,
    pub max_index_bytes: usize,
}

impl Default for PluginsInstall {
    fn default() -> Self {
        let hub = SkillsHub::default();
        Self {
            enabled: false,
            sources: Vec::new(),
            timeout_s: hub.timeout_s,
            max_files: hub.max_files,
            max_file_bytes: hub.max_file_bytes,
            max_total_bytes: hub.max_total_bytes,
            max_index_bytes: hub.max_index_bytes,
        }
    }
}

impl PluginsInstall {
    /// Les réglages sous la forme du hub de skills (le client de hub est partagé).
    pub fn as_hub(&self) -> SkillsHub {
        SkillsHub {
            enabled: self.enabled,
            install_enabled: self.enabled,
            sources: self.sources.clone(),
            timeout_s: self.timeout_s,
            max_files: self.max_files,
            max_file_bytes: self.max_file_bytes,
            max_total_bytes: self.max_total_bytes,
            max_index_bytes: self.max_index_bytes,
        }
    }

    /// Hôtes joignables : la liste fixe du hub plus l'hôte des sources `url`.
    pub fn allowed_hosts(&self) -> Vec<String> {
        let mut v: Vec<String> = HUB_FIXED_HOSTS.iter().map(|s| (*s).to_owned()).collect();
        for s in &self.sources {
            if let Some(h) = s.url_host() {
                if !v.contains(&h) {
                    v.push(h);
                }
            }
        }
        v
    }
}

impl PluginsSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: String| Err(ConfigError::Invalid(m));
        for (list, names) in [("enabled", &self.enabled), ("disabled", &self.disabled)] {
            if names.len() > MAX_ENABLED_PLUGINS {
                return bad(format!(
                    "plugins.{list} has at most {MAX_ENABLED_PLUGINS} entries"
                ));
            }
            let mut seen = std::collections::BTreeSet::new();
            for n in names {
                if !valid_plugin_key(n) {
                    return bad(format!(
                        "plugins.{list}: each entry must be a plugin key such as `name` or `category/name` \
                         (letters, digits, `.`, `_`, `-`; at most two segments)"
                    ));
                }
                if !seen.insert(n.as_str()) {
                    return bad(format!("plugins.{list}: duplicate entry `{n}`"));
                }
            }
        }
        if !(1..=MAX_CLONE_TIMEOUT_SECONDS).contains(&self.clone_timeout_seconds) {
            return bad(format!(
                "plugins.clone_timeout_seconds must be in 1..={MAX_CLONE_TIMEOUT_SECONDS}"
            ));
        }
        if self.entries.len() > MAX_PLUGIN_ENTRIES {
            return bad(format!(
                "plugins.entries has at most {MAX_PLUGIN_ENTRIES} entries"
            ));
        }
        for (k, v) in &self.entries {
            if !valid_plugin_key(k) {
                return bad(format!("plugins.entries: `{k}` is not a plugin key"));
            }
            if !v.is_object() {
                return bad(format!("plugins.entries.{k} must be a mapping"));
            }
            if v.to_string().len() > MAX_PLUGIN_ENTRY_BYTES {
                return bad(format!(
                    "plugins.entries.{k} is larger than {MAX_PLUGIN_ENTRY_BYTES} bytes"
                ));
            }
        }
        let i = &self.install;
        let range = |k: &str, v: u64, r: std::ops::RangeInclusive<u64>| {
            if r.contains(&v) {
                Ok(())
            } else {
                Err(ConfigError::Invalid(format!(
                    "plugins.install.{k} must be in {}..={}",
                    r.start(),
                    r.end()
                )))
            }
        };
        range(
            "timeout_s",
            i.timeout_s,
            crate::skills_config::HUB_TIMEOUT_RANGE,
        )?;
        range("max_files", i.max_files as u64, 1..=50)?;
        range("max_file_bytes", i.max_file_bytes as u64, 1024..=262_144)?;
        range(
            "max_total_bytes",
            i.max_total_bytes as u64,
            4096..=1_048_576,
        )?;
        range(
            "max_index_bytes",
            i.max_index_bytes as u64,
            4096..=2_097_152,
        )?;
        if i.sources.len() > PLUGIN_INSTALL_MAX_SOURCES {
            return bad(format!(
                "plugins.install.sources has at most {PLUGIN_INSTALL_MAX_SOURCES} entries"
            ));
        }
        let mut ids = std::collections::BTreeSet::new();
        for (n, s) in i.sources.iter().enumerate() {
            s.validate_at(&format!("plugins.install.sources[{n}]"))?;
            if !ids.insert(s.id.as_str()) {
                return bad(format!("plugins.install.sources: duplicate id `{}`", s.id));
            }
        }
        Ok(())
    }
}
