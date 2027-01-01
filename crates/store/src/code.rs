//! Code mode (tables `code_environments`, `code_sessions`): which repository, branch and environment a
//! session works with, and where its disposable folder is. Only the environments are meant to last.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use neo_core::netpolicy::NetSettings;

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension, Row};
use crate::{Result, Store, StoreError};

/// Most environments one profile may keep.
pub const MAX_ENVIRONMENTS: usize = 50;
/// Longest set-up script, in bytes.
pub const MAX_SETUP_BYTES: usize = 16 * 1024;
const MAX_NAME_CHARS: usize = 60;
const MAX_VARIABLES: usize = 50;
const MAX_VALUE_BYTES: usize = 4096;
const MAX_SECRET_NAME: usize = 64;
/// Longest text kept to explain a state (the tail is what tells).
const MAX_DETAIL_BYTES: usize = 4096;

/// What a code session's commands run with. `id` also names its folder of installed tools.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CodeEnvironment {
    pub id: String,
    pub name: String,
    /// Network of the commands. It narrows the server's policy, never widens it.
    pub network: NetSettings,
    /// Plain variables of the commands. Not secrets: the agent reads them.
    pub variables: BTreeMap<String, String>,
    /// Names of the secret variables of the commands. Their values are in the vault, never here.
    pub secrets: BTreeSet<String>,
    /// Shell script run in the fresh clone, before the agent's first turn.
    pub setup: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeState {
    /// The folder is to be made (a new session, or one whose folder was destroyed).
    Pending,
    Preparing,
    Ready,
    Failed,
    /// The session was deleted: its folder is still to be destroyed.
    Dropping,
}

impl CodeState {
    pub fn as_str(self) -> &'static str {
        match self {
            CodeState::Pending => "pending",
            CodeState::Preparing => "preparing",
            CodeState::Ready => "ready",
            CodeState::Failed => "failed",
            CodeState::Dropping => "dropping",
        }
    }

    fn parse(s: &str) -> CodeState {
        match s {
            "preparing" => CodeState::Preparing,
            "ready" => CodeState::Ready,
            "failed" => CodeState::Failed,
            "dropping" => CodeState::Dropping,
            _ => CodeState::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSession {
    pub session_id: String,
    pub profile: String,
    /// `owner/name`.
    pub repo: String,
    /// The branch the user picked.
    pub base_branch: String,
    /// The branch the agent works on and pushes to: `base_branch` itself, or a new one started from it.
    pub work_branch: String,
    pub environment_id: String,
    /// Key of the folder in the tool daemon; empty when there is none.
    pub workspace: String,
    pub state: CodeState,
    /// Why it failed, or what the set-up script complained about.
    pub detail: String,
    pub pr_url: Option<String>,
    pub updated_at: i64,
    /// How its pull request is followed; `None`: it never was.
    pub watch: Option<CodeWatch>,
}

/// Where a followed pull request stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchState {
    #[default]
    Watching,
    /// Too many turns in a row without the person: they take over, or resume.
    Paused,
    Merged,
    Closed,
    /// Turned off by the person.
    Off,
}

/// The follow-up of a pull request: what was already told to the agent, and what the screens show.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CodeWatch {
    pub state: WatchState,
    /// The agent pushes and answers without a card.
    pub auto: bool,
    /// When it was turned on (ms): a pass started before that is void.
    pub epoch: i64,
    /// Comments older than this (GitHub's own time) were there before.
    pub since: String,
    /// The comments already told.
    pub known: Vec<String>,
    /// The commit whose failed checks were told.
    pub failed: String,
    /// The pair of commits whose conflict was told.
    pub conflict: String,
    /// Turns started since the person last spoke.
    pub rounds: u32,
    pub passed: u32,
    pub failing: u32,
    pub pending: u32,
    /// Comments left aside: their authors are outside the repository.
    pub ignored: u32,
    /// Why the last pass could not read GitHub.
    pub error: String,
    pub checked_at: i64,
}

impl CodeWatch {
    pub fn is_on(&self) -> bool {
        self.state == WatchState::Watching
    }
}

impl CodeEnvironment {
    /// Whether it can be saved.
    pub fn check(&self) -> Result<()> {
        check(self)
    }
}

