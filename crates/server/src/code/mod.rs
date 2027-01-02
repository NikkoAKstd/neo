//! The code mode: a session tied to a repository of GitHub or GitLab, a branch and an environment.
//!
//! The working folder is a clone in a workspace of its own (`c_<id>`), made by the server before the first
//! turn and destroyed with the session (archived, deleted, or left unused with everything pushed). Clone,
//! fetch, push and pull request are done by the server ([`git`], [`forge`]): the agent asks for them with
//! [`tool::TOOL_NAME`], and no credential enters the sandbox its commands run in.
//!
//! The environment (`e_<id>`) is what stays: network, variables, set-up script, and the folder holding what
//! was installed.

pub mod forge;
pub mod git;
pub mod github;
pub mod gitlab;
pub mod issues;
pub mod pull;
pub mod review;
pub mod tool;
pub mod watch;
pub mod workspace;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_store::code_config::CodeSettings;
use neo_store::{CodeEnvironment, CodeReview, CodeSession, CodeState, SessionId, Store};
use neo_tools::client::{ToolClient, CODE_WORKSPACE_PREFIX, ENV_WORKSPACE_PREFIX};
use neo_tools::daemon::envs::EnvChoice;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::log::Logger;
use crate::roots::Roots;
use crate::secrets::Secrets;
use crate::subagents::random_hex;
use forge::{Access, Account, DeviceStep, Forge, Forges, Grant, NewPull, Repo};
use git::Scratch;
use workspace::{Changes, Workspace};

/// Environment made for a profile that has none.
const DEFAULT_ENVIRONMENT: &str = "Default";
/// Lists of repositories and accounts asked again after this long.
const FRESH: Duration = Duration::from_secs(60);
/// Longest a set-up script may run (the daemon's limit for one command).
const SETUP_TIMEOUT: Duration = Duration::from_secs(300);
/// Pause between two passes of the clean-up.
const SWEEP_EVERY: Duration = Duration::from_secs(1800);
/// Fewest characters of a secret variable.
const MIN_SECRET: usize = 8;
/// A sign-in that ends is renewed this long before.
const RENEW_BEFORE: i64 = 600;

/// How the vault entries that hold the sign-ins begin.
fn sign_in_prefix(forge: Forge) -> &'static str {
    match forge {
        Forge::GitHub => "CODE_GITHUB_",
        Forge::GitLab => "CODE_GITLAB_",
    }
}

/// How those that hold what renews them begin: `<end, seconds since 1970> <refresh token>`.
const RENEWAL_PREFIX: &str = "CODE_RENEWAL_";

/// Start of the refusal to destroy work that was not pushed: the clients recognise it and ask.
pub const UNPUSHED: &str = "unpushed work: ";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct SignIn {
    device: String,
    interval: Duration,
    next: Instant,
    expires: Instant,
}

const ABLE_KEPT: Duration = Duration::from_secs(600);
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

type Cached<T> = Mutex<HashMap<String, (Instant, T)>>;

neo_core::veiled! {
    pub struct CodeMode(CodeParts);
}

/// The fields of [`CodeMode`], used through it.
pub struct CodeParts {
    store: Store,
    /// For `enterprise.shared_token_access`.
    config: neo_store::config::Config,
    settings: CodeSettings,
    /// `tools.network`: the environments only narrow it.
    network: NetSettings,
    secrets: Arc<Secrets>,
    client: Arc<ToolClient>,
    roots: Arc<Roots>,
    forges: Forges,
    scratch: PathBuf,
    log: Logger,
    /// One operation at a time on the folder of a session.
    busy: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    repos: Cached<Vec<Repo>>,
    accounts: Cached<Account>,
    sign_ins: Mutex<HashMap<(Forge, String), SignIn>>,
    /// One renewal at a time: a refresh token serves once.
    renewing: tokio::sync::Mutex<()>,
    /// Repository and work branch of the sessions seen, for the approval cards.
    names: Mutex<HashMap<String, (String, String)>>,
    /// One writer at a time of the follow-up of the pull requests ([`watch`]).
    watching: tokio::sync::Mutex<()>,
    /// A webhook of the forge, or the person, asks for a look now ([`issues`], [`watch`]).
    wake_issues: tokio::sync::Notify,
    wake_pulls: tokio::sync::Notify,
    /// `cron.hooks`: whether addresses may be called, and under which public name.
    hooks: neo_store::config::CronHookSettings,
    home: PathBuf,
    /// The changes of the pull requests under review, by repository and commit ([`review`]).
    files: Cached<Arc<Vec<review::FilePatch>>>,
    /// When the tool daemon was last seen able to do the local work ([`CodeMode::check`]).
    able: Mutex<Option<Instant>>,
}

/// What a new code session is made from.
#[derive(Debug, Clone)]
pub struct Start {
    pub repo: Repo,
    pub base: String,
    pub work: String,
    pub environment: CodeEnvironment,
    /// The pull request of someone else to review: `base` is its target.
    pub review: Option<CodeReview>,
}

#[derive(Debug, Clone, Default)]
pub struct PullRequest {
    pub title: String,
    pub body: String,
    pub draft: bool,
}

impl CodeMode {
    pub fn new(
        store: Store,
        config: &neo_store::config::Config,
        secrets: Arc<Secrets>,
        client: Arc<ToolClient>,
        roots: Arc<Roots>,
    ) -> CodeMode {
        let c = &config.code;
        CodeMode::veil(CodeParts {
            store,
            config: config.clone(),
            network: config.tools.network.clone(),
            secrets,
            client,
            roots,
            forges: Forges::new(c),
            settings: c.clone(),
            scratch: config.data_dir.join("code-tmp"),
            log: Logger::stderr(),
            busy: Mutex::default(),
            repos: Mutex::default(),
            accounts: Mutex::default(),
            sign_ins: Mutex::default(),
            renewing: Default::default(),
            names: Mutex::default(),
            watching: Default::default(),
            wake_issues: Default::default(),
            wake_pulls: Default::default(),
            able: Mutex::default(),
            files: Mutex::default(),
            hooks: config.cron.hooks.clone(),
            home: config.data_dir.clone(),
        })
    }

    // ------------------------------------------------------------------ the account

    /// The key under which a sign-in made from the terminal of the server is kept: no user has it.
    pub const TERMINAL: &'static str = "\u{0}terminal";

