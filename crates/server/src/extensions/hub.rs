//! Le hub de skills côté serveur : client (présent avec `skills.hub.enabled`), actions de fond
//! (`/api/actions/{nom}/status`, ce que l'app interroge après `install`, `update`, `uninstall`),
//! installation DÉSACTIVÉE, journal d'usage.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use neo_extensions::skills::guard::TrustLevel;
use neo_extensions::skills::sync::is_bundled;
use neo_store::skills_config::SkillsHub;
use neo_store::{ExtKind, SkillUsageTotals};

use super::Extensions;
use crate::skills_hub::{
    install, uninstall, FetchTransport, HubClient, HubError, HubTransport, Lock,
};

const MAX_ACTIONS: usize = 64;
const MAX_LINES: usize = 200;

#[derive(Debug, Clone, Default)]
pub struct ActionState {
    pub running: bool,
    pub exit_code: Option<i32>,
    pub lines: Vec<String>,
}

#[derive(Default)]
struct Inner {
    order: VecDeque<String>,
    map: HashMap<String, ActionState>,
    n: u64,
}

/// Actions de fond du hub : en mémoire, bornées (64), perdues au redémarrage.
#[derive(Default)]
pub struct Actions {
    inner: Mutex<Inner>,
}

impl Actions {
    /// Ouvre une action et rend son nom (`<préfixe>-<n>`).
    pub fn start(&self, prefix: &str) -> String {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        g.n += 1;
        let name = format!("{prefix}-{}", g.n);
        g.order.push_back(name.clone());
        g.map.insert(
            name.clone(),
            ActionState {
                running: true,
                ..ActionState::default()
            },
        );
        while g.order.len() > MAX_ACTIONS {
            if let Some(old) = g.order.pop_front() {
                g.map.remove(&old);
            }
        }
        name
    }

    pub fn push(&self, name: &str, line: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(a) = g.map.get_mut(name) {
            if a.lines.len() < MAX_LINES {
                a.lines
                    .push(line.chars().filter(|c| !c.is_control()).take(300).collect());
            }
        }
    }

    pub fn finish(&self, name: &str, code: i32) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(a) = g.map.get_mut(name) {
            a.running = false;
            a.exit_code = Some(code);
        }
    }

    pub fn status(&self, name: &str) -> Option<ActionState> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .map
            .get(name)
            .cloned()
    }
}

/// Le client de production, si le hub est ouvert.
pub fn client_from(h: &SkillsHub) -> Option<Arc<HubClient>> {
    h.enabled.then(|| {
        let t: Arc<dyn HubTransport> =
            Arc::new(FetchTransport::new(h.allowed_hosts(), h.timeout_s));
        Arc::new(HubClient::new(h.clone(), t))
    })
}

impl Extensions {
    pub fn hub(&self) -> Option<Arc<HubClient>> {
        self.hub.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Remplace le transport du hub (tests : serveur factice). Le client suit la configuration.
    #[doc(hidden)]
    pub fn set_hub_transport(&self, t: Arc<dyn HubTransport>) {
        *self.hub.write().unwrap_or_else(|p| p.into_inner()) =
            Some(Arc::new(HubClient::new(self.cfg.hub.clone(), t)));
    }

    pub fn hub_install_enabled(&self) -> bool {
        self.cfg.hub.enabled && self.cfg.hub.install_enabled
    }

    pub fn actions(&self) -> &Actions {
        &self.actions
    }

    pub fn skills_root_path(&self) -> &std::path::Path {
        &self.skills_root
    }

    /// Le verrou du hub (vide s'il est absent ou illisible).
    pub fn hub_lock_snapshot(&self) -> Lock {
        Lock::read(&self.skills_root).unwrap_or_default()
    }

    /// D'où vient un skill : `hub`, `bundled` ou `agent` (écrit à la main ou par l'agent).
    pub fn provenance_of(&self, name: &str) -> &'static str {
        if self
            .catalog()
            .get(name)
            .is_some_and(|s| s.rel_path.starts_with("plugins/"))
        {
            "plugin"
        } else if Lock::read(&self.skills_root).is_ok_and(|l| l.by_name(name).is_some()) {
            "hub"
        } else if is_bundled(&self.skills_root, name) {
            "bundled"
        } else {
            "agent"
        }
    }

