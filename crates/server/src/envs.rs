//! Which Python and Node environment a session's commands and scripts use (`neo_tools::daemon::envs`):
//! one per PROFILE and PROJECT, never per session. The project is the one of the session's profile
//! (its own, or one shared with it) whose folder holds the session's folder; any other session uses
//! the profile's `home` environment. A code session has the environment its user chose (`crate::code`).
//! Chosen here on every call: the model cannot name it.

use std::sync::Arc;

use neo_store::{folder_contains, SessionId, Store};
use neo_tools::daemon::envs::EnvChoice;
use neo_tools::proxy::EnvScope;

pub struct ProjectEnvs {
    store: Store,
    /// `tools.envs`; a code session always has the environment it was opened with.
    projects: bool,
    /// Holds the secret variables of the code environments.
    secrets: Option<Arc<crate::secrets::Secrets>>,
}

impl ProjectEnvs {
    pub fn new(store: Store) -> ProjectEnvs {
        ProjectEnvs::with_projects(store, true, None)
    }

    pub fn with_projects(
        store: Store,
        projects: bool,
        secrets: Option<Arc<crate::secrets::Secrets>>,
    ) -> ProjectEnvs {
        ProjectEnvs {
            store,
            projects,
            secrets,
        }
    }

    async fn code(&self, session_id: &str) -> Option<EnvChoice> {
        let s = self.store.code_session(session_id).await.ok()??;
        let named = self.store.code_environment(&s.profile, &s.environment_id);
        let e = match named.await.ok()? {
            Some(e) => e,
            // Deleted since: the one used last, as `CodeMode` does.
            None => {
                let all = self.store.code_environments(&s.profile).await.ok()?;
                all.into_iter().next()?
            }
        };
        // The code of someone else runs there: no secret, and nothing left for the other sessions.
        if self.store.code_review(session_id).await.ok()?.is_some() {
            return Some(crate::code::review_choice(&e, &s.workspace));
        }
        let hidden = self.secrets.as_ref().map(|s| s.of_environment(&e));
        Some(crate::code::environment_choice(
            &e,
            hidden.unwrap_or_default(),
        ))
    }
}

/// `proj-<id>` in the characters an environment key allows.
pub fn project_key(id: &str) -> String {
    let id: String = id
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
        .take(56)
        .collect();
    format!("proj-{id}")
}

#[async_trait::async_trait]
impl EnvScope for ProjectEnvs {
    async fn choice(&self, session_id: &str) -> Option<EnvChoice> {
        if let Some(c) = self.code(session_id).await {
            return Some(c);
        }
        if !self.projects {
            return None;
        }
        self.key(session_id).await.map(EnvChoice::key)
    }

    async fn key(&self, session_id: &str) -> Option<String> {
        let rec = self
            .store
            .get_session(&SessionId(session_id.to_owned()))
            .await
            .ok()?;
        let Some(cwd) = rec.cwd.filter(|c| c.starts_with('/')) else {
            return Some("home".into());
        };
        let projects = self.store.list_projects_visible(&rec.profile).await.ok()?;
        Some(
            projects
                .iter()
                .find(|p| p.folders.iter().any(|f| folder_contains(f, &cwd)))
                .map_or_else(|| "home".to_owned(), |p| project_key(&p.id)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_valid_environment_keys() {
        let k = project_key("p_AB12");
        assert_eq!(k, "proj-p_ab12");
        assert!(neo_tools::daemon::envs::valid_key(&k));
        assert!(neo_tools::daemon::envs::valid_key(&project_key("p_../x y")));
    }

    fn new_session(cwd: Option<&str>) -> neo_store::NewSession {
        neo_store::NewSession {
            model: "m".into(),
            system_prompt: "s".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: cwd.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn the_key_follows_the_profile_and_the_project_never_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("neo.db")).unwrap();
        let proj = store
            .create_project(
                "default",
                neo_store::NewProject {
                    name: "App".into(),
                    primary_path: Some("/work/app".into()),
                    icon: None,
                    color: None,
                    folders: vec!["/work/app".into()],
                },
            )
            .await
            .unwrap();
        let envs = ProjectEnvs::new(store.clone());
        let inside = store
            .create_session(new_session(Some("/work/app/src")))
            .await
            .unwrap()
            .id
            .0;
        let other_inside = store
            .create_session(new_session(Some("/work/app")))
            .await
            .unwrap()
            .id
            .0;
        let outside = store
            .create_session(new_session(Some("/elsewhere")))
            .await
            .unwrap()
            .id
            .0;
        let none = store.create_session(new_session(None)).await.unwrap().id.0;
        let virt = store
            .create_session(new_session(Some("@projects/x")))
            .await
            .unwrap()
            .id
            .0;
        let k = envs.key(&inside).await.unwrap();
        assert_eq!(k, project_key(&proj.id));
        // Two sessions of the same project share the environment; the others use `home`.
        assert_eq!(envs.key(&other_inside).await.unwrap(), k);
        for s in [&outside, &none, &virt] {
            assert_eq!(envs.key(s).await.unwrap(), "home");
        }
        // Another profile never gets a project that is not its own or shared with it.
        let other = store
            .create_session_in_profile(new_session(Some("/work/app/src")), "other")
            .await
            .unwrap()
            .id
            .0;
        assert_eq!(envs.key(&other).await.unwrap(), "home");
    }
}
