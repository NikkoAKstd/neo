//! Plugins : un dossier `<data_dir>/plugins/<nom>/` avec un `plugin.yaml`.
//!
//! Un plugin apporte des **skills** (dossier `skills/` du plugin, lus par le catalogue des skills) et
//! des **serveurs MCP** (entrées validées comme `mcp_servers`, lancées par le démon MCP avec ses
//! limites). Il n'apporte JAMAIS de code chargé dans le processus du serveur, et ses outils MCP
//! gardent `require_approval`.
//!
//! - **Activation** : deux origines, jamais l'agent. `plugins.enabled` dans `config.yaml` (plancher
//!   de l'outil `config`, plugins « épinglés ») et l'état de l'app (`plugins/app-state.json`, écrit
//!   seulement par les routes authentifiées de l'app, lié à l'empreinte du plugin, sous
//!   `plugins.app_activation`). Un plugin présent mais ni épinglé ni activé par l'app n'apporte rien.
//! - **Verrou** : `plugins/plugins.lock` (source, empreinte, dates) pour ce qui vient d'une
//!   installation. Un plugin dont le contenu ne correspond plus à son empreinte n'est PAS chargé
//!   (quarantaine) ; un verrou illisible ferme tout (on ne devine pas ce qui a été vérifié).
//! - **Dépendances** : `requires_plugins` doivent être actifs, sinon le plugin est inactif.

pub mod app_state;
pub mod manifest;
pub mod marketplace;
pub mod mod_state;
pub mod mods;
pub mod scope;
pub mod service;
pub mod view;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use neo_extensions::skills::fsutil::{read_plugin_dir, read_state_file, write_state_file};
use neo_extensions::skills::guard::content_hash;
use neo_store::config::McpServerEntry;
use neo_store::plugins_config::valid_plugin_name;
use serde::{Deserialize, Serialize};

pub use app_state::{AppActivation, AppEntry};
pub use manifest::{env_prefix, mcp_name, Manifest};

pub const PLUGINS_DIR: &str = "plugins";
pub const LOCK_FILE: &str = "plugins.lock";
const LOCK_MAX_BYTES: usize = 262_144;
/// Dossiers examinés au plus.
pub const MAX_PLUGIN_DIRS: usize = 64;

/// Ce que dit le verrou d'un plugin installé depuis une source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub name: String,
    /// Identifiant `source/nom` de l'index.
    pub identifier: String,
    pub source: String,
    pub version: String,
    /// Empreinte de l'arbre installé ([`content_hash`]).
    pub hash: String,
    pub installed_at: u64,
    pub updated_at: u64,
    pub trust_level: String,
    pub scanner: String,
    pub verdict: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginLock {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub installed: BTreeMap<String, LockEntry>,
}

impl PluginLock {
    pub fn path(root: &Path) -> PathBuf {
        root.join(LOCK_FILE)
    }

    /// Absent : vide. Illisible : erreur (rien ne s'active, rien ne s'installe par-dessus).
    pub fn read(root: &Path) -> Result<PluginLock, String> {
        let p = PluginLock::path(root);
        if std::fs::symlink_metadata(&p).is_err() {
            return Ok(PluginLock::default());
        }
        let text = read_state_file(&p, LOCK_MAX_BYTES);
        if text.is_empty() {
            return Err("plugins.lock is unreadable".into());
        }
        let mut l: PluginLock =
            serde_json::from_str(&text).map_err(|_| "plugins.lock is corrupt".to_string())?;
        l.installed
            .retain(|n, e| valid_plugin_name(n) && e.name == *n);
        Ok(l)
    }