    fn digest(of: &str) -> String {
        let h = Sha256::digest(of.as_bytes());
        h[..12].iter().map(|b| format!("{b:02X}")).collect()
    }

    fn sign_in_name(forge: Forge, login: &str) -> String {
        format!("{}{}", sign_in_prefix(forge), Self::digest(login))
    }

    /// The entry that renews the sign-in kept under `name`.
    fn renewal_name(name: &str) -> String {
        format!("{RENEWAL_PREFIX}{}", Self::digest(name))
    }

    fn token_names(&self, forge: Forge) -> Vec<&str> {
        match forge {
            Forge::GitHub => self.settings.token_names(),
            Forge::GitLab => self.settings.gitlab_token_names(),
        }
    }

    fn client_id(&self, forge: Forge) -> &str {
        match forge {
            Forge::GitHub => &self.settings.client_id,
            Forge::GitLab => &self.settings.gitlab.client_id,
        }
    }

    /// The vault entry of this user's sign-in, if there is one. `None` as a login is the terminal of the
    /// server's administrator: the sign-in made there, else the only one there is.
    fn sign_in_entry(&self, login: Option<&str>, forge: Forge) -> Option<String> {
        let names = self.secrets.vault.names();
        let own = Self::sign_in_name(forge, login.unwrap_or(Self::TERMINAL));
        if names.contains(&own) || login.is_some() {
            return Some(own).filter(|n| names.contains(n));
        }
        let mut all = names
            .into_iter()
            .filter(|n| n.starts_with(sign_in_prefix(forge)));
        all.next().filter(|_| all.next().is_none())
    }

    /// The access of this user to a forge, and where it comes from: their own sign-in, else the shared
    /// secret. `Ok(None)`: there is none.
    async fn access(
        &self,
        login: Option<&str>,
        forge: Forge,
    ) -> Result<Option<(Access, &'static str)>, String> {
        let of = |token: String| Access { forge, token };
        if let Some(entry) = self.sign_in_entry(login, forge) {
            if let Some(token) = self.signed_in(forge, &entry).await? {
                return Ok(Some((of(token), "sign_in")));
            }
        }
        if !self.may_share_token(login).await {
            return Ok(None);
        }
        Ok(self
            .token_names(forge)
            .into_iter()
            .find_map(|n| self.secrets.resolve(n))
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .map(|t| (of(t), "secret")))
    }

    /// `login` may use the token of the server (`enterprise.shared_token_access`); `None`: the terminal.
    async fn may_share_token(&self, login: Option<&str>) -> bool {
        match login {
            Some(l) => crate::governance::may_use_shared_token(&self.store, &self.config, l).await,
            None => true,
        }
    }

    /// The token of a sign-in, renewed when it is about to end.
    async fn signed_in(&self, forge: Forge, entry: &str) -> Result<Option<String>, String> {
        let vault = &self.secrets.vault;
        let read = || vault.get(entry).filter(|t| !t.trim().is_empty());
        let renewal = Self::renewal_name(entry);
        let ends = || {
            let v = vault.get(&renewal)?;
            let (end, refresh) = v.split_once(' ')?;
            Some((end.parse::<i64>().ok()?, refresh.to_owned()))
        };
        let now = crate::clock::now_secs_f64() as i64;
        let due = |e: &Option<(i64, String)>| e.as_ref().is_some_and(|e| e.0 - RENEW_BEFORE <= now);
        if !due(&ends()) {
            return Ok(read());
        }
        let _one = self.renewing.lock().await;
        // Another request may have just done it.
        let (token, end) = (read(), ends());
        let Some((end, refresh)) = end.filter(|e| due(&Some(e.clone()))) else {
            return Ok(token);
        };
        match self
            .forges
            .renew(forge, self.client_id(forge), &refresh)
            .await
        {
            Ok(Some(g)) => {
                let new = g.token.clone();
                self.keep_sign_in(entry, &g)?;
                Ok(Some(new))
            }
            // The terminal and the server share the vault: the other one may have been faster.
            Ok(None) if ends().is_some_and(|e| e.1 != refresh) => Ok(read()),
            Ok(None) => Err(format!(
                "the sign-in with {} has ended: sign in again",
                forge.label()
            )),
            // Not reached: the token still serves until its end.
            Err(_) if end > now => Ok(token),
            Err(e) => Err(e),
        }
    }

    fn keep_sign_in(&self, entry: &str, g: &Grant) -> Result<(), String> {
        let vault = &self.secrets.vault;
        let renewal = Self::renewal_name(entry);
        let lost = |e: String| format!("the sign-in cannot be kept: {e}");
        match &g.renewal {
            // First: without it, the token would be lost at its end.
            Some((refresh, lasts)) => {
                let end = crate::clock::now_secs_f64() as u64 + lasts;
                vault
                    .set(&renewal, &format!("{end} {refresh}"))
                    .map_err(|e| lost(e.to_string()))?;
            }
            None => {
                let _ = vault.remove(&renewal);
            }
        }
        vault
            .set(entry, &g.token)
            .map_err(|e| lost(e.to_string()))?;
        self.secrets.invalidate();
        Ok(())
    }

    async fn need_access(&self, login: Option<&str>, forge: Forge) -> Result<Access, String> {
        if let Some((a, _)) = self.access(login, forge).await? {
            return Ok(a);
        }
        let (name, names) = (forge.label(), self.token_names(forge).join(" or "));
        Err(match self.may_share_token(login).await {
            true => format!("no {name} access: sign in with {name}, or set the secret {names}"),
            false => format!(
                "no {name} access: the server's token is not yours to use, sign in with {name}"
            ),
        })
    }

    /// `login`'s OWN sign-in with `github` or `gitlab`, renewed if needed: never the token of the server.
    pub async fn own_token(&self, login: &str, forge: &str) -> Result<String, String> {
        let forge = match forge {
            "gitlab" => Forge::GitLab,
            _ => Forge::GitHub,
        };
        let token = match self.sign_in_entry(Some(login), forge) {
            Some(entry) => self.signed_in(forge, &entry).await?,
            None => None,
        };
        token.ok_or_else(|| {
            let name = forge.label();
            format!("you are not signed in with {name}: sign in on the Code page, then try again")
        })
    }

