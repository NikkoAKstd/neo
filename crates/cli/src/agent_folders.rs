//! `neo db agent-folders`: which folders of the tools' disk belong to an agent other than the root one. The
//! installer moves them when it gives each agent its own tool daemon (`deploy/neo-agent-accounts.sh`).

use std::path::Path;

use neo_store::config::Config;
use neo_store::profile::DEFAULT_PROFILE;
use neo_store::profiles::ProfileRegistry;
use neo_store::Store;
use neo_tools::client::{
    profile_workspace_key, shared_workspace_key, CODE_WORKSPACE_PREFIX, ENV_WORKSPACE_PREFIX,
};

use crate::backup::DB_FILE;
use crate::render::{put, Sink};
use crate::{CliError, Result};

pub(crate) async fn run(home: &Path, out: Sink) -> Result<u8> {
    let config = Config::load(home).map_err(err)?;
    let store = match config.database.postgres_url(home).map_err(err)? {
        Some(url) => Store::open_postgres(&url).map_err(err)?,
        None => Store::open_sqlite(&home.join(DB_FILE)).map_err(err)?,
    };
    put(&out, &list(&store, &ProfileRegistry::new(home)).await?);
    Ok(0)
}

async fn list(store: &Store, profiles: &ProfileRegistry) -> Result<String> {
    let code = store.code_sessions().await.map_err(err)?;
    let mut o = String::new();
    for p in profiles.list() {
        let name = p.name;
        if name == DEFAULT_PROFILE {
            continue;
        }
        o.push_str(&format!("agent {name}\n"));
        let mut keys = vec![profile_workspace_key(&name)];
        for s in store.list_shared_for(&name).await.map_err(err)? {
            if s.owner == name {
                keys.push(shared_workspace_key(&s.name));
            }
        }
        for c in code.iter().filter(|c| c.profile == name) {
            if let Some(id) = c.workspace.strip_prefix(CODE_WORKSPACE_PREFIX) {
                keys.push(c.workspace.clone());
                // Where the review of that session keeps its home.
                keys.push(format!("{ENV_WORKSPACE_PREFIX}r{id}"));
            }
        }
        for e in store.code_environments(&name).await.map_err(err)? {
            if e.id.starts_with(ENV_WORKSPACE_PREFIX) {
                keys.push(e.id);
            }
        }
        for k in keys {
            o.push_str(&format!("folder {name} {k}\n"));
        }
    }
    Ok(o)
}

fn err(e: impl std::fmt::Display) -> CliError {
    CliError(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use neo_store::profiles::NewProfile;

    #[tokio::test]
    async fn each_other_agent_is_listed_with_its_folders() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_sqlite(&dir.path().join(DB_FILE)).unwrap();
        let profiles = ProfileRegistry::new(dir.path());
        profiles
            .create(
                NewProfile {
                    name: "coder".into(),
                    ..NewProfile::default()
                },
                &[],
            )
            .unwrap();
        store.create_shared("coder", "equipe").await.unwrap();
        store.create_shared("default", "maison").await.unwrap();
        let out = list(&store, &profiles).await.unwrap();
        assert_eq!(
            out,
            "agent coder\nfolder coder p_coder\nfolder coder s_equipe\n"
        );
    }
}
