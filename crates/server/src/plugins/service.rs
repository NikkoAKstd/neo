//! Installation de plugins depuis une source : le client de hub de skills (mêmes hôtes
//! autorisés, protection SSRF, tailles, noms assainis, empreinte) lit un `plugins-index.json`.
//! Rien n'est jamais exécuté, et un plugin installé n'est JAMAIS activé par l'installation.
//!
//! Activation par l'app : [`PluginService::app_set_enabled`], appelée seulement par les
//! routes authentifiées de l'app. Garde-fous : plugin présent, manifeste valide, empreinte égale au
//! verrou (sinon quarantaine), scan statique non `dangerous`, dépendances actives ; l'activation
//! est liée à l'empreinte et à la date. Journal : nom du plugin et action seulement.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use neo_extensions::skills::fsutil::{read_plugin_dir, remove_skill_dir, write_skill_dir};
use neo_extensions::skills::guard::{content_hash, Policy, SCANNER_VERSION};
use neo_extensions::skills::manage::validate_skill_md;
use neo_store::config::Config;
use neo_store::plugins_config::PluginsSettings;

use super::app_state::{AppActivation, AppEntry};
use super::manifest::{self, Manifest};
use super::{
    load_for, load_with_disabled, plugins_root, EnabledBy, LockEntry, PluginLock, Status,
    MAX_PLUGIN_DIRS,
};
use crate::skills_hub::{
    split_identifier, FetchTransport, Fetched, HubClient, HubError, HubTransport, IndexKind,
};

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Ce que l'installation ou la mise à jour a fait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub identifier: String,
    pub version: String,
    pub hash: String,
    /// Variables que le plugin dit attendre (`requires_env`) et qui ne sont pas définies.
    pub missing_env: Vec<String>,
    pub unchanged: bool,
}

/// Une ligne du catalogue (index des sources).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    pub name: String,
    pub identifier: String,
    pub description: String,
    pub trusted: bool,
    pub category: String,
    pub version: String,
    pub repo: String,
    pub installed: bool,
    pub update_available: bool,
}

/// Pourquoi l'app ne peut pas activer ou désactiver un plugin (la route en fait un code HTTP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToggleError {
    /// 403 : l'activation par l'app est fermée.
    Closed(String),
    /// 403 : refus de sécurité (quarantaine, scan `dangerous`).
    Refused(String),
    /// 404.
    NotFound(String),
    /// 409 : l'état du plugin ne le permet pas (épinglé, manifeste invalide, dépendance, état
    /// illisible, trop d'entrées).
    Conflict(String),
}

impl ToggleError {
    pub fn message(&self) -> &str {
        match self {
            ToggleError::Closed(m)
            | ToggleError::Refused(m)
            | ToggleError::NotFound(m)
            | ToggleError::Conflict(m) => m,
        }
    }
}

/// Ce que l'activation ou la désactivation a changé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToggleOutcome {
    pub name: String,
    /// Actif après l'opération (état relu du disque).
    pub enabled: bool,
    pub enabled_by: Option<EnabledBy>,
    /// L'état demandé était déjà le bon : rien n'a été écrit.
    pub unchanged: bool,
    /// Verdict du scan statique à l'activation (`safe` ou `caution`).
    pub scan_verdict: Option<String>,
    /// Dépendants devenus inactifs (désactivation) .
    pub inactive_dependents: Vec<String>,
    /// Les skills actifs ont changé (catalogue à recharger).
    pub skills_changed: bool,
    /// Les serveurs MCP de plugins actifs ont changé (démon MCP à recharger).
    pub mcp_changed: bool,
}

pub struct PluginService {
    data_dir: PathBuf,
    log: RwLock<crate::log::Logger>,
    settings: PluginsSettings,
    allow_launchers: bool,
    client: RwLock<Option<Arc<HubClient>>>,
    marketplaces: super::marketplace::MarketplaceService,
    write_lock: tokio::sync::Mutex<()>,
}

