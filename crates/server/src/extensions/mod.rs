//! État partagé des extensions : catalogue des skills, mémoire intégrée, prompt système et
//! outils offerts à une **nouvelle** session. Rien de ceci ne dépend de `tools.enabled` ni du
//! démon d'outils : skills et mémoire sont servis par le serveur lui-même.
//!
//! Tout ce que cet état produit est **figé** à la création de la session (prompt dans
//! `system_prompt`, noms d'outils dans `tools_json`) : une activation ou une écriture de
//! mémoire ne vaut que pour la session suivante.

pub mod hub;
pub mod mcp;
mod mcp_files;
pub mod mcp_host;
pub mod mcp_oauth;
mod skills;
mod slash;
mod surface;

pub use surface::{SkillReload, SkillRow};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use neo_core::{FrozenTool, ToolRegistry};
use neo_extensions::memory::{
    LocalProvider, ManagerSettings, MemoryLimits, MemoryManager, MemorySnapshot, MemoryStore,
    MemoryTarget, MemoryTool,
};
use neo_extensions::prompt::assemble_system_prompt;
use neo_extensions::skills::manage::{SkillManageHost, SkillManageTool, MANAGE_TOOL};
use neo_extensions::skills::sync::{
    embedded_bundle, load_bundle_dir, merge_bundles, sync_bundled, BundledSkill,
};
use neo_extensions::skills::{
    render_index_with, SkillCatalog, SkillCreateTool, SkillMeta, SkillSource, SkillViewTool,
    SkillsListTool,
};
use neo_store::config::Config;
use neo_store::{ExtKind, ScopedOverrides, Store};

const SKILL_TOOLS: [&str; 2] = ["skills_list", "skill_view"];
pub(crate) const MEMORY_TOOL: &str = "memory";
const SKILL_CREATE: &str = neo_extensions::skills::SKILL_CREATE_TOOL;

/// Le dossier `skills/` plus les skills des plugins actifs (bloquant).
pub(crate) fn scan_all(
    skills_root: &Path,
    plugins: &crate::plugins::service::PluginService,
) -> SkillCatalog {
    let mut cat = SkillCatalog::scan(skills_root);
    for a in plugins.load_now().active {
        if let Some(dir) = &a.skills_dir {
            cat.absorb_plugin(&a.name, SkillCatalog::scan(dir));
        }
    }
    cat
}

neo_core::veiled! {
    pub struct Extensions(ExtensionParts);
}

/// The fields of [`Extensions`], used through it.
pub struct ExtensionParts {
    store: Store,
    /// Trust lifecycle of the skills the agent writes: the held ones are not served.
    lifecycle: crate::skill_lifecycle::Lifecycle,
    skills_enabled: bool,
    /// `skills.agent_create` : l'agent peut proposer un skill.
    agent_create: bool,
    /// `skills.agent_manage` : l'agent peut modifier un skill (`skill_manage`).
    agent_manage: bool,
    /// Réglages de la section `skills` (hub, curateur, variables de modèle…).
    cfg: neo_store::config::SkillsSettings,
    /// Les skills fournis (embarqués + dossier d'opérateur), pour `reset`.
    bundle: Vec<BundledSkill>,
    /// Le client du hub (présent avec `skills.hub.enabled`).
    hub: RwLock<Option<Arc<crate::skills_hub::HubClient>>>,
    /// Actions de fond du hub (`/api/actions/{nom}/status`).
    actions: hub::Actions,
    /// Sérialise les écritures du hub (installation, mise à jour, désinstallation).
    hub_lock: tokio::sync::Mutex<()>,
    /// `skills.disabled` : valeur par défaut, l'état de la table l'emporte.
    skills_defaults: HashSet<String>,
    index_max_bytes: usize,
    web_available: bool,
    /// Dossier des skills (`<home>/skills`), relu par `skills.reload`.
    skills_root: PathBuf,
    /// Dossier des commandes personnalisées (`<home>/commands`), relu à chaque usage.
    commands_dir: PathBuf,
    /// Sérialise les rechargements (le delta se calcule contre le catalogue courant).
    reload_lock: tokio::sync::Mutex<()>,
    /// Catalogue complet (activés ou non), remplacé par `skills.reload`.
    catalog: RwLock<Arc<SkillCatalog>>,
    /// État d'activation de la table `extension_state`, par `(profil, nom)` (`""` : global).
    overrides: Mutex<ScopedOverrides>,
    /// `None` quand les deux cibles sont désactivées.
    memory: Option<Arc<MemoryStore>>,
    /// `memory.per_profile` : une mémoire par profil non racine (ouvertes à la demande).
    per_profile: bool,
    profile_memories: Mutex<std::collections::HashMap<String, Option<Arc<MemoryStore>>>>,
    mem_limits: MemoryLimits,
    /// `enterprise` mode: the folder of what is remembered about each person ([`Extensions::memory_of`]).
    people: Option<PathBuf>,
    write_approval: bool,
    /// Le MCP (définitions, pool, activation) ; `None` pour un état sans MCP du tout.
    mcp: Option<Arc<mcp::McpService>>,
    /// Les plugins : actifs = `plugins.enabled` plus l'état de l'app ; installation si ouverte.
    plugins: Arc<crate::plugins::service::PluginService>,
    /// Gestionnaire de fournisseurs de mémoire : le magasin local, plus au plus un
    /// fournisseur externe déclaré par un humain.
    memory_mgr: RwLock<Option<Arc<MemoryManager>>>,
}