fn check(env: &CodeEnvironment) -> Result<()> {
    let bad = |m: String| Err(StoreError::InvalidContent(m));
    let name = env.name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return bad(format!(
            "an environment name has 1 to {MAX_NAME_CHARS} characters"
        ));
    }
    if env.setup.len() > MAX_SETUP_BYTES || env.setup.contains('\0') {
        return bad(format!("the setup script is over {MAX_SETUP_BYTES} bytes"));
    }
    if env.variables.len() + env.secrets.len() > MAX_VARIABLES {
        return bad(format!("at most {MAX_VARIABLES} variables"));
    }
    for (k, v) in &env.variables {
        if !crate::secrets::valid_secret_name(k) || crate::secrets::reserved_secret_name(k) {
            return bad(format!("variable name not allowed: {k}"));
        }
        if v.len() > MAX_VALUE_BYTES || v.contains('\0') {
            return bad(format!("value too long or invalid: {k}"));
        }
    }
    for k in &env.secrets {
        if !crate::secrets::valid_secret_name(k)
            || crate::secrets::reserved_secret_name(k)
            || k.len() > MAX_SECRET_NAME
        {
            return bad(format!("variable name not allowed: {k}"));
        }
        if env.variables.contains_key(k) {
            return bad(format!("this variable is there twice: {k}"));
        }
    }
    env.network
        .validate()
        .map_err(|e| StoreError::InvalidContent(format!("network: {e}")))
}

const ENV_COLS: &str = "id, name, network, variables, setup, secrets";

fn env_row(r: &Row<'_>) -> crate::sql::Result<CodeEnvironment> {
    let (network, variables): (String, String) = (r.get(2)?, r.get(3)?);
    Ok(CodeEnvironment {
        id: r.get(0)?,
        name: r.get(1)?,
        // Unreadable: no network, rather than an open one.
        network: serde_json::from_str(&network).unwrap_or(NetSettings {
            mode: neo_core::netpolicy::NetMode::Deny,
            allow: Vec::new(),
            ..Default::default()
        }),
        variables: serde_json::from_str(&variables).unwrap_or_default(),
        setup: r.get(4)?,
        secrets: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
    })
}

const COLS: &str =
    "session_id, profile, repo, base_branch, work_branch, environment_id, workspace, \
                    state, detail, pr_url, updated_at, watch";

fn code_row(r: &Row<'_>) -> crate::sql::Result<CodeSession> {
    let state: String = r.get(7)?;
    let watch: Option<String> = r.get(11)?;
    Ok(CodeSession {
        session_id: r.get(0)?,
        profile: r.get(1)?,
        repo: r.get(2)?,
        base_branch: r.get(3)?,
        work_branch: r.get(4)?,
        environment_id: r.get(5)?,
        workspace: r.get(6)?,
        state: CodeState::parse(&state),
        detail: r.get(8)?,
        pr_url: r.get(9)?,
        updated_at: r.get(10)?,
        watch: watch.and_then(|w| serde_json::from_str(&w).ok()),
    })
}

fn tail(s: &str) -> String {
    let mut at = s.len().saturating_sub(MAX_DETAIL_BYTES);
    while !s.is_char_boundary(at) {
        at += 1;
    }
    s[at..].replace('\0', "")
}