    pub fn write(&self, root: &Path) -> Result<(), String> {
        std::fs::create_dir_all(root).map_err(|_| "cannot prepare the plugins directory")?;
        let mut l = self.clone();
        l.version = 1;
        let text = serde_json::to_string_pretty(&l).map_err(|e| e.to_string())?;
        write_state_file(&PluginLock::path(root), &text)
            .map_err(|_| "cannot write plugins.lock".to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Épinglé (`plugins.enabled`) ou activé par l'app, et chargeable.
    Enabled,
    /// Présent, ni épinglé ni activé par l'app.
    Disabled,
    /// Listé mais pas chargeable (raison) ; ou manifeste invalide.
    Inactive(String),
}

impl Status {
    /// Le `runtime_status` lu par l'app.
    pub fn runtime(&self) -> &'static str {
        match self {
            Status::Enabled => "enabled",
            Status::Disabled => "disabled",
            Status::Inactive(_) => "inactive",
        }
    }
}

/// D'où vient l'activation d'un plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnabledBy {
    /// `plugins.enabled` de `config.yaml` : ne se défait pas depuis l'app.
    Config,
    /// Une route authentifiée de l'app (état `app-state.json`).
    App,
}

impl EnabledBy {
    pub fn as_str(self) -> &'static str {
        match self {
            EnabledBy::Config => "config",
            EnabledBy::App => "app",
        }
    }
}

/// Un plugin tel que la liste le montre.
#[derive(Debug, Clone)]
pub struct PluginRow {
    pub name: String,
    pub manifest: Option<Manifest>,
    pub status: Status,
    /// Origine de l'activation (renseignée seulement quand `status` est `Enabled`).
    pub enabled_by: Option<EnabledBy>,
    /// Date d'activation par l'app (secondes Unix), quand `enabled_by` est `App`.
    pub app_activated_at: Option<u64>,
    pub lock: Option<LockEntry>,
    /// Pourquoi il n'est pas utilisable (manifeste invalide, quarantaine, dépendance).
    pub problems: Vec<String>,
}

/// Ce qu'un plugin actif apporte.
#[derive(Debug, Clone)]
pub struct ActivePlugin {
    pub name: String,
    pub dir: PathBuf,
    /// Dossier des skills, s'il existe (jamais un lien).
    pub skills_dir: Option<PathBuf>,
    /// `(nom effectif, entrée)`.
    pub mcp: Vec<(String, McpServerEntry)>,
    /// Le fichier `bootstrap` du manifeste, s'il existe (fichier ordinaire, jamais un lien).
    pub bootstrap: Option<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub rows: Vec<PluginRow>,
    pub active: Vec<ActivePlugin>,
}

pub fn plugins_root(data_dir: &Path) -> PathBuf {
    data_dir.join(PLUGINS_DIR)
}

fn is_plain_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// Dossier de plugin, relu à chaque appel (l'état est le disque, jamais un cache).
fn read_manifest(dir: &Path, name: &str, allow_launchers: bool) -> Result<Manifest, String> {
    let text = read_state_file(
        &dir.join(manifest::MANIFEST_FILE),
        manifest::MANIFEST_MAX_BYTES,
    );
    manifest::parse(&text, name, allow_launchers)
}

/// Découvre les plugins et décide lesquels sont actifs d'après `plugins.enabled` SEUL (sans l'état
/// de l'app). Bloquant (lectures de fichiers).
pub fn load(data_dir: &Path, enabled: &[String], allow_launchers: bool) -> Loaded {
    load_with(data_dir, enabled, &BTreeMap::new(), allow_launchers)
}

/// Comme [`load`] avec les réglages de la config : lit l'état de l'app quand
/// `plugins.app_activation` est vrai (illisible : aucun plugin activé par l'app).
pub fn load_for(
    data_dir: &Path,
    settings: &neo_store::plugins_config::PluginsSettings,
    allow_launchers: bool,
) -> Loaded {
    let app = app_state::read_for_load(&plugins_root(data_dir), settings.app_activation);
    load_with_disabled(
        data_dir,
        &settings.enabled,
        &settings.disabled,
        &app,
        allow_launchers,
    )
}

/// Plugins actifs = épinglés (`enabled`) ∪ activés par l'app (`app`, lié à l'empreinte).
pub fn load_with(
    data_dir: &Path,
    enabled: &[String],
    app: &BTreeMap<String, AppEntry>,
    allow_launchers: bool,
) -> Loaded {
    load_with_disabled(data_dir, enabled, &[], app, allow_launchers)
}