    pub fn trust_of_source(&self, source: &str) -> TrustLevel {
        if self
            .cfg
            .hub
            .sources
            .iter()
            .any(|s| s.id == source && s.trusted)
        {
            TrustLevel::Trusted
        } else {
            TrustLevel::Community
        }
    }

    // ------------------------------------------------------------------ actions du hub

    /// Un skill archivé ou supprimé : plus d'état d'activation ni de journal d'usage.
    pub async fn forget_skill_state(&self, name: &str) {
        self.forget_state(name).await;
        let _ = self.store.skill_usage_forget(name).await;
    }

    /// Les skills fournis (pour `reset`).
    pub fn bundled(&self) -> &[neo_extensions::skills::sync::BundledSkill] {
        &self.bundle
    }

    async fn forget_state(&self, name: &str) {
        let _ = self
            .store
            .clear_extension_everywhere(ExtKind::Skill, name)
            .await;
        self.refresh_overrides().await;
    }

    async fn do_install(&self, identifier: &str) -> Result<String, String> {
        let _g = self.hub_lock.lock().await;
        let client = self.hub().ok_or("the skill hub is off")?;
        let fetched = client.fetch(identifier).await.map_err(|e| e.message())?;
        let name = fetched.entry.name.clone();
        let names: Vec<String> = self
            .catalog()
            .skills()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        if names.contains(&name) {
            return Err(format!(
                "a skill named `{name}` already exists: it is never replaced by an install"
            ));
        }
        // Désactivé AVANT d'exister : aucune session ne peut le voir tant qu'un humain ne l'a
        // pas activé (aucune ligne de profil ne survit d'une installation précédente).
        self.forget_state(&name).await;
        self.store
            .set_extension_enabled(ExtKind::Skill, &name, false)
            .await
            .map_err(|_| "cannot record the skill as disabled".to_string())?;
        self.refresh_overrides().await;
        let root = self.skills_root.clone();
        let res = tokio::task::spawn_blocking(move || install(&root, &fetched, &names, false))
            .await
            .map_err(|e| e.to_string())?;
        match res {
            Ok(o) => {
                self.reload_skills().await;
                Ok(format!(
                    "installed {} ({}, scan: {}); it is DISABLED until you enable it",
                    o.name,
                    if o.version.is_empty() {
                        "no version"
                    } else {
                        &o.version
                    },
                    o.verdict.as_str()
                ))
            }
            Err(e) => {
                self.forget_state(&name).await;
                Err(e.message())
            }
        }
    }

    async fn do_update(&self, action: &str) -> Result<(), String> {
        let _g = self.hub_lock.lock().await;
        let client = self.hub().ok_or("the skill hub is off")?;
        let rows = client
            .updates(&self.skills_root)
            .await
            .map_err(|e| e.message())?;
        if rows.is_empty() {
            self.actions.push(action, "every hub skill is up to date");
            return Ok(());
        }
        let mut failed = 0;
        for r in rows {
            let step = async {
                let f = client.fetch(&r.identifier).await?;
                let root = self.skills_root.clone();
                tokio::task::spawn_blocking(move || install(&root, &f, &[], true))
                    .await
                    .map_err(|e| HubError::Invalid(e.to_string()))?
            }
            .await;
            match step {
                Ok(o) => self
                    .actions
                    .push(action, &format!("updated {} to {}", o.name, o.version)),
                Err(e) => {
                    failed += 1;
                    self.actions
                        .push(action, &format!("{}: {}", r.name, e.message()));
                }
            }
        }
        self.reload_skills().await;
        if failed > 0 {
            Err(format!("{failed} update(s) failed"))
        } else {
            Ok(())
        }
    }