    /// The name and address `login` commits with on `forge`, as Code mode writes them.
    pub async fn own_author(&self, login: &str, forge: &str) -> Option<(String, String)> {
        let token = self.own_token(login, forge).await.ok()?;
        let forge = match forge {
            "gitlab" => Forge::GitLab,
            _ => Forge::GitHub,
        };
        let account = self.account(&Access { forge, token }).await.ok()?;
        Some((account.name, account.email))
    }

    /// The access of the owner of a session to its repository.
    async fn access_of(&self, row: &CodeSession) -> Result<Access, String> {
        let login = self.login_of(&row.session_id).await;
        self.need_access(login.as_deref(), forge::split(&row.repo).0)
            .await
    }

    async fn account(&self, a: &Access) -> Result<Account, String> {
        let key = Self::sign_in_name(a.forge, &a.token);
        if let Some((at, a)) = lock(&self.accounts).get(&key) {
            if at.elapsed() < FRESH * 10 {
                return Ok(a.clone());
            }
        }
        let account = self.forges.account(a).await?;
        let mut m = lock(&self.accounts);
        if m.len() > 64 {
            m.clear();
        }
        m.insert(key, (Instant::now(), account.clone()));
        Ok(account)
    }

    /// Can the tool daemon unpack a repository? A yes is kept for a while, a no is asked again.
    pub async fn check(&self) -> Result<(), String> {
        if lock(&self.able).is_some_and(|t| t.elapsed() < ABLE_KEPT) {
            return Ok(());
        }
        let ws = self.workspace("doctor");
        match tokio::time::timeout(CHECK_TIMEOUT, ws.check()).await {
            Ok(done) => done?,
            Err(_) => return Err("the tool daemon did not answer in time".into()),
        }
        *lock(&self.able) = Some(Instant::now());
        Ok(())
    }

    /// What the screen needs before anything: for each forge, is there an access, whose, and can one sign in.
    pub async fn overview(&self, login: Option<&str>) -> Value {
        let (github, gitlab, able) = tokio::join!(
            self.forge_state(login, Forge::GitHub),
            self.forge_state(login, Forge::GitLab),
            self.check()
        );
        json!({
            "enabled": true,
            "git": git::available(),
            "tools_refused": able.err(),
            "secrets_refused": self.secrets.environment_refusal(),
            "branch_prefix": self.settings.branch_prefix,
            "forges": [github, gitlab],
        })
    }

    /// The forges this user has an access to; one whose sign-in has ended is there too, the try says why.
    pub async fn reachable(&self, login: Option<&str>) -> Vec<Forge> {
        let mut out = Vec::new();
        for f in Forge::ALL {
            if !matches!(self.access(login, f).await, Ok(None)) {
                out.push(f);
            }
        }
        out
    }

    /// Asks the forge now, past what is remembered: whose access it is, and how many repositories it opens.
    pub async fn try_access(
        &self,
        login: Option<&str>,
        forge: Forge,
    ) -> Result<(String, usize), String> {
        let a = self.need_access(login, forge).await?;
        let (who, repos) = tokio::join!(self.forges.account(&a), self.forges.repos(&a));
        Ok((who?.login, repos?.len()))
    }

    /// Nothing is asked of a forge nobody has an access to.
    async fn forge_state(&self, login: Option<&str>, forge: Forge) -> Value {
        let (from, account, error) = match self.access(login, forge).await {
            Ok(Some((a, from))) => match self.account(&a).await {
                Ok(who) => (Some(from), Some(who.login), None),
                Err(e) => (Some(from), None, Some(e)),
            },
            Ok(None) => (None, None, None),
            Err(e) => (Some("sign_in"), None, Some(e)),
        };
        json!({
            "forge": forge.as_str(),
            "access": from,
            "account": account,
            "error": error,
            "can_sign_in": !self.client_id(forge).is_empty() && self.secrets.vault.is_available(),
            "secret_names": self.token_names(forge),
            "web_url": self.forges.web(forge),
        })
    }

    /// Starts the device flow: the user types `user_code` at `url`.
    pub async fn sign_in(&self, login: &str, forge: Forge) -> Result<Value, String> {
        if self.client_id(forge).is_empty() {
            return Err(match forge {
                Forge::GitHub => "signing in with GitHub is not set up (code.client_id)",
                Forge::GitLab => "signing in with GitLab is not set up (code.gitlab.client_id)",
            }
            .into());
        }
        if let Some(why) = self.secrets.vault.unavailable_reason() {
            return Err(format!("the sign-in cannot be kept: {why}"));
        }
        let d = self
            .forges
            .device_start(forge, self.client_id(forge))
            .await?;
        let interval = Duration::from_secs(d.interval);
        let now = Instant::now();
        let mut m = lock(&self.sign_ins);
        m.retain(|_, s| s.expires > now);
        m.insert(
            (forge, login.to_owned()),
            SignIn {
                device: d.device,
                interval,
                next: now + interval,
                expires: now + Duration::from_secs(d.expires_in),
            },
        );
        Ok(
            json!({"user_code": d.user, "url": d.url, "interval": d.interval, "expires_in": d.expires_in}),
        )
    }

    /// `done: false` while the user has not finished there.
    pub async fn sign_in_poll(&self, login: &str, forge: Forge) -> Result<Value, String> {
        let key = (forge, login.to_owned());
        let device = {
            let mut m = lock(&self.sign_ins);
            let now = Instant::now();
            let s = m
                .get_mut(&key)
                .filter(|s| s.expires > now)
                .ok_or("the code expired: start again")?;
            // A client that asks too often is refused: the pace is kept here.
            if s.next > now {
                return Ok(json!({"done": false}));
            }
            s.next = now + s.interval;
            s.device.clone()
        };
        let step = self
            .forges
            .device_poll(forge, self.client_id(forge), &device)
            .await;
        match step {
            Ok(DeviceStep::Wait) => Ok(json!({"done": false})),
            Ok(DeviceStep::SlowDown) => {
                if let Some(s) = lock(&self.sign_ins).get_mut(&key) {
                    s.interval += Duration::from_secs(5);
                    s.next = Instant::now() + s.interval;
                }
                Ok(json!({"done": false}))
            }
            Ok(DeviceStep::Done(g)) => {
                lock(&self.sign_ins).remove(&key);
                let token = g.token.clone();
                let account = self.forges.account(&Access { forge, token }).await?;
                self.keep_sign_in(&Self::sign_in_name(forge, login), &g)?;
                Ok(json!({"done": true, "account": account.login}))
            }
            Err(e) => {
                lock(&self.sign_ins).remove(&key);
                Err(e)
            }
        }
    }