impl PluginService {
    pub fn new(cfg: &Config) -> PluginService {
        let s = cfg.plugins.clone();
        let client = s.install.enabled.then(|| {
            let t: Arc<dyn HubTransport> = Arc::new(FetchTransport::new(
                s.install.allowed_hosts(),
                s.install.timeout_s,
            ));
            Arc::new(HubClient::with_kind(
                s.install.as_hub(),
                t,
                IndexKind::Plugins,
            ))
        });
        PluginService {
            data_dir: cfg.data_dir.clone(),
            log: RwLock::new(crate::log::Logger::stderr()),
            allow_launchers: cfg.mcp.allow_launchers,
            marketplaces: super::marketplace::MarketplaceService::new(&cfg.data_dir, &s),
            settings: s,
            client: RwLock::new(client),
            write_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn settings(&self) -> &PluginsSettings {
        &self.settings
    }

    pub fn marketplaces(&self) -> &super::marketplace::MarketplaceService {
        &self.marketplaces
    }

    pub fn install_enabled(&self) -> bool {
        self.settings.install.enabled
    }

    pub fn root(&self) -> PathBuf {
        plugins_root(&self.data_dir)
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    /// Remplace le transport (tests : serveur factice). Le client suit la configuration.
    #[doc(hidden)]
    pub fn set_transport(&self, t: Arc<dyn HubTransport>) {
        *self.client.write().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(
            HubClient::with_kind(self.settings.install.as_hub(), t, IndexKind::Plugins),
        ));
    }

    pub fn client(&self) -> Option<Arc<HubClient>> {
        self.client
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// État du disque relu à l'instant : plugins présents et actifs (bloquant). Actifs =
    /// épinglés par la config plus activés par l'app (si `plugins.app_activation`).
    pub fn load_now(&self) -> super::Loaded {
        load_for(&self.data_dir, &self.settings, self.allow_launchers)
    }

    /// Remplace le journal (tests).
    #[doc(hidden)]
    pub fn set_logger(&self, l: crate::log::Logger) {
        *self.log.write().unwrap_or_else(|p| p.into_inner()) = l;
    }

    fn log_info(&self, msg: &str) {
        self.log.read().unwrap_or_else(|p| p.into_inner()).info(msg);
    }

    /// Active (`enable`) ou désactive un plugin DEPUIS L'APP. Seul point d'écriture de
    /// `app-state.json` ; l'appelant (route authentifiée) recharge ensuite skills et MCP.
    pub async fn app_set_enabled(
        &self,
        name: &str,
        enable: bool,
    ) -> Result<ToggleOutcome, ToggleError> {
        if !self.settings.app_activation {
            return Err(ToggleError::Closed(
                "activating plugins from the app is disabled (plugins.app_activation, set by hand in config.yaml)"
                    .into(),
            ));
        }
        if !neo_store::plugins_config::valid_plugin_name(name) {
            return Err(ToggleError::NotFound("no such plugin".into()));
        }
        let _one = self.write_lock.lock().await;
        let (data_dir, settings, launchers, n) = (
            self.data_dir.clone(),
            self.settings.clone(),
            self.allow_launchers,
            name.to_owned(),
        );
        let out = tokio::task::spawn_blocking(move || {
            toggle_blocking(&data_dir, &settings, launchers, &n, enable)
        })
        .await
        .map_err(|_| ToggleError::Conflict("operation aborted".into()))??;
        if !out.unchanged {
            self.log_info(&format!(
                "plugins: {} {} from the app",
                name,
                if enable { "enabled" } else { "disabled" }
            ));
        }
        Ok(out)
    }

    fn disabled() -> HubError {
        HubError::Disabled(
            "installing plugins is disabled (plugins.install.enabled, set by hand in config.yaml)"
                .into(),
        )
    }

    fn need_client(&self) -> Result<Arc<HubClient>, HubError> {
        if !self.settings.install.enabled {
            return Err(Self::disabled());
        }
        self.client().ok_or_else(Self::disabled)
    }

    /// Vérifie un plugin téléchargé : manifeste, serveurs MCP, skills, version annoncée.
    fn check(&self, f: &Fetched) -> Result<Manifest, HubError> {
        let inv = |m: String| HubError::Invalid(m);
        let md = f
            .files
            .iter()
            .find(|(p, _)| p == manifest::MANIFEST_FILE)
            .and_then(|(_, b)| std::str::from_utf8(b).ok())
            .ok_or_else(|| inv("plugin.yaml is missing or not valid UTF-8".into()))?;
        let m = manifest::parse(md, &f.entry.name, self.allow_launchers).map_err(inv)?;
        if !f.entry.version.is_empty() && !m.version.is_empty() && f.entry.version != m.version {
            return Err(inv(
                "the version announced by the index differs from the manifest's".into(),
            ));
        }
        let dir = m.skills_dir.clone().unwrap_or_else(|| "skills".into());
        let prefix = format!("{dir}/");
        for (rel, bytes) in &f.files {
            let Some(rest) = rel.strip_prefix(&prefix) else {
                continue;
            };
            let Some(parent) = rest.strip_suffix("/SKILL.md") else {
                continue;
            };
            if parent.split('/').count() > 2 {
                return Err(inv(format!("skill too deeply nested: {rel}")));
            }
            let name = parent.rsplit('/').next().unwrap_or("");
            if !neo_extensions::skills::valid_name(name) {
                return Err(inv(format!("invalid skill name in {rel}")));
            }
            let text =
                std::str::from_utf8(bytes).map_err(|_| inv(format!("{rel} is not valid UTF-8")))?;
            validate_skill_md(text, name).map_err(|e| inv(format!("{rel}: {e}")))?;
        }
        Ok(m)
    }

    fn missing_env(&self, m: &Manifest) -> Vec<String> {
        m.requires_env
            .iter()
            .filter(|n| neo_store::config::read_secret(&self.data_dir, n).is_none())
            .cloned()
            .collect()
    }

    /// Cherche l'identifiant d'une entrée par son nom (`catalog_name` de l'app).
    pub async fn resolve_name(&self, name: &str) -> Result<String, HubError> {
        let client = self.need_client()?;
        let found = client.search(name, None, 50).await?;
        let hits: Vec<_> = found.results.iter().filter(|h| h.name == name).collect();
        match hits.as_slice() {
            [one] => Ok(one.identifier.clone()),
            [] => Err(HubError::NotFound(format!(
                "no plugin named `{}` in the configured sources",
                name.chars().take(32).collect::<String>()
            ))),
            _ => Err(HubError::Conflict(
                "several sources offer this name: give the identifier `source/name`".into(),
            )),
        }
    }

    /// Aperçu : `plugin.yaml` seul.
    pub async fn preview(&self, identifier: &str) -> Result<String, HubError> {
        self.need_client()?.preview(identifier).await
    }

    /// Télécharge, vérifie et analyse sans rien écrire.
    pub async fn scan(
        &self,
        identifier: &str,
    ) -> Result<(Fetched, Manifest, crate::skills_hub::ScanView), HubError> {
        let client = self.need_client()?;
        let f = client.fetch(identifier).await?;
        let m = self.check(&f)?;
        let view = HubClient::scan(&f);
        Ok((f, m, view))
    }

    /// Installe (`update: false`) ou met à jour (`update: true`). Le plugin arrive désactivé.
    pub async fn install(&self, identifier: &str, update: bool) -> Result<Installed, HubError> {
        if split_identifier(identifier).is_none() {
            return Err(HubError::Invalid(
                "invalid identifier (expected `source/name`)".into(),
            ));
        }
        let (f, m, view) = self.scan(identifier).await?;
        if view.policy != Policy::Allow {
            return Err(HubError::Blocked {
                report: view.report,
                policy: view.policy,
            });
        }
        let _one = self.write_lock.lock().await;
        let root = self.root();
        let name = f.entry.name.clone();
        let missing = self.missing_env(&m);
        let ident = identifier.to_owned();
        let hash = content_hash(&f.files);
        let (version, verdict, trust, source) = (
            m.version.clone(),
            view.report.verdict.as_str().to_owned(),
            view.trust.as_str().to_owned(),
            f.source.id.clone(),
        );
        let files = f.files.clone();
        let n2 = name.clone();
        let out = tokio::task::spawn_blocking(move || -> Result<bool, HubError> {
            let mut lock = PluginLock::read(&root).map_err(HubError::Invalid)?;
            let existing = lock.installed.get(&n2).cloned();
            let dest = root.join(&n2);
            if update {
                let le = existing.ok_or_else(|| {
                    HubError::NotFound("this plugin was not installed from a source".into())
                })?;
                if le.identifier != ident {
                    return Err(HubError::Conflict(
                        "this plugin was installed from another source".into(),
                    ));
                }
                let current = read_plugin_dir(&dest).map_err(HubError::Invalid)?;
                if content_hash(&current) != le.hash {
                    return Err(HubError::Conflict(
                        "the installed copy was modified: it is not overwritten (remove it first)"
                            .into(),
                    ));
                }
                if le.hash == hash {
                    return Ok(true);
                }
                write_skill_dir(&root, &n2, &files, true).map_err(HubError::Invalid)?;
                let mut e = le;
                e.version = version;
                e.hash = hash;
                e.updated_at = now_s();
                e.scanner = SCANNER_VERSION.into();
                e.verdict = verdict;
                e.trust_level = trust;
                lock.installed.insert(n2, e);
                lock.write(&root).map_err(HubError::Invalid)?;
                return Ok(false);
            }
            if existing.is_some() {
                return Err(HubError::Conflict("already installed".into()));
            }
            if std::fs::symlink_metadata(&dest).is_ok() {
                return Err(HubError::Conflict(format!(
                    "a plugin folder named `{n2}` already exists: it is never replaced by an install"
                )));
            }
            if lock.installed.len() >= MAX_PLUGIN_DIRS {
                return Err(HubError::Conflict(format!(
                    "at most {MAX_PLUGIN_DIRS} installed plugins"
                )));
            }
            write_skill_dir(&root, &n2, &files, false).map_err(HubError::Invalid)?;
            lock.installed.insert(
                n2.clone(),
                LockEntry {
                    name: n2.clone(),
                    identifier: ident,
                    source,
                    version,
                    hash,
                    installed_at: now_s(),
                    updated_at: now_s(),
                    trust_level: trust,
                    scanner: SCANNER_VERSION.into(),
                    verdict,
                },
            );
            if let Err(e) = lock.write(&root) {
                // Le verrou est la provenance : pas de plugin orphelin.
                let _ = remove_skill_dir(&root, &n2);
                return Err(HubError::Invalid(e));
            }
            Ok(false)
        })
        .await
        .map_err(|_| HubError::Invalid("installation aborted".into()))??;
        Ok(Installed {
            name,
            identifier: identifier.to_owned(),
            version: m.version,
            hash: content_hash(&f.files),
            missing_env: missing,
            unchanged: out,
        })
    }

    /// Désinstalle un plugin installé depuis une source (jamais un dossier posé à la main).
    pub async fn uninstall(&self, name: &str) -> Result<(), HubError> {
        if !self.settings.install.enabled {
            return Err(Self::disabled());
        }
        let _one = self.write_lock.lock().await;
        let root = self.root();
        let data_dir = self.data_dir.clone();
        let n = name.to_owned();
        tokio::task::spawn_blocking(move || {
            if !neo_store::plugins_config::valid_plugin_slug(&n) {
                return Err(HubError::Invalid("invalid plugin name".into()));
            }
            let mut lock = PluginLock::read(&root).map_err(HubError::Invalid)?;
            if lock.installed.remove(&n).is_none() {
                // Installé depuis Git (CLI, marketplace) : retiré avec ses traces par l'installeur
                // de la CLI. Un dossier posé à la main n'a pas d'enregistrement : jamais effacé.
                let recorded =
                    neo_plugins::read_install_metadata(&root).is_ok_and(|m| m.contains_key(&n));
                if !recorded {
                    return Err(HubError::NotFound(
                        "this plugin was not installed from a source (remove its folder by hand)"
                            .into(),
                    ));
                }
                let mut diag = neo_plugins::Diagnostics::default();
                let entries = neo_plugins::discover_all_plugins(
                    &neo_plugins::DiscoveryRoots {
                        bundled: None,
                        user: root.clone(),
                        project: None,
                    },
                    &mut diag,
                );
                neo_plugins::remove_user_plugin(&data_dir, &root, &n, &root.join(&n), &entries)
                    .map_err(|e| HubError::Invalid(e.to_string().chars().take(200).collect()))?;
                return Ok(());
            }
            remove_skill_dir(&root, &n).map_err(HubError::Invalid)?;
            lock.write(&root).map_err(HubError::Invalid)
        })
        .await
        .map_err(|_| HubError::Invalid("removal aborted".into()))?
    }

    /// Suppression « dure » : efface le dossier, l'enregistrement d'installation, l'entrée du verrou,
    /// l'activation par l'app et les mentions de `config.yaml`, même si le plugin n'est plus
    /// reconnu (dossier posé à la main, enregistrement orphelin, verrou illisible). Un lien symbolique
    /// n'est jamais suivi ; rien hors du dossier des plugins n'est touché.
    pub async fn force_remove(&self, name: &str) -> Result<(), HubError> {
        if !self.settings.install.enabled {
            return Err(Self::disabled());
        }
        let _one = self.write_lock.lock().await;
        let root = self.root();
        let data_dir = self.data_dir.clone();
        let n = name.to_owned();
        tokio::task::spawn_blocking(move || {
            if !neo_store::plugins_config::valid_plugin_slug(&n) {
                return Err(HubError::Invalid("invalid plugin name".into()));
            }
            let bad = |e: neo_plugins::RemoveError| {
                HubError::Invalid(e.to_string().chars().take(200).collect())
            };
            let mut found = false;
            let dir = root.join(&n);
            if std::fs::symlink_metadata(&dir).is_ok() {
                found = true;
                let mut diag = neo_plugins::Diagnostics::default();
                let entries = neo_plugins::discover_all_plugins(
                    &neo_plugins::DiscoveryRoots {
                        bundled: None,
                        user: root.clone(),
                        project: None,
                    },
                    &mut diag,
                );
                neo_plugins::remove_user_plugin(&data_dir, &root, &n, &dir, &entries)
                    .map_err(bad)?;
            }
            found |= neo_plugins::purge_plugin_records(&data_dir, &root, &n).map_err(bad)?;
            if let Ok(mut st) = AppActivation::read(&root) {
                if st.enabled.remove(&n).is_some() {
                    found = true;
                    st.write(&root).map_err(HubError::Invalid)?;
                }
            }
            // Un verrou illisible n'empêche pas la suppression : on ne le réécrit pas.
            if let Ok(mut lock) = PluginLock::read(&root) {
                if lock.installed.remove(&n).is_some() {
                    found = true;
                    lock.write(&root).map_err(HubError::Invalid)?;
                }
            }
            if found {
                Ok(())
            } else {
                Err(HubError::NotFound(
                    "nothing is installed under this name".into(),
                ))
            }
        })
        .await
        .map_err(|_| HubError::Invalid("removal aborted".into()))?
    }

    /// Le catalogue : les entrées des index des sources, état d'installation lu dans le verrou.
    pub async fn catalog(&self) -> Result<Vec<CatalogEntry>, HubError> {
        let client = self.need_client()?;
        let root = self.root();
        let lock = tokio::task::spawn_blocking(move || PluginLock::read(&root).unwrap_or_default())
            .await
            .unwrap_or_default();
        let found = client.search("", None, 50).await?;
        Ok(found
            .results
            .into_iter()
            .map(|h| {
                let le = lock.installed.get(&h.name);
                CatalogEntry {
                    installed: le.is_some(),
                    update_available: le
                        .is_some_and(|e| !h.version.is_empty() && e.version != h.version),
                    trusted: h.trust_level == "trusted",
                    name: h.name,
                    identifier: h.identifier,
                    description: h.description,
                    category: h.category,
                    version: h.version,
                    repo: h.repo,
                }
            })
            .collect())
    }
}

/// Noms des plugins actifs et leurs serveurs MCP, pour comparer avant et après.
fn snapshot(l: &super::Loaded) -> (Vec<String>, Vec<String>, Vec<String>) {
    let names = l.active.iter().map(|a| a.name.clone()).collect();
    let skills = l
        .active
        .iter()
        .filter(|a| a.skills_dir.is_some())
        .map(|a| a.name.clone())
        .collect();
    let mut mcp: Vec<String> = l
        .active
        .iter()
        .flat_map(|a| a.mcp.iter().map(|(n, _)| n.clone()))
        .collect();
    mcp.sort();
    (names, skills, mcp)
}

fn toggle_blocking(
    data_dir: &std::path::Path,
    settings: &PluginsSettings,
    allow_launchers: bool,
    name: &str,
    enable: bool,
) -> Result<ToggleOutcome, ToggleError> {
    let conflict = |m: &str| ToggleError::Conflict(m.to_owned());
    let root = plugins_root(data_dir);
    // L'état de l'app : illisible, on n'écrit rien par-dessus (échec fermé) ; désactiver ne fait
    // rien puisque rien n'est actif par l'app.
    let state = AppActivation::read(&root);
    let mut app = match (&state, enable) {
        (Ok(s), _) => s.enabled.clone(),
        (Err(_), false) => std::collections::BTreeMap::new(),
        (Err(e), true) => {
            return Err(ToggleError::Conflict(format!(
                "{e}: remove it to start over, no plugin is activated by the app until then"
            )))
        }
    };
    let before = load_with_disabled(
        data_dir,
        &settings.enabled,
        &settings.disabled,
        &app,
        allow_launchers,
    );
    let Some(row) = before.rows.iter().find(|r| r.name == name).cloned() else {
        return Err(ToggleError::NotFound("no such plugin".into()));
    };
    let denied = settings.disabled.iter().any(|n| n == name);
    let pinned = !denied && settings.enabled.iter().any(|n| n == name);
    if denied && enable {
        return Err(conflict(
            "this plugin is listed in plugins.disabled in config.yaml: remove it there to allow activation",
        ));
    }
    let done = |l: &super::Loaded, unchanged: bool, verdict: Option<String>, deps: Vec<String>| {
        let r = l.rows.iter().find(|r| r.name == name);
        let (b, a) = (snapshot(&before), snapshot(l));
        ToggleOutcome {
            name: name.to_owned(),
            enabled: r.is_some_and(|r| r.status == Status::Enabled),
            enabled_by: r
                .filter(|r| r.status == Status::Enabled)
                .and_then(|r| r.enabled_by),
            unchanged,
            scan_verdict: verdict,
            inactive_dependents: deps,
            skills_changed: b.1 != a.1,
            mcp_changed: b.2 != a.2,
        }
    };
    if pinned {
        if enable {
            return Ok(done(&before, true, None, Vec::new()));
        }
        return Err(conflict(
            "this plugin is activated by plugins.enabled in config.yaml: remove it there to deactivate it",
        ));
    }
    if !enable {
        if app.remove(name).is_none() {
            return Ok(done(&before, true, None, Vec::new()));
        }
        AppActivation {
            version: 1,
            enabled: app.clone(),
        }
        .write(&root)
        .map_err(ToggleError::Conflict)?;
        let after = load_with_disabled(
            data_dir,
            &settings.enabled,
            &settings.disabled,
            &app,
            allow_launchers,
        );
        let (b, a) = (snapshot(&before).0, snapshot(&after).0);
        let deps: Vec<String> = b
            .into_iter()
            .filter(|n| n != name && !a.contains(n))
            .collect();
        return Ok(done(&after, false, None, deps));
    }
    // --- activation : garde-fous, du plus sûr au plus fin.
    if row.manifest.is_none() {
        let why: String = row
            .problems
            .first()
            .map(|p| p.chars().filter(|c| !c.is_control()).take(160).collect())
            .unwrap_or_else(|| "invalid manifest".into());
        return Err(ToggleError::Conflict(format!(
            "the plugin cannot be activated: {why}"
        )));
    }
    let dir = root.join(name);
    let lock = PluginLock::read(&root).map_err(ToggleError::Conflict)?;
    let files = read_plugin_dir(&dir)
        .map_err(|why| conflict(&format!("the plugin folder cannot be read: {why}")))?;
    let hash = content_hash(&files);
    if let Some(le) = lock.installed.get(name) {
        if le.hash != hash {
            return Err(ToggleError::Refused(
                "the plugin is in quarantine: it was modified after installation (it no longer matches plugins.lock)"
                    .into(),
            ));
        }
    }
    // Même scan qu'à l'installation (un plugin, pas un skill) : les docs et tests d'un plugin ne comptent pas
    // comme du code qui s'exécute.
    let findings = neo_extensions::skills::guard::scan_plugin_tree(&files);
    let scan_verdict = neo_extensions::skills::guard::verdict_of(&findings);
    if scan_verdict == neo_extensions::skills::guard::Verdict::Dangerous {
        return Err(ToggleError::Refused(format!(
            "the static scan of the plugin is `dangerous` ({} finding(s)): it cannot be activated",
            findings.len()
        )));
    }
    let missing = row.manifest.as_ref().map(|m| {
        m.requires_plugins
            .iter()
            .filter(|d| !before.active.iter().any(|a| &a.name == *d))
            .cloned()
            .collect::<Vec<_>>()
    });
    if let Some(d) = missing.as_ref().and_then(|m| m.first()) {
        return Err(ToggleError::Conflict(format!(
            "the plugin requires `{d}`, which is not active: activate it first"
        )));
    }
    let verdict = Some(scan_verdict.as_str().to_owned());
    if row.status == Status::Enabled && row.enabled_by == Some(EnabledBy::App) {
        return Ok(done(&before, true, verdict, Vec::new()));
    }
    if !app.contains_key(name) && app.len() >= neo_store::plugins_config::MAX_ENABLED_PLUGINS {
        return Err(conflict("too many plugins are activated from the app"));
    }
    app.insert(
        name.to_owned(),
        AppEntry {
            hash,
            activated_at: now_s(),
        },
    );
    AppActivation {
        version: 1,
        enabled: app.clone(),
    }
    .write(&root)
    .map_err(ToggleError::Conflict)?;
    let after = load_with_disabled(
        data_dir,
        &settings.enabled,
        &settings.disabled,
        &app,
        allow_launchers,
    );
    Ok(done(&after, false, verdict, Vec::new()))
}