impl Extensions {
    /// Lit le dossier `skills/` (bloquant : à appeler au démarrage) et ouvre la mémoire.
    pub fn new(store: Store, config: &Config, home: &Path) -> Extensions {
        let root = &config.data_dir;
        let log = crate::log::Logger::stderr();
        let mut bundle: Vec<BundledSkill> = Vec::new();
        if config.skills.enabled && config.skills.bundled.enabled {
            let (from_dir, skipped) = load_bundle_dir(&root.join(&config.skills.bundled.dir));
            for _ in &skipped {
                log.warn("skills: a bundled skill was skipped (invalid)");
            }
            bundle = merge_bundles(embedded_bundle(), from_dir);
            let r = sync_bundled(&root.join("skills"), &bundle);
            log.info(&format!(
                "skills: bundled sync copied={} updated={} kept_modified={} kept_deleted={} conflicts={} failed={}",
                r.copied.len(),
                r.updated.len(),
                r.user_modified.len(),
                r.deleted_kept.len(),
                r.conflicts.len(),
                r.failed.len()
            ));
        }
        let plugins = Arc::new(crate::plugins::service::PluginService::new(config));
        let catalog = if config.skills.enabled {
            scan_all(&root.join("skills"), &plugins)
        } else {
            SkillCatalog::default()
        };
        let m = &config.memory;
        let memory = if m.memory_enabled || m.user_profile_enabled {
            MemoryStore::open(
                &root.join("memories"),
                MemoryLimits {
                    memory_chars: m.memory_char_limit,
                    user_chars: m.user_char_limit,
                    memory_enabled: m.memory_enabled,
                    user_enabled: m.user_profile_enabled,
                },
            )
            .map_err(|e| {
                crate::log::Logger::stderr().warn(&format!(
                    "memory: cannot open {}: {e}; the memory block and tool are off",
                    root.join("memories").display()
                ))
            })
            .ok()
            .map(Arc::new)
        } else {
            None
        };
        let people = config
            .deployment
            .mode
            .is_enterprise()
            .then(|| root.join("people"));
        if people.is_some() && root.join("memories/USER.md").exists() {
            log.warn(
                "memory: memories/USER.md was shared by everyone and is no longer given to the agents: each person now has \
                 their own (docs/enterprise.md)",
            );
        }
        let memory_mgr = build_memory_manager(config, home, memory.as_ref());
        Extensions::veil(ExtensionParts {
            lifecycle: crate::skill_lifecycle::Lifecycle::new(
                store.clone(),
                root.join("skills"),
                config.skills.agent_created_enabled,
                config.skills.require_evaluation,
            )
            .with_model_review(config.skills.model_review),
            store,
            skills_enabled: config.skills.enabled,
            agent_create: config.skills.agent_create,
            agent_manage: config.skills.agent_manage,
            cfg: config.skills.clone(),
            bundle,
            hub: RwLock::new(hub::client_from(&config.skills.hub)),
            actions: hub::Actions::default(),
            hub_lock: tokio::sync::Mutex::new(()),
            skills_defaults: config.skills.disabled.iter().cloned().collect(),
            index_max_bytes: config.skills.index_max_bytes,
            web_available: !config.web_search_backends(home).is_empty(),
            skills_root: root.join("skills"),
            commands_dir: root.join(neo_extensions::commands::DIR),
            reload_lock: tokio::sync::Mutex::new(()),
            catalog: RwLock::new(Arc::new(catalog)),
            overrides: Mutex::new(ScopedOverrides::new()),
            memory,
            per_profile: m.per_profile,
            profile_memories: Mutex::new(std::collections::HashMap::new()),
            mem_limits: MemoryLimits {
                memory_chars: m.memory_char_limit,
                user_chars: m.user_char_limit,
                memory_enabled: m.memory_enabled,
                user_enabled: m.user_profile_enabled,
            },
            people,
            write_approval: m.write_approval,
            mcp: None,
            plugins,
            memory_mgr: RwLock::new(memory_mgr),
        })
    }