    pub fn sign_out(&self, login: &str, forge: Forge) -> Result<bool, String> {
        Self::forget_sign_in(&self.secrets, login, forge)
    }

    /// Removes a sign-in from the vault without asking the forge, whether or not the code mode is on.
    pub fn has_sign_in(secrets: &Secrets, login: &str, forge: Forge) -> bool {
        secrets
            .vault
            .names()
            .contains(&Self::sign_in_name(forge, login))
    }

    pub fn forget_sign_in(secrets: &Secrets, login: &str, forge: Forge) -> Result<bool, String> {
        let entry = Self::sign_in_name(forge, login);
        let vault = &secrets.vault;
        // Nothing kept: nothing to write, and no vault is needed for that.
        if !vault.names().contains(&entry) {
            return Ok(false);
        }
        let _ = vault.remove(&Self::renewal_name(&entry));
        let gone = vault.remove(&entry).map_err(|e| e.to_string())?;
        secrets.invalidate();
        Ok(gone)
    }

    // ------------------------------------------------------------------ what one chooses

    /// The repositories whose name contains `query`, those of every forge there is an access to; a full
    /// name is asked for even when it is not in the list (a public repository). A forge that does not
    /// answer leaves the others: [`CodeMode::overview`] says why.
    pub async fn repos(&self, login: Option<&str>, query: &str) -> Result<Vec<Repo>, String> {
        let (github, gitlab) = tokio::join!(
            self.repos_of(login, Forge::GitHub, query),
            self.repos_of(login, Forge::GitLab, query)
        );
        let (mut out, mut any, mut error) = (Vec::new(), false, None);
        for r in [github, gitlab] {
            match r {
                Ok(Some(l)) => {
                    any = true;
                    out.extend(l);
                }
                Ok(None) => {}
                Err(e) => error = error.or(Some(e)),
            }
        }
        match error {
            Some(e) if !any => Err(e),
            None if !any => {
                let names: Vec<&str> = Forge::ALL
                    .into_iter()
                    .flat_map(|f| self.token_names(f))
                    .collect();
                Err(format!(
                    "no access to GitHub or GitLab: sign in, or set the secret {}",
                    names.join(" or ")
                ))
            }
            _ => Ok(out),
        }
    }