    async fn do_uninstall(&self, name: &str) -> Result<String, String> {
        let _g = self.hub_lock.lock().await;
        let root = self.skills_root.clone();
        let n = name.to_owned();
        let id = tokio::task::spawn_blocking(move || uninstall(&root, &n))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.message())?;
        self.forget_state(name).await;
        let _ = self.store.skill_usage_forget(name).await;
        self.reload_skills().await;
        Ok(format!("removed {id}"))
    }

    fn run_action<F>(self: &Arc<Self>, prefix: &str, work: F) -> String
    where
        F: FnOnce(
                Arc<Extensions>,
                String,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<String, String>> + Send>,
            > + Send
            + 'static,
    {
        let name = self.actions.start(prefix);
        let me = self.clone();
        let n = name.clone();
        tokio::spawn(async move {
            match work(me.clone(), n.clone()).await {
                Ok(msg) => {
                    if !msg.is_empty() {
                        me.actions.push(&n, &msg);
                    }
                    me.actions.finish(&n, 0);
                }
                Err(e) => {
                    me.actions.push(&n, &e);
                    me.actions.finish(&n, 1);
                }
            }
        });
        name
    }

    /// Lance l'installation en fond ; rend le nom de l'action. Refus immédiat : hub fermé,
    /// installation interdite, identifiant invalide.
    pub fn spawn_install(self: &Arc<Self>, identifier: &str) -> Result<String, HubError> {
        if !self.cfg.hub.enabled {
            return Err(HubError::Disabled(
                "the skill hub is off (skills.hub.enabled)".into(),
            ));
        }
        if !self.cfg.hub.install_enabled {
            return Err(HubError::Disabled(
                "installing from the hub is disabled (skills.hub.install_enabled, set by hand in config.yaml)".into(),
            ));
        }
        if crate::skills_hub::split_identifier(identifier).is_none() {
            return Err(HubError::Invalid(
                "invalid identifier (expected `source/name`)".into(),
            ));
        }
        let id = identifier.to_owned();
        Ok(self.run_action("skill-install", move |me, _| {
            Box::pin(async move { me.do_install(&id).await })
        }))
    }

    pub fn spawn_update(self: &Arc<Self>) -> Result<String, HubError> {
        if !self.hub_install_enabled() {
            return Err(HubError::Disabled(
                "updating hub skills is disabled (skills.hub.install_enabled)".into(),
            ));
        }
        Ok(self.run_action("skills-update", |me, n| {
            Box::pin(async move { me.do_update(&n).await.map(|()| String::new()) })
        }))
    }

    pub fn spawn_uninstall(self: &Arc<Self>, name: &str) -> Result<String, HubError> {
        if !self.cfg.hub.enabled {
            return Err(HubError::Disabled(
                "the skill hub is off (skills.hub.enabled)".into(),
            ));
        }
        if !neo_extensions::skills::valid_name(name) {
            return Err(HubError::Invalid("invalid skill name".into()));
        }
        let n = name.to_owned();
        Ok(self.run_action("skill-uninstall", move |me, _| {
            Box::pin(async move { me.do_uninstall(&n).await })
        }))
    }

    // ------------------------------------------------------------------ usage

    pub async fn record_usage(&self, profile: &str, session_id: &str, name: &str, kind: &str) {
        let _ = self
            .store
            .skill_usage_record(name, profile, session_id, kind)
            .await;
    }

    /// Fin d'un tour : les chargements en attente de la session reçoivent le résultat.
    pub async fn resolve_usage(&self, session_id: &str, success: bool) {
        let _ = self.store.skill_usage_resolve(session_id, success).await;
    }

    pub async fn usage_totals(&self, profile: Option<&str>) -> BTreeMap<String, SkillUsageTotals> {
        self.store
            .skill_usage_totals(profile)
            .await
            .unwrap_or_default()
    }
}
