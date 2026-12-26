//! `Extensions` comme source vivante des outils `skills_list` / `skill_view`.

use std::sync::Arc;

use neo_extensions::skills::lifecycle::State;
use neo_extensions::skills::{SkillAuthor, SkillCatalog, SkillSource, AGENT_CATEGORY};
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::{effective_scoped, ExtKind, SessionId};

use super::Extensions;
use crate::skill_lifecycle::Origin;

impl Extensions {
    /// État effectif pour un profil : sa propre ligne, sinon la ligne globale, sinon
    /// `skills.disabled`.
    pub(super) fn effective(&self, profile: &str, name: &str) -> bool {
        // A held version of an agent skill is served to no one, whatever the switches say.
        if self.lifecycle().is_held(name) {
            return false;
        }
        let over = self.overrides.lock().unwrap_or_else(|p| p.into_inner());
        effective_scoped(
            !self.skills_defaults.contains(name),
            over.get(&(String::new(), name.to_owned())).copied(),
            if profile.is_empty() {
                None
            } else {
                over.get(&(profile.to_owned(), name.to_owned())).copied()
            },
        )
    }

    /// Catalogue des skills activés pour `profile` d'après l'état en cache (mis à jour par chaque
    /// écriture d'activation et relu à chaque création de session) ; vide si `skills.enabled`
    /// est faux. `profile` vide : vue globale (sans ligne de profil).
    pub(super) fn enabled_now(&self, profile: &str) -> SkillCatalog {
        if !self.skills_enabled {
            return SkillCatalog::default();
        }
        // Portée des plugins (`plugins/scopes.json`) : un skill de plugin n'est vu que des profils de
        // la portée du plugin. Lu à chaque appel (petit fichier, absent le plus souvent).
        let scopes = crate::plugins::scope::Scopes::read(&self.plugins.root());
        let cat = self.catalog();
        cat.filter_enabled(|n| {
            self.effective(profile, n)
                && cat
                    .get(n)
                    .is_none_or(|s| scopes.allows_rel(profile, &s.rel_path))
        })
    }
}

impl Extensions {
    /// Deletes a skill of the host from the WebUI (administrator): its folder goes after a backup
    /// (`.backups/`, restorable by hand), then the activation state, usage and hub lock entry are
    /// forgotten and the catalogue is reloaded. Refused for a locked skill (`skills.locked`) and
    /// for a plugin's skill (it goes with its plugin). Returns the backup id.
    pub async fn delete_skill(&self, name: &str) -> Result<String, String> {
        use neo_extensions::skills::manage::{ManageEvent, SkillManageHost};
        if !neo_extensions::skills::valid_name(name) {
            return Err("invalid skill name".into());
        }
        let meta = self
            .catalog()
            .get(name)
            .cloned()
            .ok_or_else(|| "skill not found".to_owned())?;
        if self.is_locked(name) {
            return Err(
                "this skill is locked (skills.locked): unlock it in config.yaml first".into(),
            );
        }
        let Some(rel) = meta
            .rel_path
            .strip_prefix("skills/")
            .and_then(|p| p.strip_suffix("/SKILL.md"))
            .map(str::to_owned)
        else {
            return Err("this skill comes from a plugin: remove the plugin instead".into());
        };
        let root = self.skills_root.clone();
        let (r, n) = (rel, name.to_owned());
        let id = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let id = neo_extensions::skills::backup::create(&root, &r, &n)?;
            neo_extensions::skills::fsutil::remove_skill_dir(&root, &r)?;
            Ok(id)
        })
        .await
        .map_err(|_| "deletion aborted".to_owned())??;
        let was_agent_category = meta.category.as_deref() == Some(AGENT_CATEGORY);
        self.after_change(ManageEvent::Deleted {
            name: name.to_owned(),
            was_agent_category,
        })
        .await;
        Ok(id)
    }
}

impl Extensions {
    /// Records that a person accepted the files of the agent skill `name` as they are on disk.
    pub async fn accept_skill(&self, name: &str, actor: &str) {
        let dir = self.skills_root.join(AGENT_CATEGORY).join(name);
        let Ok(Ok(files)) = tokio::task::spawn_blocking(move || {
            neo_extensions::skills::fsutil::read_skill_dir(&dir)
        })
        .await
        else {
            return;
        };
        let origin = Origin {
            actor: actor.to_owned(),
            profile: DEFAULT_PROFILE.to_owned(),
            ..Origin::default()
        };
        let _ = self
            .lifecycle()
            .write(name, &files, origin, &self.catalog(), true)
            .await;
    }

    /// Records in the lifecycle the version of an agent skill that `session_id` is about to write.
    async fn record_version(
        &self,
        session_id: &str,
        name: &str,
        files: &neo_extensions::skills::fsutil::Files,
    ) -> Result<Option<String>, String> {
        let id = SessionId(session_id.to_owned());
        let session = self.store.get_session(&id).await.ok();
        let run = self
            .store
            .runs_of_session(&id, 1)
            .await
            .ok()
            .and_then(|r| r.into_iter().next())
            .map(|r| r.id);
        let origin = Origin {
            actor: "agent".into(),
            profile: session
                .as_ref()
                .map_or_else(|| DEFAULT_PROFILE.to_owned(), |r| r.profile.clone()),
            model: session.map(|r| r.model),
            session: Some(session_id.to_owned()),
            run,
        };
        self.lifecycle()
            .write(name, files, origin, &self.catalog(), false)
            .await
            .map_err(|e| e.to_string())
    }
}