    /// `None`: no access to this forge.
    async fn repos_of(
        &self,
        login: Option<&str>,
        forge: Forge,
        query: &str,
    ) -> Result<Option<Vec<Repo>>, String> {
        let Some((a, _)) = self.access(login, forge).await? else {
            return Ok(None);
        };
        let key = Self::sign_in_name(forge, &a.token);
        let known = lock(&self.repos)
            .get(&key)
            .filter(|(at, _)| at.elapsed() < FRESH)
            .map(|(_, l)| l.clone());
        let all = match known {
            Some(l) => l,
            None => {
                let l = self.forges.repos(&a).await?;
                let mut m = lock(&self.repos);
                if m.len() > 64 {
                    m.clear();
                }
                m.insert(key, (Instant::now(), l.clone()));
                l
            }
        };
        let query = query.trim();
        let q = query.to_lowercase();
        let mut found: Vec<Repo> = all
            .into_iter()
            .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q))
            .collect();
        // `group/app` may be on either.
        let full = match forge {
            Forge::GitLab if !query.contains(':') => forge::of_gitlab(query),
            _ => query.to_owned(),
        };
        if forge::split(&full).0 == forge
            && forge::valid_repo(&full)
            && !found.iter().any(|r| r.name.eq_ignore_ascii_case(&full))
        {
            found.extend(self.forges.repo(&a, &full).await?);
        }
        Ok(Some(found))
    }

    async fn find_repo(&self, a: &Access, name: &str) -> Result<Repo, String> {
        if !forge::valid_repo(name) {
            return Err(match a.forge {
                Forge::GitHub => "a repository is written owner/name",
                Forge::GitLab => "a repository of GitLab is written gitlab:group/name",
            }
            .into());
        }
        self.forges.repo(a, name).await?.ok_or_else(|| {
            format!(
                "{} does not exist, or the token cannot see it",
                forge::split(name).1
            )
        })
    }

    /// `(branches and whether each is protected, default branch)`, the default one first.
    pub async fn branches(
        &self,
        login: Option<&str>,
        repo: &str,
        query: &str,
    ) -> Result<(Vec<(String, bool)>, String), String> {
        let a = self.need_access(login, forge::split(repo).0).await?;
        let r = self.find_repo(&a, repo).await?;
        let mut list = self.forges.branches(&a, &r.name, query.trim()).await?;
        if let Some(i) = list.iter().position(|b| b.0 == r.default_branch) {
            let d = list.remove(i);
            list.insert(0, d);
        }
        Ok((list, r.default_branch))
    }

    /// Checks a choice, and decides the branch the agent will push to: a new one when the chosen
    /// branch is the repository's default or a protected one, that branch itself otherwise.
    pub async fn start(
        &self,
        login: Option<&str>,
        profile: &str,
        repo: &str,
        branch: Option<&str>,
        environment: Option<&str>,
    ) -> Result<Start, String> {
        if !git::available() {
            return Err("git is not installed on the server".into());
        }
        let a = self.need_access(login, forge::split(repo).0).await?;
        let repo = self.find_repo(&a, repo).await?;
        let base = branch.unwrap_or(&repo.default_branch).to_owned();
        if !forge::valid_branch(&base) {
            return Err("this branch name is not valid".into());
        }
        let protected = self
            .forges
            .branch_protected(&a, &repo.name, &base)
            .await?
            .ok_or_else(|| format!("{} has no branch {base}", forge::split(&repo.name).1))?;
        let work = if protected || base == repo.default_branch {
            format!("{}{}", self.settings.branch_prefix, random_hex(3))
        } else {
            base.clone()
        };
        let environment = self.environment(profile, environment.unwrap_or("")).await?;
        Ok(Start {
            repo,
            base,
            work,
            environment,
            review: None,
        })
    }

    // ------------------------------------------------------------------ environments

    /// The environments of a profile: at least one.
    pub async fn environments(&self, profile: &str) -> Result<Vec<CodeEnvironment>, String> {
        let list = self.store.code_environments(profile).await.map_err(said)?;
        if !list.is_empty() {
            return Ok(list);
        }
        let e = CodeEnvironment {
            id: new_environment_id(),
            name: DEFAULT_ENVIRONMENT.into(),
            network: NetSettings::default(),
            variables: Default::default(),
            secrets: Default::default(),
            setup: String::new(),
        };
        self.store
            .save_code_environment(profile, &e)
            .await
            .map_err(said)?;
        Ok(vec![e])
    }

    /// The environment `id`, or the one used last when there is none by that id.
    async fn environment(&self, profile: &str, id: &str) -> Result<CodeEnvironment, String> {
        if let Some(e) = self
            .store
            .code_environment(profile, id)
            .await
            .map_err(said)?
        {
            return Ok(e);
        }
        self.environments(profile)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| "no environment".into())
    }

    /// `secrets`: the secret variables it has from now on, each with its value, or `None` to keep the one
    /// it has; `None` altogether: they do not change. (`e.secrets` is not read.)
    pub async fn save_environment(
        &self,
        profile: &str,
        mut e: CodeEnvironment,
        secrets: Option<BTreeMap<String, Option<String>>>,
    ) -> Result<CodeEnvironment, String> {
        let before = if e.id.is_empty() {
            e.id = new_environment_id();
            Default::default()
        } else {
            let old = self.store.code_environment(profile, &e.id).await;
            let old = old.map_err(said)?;
            old.ok_or("this environment does not exist any more")?
                .secrets
        };
        e.name = e.name.trim().to_owned();
        e.setup = e.setup.replace("\r\n", "\n");
        let secrets = secrets.unwrap_or_else(|| before.iter().map(|n| (n.clone(), None)).collect());
        e.secrets = secrets.keys().cloned().collect();
        e.check().map_err(said)?;
        let new: Vec<(&String, &String)> = secrets
            .iter()
            .filter_map(|(n, v)| Some((n, v.as_ref()?)))
            .collect();
        for (n, v) in &secrets {
            match v {
                None if !before.contains(n) => return Err(format!("{n} has no value")),
                // A shorter one is not masked: it could be any word.
                Some(v) if v.chars().count() < MIN_SECRET => {
                    return Err(format!(
                    "{n} is too short to be hidden: a secret has at least {MIN_SECRET} characters"
                ))
                }
                _ => {}
            }
        }
        if !new.is_empty() {
            if let Some(why) = self.secrets.environment_refusal() {
                return Err(format!("secrets cannot be kept: {why}"));
            }
        }
        for (n, v) in new {
            self.secrets.set_of_environment(&e.id, n, v)?;
        }
        self.store
            .save_code_environment(profile, &e)
            .await
            .map_err(|err| {
                self.secrets.forget_of_environment(&e.id, &before);
                said(err)
            })?;
        self.secrets.forget_of_environment(&e.id, &e.secrets);
        Ok(e)
    }

    pub async fn delete_environment(&self, profile: &str, id: &str) -> Result<bool, String> {
        let gone = self
            .store
            .delete_code_environment(profile, id)
            .await
            .map_err(said)?;
        if gone {
            self.secrets.forget_of_environment(id, &Default::default());
        }
        if gone && id.starts_with(ENV_WORKSPACE_PREFIX) {
            if let Err(e) = self.client.workspace_drop_on(profile, id).await {
                self.log
                    .warn(&format!("files of a deleted environment not removed ({e})"));
            }
        }
        Ok(gone)
    }

    // ------------------------------------------------------------------ the folder of a session

    /// Records the session and starts making its folder.
    pub async fn open(
        self: &Arc<Self>,
        session: &str,
        profile: &str,
        s: &Start,
    ) -> Result<(), String> {
        if let Some(r) = &s.review {
            let r = CodeReview {
                session_id: session.to_owned(),
                ..r.clone()
            };
            self.store.save_code_review(&r).await.map_err(said)?;
        }
        let reviewed = s.review.as_ref().map(|r| r.number);
        self.store
            .create_code_session(&CodeSession {
                session_id: session.to_owned(),
                profile: profile.to_owned(),
                repo: s.repo.name.clone(),
                base_branch: s.base.clone(),
                work_branch: s.work.clone(),
                environment_id: s.environment.id.clone(),
                workspace: String::new(),
                state: CodeState::Pending,
                detail: String::new(),
                pr_url: reviewed.map(|n| self.forges.pull_url(&s.repo.name, n)),
                updated_at: 0,
                watch: None,
            })
            .await
            .map_err(said)?;
        let (me, id) = (self.clone(), session.to_owned());
        tokio::spawn(async move {
            // A failure is kept with the session, which shows it.
            let _ = me.ensure(&id).await;
        });
        Ok(())
    }

    fn turn_of(&self, session: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut m = lock(&self.busy);
        m.retain(|_, l| Arc::strong_count(l) > 1);
        m.entry(session.to_owned()).or_default().clone()
    }

    async fn row(&self, session: &str) -> Result<CodeSession, String> {
        self.store
            .code_session(session)
            .await
            .map_err(said)?
            .ok_or_else(|| "this is not a code session".into())
    }

    fn workspace<'a>(&'a self, session: &'a str) -> Workspace<'a> {
        Workspace {
            client: &self.client,
            session,
        }
    }

    async fn login_of(&self, session: &str) -> Option<String> {
        self.store
            .session_owner(&SessionId(session.to_owned()))
            .await
            .ok()
            .flatten()
    }

    async fn scratch(&self, row: &CodeSession) -> Result<Scratch, String> {
        let access = self.access_of(row).await?;
        Scratch::new(
            &self.scratch,
            self.forges.clone_url(&row.repo),
            &access,
            Duration::from_secs(self.settings.git_timeout_s),
        )
        .await
    }

    /// Makes sure the folder of a code session is there, making it if needed. Does nothing for any
    /// other session.
    pub async fn ensure(&self, session: &str) -> Result<(), String> {
        let Some(row) = self.store.code_session(session).await.map_err(said)? else {
            return Ok(());
        };
        {
            let mut m = lock(&self.names);
            if m.len() > 4096 {
                m.clear();
            }
            m.insert(
                session.to_owned(),
                (row.repo.clone(), row.work_branch.clone()),
            );
        }
        let environment = self.environment(&row.profile, &row.environment_id).await?;
        self.roots
            .set_code_net(session, Some(environment.network.clone()));
        if row.state == CodeState::Ready {
            return Ok(());
        }
        let turn = self.turn_of(session);
        let _one = turn.lock().await;
        let row = self.row(session).await?;
        match row.state {
            CodeState::Ready => return Ok(()),
            CodeState::Dropping => return Err("this session was deleted".into()),
            _ => {}
        }
        let done = self.make(&row, &environment).await;
        let (state, detail) = match &done {
            Ok(warning) => (CodeState::Ready, warning.as_str()),
            Err(e) => (CodeState::Failed, e.as_str()),
        };
        self.store
            .set_code_state(session, state, &self.secrets.redact(detail), None)
            .await
            .map_err(said)?;
        done.map(drop)
    }

    /// [`CodeMode::ensure`], which goes on to its end even if the caller stops waiting.
    pub async fn ensure_whole(self: Arc<Self>, session: &str) -> Result<(), String> {
        let id = session.to_owned();
        tokio::spawn(async move { self.ensure(&id).await })
            .await
            .unwrap_or_else(|_| Err("internal error".into()))
    }

    /// `to`, a branch of the conversation `from`, works on the same choice, in a clone of its own.
    pub async fn fork(&self, from: &str, to: &str) {
        if let Ok(Some(row)) = self.store.code_session(from).await {
            // Its own draft, with nothing in it: the same remark must not be sent twice.
            let review = self.review_of(from).await.ok().flatten();
            if let Some(r) = &review {
                let r = CodeReview {
                    session_id: to.to_owned(),
                    summary: String::new(),
                    comments: Vec::new(),
                    sent_at: 0,
                    ..r.clone()
                };
                let _ = self.store.save_code_review(&r).await;
            }
            let pr_url = row.pr_url.clone().filter(|_| review.is_some());
            let _ = self
                .store
                .create_code_session(&CodeSession {
                    session_id: to.to_owned(),
                    workspace: String::new(),
                    state: CodeState::Pending,
                    detail: String::new(),
                    pr_url,
                    watch: None,
                    ..row
                })
                .await;
        }
    }

    /// The clone, then the set-up script. `Ok`: what the script complained about, if it failed.
    async fn make(&self, row: &CodeSession, env: &CodeEnvironment) -> Result<String, String> {
        let session = row.session_id.as_str();
        self.drop_workspace(row).await;
        let key = format!("{CODE_WORKSPACE_PREFIX}{}", random_hex(8));
        self.store
            .set_code_state(session, CodeState::Preparing, "clone", Some(&key))
            .await
            .map_err(said)?;
        self.workspace(session).check().await?;
        let from = self.scratch(row).await?;
        let (base, work) = (row.base_branch.as_str(), row.work_branch.as_str());
        let review = self.review_of(session).await?;
        let heads = from.heads(&[base, work]).await?;
        if !heads.contains_key(base) {
            return Err(format!(
                "{} has no branch {base} any more",
                forge::split(&row.repo).1
            ));
        }
        if let Some(r) = review {
            return self.make_review(row, r, from).await.map(|()| String::new());
        }
        // A session taken up again: its branch was pushed before the folder went.
        let resumed = heads.contains_key(work);
        let mut wanted = vec![base];
        if resumed && work != base {
            wanted.push(work);
        }
        from.fetch(&wanted, self.settings.clone_depth).await?;
        let account = match self.access_of(row).await {
            Ok(a) => self.account(&a).await.ok(),
            Err(_) => None,
        };
        let author = account
            .as_ref()
            .map(|a| (a.name.as_str(), a.email.as_str()));
        let ws = self.workspace(session);
        ws.unpack(
            &from,
            &self.forges.clone_url(&row.repo),
            base,
            work,
            resumed,
            author,
        )
        .await?;
        drop(from);
        if env.setup.trim().is_empty() {
            return Ok(String::new());
        }
        self.store
            .set_code_state(session, CodeState::Preparing, "setup", None)
            .await
            .map_err(said)?;
        // The policy of the session's profile, narrowed by the environment.
        let net = neo_tools::proxy::RootsView::net_for(&*self.roots, session)
            .unwrap_or_else(|| self.network.meet(&env.network));
        let choice = environment_choice(env, self.secrets.of_environment(env)).to_value();
        Ok(ws
            .setup(&env.setup, &net, choice, SETUP_TIMEOUT)
            .await
            .err()
            .unwrap_or_default())
    }

    /// `false`: the daemon was not there to do it.
    async fn drop_workspace(&self, row: &CodeSession) -> bool {
        if row.workspace.is_empty() {
            return true;
        }
        if !matches!(self.review_of(&row.session_id).await, Ok(None)) {
            let home = review_home(&row.workspace);
            let _ = self.client.workspace_drop_on(&row.profile, &home).await;
        }
        match self
            .client
            .workspace_drop_on(&row.profile, &row.workspace)
            .await
        {
            Ok(()) => true,
            Err(e) => {
                self.log
                    .warn(&format!("folder of a code session not removed yet ({e})"));
                false
            }
        }
    }

    /// Where the session stands; `changes`: also read its folder.
    pub async fn state(&self, session: &str, changes: bool) -> Result<Option<Value>, String> {
        let Some(row) = self.store.code_session(session).await.map_err(said)? else {
            return Ok(None);
        };
        let env = self.environment(&row.profile, &row.environment_id).await?;
        let mut v = json!({
            "repo": row.repo,
            "base_branch": row.base_branch,
            "work_branch": row.work_branch,
            "environment": {"id": env.id, "name": env.name},
            "state": row.state.as_str(),
            "detail": row.detail,
            "pr_url": row.pr_url,
            "repo_url": self.forges.repo_url(&row.repo),
            "can_watch": self.settings.watch.enabled,
            "watch": self.watch_state(&row),
        });
        if let Ok(Some(i)) = self.store.code_issue_of(session).await {
            v["issue"] = json!({
                "number": i.number,
                "url": self.forges.issue_url(&i.repo, i.number),
            });
        }
        if let Some(r) = self.review_of(session).await? {
            v["review"] = review::json_of(&r, false);
            v["can_watch"] = json!(false);
        }
        if changes && row.state == CodeState::Ready {
            match self.changes(&row).await {
                Ok(c) => v["changes"] = c.json(),
                Err(e) => v["changes_error"] = json!(e),
            }
        }
        Ok(Some(v))
    }

    async fn changes(&self, row: &CodeSession) -> Result<Changes, String> {
        self.workspace(&row.session_id)
            .changes(&row.base_branch, &row.work_branch)
            .await
    }

    async fn ready(&self, session: &str) -> Result<CodeSession, String> {
        self.ensure(session).await?;
        self.row(session).await
    }

    pub async fn diff(&self, session: &str, path: &str) -> Result<String, String> {
        if path.is_empty() || path.len() > 1024 || path.chars().any(char::is_control) {
            return Err("invalid path".into());
        }
        let row = self.row(session).await?;
        if row.state != CodeState::Ready {
            return Err("the working folder is not there".into());
        }
        self.workspace(session).diff(&row.base_branch, path).await
    }

    /// Pushes the commits of the work branch. `message`: first commit what is not committed.
    pub async fn push(&self, session: &str, message: Option<&str>) -> Result<String, String> {
        self.not_in_review(session).await?;
        let row = self.ready(session).await?;
        let turn = self.turn_of(session);
        let _one = turn.lock().await;
        self.push_locked(&row, message).await
    }

    async fn push_locked(
        &self,
        row: &CodeSession,
        message: Option<&str>,
    ) -> Result<String, String> {
        let ws = self.workspace(&row.session_id);
        let work = row.work_branch.as_str();
        if let Some(m) = message.map(str::trim).filter(|m| !m.is_empty()) {
            ws.commit_all(work, m).await?;
        }
        let from = self.scratch(row).await?;
        let file = from.path().join("work.bundle");
        let Some(p) = ws.bundle(work, &file).await? else {
            let on = forge::split(&row.repo).0.label();
            return Ok(format!("nothing to push: {work} is up to date on {on}"));
        };
        from.import(&file, work).await?;
        // The agent does not see the values: it could commit one without knowing.
        let env = self.environment(&row.profile, &row.environment_id).await?;
        let hidden = self.secrets.of_environment(&env);
        if let Some(path) = from.holding(work, &hidden).await? {
            return Err(format!(
                "not pushed: {path} holds a secret of the environment; take it out of the commits first"
            ));
        }
        let expected = p.rewritten.then_some(p.remote.as_deref()).flatten();
        from.push(work, expected).await?;
        ws.pushed(work, &p.tip).await?;
        Ok(format!(
            "{} commit(s) pushed to {work} on {}{}",
            p.commits,
            forge::shown(&row.repo),
            if p.rewritten {
                " (the rewritten branch replaces the old one)"
            } else {
                ""
            }
        ))
    }

    /// Brings what is new there.
    pub async fn fetch(&self, session: &str) -> Result<String, String> {
        let row = self.ready(session).await?;
        if let Some(r) = self.review_of(session).await? {
            return self.fetch_review(&row, r).await;
        }
        let turn = self.turn_of(session);
        let _one = turn.lock().await;
        let (base, work) = (row.base_branch.as_str(), row.work_branch.as_str());
        let from = self.scratch(&row).await?;
        let heads = from.heads(&[base, work]).await?;
        let mut wanted: Vec<&str> = vec![base, work];
        wanted.dedup();
        wanted.retain(|b| heads.contains_key(*b));
        if wanted.is_empty() {
            return Err(format!(
                "neither branch is on {} any more",
                forge::split(&row.repo).0.label()
            ));
        }
        from.fetch(&wanted, self.settings.clone_depth).await?;
        self.workspace(session).update(&from, base, work).await
    }

    /// Pushes, then opens the pull request (or finds the one already open): its address.
    pub async fn pull_request(
        &self,
        session: &str,
        pr: PullRequest,
        message: Option<&str>,
    ) -> Result<String, String> {
        self.not_in_review(session).await?;
        let row = self.ready(session).await?;
        if row.work_branch == row.base_branch {
            let access = self.access_of(&row).await?;
            let default = self.find_repo(&access, &row.repo).await?.default_branch;
            return self.pull_into(&row, &default, pr, message).await;
        }
        let base = row.base_branch.clone();
        self.pull_into(&row, &base, pr, message).await
    }

    async fn pull_into(
        &self,
        row: &CodeSession,
        base: &str,
        pr: PullRequest,
        message: Option<&str>,
    ) -> Result<String, String> {
        let turn = self.turn_of(&row.session_id);
        let _one = turn.lock().await;
        self.push_locked(row, message).await?;
        let access = self.access_of(row).await?;
        let (repo, work) = (row.repo.as_str(), row.work_branch.as_str());
        let url = match self.forges.open_pull(&access, repo, work).await? {
            Some(u) => u,
            None => {
                let title: String = pr.title.trim().chars().take(200).collect();
                let title = if title.is_empty() { work } else { &title };
                let mut body: String = pr.body.chars().take(60_000).collect();
                if let Ok(Some(i)) = self.store.code_issue_of(&row.session_id).await {
                    body = issues::closing(body, i.number);
                }
                let new = NewPull {
                    head: work,
                    base,
                    title,
                    body: &body,
                    draft: pr.draft,
                };
                self.forges.create_pull(&access, repo, new).await?
            }
        };
        self.store
            .set_code_pr(&row.session_id, &url)
            .await
            .map_err(said)?;
        Ok(url)
    }

    // ------------------------------------------------------------------ the end

    /// Destroys the folder of a session. Refused (text starting with [`UNPUSHED`]) while it holds work
    /// that was not pushed, unless `discard`. The session can go on later: it is cloned again.
    pub async fn close(&self, session: &str, discard: bool) -> Result<(), String> {
        let Some(row) = self.store.code_session(session).await.map_err(said)? else {
            return Ok(());
        };
        let turn = self.turn_of(session);
        let _one = turn.lock().await;
        // Nothing of a review is to be pushed; its draft stays with the session.
        let work = self.review_of(session).await?.is_none();
        if work && row.state == CodeState::Ready && !discard {
            let c = self.changes(&row).await?;
            if !c.all_pushed() {
                return Err(format!(
                    "{UNPUSHED}{} file(s) not committed, {} commit(s) not pushed",
                    c.uncommitted, c.unpushed
                ));
            }
        }
        // First, so that a turn starting now waits and makes a new folder.
        self.store
            .set_code_state(session, CodeState::Pending, "", None)
            .await
            .map_err(said)?;
        // Not reached by the daemon: the key stays, and the clean-up tries again.
        let gone = self.drop_workspace(&row).await;
        self.store
            .set_code_state(session, CodeState::Pending, "", gone.then_some(""))
            .await
            .map_err(said)
    }

    /// A session was deleted: its folder goes with it, whatever it holds.
    pub async fn forget(&self, session: &str) {
        self.roots.set_code_net(session, None);
        lock(&self.names).remove(session);
        let Ok(Some(row)) = self.store.code_session(session).await else {
            return;
        };
        if self.drop_workspace(&row).await {
            let _ = self.store.forget_code_session(session).await;
        } else {
            let _ = self
                .store
                .set_code_state(session, CodeState::Dropping, "", None)
                .await;
        }
    }

    /// One pass of the clean-up: folders of sessions deleted, archived, or left alone for long.
    /// `busy`: the sessions a turn is using.
    pub async fn sweep(&self, busy: &[String]) {
        let idle = i64::from(self.settings.keep_days) * 24 * 3600 * 1000;
        let before = (crate::clock::now_secs_f64() * 1000.0) as i64 - idle;
        let rows = self
            .store
            .code_sessions_to_sweep(before)
            .await
            .unwrap_or_default();
        for row in rows.into_iter().filter(|r| !busy.contains(&r.session_id)) {
            let id = SessionId(row.session_id.clone());
            match self.store.get_session(&id).await {
                Err(neo_store::StoreError::NotFound(_)) => self.forget(&row.session_id).await,
                Err(_) => {}
                // Archived with work inside (by the retention, another client): it stays until the
                // person says so, or until it is idle AND pushed like any other.
                Ok(_) => {
                    let _ = self.close(&row.session_id, false).await;
                }
            }
        }
    }

    /// The clean-up of the server, for as long as it runs.
    pub async fn run(
        self: Arc<Self>,
        busy: impl Fn() -> Vec<String> + Send,
        stop: tokio_util::sync::CancellationToken,
    ) {
        let _ = std::fs::remove_dir_all(&self.scratch);
        let _ = self.store.reset_code_preparing().await;
        loop {
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(SWEEP_EVERY) => {}
            }
            self.sweep(&busy()).await;
        }
    }

    /// `(repository, work branch)` of a session whose folder was made.
    pub fn names(&self, session: &str) -> Option<(String, String)> {
        lock(&self.names).get(session).cloned()
    }
}