    /// La mémoire du profil `profile` : la mémoire du serveur sans `memory.per_profile` et pour le
    /// profil racine ; sinon celle du profil, `<données>/profiles/<id>/memories`, ouverte à la
    /// première demande (un profil inconnu du disque n'en obtient pas par ce chemin : le nom est
    /// validé avant).
    ///
    /// In `enterprise` mode it has no `USER.md`: what concerns a person is only in [`Extensions::memory_of`].
    pub fn memory_for(&self, profile: &str) -> Option<Arc<MemoryStore>> {
        self.memory_of(profile, None)
    }

    /// The memory of `profile` for a conversation of `login`. In `enterprise` mode, `MEMORY.md` is the team's and
    /// `USER.md` is that person's, the same for all their agents; without a login there is none.
    pub fn memory_of(&self, profile: &str, login: Option<&str>) -> Option<Arc<MemoryStore>> {
        let shared = self.shared_memory(profile)?;
        let Some(people) = &self.people else {
            return Some(shared);
        };
        let own = login.map(|l| people.join(person_key(l)));
        Some(Arc::new(shared.for_person(own)))
    }

    /// The folder of what is remembered about `login`, whatever the mode and the settings are now.
    fn person_dir(&self, login: &str) -> Option<PathBuf> {
        Some(
            self.skills_root
                .parent()?
                .join("people")
                .join(person_key(login)),
        )
    }

