//! Ce que l'app voit des extensions : lignes de `GET /api/skills`, activation, contenu d'un
//! `SKILL.md`, rechargement (`skills.reload`) et ce que la configuration offre aux toolsets.

use neo_extensions::skills::{ReloadDiff, SkillSource};
use neo_store::{ExtKind, StoreError};

use super::Extensions;

/// Une ligne de `GET /api/skills`.
pub struct SkillRow {
    pub name: String,
    pub description: String,
    pub category: Option<String>,
    pub enabled: bool,
    /// Chargements + invocations (journal d'usage).
    pub usage: u32,
    /// `hub`, `bundled` ou `agent`.
    pub provenance: &'static str,
}

/// Résultat d'un `skills.reload`.
pub struct SkillReload {
    pub diff: ReloadDiff,
    pub total: usize,
}

impl Extensions {
    /// `skills.enabled` : faux, le catalogue reste vide et aucun skill n'est servi.
    pub fn skills_enabled(&self) -> bool {
        self.skills_enabled
    }

    /// Une clé de recherche web est configurée (outil `web_search`).
    pub fn web_search_configured(&self) -> bool {
        self.web_available
    }

    /// Les blocs de mémoire sont servis (au moins une cible activée).
    pub fn memory_enabled(&self) -> bool {
        self.memory.is_some()
    }

    /// Tous les skills du catalogue (activés ou non), état d'activation relu à l'instant.
    /// `profile` : l'état vu par ce profil ; `None` : la vue globale (sans ligne de profil).
    pub async fn skill_rows(&self, profile: Option<&str>) -> Vec<SkillRow> {
        let profile = profile.unwrap_or("");
        self.refresh_overrides().await;
        let totals = self.usage_totals(None).await;
        let root = self.skills_root.clone();
        let lock = crate::skills_hub::Lock::read(&root).unwrap_or_default();
        let manifest = neo_extensions::skills::sync::Manifest::read(&root);
        self.catalog()
            .skills()
            .iter()
            .map(|s| SkillRow {
                name: s.name.clone(),
                description: s.description.clone(),
                category: s.category.clone(),
                enabled: self.is_enabled(profile, &s.name),
                usage: totals.get(&s.name).map_or(0, |t| t.usage()),
                provenance: if s.rel_path.starts_with("plugins/") {
                    "plugin"
                } else if lock.by_name(&s.name).is_some() {
                    "hub"
                } else if manifest.0.contains_key(&s.name) {
                    "bundled"
                } else {
                    "agent"
                },
            })
            .collect()
    }

    /// Enregistre l'activation d'un skill **connu** et rend `true` ; un nom inconnu n'est pas
    /// stocké (rend `false`, sans effet). `profile` : active (ou désactive) pour ce seul profil ;
    /// `None` : pour tous les profils sans ligne propre. Ne touche qu'aux sessions créées ensuite.
    pub async fn set_skill_enabled(
        &self,
        name: &str,
        enabled: bool,
        profile: Option<&str>,
    ) -> Result<bool, StoreError> {
        if self.catalog().get(name).is_none() {
            return Ok(false);
        }
        self.store
            .set_extension_enabled_for(ExtKind::Skill, name, profile, enabled)
            .await?;
        self.refresh_overrides().await;
        Ok(true)
    }

    /// `SKILL.md` d'un skill du catalogue et son chemin relatif (lecture bloquante déportée).
    pub async fn skill_content(&self, name: &str) -> Option<(String, String)> {
        let catalog = self.catalog();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || catalog.skill_md(&name))
            .await
            .ok()
            .flatten()
    }

    /// Relit le dossier, remplace le catalogue partagé et rend le delta. Les sessions ouvertes
    /// gardent leur prompt et leurs outils figés ; les suivantes voient le nouveau catalogue.
    pub async fn reload_skills(&self) -> SkillReload {
        let _one_at_a_time = self.reload_lock.lock().await;
        if !self.skills_enabled {
            return SkillReload {
                diff: ReloadDiff::default(),
                total: 0,
            };
        }
        let root = self.skills_root.clone();
        let plugins = self.plugins.clone();
        let Ok(fresh) = tokio::task::spawn_blocking(move || super::scan_all(&root, &plugins)).await
        else {
            // Scan aborted: the catalogue stays as it was.
            let total = self.catalog().skills().len();
            return SkillReload {
                diff: ReloadDiff::default(),
                total,
            };
        };
        let diff = self.catalog().diff(&fresh);
        let total = fresh.skills().len();
        // Before the new catalogue is served: a new or changed agent skill is judged first.
        self.lifecycle().sync(&fresh).await;
        self.set_catalog(fresh);
        SkillReload { diff, total }
    }
}