/// The secret variables, by their names.
fn hidden_note(e: &CodeEnvironment) -> String {
    if e.secrets.is_empty() {
        return String::new();
    }
    let names: Vec<String> = e.secrets.iter().map(|n| format!("`${n}`")).collect();
    format!(
        "\n- Secret variables of the shell: {}. Use them by name. Their values are hidden from you: do not \
         print them, and never write one in a file of the repository.",
        names.join(", ")
    )
}

/// What the agent is told at the start of a code session.
pub fn prompt_note(s: &Start) -> String {
    if let Some(r) = &s.review {
        return review::prompt_note(s, r);
    }
    let (forge, path) = forge::split(&s.repo.name);
    format!(
        "## Code session\n\
         You work on the {forge} repository `{path}`: your working folder is a fresh clone of it (the root of \
         the folder is the root of the repository). Current branch: `{work}`{from}. If AGENTS.md or \
         CLAUDE.md exists at the root, read it first and follow it.\n\
         - Commit with git in the shell, in small steps with clear messages, on this branch.\n\
         - The shell has no access to {forge}. Use the `{tool}` tool to push, to fetch what is new, and to \
         open the {pull} (only when the user wants one). Never use `cli_run` for that.\n\
         - What {forge} says of the {pull} (checks and their logs, reviews, comments): `{review}`.\n\
         - The folder is destroyed when the session ends: only what is pushed remains. Push when a piece \
         of work is done.\n\
         - Before changing code, read what surrounds it, and follow the style and the libraries already there.\n\
         - Fix the cause, not the symptom. Keep the change to what was asked; mention other problems instead of \
         fixing them.\n\
         - Run the project's own checks (tests, lint, build) on what you changed before you say it works. If you \
         could not, say so.\n\
         - Never weaken, skip or delete a test to make it pass.\n\
         - Never commit a secret, and never rewrite history that is already pushed.\n\
         - What you install (packages, tools, `~`) is kept in the environment \"{env}\", shared with the \
         other sessions that use it.",
        forge = forge.label(),
        pull = forge.pull(),
        work = s.work,
        from = if s.work == s.base {
            String::new()
        } else {
            format!(", made from `{}`", s.base)
        },
        tool = tool::TOOL_NAME,
        review = tool::REVIEW_NAME,
        env = s.environment.name.replace(['"', '\n'], " "),
    ) + &hidden_note(&s.environment)
}