    /// What is remembered about `login`, for the export of their data.
    pub fn person_memory(&self, login: &str) -> std::io::Result<Option<String>> {
        let Some(dir) = self.person_dir(login) else {
            return Ok(None);
        };
        match std::fs::read_to_string(dir.join(MemoryTarget::User.file_name())) {
            Ok(t) => Ok(Some(t).filter(|t| !t.trim().is_empty())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Erases what is remembered about `login`.
    pub fn forget_person(&self, login: &str) -> std::io::Result<()> {
        let Some(dir) = self.person_dir(login) else {
            return Ok(());
        };
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn shared_memory(&self, profile: &str) -> Option<Arc<MemoryStore>> {
        if !self.per_profile || profile == neo_store::profile::DEFAULT_PROFILE || profile.is_empty()
        {
            return self.memory.clone();
        }
        self.memory.as_ref()?;
        if neo_store::profile::canonical_profile_name(profile).is_err() {
            return None;
        }
        let mut map = self
            .profile_memories
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.entry(profile.to_owned())
            .or_insert_with(|| {
                let dir = self
                    .skills_root
                    .parent()?
                    .join("profiles")
                    .join(profile)
                    .join("memories");
                MemoryStore::open(&dir, self.mem_limits)
                    .map_err(|e| {
                        crate::log::Logger::stderr().warn(&format!(
                            "memory: cannot open {}: {e}; this profile has no memory",
                            dir.display()
                        ))
                    })
                    .ok()
                    .map(Arc::new)
            })
            .clone()
    }

    /// Le magasin local de mémoire (`None` : les deux cibles sont désactivées) : ce que l'éditeur de
    /// l'app lit et écrit.
    pub fn memory_store(&self) -> Option<Arc<MemoryStore>> {
        self.memory.clone()
    }

    /// Le gestionnaire de mémoire (`None` : ni magasin local ni fournisseur).
    pub fn memory_manager(&self) -> Option<Arc<MemoryManager>> {
        self.memory_mgr
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Remplace le gestionnaire (tests : fournisseur factice).
    #[doc(hidden)]
    pub fn set_memory_manager(&self, m: Arc<MemoryManager>) {
        *self.memory_mgr.write().unwrap_or_else(|p| p.into_inner()) = Some(m);
    }

    pub fn plugins(&self) -> &Arc<crate::plugins::service::PluginService> {
        &self.plugins
    }

    /// Enregistre les outils dans `registry`, quelle que soit la configuration du démon ;
    /// ce qu'une session reçoit est décidé à sa création ([`Extensions::for_new_session`]).
    pub fn register_tools(self: &Arc<Self>, registry: &mut ToolRegistry) {
        if self.skills_enabled {
            let src: Arc<dyn SkillSource> = self.clone();
            registry.register(Box::new(SkillsListTool::new(src.clone())));
            registry.register(Box::new(SkillViewTool::new(src)));
            if self.agent_create {
                registry.register(Box::new(SkillCreateTool::new(self.clone())));
            }
            if self.agent_manage {
                let host: Arc<dyn SkillManageHost> = self.clone();
                registry.register(Box::new(SkillManageTool::new(host)));
            }
        }
        if let Some(m) = &self.memory {
            registry.register(Box::new(
                MemoryTool::new(m.clone(), self.write_approval)
                    .with_resolver(Arc::new(ProfileMemories(self.clone())))
                    .with_observer(Arc::new(MemoryWrites(self.clone()))),
            ));
        }
    }

    /// Catalogue complet courant.
    pub fn catalog(&self) -> Arc<SkillCatalog> {
        self.catalog
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Remplace le catalogue (`skills.reload`).
    pub fn set_catalog(&self, c: SkillCatalog) {
        *self.catalog.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(c);
    }

    /// Relit la table d'activation (en cas d'erreur de stockage, garde l'état précédent).
    pub async fn refresh_overrides(&self) {
        if let Ok(map) = self.store.extension_overrides_scoped(ExtKind::Skill).await {
            *self.overrides.lock().unwrap_or_else(|p| p.into_inner()) = map;
        }
        self.lifecycle.refresh().await;
    }

    pub fn lifecycle(&self) -> &crate::skill_lifecycle::Lifecycle {
        &self.lifecycle
    }

    /// At start: the held skills are known before any session is served, and the skills written
    /// or changed while the server was down are judged.
    pub async fn init_lifecycle(&self) {
        if self.skills_enabled {
            self.lifecycle.sync(&self.catalog()).await;
        }
    }

    /// Skills activés pour `profile`, état de la table relu à l'instant de l'appel.
    async fn enabled_skills(&self, profile: &str) -> Vec<SkillMeta> {
        if !self.skills_enabled {
            return Vec::new();
        }
        self.refresh_overrides().await;
        self.enabled_now(profile).skills().to_vec()
    }

    /// Prompt système et noms des outils d'extension d'une session créée maintenant, tirés
    /// d'**un seul** instantané de l'état d'activation (l'index et les outils concordent).
    /// L'appelant les fige dans la session.
    ///
    /// Prompt : `base`, index des skills activés, puis bloc mémoire (relu du disque). Outils :
    /// `skills_list` et `skill_view` si au moins un skill est activé, `memory` si une cible est
    /// activée et que la session n'est pas un run cron (qui lit la mémoire mais ne l'écrit pas).
    pub async fn for_new_session(
        &self,
        base: &str,
        cron: bool,
        profile: &str,
        login: Option<&str>,
    ) -> (String, Vec<String>) {
        let skills = self.enabled_skills(profile).await;
        let mut index = if skills.is_empty() {
            String::new()
        } else {
            let refs: Vec<&SkillMeta> = skills.iter().collect();
            render_index_with(
                &refs,
                self.index_max_bytes,
                self.web_available,
                self.cfg.index_desc_limit,
            )
        };
        // The tools that write skills are offered: tell the agent when to use them.
        if self.skills_enabled && !cron && (self.agent_create || self.agent_manage) {
            if !index.is_empty() {
                index.push_str("\n\n");
            }
            index.push_str(neo_extensions::skills::AUTHORING_GUIDANCE);
        }
        let snapshot = match self.memory_of(profile, login) {
            Some(m) => {
                // Lecture de fichiers : hors des threads de l'exécuteur.
                tokio::task::spawn_blocking(move || m.snapshot())
                    .await
                    .unwrap_or_default()
            }
            None => MemorySnapshot::default(),
        };
        let mut names = Vec::new();
        if !skills.is_empty() {
            names.extend(SKILL_TOOLS.map(str::to_owned));
        }
        if self.memory.is_some() && !cron {
            names.push(MEMORY_TOOL.to_owned());
        }
        // Creating a skill needs a person at the card: never in a scheduled run.
        if self.skills_enabled && self.agent_create && !cron {
            names.push(SKILL_CREATE.to_owned());
        }
        // Changing a skill needs a person at the card too: never in a scheduled run.
        if self.skills_enabled && self.agent_manage && !cron {
            names.push(MANAGE_TOOL.to_owned());
        }
        (assemble_system_prompt(base, &snapshot, &index), names)
    }

    /// Branche le MCP (avant la mise en `Arc`).
    pub fn set_mcp(&mut self, mcp: Arc<mcp::McpService>) {
        self.mcp = Some(mcp);
    }

    pub fn mcp(&self) -> Option<&Arc<mcp::McpService>> {
        self.mcp.as_ref()
    }

    /// Outils MCP figés dans une session créée maintenant : ceux du cache des serveurs
    /// activés (aucun serveur n'est ouvert) ; rien sans `mcp.enabled`.
    pub async fn frozen_mcp_tools(&self, profile: &str) -> Vec<FrozenTool> {
        match &self.mcp {
            Some(m) => m.frozen_tools(profile).await,
            None => Vec::new(),
        }
    }
}

/// Fournisseur de mémoire actif et ceux que ce serveur connaît (`plugin-providers`).
pub fn memory_provider_summary(app: &crate::app::AppState) -> (String, Vec<String>) {
    let active = match app.config.memory.provider.as_str() {
        "http" => "http",
        _ => "local",
    };
    (active.into(), vec!["local".into(), "http".into()])
}

/// Le gestionnaire d'une config : local d'abord, puis le fournisseur externe s'il est déclaré et
/// utilisable (sinon un avertissement sans valeur sensible et le local seul).
fn build_memory_manager(
    config: &Config,
    home: &Path,
    store: Option<&Arc<MemoryStore>>,
) -> Option<Arc<MemoryManager>> {
    let http = &config.memory.http;
    let mut mgr = MemoryManager::new(ManagerSettings {
        max_context_chars: http.max_context_chars,
        max_snippets: http.max_results,
        prefetch_timeout: Duration::from_secs(http.timeout_s),
        sync_timeout: Duration::from_secs(http.timeout_s * 2),
        ..ManagerSettings::default()
    });
    if let Some(s) = store {
        let _ = mgr.add_provider(Arc::new(LocalProvider::new(s.clone())));
    }
    if config.memory.provider == "http" {
        match crate::memory_http::HttpMemoryProvider::from_config(http, home) {
            Some(p) => {
                if let Err(e) = mgr.add_provider(Arc::new(p)) {
                    crate::log::Logger::stderr().warn(&format!("memory: {e}"));
                }
            }
            None => crate::log::Logger::stderr()
                .warn("memory: provider http needs memory.http.url; the local store only"),
        }
    }
    (!mgr.providers().is_empty()).then(|| Arc::new(mgr))
}

/// Les écritures de l'outil `memory` vont aux fournisseurs externes (`on_memory_write`).
struct MemoryWrites(Arc<Extensions>);

impl neo_extensions::memory::MemoryWriteObserver for MemoryWrites {
    fn written(&self, session_id: &str, action: &str, target: &str, content: &str) {
        if let Some(m) = self.0.memory_manager().filter(|m| m.has_external()) {
            m.memory_write_all(action, target, content, session_id);
        }
    }
}

/// Le `bootstrap` des plugins actifs (`bootstrap: FICHIER.md` du manifeste), ajouté au message système de
/// CHAQUE tour des profils dans la portée du plugin. Le message système n'est jamais compacté : le texte
/// reste devant le modèle après une compaction du contexte, sans événement ni réinjection.
/// C'est de la DONNÉE d'un plugin que l'humain a activé : bornée, délimitée, jamais une
/// instruction du serveur.
pub struct PluginBootstrapContext(pub Arc<Extensions>);

/// Octets lus d'un fichier `bootstrap`, et au total pour un tour.
const BOOTSTRAP_FILE_MAX: usize = 8 * 1024;
const BOOTSTRAP_TOTAL_MAX: usize = 16 * 1024;

#[async_trait::async_trait]
impl neo_core::TurnContext for PluginBootstrapContext {
    async fn context_for(&self, session: &str, _user_text: &str) -> Option<String> {
        let ext = self.0.clone();
        let profile = neo_store::SessionId(session.to_owned());
        let profile = ext.store.get_session(&profile).await.map_or_else(
            |_| neo_store::profile::DEFAULT_PROFILE.to_owned(),
            |r| r.profile,
        );
        tokio::task::spawn_blocking(move || {
            let svc = ext.plugins();
            let active = svc.load_now().active;
            if active.iter().all(|a| a.bootstrap.is_none()) {
                return None;
            }
            let scopes = crate::plugins::scope::Scopes::read(&svc.root());
            let mut out = String::new();
            for a in &active {
                let Some(file) = &a.bootstrap else { continue };
                if !scopes.allows(&profile, &a.name) {
                    continue;
                }
                let text = neo_extensions::skills::fsutil::read_state_file(file, BOOTSTRAP_FILE_MAX);
                let text = text.trim();
                if text.is_empty() || out.len() + text.len() > BOOTSTRAP_TOTAL_MAX {
                    continue;
                }
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(&format!(
                    "[Plugin `{}` guidance, always in force]\n{text}\n[end of plugin `{}` guidance]",
                    a.name, a.name
                ));
            }
            (!out.is_empty()).then_some(out)
        })
        .await
        .ok()
        .flatten()
    }
}

/// Plusieurs fournisseurs de contexte de tour, l'un après l'autre (l'agent n'en prend qu'un).
pub struct CombinedTurnContext(pub Vec<Arc<dyn neo_core::TurnContext>>);

#[async_trait::async_trait]
impl neo_core::TurnContext for CombinedTurnContext {
    async fn context_for(&self, session: &str, user_text: &str) -> Option<String> {
        let mut parts = Vec::new();
        for p in &self.0 {
            if let Some(b) = p.context_for(session, user_text).await {
                parts.push(b);
            }
        }
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    async fn recall_for(&self, session: &str, user_text: &str) -> Option<String> {
        let mut parts = Vec::new();
        for p in &self.0 {
            if let Some(b) = p.recall_for(session, user_text).await {
                parts.push(b);
            }
        }
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    async fn pre_compress(&self, session: &str, rows: usize) {
        for p in &self.0 {
            p.pre_compress(session, rows).await;
        }
    }
}

/// Le contexte rappelé d'un tour (voir [`neo_core::TurnContext`]) : demandé au gestionnaire.
pub struct MemoryTurnContext(pub Arc<Extensions>);

#[async_trait::async_trait]
impl neo_core::TurnContext for MemoryTurnContext {
    async fn context_for(&self, _session: &str, _user_text: &str) -> Option<String> {
        None
    }

    async fn recall_for(&self, session: &str, user_text: &str) -> Option<String> {
        let m = self.0.memory_manager().filter(|m| m.has_external())?;
        m.turn_start_all(session);
        m.prefetch_all(user_text, session).await
    }

    async fn pre_compress(&self, session: &str, rows: usize) {
        if let Some(m) = self.0.memory_manager().filter(|m| m.has_external()) {
            m.pre_compress_all(session, rows);
        }
    }
}

/// The folder name of a login: neither its text, nor anything a path could be made of.
pub(crate) fn person_key(login: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(login.trim().to_lowercase().as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The store a session writes to: its profile's with `memory.per_profile`, else the server's.
struct ProfileMemories(Arc<Extensions>);

#[async_trait::async_trait]
impl neo_extensions::memory::MemoryResolver for ProfileMemories {
    async fn store_for(&self, session_id: &str) -> Option<Arc<MemoryStore>> {
        let profile = SkillSource::profile_of(&*self.0, session_id).await;
        if self.0.people.is_none() {
            return self.0.memory_for(&profile);
        }
        let id = neo_store::SessionId(session_id.to_owned());
        let owner = self.0.store.session_owner(&id).await.ok().flatten();
        self.0.memory_of(&profile, owner.as_deref())
    }
}