/// Comme [`load_with`] avec la liste de refus `plugins.disabled`, qui GAGNE TOUJOURS : un plugin
/// listé est inactif (statut « disabled ») qu'il soit épinglé par `enabled` ou activé par l'app.
pub fn load_with_disabled(
    data_dir: &Path,
    enabled: &[String],
    disabled: &[String],
    app: &BTreeMap<String, AppEntry>,
    allow_launchers: bool,
) -> Loaded {
    let root = plugins_root(data_dir);
    let mut names: Vec<(String, bool)> = Vec::new(); // (nom, dossier ordinaire)
    if let Ok(rd) = std::fs::read_dir(&root) {
        for e in rd.flatten() {
            let fname = e.file_name().to_string_lossy().into_owned();
            if fname.starts_with('.') {
                continue;
            }
            let Ok(md) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if md.file_type().is_symlink() {
                names.push((fname, false));
            } else if md.is_dir() {
                names.push((fname, true));
            }
        }
    }
    names.sort();
    names.truncate(MAX_PLUGIN_DIRS);
    let lock = PluginLock::read(&root);
    let mut rows: Vec<PluginRow> = Vec::new();
    for (fname, plain) in &names {
        let clip: String = fname.chars().filter(|c| !c.is_control()).take(32).collect();
        if !valid_plugin_name(fname) {
            rows.push(PluginRow {
                name: clip,
                manifest: None,
                status: Status::Inactive("invalid folder name".into()),
                enabled_by: None,
                app_activated_at: None,
                lock: None,
                problems: vec!["the folder name is not a valid plugin name".into()],
            });
            continue;
        }
        let dir = root.join(fname);
        let denied = disabled.iter().any(|n| n == fname);
        let pinned = !denied && enabled.iter().any(|n| n == fname);
        // L'épinglage l'emporte : une entrée de l'app pour un plugin épinglé n'a aucun effet ; un
        // plugin de `disabled` n'est ni épinglé ni activable par l'app.
        let app_entry = if pinned || denied {
            None
        } else {
            app.get(fname)
        };
        let listed = pinned || app_entry.is_some();
        let le = lock
            .as_ref()
            .ok()
            .and_then(|l| l.installed.get(fname))
            .cloned();
        let mut row = PluginRow {
            name: fname.clone(),
            manifest: None,
            status: if listed {
                Status::Enabled
            } else {
                Status::Disabled
            },
            enabled_by: listed.then_some(if pinned {
                EnabledBy::Config
            } else {
                EnabledBy::App
            }),
            app_activated_at: app_entry.map(|e| e.activated_at),
            lock: le.clone(),
            problems: Vec::new(),
        };
        if !plain {
            row.problems.push("symbolic link not followed".into());
        } else {
            match read_manifest(&dir, fname, allow_launchers) {
                Ok(m) => {
                    row.problems.extend(m.warnings.clone());
                    row.manifest = Some(m);
                }
                Err(e) => row.problems.push(e),
            }
        }
        let broken = !plain || row.manifest.is_none();
        if listed {
            if broken {
                row.status = Status::Inactive(row.problems.first().cloned().unwrap_or_default());
            } else if let Err(e) = &lock {
                row.status = Status::Inactive(e.clone());
            } else if le.is_some() || app_entry.is_some() {
                let tree = read_plugin_dir(&dir).ok().map(|f| content_hash(&f));
                if let Some(le) = &le {
                    // Quarantaine : le contenu n'est plus celui qui a été analysé à l'installation.
                    if tree.as_deref() != Some(le.hash.as_str()) {
                        let why = "modified after installation (it no longer matches plugins.lock)";
                        row.problems.push(why.into());
                        row.status = Status::Inactive(why.into());
                    }
                }
                if let (Some(e), Status::Enabled) = (app_entry, &row.status) {
                    // L'activation par l'app est liée à l'empreinte : un plugin modifié (ou
                    // remis à jour) depuis n'est plus actif tant que l'app ne l'a pas réactivé.
                    let bound = tree.as_deref() == Some(e.hash.as_str())
                        && le.as_ref().is_none_or(|l| l.hash == e.hash);
                    if !bound {
                        let why =
                            "modified since it was activated from the app (activate it again)";
                        row.problems.push(why.into());
                        row.status = Status::Inactive(why.into());
                    }
                }
            }
        }
        rows.push(row);
    }
    // Plugins listés mais absents du disque.
    for n in enabled {
        // Les clés `catégorie/nom` du modèle upstream n'ont pas de dossier plat : pas de ligne.
        if valid_plugin_name(n) && !disabled.contains(n) && !rows.iter().any(|r| &r.name == n) {
            rows.push(PluginRow {
                name: n.clone(),
                manifest: None,
                status: Status::Inactive("not installed".into()),
                enabled_by: None,
                app_activated_at: None,
                lock: None,
                problems: vec!["listed in plugins.enabled but not found".into()],
            });
        }
    }
    // Dépendances : point fixe, un plugin dont une dépendance n'est pas active devient inactif.
    loop {
        let active: BTreeSet<String> = rows
            .iter()
            .filter(|r| r.status == Status::Enabled)
            .map(|r| r.name.clone())
            .collect();
        let mut changed = false;
        for r in rows.iter_mut().filter(|r| r.status == Status::Enabled) {
            let missing = r
                .manifest
                .as_ref()
                .map(|m| {
                    m.requires_plugins
                        .iter()
                        .filter(|d| !active.contains(*d))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if let Some(d) = missing.first() {
                let why = format!("requires the plugin `{d}`, which is not active");
                r.problems.push(why.clone());
                r.status = Status::Inactive(why);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut active = Vec::new();
    for r in rows.iter_mut().filter(|r| r.status == Status::Enabled) {
        let Some(m) = r.manifest.clone() else {
            continue;
        };
        let dir = root.join(&r.name);
        let skills_dir = {
            let d = m.skills_dir.clone().unwrap_or_else(|| "skills".into());
            let p = dir.join(&d);
            if is_plain_dir(&p) {
                Some(p)
            } else {
                if m.skills_dir.is_some() {
                    r.problems
                        .push(format!("the skills folder `{d}` is missing or a link"));
                }
                None
            }
        };
        let mut mcp = Vec::new();
        for (k, e) in &m.mcp_servers {
            let n = mcp_name(&r.name, k);
            if taken.insert(n.clone()) {
                mcp.push((n, e.clone()));
            }
        }
        let bootstrap = m.bootstrap.as_ref().and_then(|f| {
            let p = dir.join(f);
            if std::fs::symlink_metadata(&p).is_ok_and(|md| md.is_file()) {
                Some(p)
            } else {
                r.problems
                    .push(format!("the bootstrap file `{f}` is missing or a link"));
                None
            }
        });
        active.push(ActivePlugin {
            name: r.name.clone(),
            dir,
            skills_dir,
            mcp,
            bootstrap,
        });
    }
    Loaded { rows, active }
}

/// Les serveurs MCP des plugins actifs, à fusionner avec `mcp_servers` (qui l'emporte à nom égal).
pub fn active_mcp(
    data_dir: &Path,
    settings: &neo_store::plugins_config::PluginsSettings,
    allow_launchers: bool,
) -> BTreeMap<String, McpServerEntry> {
    if settings.enabled.is_empty() && !settings.app_activation {
        return BTreeMap::new();
    }
    load_for(data_dir, settings, allow_launchers)
        .active
        .into_iter()
        .flat_map(|a| a.mcp)
        .collect()
}

/// `mcp_servers` de la config plus ceux des plugins actifs (la config gagne à nom égal).
pub fn effective_mcp_servers(cfg: &neo_store::config::Config) -> BTreeMap<String, McpServerEntry> {
    let mut all = cfg.mcp_servers.clone();
    for (n, e) in active_mcp(&cfg.data_dir, &cfg.plugins, cfg.mcp.allow_launchers) {
        if all.len() >= neo_store::config::MAX_MCP_SERVERS {
            break;
        }
        all.entry(n).or_insert(e);
    }
    all
}