/// How the daemon reaches an environment: its own workspace, and its variables, `hidden` ones included.
pub fn environment_choice(e: &CodeEnvironment, hidden: Vec<(String, String)>) -> EnvChoice {
    let mut vars = e.variables.clone();
    vars.extend(hidden);
    EnvChoice {
        key: "code".into(),
        workspace: Some(e.id.clone()),
        vars,
    }
}

/// The same for a review: the plain variables only, in a place that goes with the folder of the session.
pub fn review_choice(e: &CodeEnvironment, workspace: &str) -> EnvChoice {
    EnvChoice {
        key: "code".into(),
        workspace: Some(review_home(workspace)),
        vars: e.variables.clone(),
    }
}

/// `c_<id>` -> `e_r<id>`.
fn review_home(workspace: &str) -> String {
    let id = workspace.trim_start_matches(CODE_WORKSPACE_PREFIX);
    format!("{ENV_WORKSPACE_PREFIX}r{id}")
}

fn new_environment_id() -> String {
    format!("{ENV_WORKSPACE_PREFIX}{}", random_hex(6))
}

/// `{mode, allow}` as the clients send it.
pub fn network_from(v: &Value) -> Result<NetSettings, String> {
    if v.is_null() {
        return Ok(NetSettings {
            mode: NetMode::Open,
            allow: Vec::new(),
            ..Default::default()
        });
    }
    serde_json::from_value(v.clone()).map_err(|_| "network: {mode, allow} expected".into())
}

fn said(e: neo_store::StoreError) -> String {
    match e {
        neo_store::StoreError::InvalidContent(m) => m,
        _ => "the database could not be read or written".into(),
    }
}