impl Store {
    pub async fn code_environments(&self, profile: &str) -> Result<Vec<CodeEnvironment>> {
        let profile = profile.to_owned();
        self.read(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {ENV_COLS} FROM code_environments WHERE profile = ?1 ORDER BY updated_at DESC, name"
            ))?;
            let rows = st.query_map([&profile], env_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    pub async fn code_environment(
        &self,
        profile: &str,
        id: &str,
    ) -> Result<Option<CodeEnvironment>> {
        let (profile, id) = (profile.to_owned(), id.to_owned());
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {ENV_COLS} FROM code_environments WHERE id = ?1 AND profile = ?2"),
                params![id, profile],
                env_row,
            )
            .optional()?)
        })
        .await
    }

    /// Creates the environment, or replaces the one with the same `id`.
    pub async fn save_code_environment(&self, profile: &str, env: &CodeEnvironment) -> Result<()> {
        check(env)?;
        let (profile, env) = (profile.to_owned(), env.clone());
        self.write(move |c| {
            let name = env.name.trim();
            let taken: Option<String> = c
                .query_row(
                    "SELECT id FROM code_environments WHERE profile = ?1 AND name = ?2",
                    params![profile, name],
                    |r| r.get(0),
                )
                .optional()?;
            if taken.is_some_and(|id| id != env.id) {
                return Err(StoreError::InvalidContent(
                    "an environment already has this name".into(),
                ));
            }
            let network = serde_json::to_string(&env.network).unwrap_or_default();
            let variables = serde_json::to_string(&env.variables).unwrap_or_default();
            let secrets = serde_json::to_string(&env.secrets).unwrap_or_default();
            let n = c.execute(
                "UPDATE code_environments SET name = ?3, network = ?4, variables = ?5, setup = ?6, \
                 updated_at = ?7, secrets = ?8 WHERE id = ?1 AND profile = ?2",
                params![env.id, profile, name, network, variables, env.setup, now_ms(), secrets],
            )?;
            if n > 0 {
                return Ok(());
            }
            let kept: i64 = c.query_row(
                "SELECT COUNT(*) FROM code_environments WHERE profile = ?1",
                [&profile],
                |r| r.get(0),
            )?;
            if kept as usize >= MAX_ENVIRONMENTS {
                return Err(StoreError::InvalidContent(format!(
                    "at most {MAX_ENVIRONMENTS} environments"
                )));
            }
            c.execute(
                "INSERT INTO code_environments (id, profile, name, network, variables, setup, \
                 created_at, updated_at, secrets) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
                params![
                    env.id,
                    profile,
                    name,
                    network,
                    variables,
                    env.setup,
                    now_ms(),
                    secrets
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// `false`: there was none. An environment still used by a session is refused.
    pub async fn delete_code_environment(&self, profile: &str, id: &str) -> Result<bool> {
        let (profile, id) = (profile.to_owned(), id.to_owned());
        self.write(move |c| {
            let used: i64 = c.query_row(
                "SELECT COUNT(*) FROM code_sessions cs JOIN sessions s ON s.id = cs.session_id \
                 WHERE cs.environment_id = ?1 AND s.archived = 0",
                [&id],
                |r| r.get(0),
            )?;
            if used > 0 {
                return Err(StoreError::InvalidContent(format!(
                    "{used} open session(s) use this environment: archive them first"
                )));
            }
            let n = c.execute(
                "DELETE FROM code_environments WHERE id = ?1 AND profile = ?2",
                params![id, profile],
            )?;
            Ok(n > 0)
        })
        .await
    }

    /// Forgets the environments and the code sessions of a deleted profile (its files go with it).
    pub async fn forget_profile_code(&self, profile: &str) -> Result<()> {
        let profile = profile.to_owned();
        self.write(move |c| {
            c.execute(
                "DELETE FROM code_environments WHERE profile = ?1",
                [&profile],
            )?;
            c.execute(
                "DELETE FROM code_reviews WHERE session_id IN \
                 (SELECT session_id FROM code_sessions WHERE profile = ?1)",
                [&profile],
            )?;
            c.execute("DELETE FROM code_sessions WHERE profile = ?1", [&profile])?;
            Ok(())
        })
        .await
    }

    pub async fn create_code_session(&self, s: &CodeSession) -> Result<()> {
        let s = s.clone();
        self.write(move |c| {
            c.execute(
                "INSERT INTO code_sessions (session_id, profile, repo, base_branch, work_branch, \
                 environment_id, workspace, state, detail, pr_url, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                params![
                    s.session_id,
                    s.profile,
                    s.repo,
                    s.base_branch,
                    s.work_branch,
                    s.environment_id,
                    s.workspace,
                    s.state.as_str(),
                    s.detail,
                    s.pr_url,
                    now_ms()
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn code_session(&self, session_id: &str) -> Result<Option<CodeSession>> {
        let id = session_id.to_owned();
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLS} FROM code_sessions WHERE session_id = ?1"),
                [&id],
                code_row,
            )
            .optional()?)
        })
        .await
    }

    pub async fn code_sessions(&self) -> Result<Vec<CodeSession>> {
        self.read(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM code_sessions ORDER BY updated_at DESC"
            ))?;
            let rows = st.query_map([], code_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// `session id -> repository` of every code session still in the list.
    pub async fn code_repositories(&self) -> Result<HashMap<String, String>> {
        self.read(move |c| {
            let mut st =
                c.prepare("SELECT session_id, repo FROM code_sessions WHERE state <> 'dropping'")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Where the folder of a session stands. `workspace`: the new key (`None`: unchanged).
    pub async fn set_code_state(
        &self,
        session_id: &str,
        state: CodeState,
        detail: &str,
        workspace: Option<&str>,
    ) -> Result<()> {
        let (id, detail) = (session_id.to_owned(), tail(detail));
        let workspace = workspace.map(str::to_owned);
        self.write(move |c| {
            c.execute(
                "UPDATE code_sessions SET state = ?2, detail = ?3, \
                 workspace = COALESCE(?4, workspace), updated_at = ?5 WHERE session_id = ?1",
                params![id, state.as_str(), detail, workspace, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn set_code_pr(&self, session_id: &str, url: &str) -> Result<()> {
        let (id, url) = (session_id.to_owned(), url.to_owned());
        self.write(move |c| {
            c.execute(
                "UPDATE code_sessions SET pr_url = ?2 WHERE session_id = ?1",
                params![id, url],
            )?;
            Ok(())
        })
        .await
    }

    /// The sessions whose pull request is followed (an archived one is left alone).
    pub async fn code_watched(&self) -> Result<Vec<CodeSession>> {
        let all = self
            .read(move |c| {
                let cols: Vec<String> = COLS
                    .split(", ")
                    .map(|n| format!("cs.{}", n.trim()))
                    .collect();
                let mut st = c.prepare(&format!(
                    "SELECT {} FROM code_sessions cs JOIN sessions s ON s.id = cs.session_id \
                     WHERE cs.watch IS NOT NULL AND s.archived = 0 AND cs.state <> 'dropping'",
                    cols.join(", ")
                ))?;
                let rows = st.query_map([], code_row)?;
                Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
            })
            .await?;
        let on = |s: &CodeSession| s.watch.as_ref().is_some_and(CodeWatch::is_on);
        Ok(all.into_iter().filter(on).collect())
    }

    pub async fn set_code_watch(&self, session_id: &str, watch: &CodeWatch) -> Result<()> {
        let id = session_id.to_owned();
        let watch =
            serde_json::to_string(watch).map_err(|_| StoreError::InvalidContent("watch".into()))?;
        self.write(move |c| {
            c.execute(
                "UPDATE code_sessions SET watch = ?2 WHERE session_id = ?1",
                params![id, watch],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn forget_code_session(&self, session_id: &str) -> Result<()> {
        let id = session_id.to_owned();
        self.write(move |c| {
            c.execute("DELETE FROM code_sessions WHERE session_id = ?1", [&id])?;
            c.execute("DELETE FROM code_reviews WHERE session_id = ?1", [&id])?;
            Ok(())
        })
        .await
    }

    /// The code sessions whose folder may go: deleted or archived sessions, and the ones nobody
    /// used since `before_ms`.
    pub async fn code_sessions_to_sweep(&self, before_ms: i64) -> Result<Vec<CodeSession>> {
        self.read(move |c| {
            let cols: Vec<String> = COLS
                .split(", ")
                .map(|n| format!("cs.{}", n.trim()))
                .collect();
            let mut st = c.prepare(&format!(
                "SELECT {} FROM code_sessions cs LEFT JOIN sessions s ON s.id = cs.session_id \
                 WHERE s.id IS NULL OR (cs.workspace <> '' AND cs.state <> 'preparing' \
                 AND (s.archived <> 0 OR (cs.updated_at < ?1 AND s.updated_at < ?1)))",
                cols.join(", ")
            ))?;
            let rows = st.query_map([before_ms], code_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// At start-up: a folder that was being made when the server stopped is made again.
    pub async fn reset_code_preparing(&self) -> Result<()> {
        self.write(move |c| {
            c.execute(
                "UPDATE code_sessions SET state = 'pending' WHERE state = 'preparing'",
                [],
            )?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(id: &str, name: &str) -> CodeEnvironment {
        CodeEnvironment {
            id: id.into(),
            name: name.into(),
            network: NetSettings::default(),
            variables: BTreeMap::from([("NODE_ENV".into(), "test".into())]),
            secrets: BTreeSet::from(["API_KEY".into()]),
            setup: "npm ci".into(),
        }
    }

    fn session(id: &str, environment: &str) -> CodeSession {
        CodeSession {
            session_id: id.into(),
            profile: "default".into(),
            repo: "acme/app".into(),
            base_branch: "main".into(),
            work_branch: "neo/ab12".into(),
            environment_id: environment.into(),
            workspace: "c_1".into(),
            state: CodeState::Ready,
            detail: String::new(),
            pr_url: None,
            updated_at: 0,
            watch: None,
        }
    }

    async fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("t.db")).unwrap();
        (dir, s)
    }

    #[tokio::test]
    async fn an_environment_is_kept_per_profile_and_checked() {
        let (_d, s) = store().await;
        s.save_code_environment("default", &env("e_1", "Node"))
            .await
            .unwrap();
        assert_eq!(
            s.code_environments("default").await.unwrap(),
            vec![env("e_1", "Node")]
        );
        assert!(s.code_environments("other").await.unwrap().is_empty());
        assert!(s.code_environment("other", "e_1").await.unwrap().is_none());
        let twin = s
            .save_code_environment("default", &env("e_2", "Node"))
            .await;
        assert!(matches!(twin, Err(StoreError::InvalidContent(m)) if m.contains("already")));
        for (k, v) in [("LD_PRELOAD", "x"), ("a b", "x"), ("OK", "a\0b")] {
            let mut e = env("e_3", "Bad");
            e.variables = BTreeMap::from([(k.into(), v.into())]);
            assert!(s.save_code_environment("default", &e).await.is_err(), "{k}");
        }
        for k in ["LD_PRELOAD", "a b", "NODE_ENV"] {
            let mut e = env("e_3", "Bad");
            e.secrets = BTreeSet::from([k.into()]);
            assert!(s.save_code_environment("default", &e).await.is_err(), "{k}");
        }
        let mut e = env("e_1", "Node 22");
        e.setup = "x".repeat(MAX_SETUP_BYTES + 1);
        assert!(s.save_code_environment("default", &e).await.is_err());
    }

    #[tokio::test]
    async fn only_the_followed_pull_requests_of_open_sessions_are_listed() {
        let (_d, s) = store().await;
        let new = crate::NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        };
        let id = s.create_session(new).await.unwrap().id;
        s.create_code_session(&session(&id.0, "e_1")).await.unwrap();
        assert!(s.code_watched().await.unwrap().is_empty());
        let mut w = CodeWatch {
            auto: true,
            known: vec!["c1".into()],
            ..CodeWatch::default()
        };
        s.set_code_watch(&id.0, &w).await.unwrap();
        let got = s.code_watched().await.unwrap();
        assert_eq!(got[0].watch.as_ref(), Some(&w));
        w.state = WatchState::Paused;
        s.set_code_watch(&id.0, &w).await.unwrap();
        assert!(s.code_watched().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_folders_to_sweep_are_those_of_ended_or_idle_sessions() {
        let (_d, s) = store().await;
        let new = || crate::NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        };
        s.save_code_environment("default", &env("e_1", "Node"))
            .await
            .unwrap();
        let live = s.create_session(new()).await.unwrap().id.0;
        s.create_code_session(&session(&live, "e_1")).await.unwrap();
        s.create_code_session(&session("gone", "e_1"))
            .await
            .unwrap();
        let ids = |v: Vec<CodeSession>| v.into_iter().map(|c| c.session_id).collect::<Vec<_>>();
        assert_eq!(ids(s.code_sessions_to_sweep(0).await.unwrap()), ["gone"]);
        s.forget_code_session("gone").await.unwrap();
        let later = now_ms() + 1000;
        assert_eq!(
            ids(s.code_sessions_to_sweep(later).await.unwrap()),
            std::slice::from_ref(&live)
        );

        assert!(
            s.delete_code_environment("default", "e_1").await.is_err(),
            "in use"
        );
        let patch = crate::SessionPatch {
            archived: Some(true),
            ..Default::default()
        };
        let id = crate::SessionId(live.clone());
        s.update_session_flags(&id, patch).await.unwrap();
        assert_eq!(
            ids(s.code_sessions_to_sweep(0).await.unwrap()),
            std::slice::from_ref(&live)
        );
        s.set_code_state(&live, CodeState::Pending, "", Some(""))
            .await
            .unwrap();
        assert!(
            s.code_sessions_to_sweep(0).await.unwrap().is_empty(),
            "nothing left"
        );
        assert!(s.delete_code_environment("default", "e_1").await.unwrap());

        s.set_code_state(&live, CodeState::Preparing, "clone", None)
            .await
            .unwrap();
        s.reset_code_preparing().await.unwrap();
        let c = s.code_session(&live).await.unwrap().unwrap();
        assert_eq!(c.state, CodeState::Pending);
    }
}