#[async_trait::async_trait]
impl SkillSource for Extensions {
    async fn profile_of(&self, session_id: &str) -> String {
        self.store
            .get_session(&SessionId(session_id.to_owned()))
            .await
            .map_or_else(|_| DEFAULT_PROFILE.to_owned(), |r| r.profile)
    }

    fn enabled_catalog(&self, profile: &str) -> Arc<SkillCatalog> {
        Arc::new(self.enabled_now(profile))
    }

    fn is_enabled(&self, profile: &str, name: &str) -> bool {
        self.skills_enabled
            && self.effective(profile, name)
            && self.catalog().get(name).is_none_or(|s| {
                crate::plugins::scope::Scopes::read(&self.plugins.root())
                    .allows_rel(profile, &s.rel_path)
            })
    }

    async fn note_loaded(&self, profile: &str, session_id: &str, name: &str) {
        self.record_usage(profile, session_id, name, "loaded").await;
    }
}

#[async_trait::async_trait]
impl SkillAuthor for Extensions {
    fn root(&self) -> std::path::PathBuf {
        self.skills_root.clone()
    }

    fn exists(&self, name: &str) -> bool {
        self.catalog().get(name).is_some()
    }

    fn agent_skill_count(&self) -> usize {
        self.catalog()
            .skills()
            .iter()
            .filter(|s| s.category.as_deref() == Some(AGENT_CATEGORY))
            .count()
    }

    async fn reserve(&self, name: &str) -> Result<(), String> {
        self.store
            .set_extension_enabled(ExtKind::Skill, name, false)
            .await
            .map_err(|_| "cannot record the skill as disabled".to_string())?;
        self.refresh_overrides().await;
        Ok(())
    }

    async fn registered(&self, name: &str) -> Result<(), String> {
        self.reload_skills().await;
        if self.catalog().get(name).is_none() {
            return Err("the skill did not load (check the format rules)".into());
        }
        Ok(())
    }

    async fn release(&self, name: &str) {
        let _ = self.store.clear_extension(ExtKind::Skill, name).await;
        self.refresh_overrides().await;
    }

    async fn propose(
        &self,
        session_id: &str,
        name: &str,
        skill_md: &str,
    ) -> Result<Option<String>, String> {
        let files = vec![("SKILL.md".to_owned(), skill_md.as_bytes().to_vec())];
        self.record_version(session_id, name, &files).await
    }

    async fn discard(&self, name: &str) {
        self.lifecycle().forget(name).await;
    }

    fn needs_card(&self) -> bool {
        self.cfg.agent_create_approval
    }

    fn creates_enabled(&self) -> bool {
        self.cfg.agent_created_enabled
    }

    fn scoped_to_creator(&self) -> bool {
        self.cfg.agent_created_enabled && self.cfg.agent_created_scope == "profile"
    }

    async fn enable_for_session(&self, session_id: &str, name: &str) -> Result<(), String> {
        let profile = SkillSource::profile_of(self, session_id).await;
        self.store
            .set_extension_enabled_for(ExtKind::Skill, name, Some(&profile), true)
            .await
            .map_err(|_| "cannot enable the skill for your profile".to_string())?;
        self.refresh_overrides().await;
        Ok(())
    }
}

#[async_trait::async_trait]
impl neo_extensions::skills::manage::SkillManageHost for Extensions {
    fn root(&self) -> std::path::PathBuf {
        self.skills_root.clone()
    }

    fn is_locked(&self, name: &str) -> bool {
        self.cfg.locked.iter().any(|n| n == name)
    }

    fn catalog(&self) -> Arc<SkillCatalog> {
        Extensions::catalog(self)
    }

    fn refusal(&self, name: &str) -> Option<String> {
        (self.lifecycle().held_state(name) == Some(State::Revoked)).then(|| {
            format!("Skill '{name}' was revoked by a person: it cannot be read or changed.")
        })
    }

    async fn propose(
        &self,
        session_id: &str,
        name: &str,
        files: &neo_extensions::skills::fsutil::Files,
    ) -> Result<Option<String>, String> {
        self.record_version(session_id, name, files).await
    }

    async fn session_profile(&self, session_id: &str) -> String {
        SkillSource::profile_of(self, session_id).await
    }

    fn is_visible(&self, profile: Option<&str>, name: &str) -> bool {
        if !self.skills_enabled || self.lifecycle().is_held(name) {
            return false;
        }
        match profile {
            Some(p) => self.effective(p, name),
            None => {
                let anyone = self
                    .overrides
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .iter()
                    .any(|((_, n), on)| n == name && *on);
                anyone || self.effective("", name)
            }
        }
    }

    fn agent_skills_without_card(&self) -> bool {
        !self.cfg.agent_create_approval
    }

    async fn after_change(&self, event: neo_extensions::skills::manage::ManageEvent) {
        use neo_extensions::skills::manage::ManageEvent;
        if let ManageEvent::Deleted { name, .. } = &event {
            // Journal de suppression des skills fournis, verrou du hub, état d'activation, usage.
            neo_extensions::skills::sync::note_deleted(&self.skills_root, name);
            let root = self.skills_root.clone();
            let n = name.clone();
            let _ = tokio::task::spawn_blocking(move || {
                crate::skills_hub::forget_lock_entry(&root, &n)
            })
            .await;
            let _ = self
                .store
                .clear_extension_everywhere(ExtKind::Skill, name)
                .await;
            let _ = self.store.skill_usage_forget(name).await;
            self.lifecycle().forget(name).await;
            self.refresh_overrides().await;
        }
        self.reload_skills().await;
    }
}
