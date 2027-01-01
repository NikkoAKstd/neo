//! The forges a code session works with: GitHub and GitLab. What they share is here (addresses, requests,
//! sign-in by a code), and [`Forges`] sends each question to the right one.
//!
//! A repository is written `owner/name` on GitHub and `gitlab:group/…/name` on GitLab, everywhere: in the
//! database, on the screens, in the tools. An access ([`Access`]) belongs to one forge, and is refused for a
//! repository of the other: a token never leaves for a forge it was not made for.

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

use super::github::GitHub;
use super::gitlab::GitLab;
use super::issues::{Found, IssueText};
use super::pull::{Check, Comment, Pull};
use super::review::{FilePatch, Listed};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: usize = 8 * 1024 * 1024;
pub(super) const PER_PAGE: usize = 100;
/// Pages read for a list: past that, the user types a name.
pub(super) const MAX_PAGES: usize = 5;
/// End of a log that is kept, and most of it that is read.
const LOG_KEPT: usize = 256 * 1024;
const LOG_READ: usize = 64 * 1024 * 1024;
const LOG_TIME: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Forge {
    GitHub,
    GitLab,
}

/// How the name of a repository of GitLab begins. A `:` is in no name of GitHub.
const GITLAB: &str = "gitlab:";

impl Forge {
    pub const ALL: [Forge; 2] = [Forge::GitHub, Forge::GitLab];

    pub fn as_str(self) -> &'static str {
        match self {
            Forge::GitHub => "github",
            Forge::GitLab => "gitlab",
        }
    }

    pub fn parse(s: &str) -> Option<Forge> {
        Forge::ALL
            .into_iter()
            .find(|f| f.as_str().eq_ignore_ascii_case(s))
    }

    /// Its name, as people write it.
    pub fn label(self) -> &'static str {
        match self {
            Forge::GitHub => "GitHub",
            Forge::GitLab => "GitLab",
        }
    }

    /// What it calls a pull request.
    pub fn pull(self) -> &'static str {
        match self {
            Forge::GitHub => "pull request",
            Forge::GitLab => "merge request",
        }
    }

    /// `#12`, or `!12` on GitLab.
    pub fn number(self, n: u64) -> String {
        match self {
            Forge::GitHub => format!("#{n}"),
            Forge::GitLab => format!("!{n}"),
        }
    }

    /// The user name git gives along with a token.
    pub fn git_user(self) -> &'static str {
        match self {
            Forge::GitHub => "x-access-token",
            Forge::GitLab => "oauth2",
        }
    }
}

/// The forge of a repository, and its path there.
pub fn split(repo: &str) -> (Forge, &str) {
    match repo.strip_prefix(GITLAB) {
        Some(path) => (Forge::GitLab, path),
        None => (Forge::GitHub, repo),
    }
}

/// The name of a repository of GitLab, everywhere but on GitLab.
pub(super) fn of_gitlab(path: &str) -> String {
    format!("{GITLAB}{path}")
}

/// `acme/app`, `GitLab group/app`: for a person.
pub fn shown(repo: &str) -> String {
    match split(repo) {
        (Forge::GitHub, path) => path.to_owned(),
        (f, path) => format!("{} {path}", f.label()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// `owner/name` or `gitlab:group/name`, as the forge writes it.
    pub name: String,
    pub private: bool,
    pub default_branch: String,
    pub description: String,
    pub can_push: bool,
}

impl Repo {
    pub fn json(&self) -> Value {
        json!({
            "name": self.name,
            "private": self.private,
            "default_branch": self.default_branch,
            "description": self.description,
            "can_push": self.can_push,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    pub name: String,
    pub id: u64,
    /// The address the forge gives to people who keep theirs private, or the one chosen there for commits.
    pub email: String,
}

/// Someone, as an event names them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Who {
    pub login: String,
    pub id: u64,
}

/// A name of an account, a group or a repository: nothing a path or an option could hide in.
fn part(p: &str) -> bool {
    (1..=255).contains(&p.len())
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !p.starts_with('-')
        && p != "."
        && p != ".."
}

/// `owner/name`, or `gitlab:group/…/name` (groups may be nested), in the characters the forge allows.
pub fn valid_repo(repo: &str) -> bool {
    let (forge, path) = split(repo);
    let parts: Vec<&str> = path.split('/').collect();
    let count = match forge {
        Forge::GitHub => 2..=2,
        Forge::GitLab => 2..=22,
    };
    path.len() <= 1000
        && count.contains(&parts.len())
        && parts.iter().all(|p| part(p))
        && (forge == Forge::GitLab
            || (!parts[0].starts_with('.') && parts.iter().all(|p| p.len() <= 100)))
}

/// A branch name git accepts, without the forms a shell or an option parser could read otherwise.
pub fn valid_branch(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= 200
        && !b.starts_with(['-', '/', '.'])
        && !b.ends_with(['/', '.'])
        && !b.ends_with(".lock")
        && !b.contains("..")
        && !b.contains("//")
        && !b.contains("/.")
        && !b.contains("@{")
        && b != "@"
        && b != "HEAD"
        && !b
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\'\"`$;&|<>(){}!#".contains(c))
}

pub(super) fn segment(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

pub(super) fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}

/// What the forge said, on one short line.
fn said(v: &Value) -> String {
    let mut s = match &v["message"] {
        Value::Null => v["error_description"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .unwrap_or("no reason given")
            .to_owned(),
        Value::String(m) => m.clone(),
        // GitLab: a list, or the errors of each field.
        more => more.to_string(),
    };
    if let Some(m) = v["errors"][0]["message"].as_str() {
        s.push_str(": ");
        s.push_str(m);
    }
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect()
}

const NO_RIGHT: &str = " refused: the token has no right for this";

/// Whether this error is the refusal of a request the token has no right to make.
pub(super) fn lacks_right(e: &str) -> bool {
    e.contains(NO_RIGHT)
}

/// What a token opens.
#[derive(Clone)]
pub struct Access {
    pub forge: Forge,
    pub token: String,
}

/// A sign-in accepted, or renewed.
pub struct Grant {
    pub token: String,
    /// What renews it, and the seconds it lasts, when it does not last forever.
    pub renewal: Option<(String, u64)>,
}

pub struct DeviceCode {
    pub device: String,
    pub user: String,
    pub url: String,
    pub interval: u64,
    pub expires_in: u64,
}

pub enum DeviceStep {
    Wait,
    SlowDown,
    Done(Grant),
}

/// The requests to one forge. The token only ever goes in a header.
pub struct Rest {
    pub(super) forge: Forge,
    http: reqwest::Client,
    api: String,
    pub(super) web: String,
}

impl Rest {
    pub(super) fn new(forge: Forge, api: &str, web: &str) -> Rest {
        Rest {
            forge,
            http: neo_core::outbound::client_builder()
                .timeout(TIMEOUT)
                .user_agent("neo")
                .build()
                .unwrap_or_default(),
            api: api.to_owned(),
            web: web.to_owned(),
        }
    }

    fn unreachable(&self) -> String {
        format!("{} cannot be reached from this server", self.forge.label())
    }

    async fn read(&self, resp: reqwest::Response) -> Result<Value, String> {
        let name = self.forge.label();
        let bytes = resp
            .bytes()
            .await
            .map_err(|_| format!("{name} cut the answer short"))?;
        if bytes.len() > MAX_BODY {
            return Err(format!("{name}'s answer is too large"));
        }
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn request(&self, token: &str, method: Method, path: &str) -> reqwest::RequestBuilder {
        let r = self
            .http
            .request(method, format!("{}{path}", self.api))
            .header("Authorization", format!("Bearer {token}"));
        match self.forge {
            Forge::GitHub => r
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28"),
            Forge::GitLab => r.header("Accept", "application/json"),
        }
    }

    /// `Ok(None)`: 404.
    pub(super) async fn call(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Option<Value>, String> {
        let name = self.forge.label();
        let mut r = self.request(token, method, path);
        if let Some(b) = body {
            r = r
                .header("Content-Type", "application/json")
                .body(b.to_string());
        }
        let resp = r.send().await.map_err(|e| {
            if e.is_timeout() {
                format!("{name} did not answer in time")
            } else {
                self.unreachable()
            }
        })?;
        let status = resp.status();
        let spent = ["x-ratelimit-remaining", "ratelimit-remaining"]
            .iter()
            .any(|h| resp.headers().get(*h).is_some_and(|v| v == "0"));
        let v = self.read(resp).await?;
        match status {
            s if s.is_success() => Ok(Some(v)),
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED => Err(format!(
                "{name} refused the token: it is wrong, expired or revoked"
            )),
            StatusCode::TOO_MANY_REQUESTS => {
                Err(format!("{name}'s request limit is reached: retry later"))
            }
            StatusCode::FORBIDDEN if spent => {
                Err(format!("{name}'s request limit is reached: retry later"))
            }
            StatusCode::FORBIDDEN => Err(format!("{name}{NO_RIGHT} ({})", said(&v))),
            s => Err(format!("{name} answered {}: {}", s.as_u16(), said(&v))),
        }
    }

    /// The first pages of a list; `key`: where the list is in the answer.
    pub(super) async fn list(
        &self,
        token: &str,
        path: &str,
        key: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        let sep = if path.contains('?') { '&' } else { '?' };
        for page in 1..=MAX_PAGES {
            let path = format!("{path}{sep}per_page={PER_PAGE}&page={page}");
            let v = self.call(token, Method::GET, &path, None).await?;
            let v = v.unwrap_or_default();
            let part = key.map_or(&v, |k| &v[k]).as_array().cloned();
            let part = part.unwrap_or_default();
            let last = part.len() < PER_PAGE;
            out.extend(part);
            if last {
                break;
            }
        }
        Ok(out)
    }

    /// The end of a log, as it is.
    pub(super) async fn log(&self, token: &str, path: &str) -> Result<String, String> {
        let name = self.forge.label();
        // It may redirect to a storage, where the token does not follow (reqwest drops it).
        let mut resp = self
            .request(token, Method::GET, path)
            .timeout(LOG_TIME)
            .send()
            .await
            .map_err(|_| self.unreachable())?;
        match resp.status().as_u16() {
            200..=299 => {}
            404 | 410 => {
                return Err(format!(
                    "{name} has no log for this job (it may have expired)"
                ))
            }
            s => return Err(format!("{name} refused the log ({s})")),
        }
        let (mut kept, mut read) = (Vec::new(), 0);
        while let Some(part) = resp
            .chunk()
            .await
            .map_err(|_| format!("{name} cut the log short"))?
        {
            read += part.len();
            kept.extend_from_slice(&part);
            if kept.len() > 2 * LOG_KEPT {
                kept.drain(..kept.len() - LOG_KEPT);
            }
            if read > LOG_READ {
                break;
            }
        }
        Ok(String::from_utf8_lossy(&kept).into_owned())
    }

    // ------------------------------------------------------------------ the sign-in

    async fn form(&self, path: &str, fields: &[(&str, &str)]) -> Result<Value, String> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish();
        let resp = self
            .http
            .post(format!("{}{path}", self.web))
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|_| self.unreachable())?;
        self.read(resp).await
    }

    /// Where a code is asked for, where it becomes a token, and what the token may do.
    fn sign_in_paths(&self) -> (&'static str, &'static str, &'static str) {
        match self.forge {
            Forge::GitHub => ("/login/device/code", "/login/oauth/access_token", "repo"),
            Forge::GitLab => ("/oauth/authorize_device", "/oauth/token", "api"),
        }
    }

    async fn device_start(&self, client_id: &str) -> Result<DeviceCode, String> {
        let (path, _, scope) = self.sign_in_paths();
        let v = self
            .form(path, &[("client_id", client_id), ("scope", scope)])
            .await?;
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        match (
            text("device_code"),
            text("user_code"),
            text("verification_uri"),
        ) {
            (Some(device), Some(user), Some(url)) if url.starts_with("https://") => {
                Ok(DeviceCode {
                    device,
                    user,
                    url,
                    interval: v["interval"].as_u64().unwrap_or(5).clamp(1, 60),
                    expires_in: v["expires_in"].as_u64().unwrap_or(900).min(3600),
                })
            }
            _ => Err(format!(
                "{} refused the sign-in: check {} and that the app allows the device flow ({})",
                self.forge.label(),
                match self.forge {
                    Forge::GitHub => "code.client_id",
                    Forge::GitLab => "code.gitlab.client_id",
                },
                said(&v)
            )),
        }
    }

    fn grant(v: &Value) -> Option<Grant> {
        let some = |k: &str| v[k].as_str().filter(|t| !t.is_empty()).map(str::to_owned);
        Some(Grant {
            token: some("access_token")?,
            renewal: some("refresh_token").zip(v["expires_in"].as_u64()),
        })
    }

    async fn device_poll(&self, client_id: &str, device: &str) -> Result<DeviceStep, String> {
        let name = self.forge.label();
        let v = self
            .form(
                self.sign_in_paths().1,
                &[
                    ("client_id", client_id),
                    ("device_code", device),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )
            .await?;
        if let Some(g) = Self::grant(&v) {
            return Ok(DeviceStep::Done(g));
        }
        match v["error"].as_str().unwrap_or("") {
            "authorization_pending" => Ok(DeviceStep::Wait),
            "slow_down" => Ok(DeviceStep::SlowDown),
            "access_denied" => Err(format!("the sign-in was refused on {name}")),
            "expired_token" | "token_expired" => Err("the code expired: start again".into()),
            _ => Err(format!("{name} refused the sign-in ({})", said(&v))),
        }
    }

    /// A new token for a sign-in; `Ok(None)`: the forge does not know this sign-in any more.
    async fn renew(&self, client_id: &str, refresh: &str) -> Result<Option<Grant>, String> {
        let v = self
            .form(
                self.sign_in_paths().1,
                &[
                    ("client_id", client_id),
                    ("refresh_token", refresh),
                    ("grant_type", "refresh_token"),
                ],
            )
            .await?;
        match (Self::grant(&v), v["error"].as_str()) {
            (Some(g), _) => Ok(Some(g)),
            (None, Some("invalid_grant")) => Ok(None),
            _ => Err(format!(
                "{} did not renew the sign-in ({})",
                self.forge.label(),
                said(&v)
            )),
        }
    }
}

/// Each question, to the forge of the repository.
pub struct Forges {
    github: GitHub,
    gitlab: GitLab,
}

/// The path of a repository, for an access of its own forge only.
fn path_for<'a>(a: &Access, repo: &'a str) -> Result<&'a str, String> {
    match split(repo) {
        (f, path) if f == a.forge => Ok(path),
        (f, _) => Err(format!("this access is not for {}", f.label())),
    }
}

/// `ask!(self, access, repo => method(arguments))`: the same question to either.
macro_rules! ask {
    ($self:ident, $a:ident, $repo:ident => $method:ident($($arg:expr),*)) => {{
        let path = path_for($a, $repo)?;
        match $a.forge {
            Forge::GitHub => $self.github.$method(&$a.token, path $(, $arg)*).await,
            Forge::GitLab => $self.gitlab.$method(&$a.token, path $(, $arg)*).await,
        }
    }};
}

impl Forges {
    pub fn new(c: &neo_store::code_config::CodeSettings) -> Forges {
        Forges {
            github: GitHub(Rest::new(Forge::GitHub, &c.api_url, &c.web_url)),
            gitlab: GitLab::new(&c.gitlab.web_url),
        }
    }

    pub(super) fn github(&self) -> &GitHub {
        &self.github
    }

    pub(super) fn gitlab(&self) -> &GitLab {
        &self.gitlab
    }

    fn rest(&self, forge: Forge) -> &Rest {
        match forge {
            Forge::GitHub => &self.github,
            Forge::GitLab => &self.gitlab,
        }
    }

    // ------------------------------------------------------------------ addresses

    pub fn web(&self, forge: Forge) -> &str {
        &self.rest(forge).web
    }

    pub fn repo_url(&self, repo: &str) -> String {
        let (forge, path) = split(repo);
        format!("{}/{path}", self.web(forge))
    }

    /// The address a repository is cloned from.
    pub fn clone_url(&self, repo: &str) -> String {
        format!("{}.git", self.repo_url(repo))
    }

    pub fn pull_url(&self, repo: &str, number: u64) -> String {
        let at = match split(repo).0 {
            Forge::GitHub => "pull",
            Forge::GitLab => "-/merge_requests",
        };
        format!("{}/{at}/{number}", self.repo_url(repo))
    }

    pub fn issue_url(&self, repo: &str, number: u64) -> String {
        let at = match split(repo).0 {
            Forge::GitHub => "issues",
            Forge::GitLab => "-/issues",
        };
        format!("{}/{at}/{number}", self.repo_url(repo))
    }

    // ------------------------------------------------------------------ the account

    pub async fn account(&self, a: &Access) -> Result<Account, String> {
        match a.forge {
            Forge::GitHub => self.github.account(&a.token).await,
            Forge::GitLab => self.gitlab.account(&a.token).await,
        }
    }

    pub async fn device_start(&self, forge: Forge, client: &str) -> Result<DeviceCode, String> {
        self.rest(forge).device_start(client).await
    }

    pub async fn device_poll(
        &self,
        forge: Forge,
        client: &str,
        device: &str,
    ) -> Result<DeviceStep, String> {
        self.rest(forge).device_poll(client, device).await
    }

    pub async fn renew(
        &self,
        forge: Forge,
        client: &str,
        refresh: &str,
    ) -> Result<Option<Grant>, String> {
        self.rest(forge).renew(client, refresh).await
    }

    // ------------------------------------------------------------------ repositories

    /// The repositories the token may reach, the last active first.
    pub async fn repos(&self, a: &Access) -> Result<Vec<Repo>, String> {
        match a.forge {
            Forge::GitHub => self.github.repos(&a.token).await,
            Forge::GitLab => self.gitlab.repos(&a.token).await,
        }
    }

    pub async fn repo(&self, a: &Access, repo: &str) -> Result<Option<Repo>, String> {
        ask!(self, a, repo => repo())
    }

    /// The branches, and whether each is protected; `query`: only those that start with it (their
    /// protection may then be unknown, said `false`).
    pub async fn branches(
        &self,
        a: &Access,
        repo: &str,
        query: &str,
    ) -> Result<Vec<(String, bool)>, String> {
        ask!(self, a, repo => branches(query))
    }

    /// Whether the branch is protected; `None`: no such branch.
    pub async fn branch_protected(
        &self,
        a: &Access,
        repo: &str,
        branch: &str,
    ) -> Result<Option<bool>, String> {
        ask!(self, a, repo => branch_protected(branch))
    }

    // ------------------------------------------------------------------ pull requests

    /// The address of the open pull request of `head`, if there is one.
    pub async fn open_pull(
        &self,
        a: &Access,
        repo: &str,
        head: &str,
    ) -> Result<Option<String>, String> {
        ask!(self, a, repo => open_pull(head))
    }

    pub async fn create_pull(
        &self,
        a: &Access,
        repo: &str,
        p: NewPull<'_>,
    ) -> Result<String, String> {
        ask!(self, a, repo => create_pull(p))
    }

    pub async fn pull(&self, a: &Access, repo: &str, number: u64) -> Result<Pull, String> {
        ask!(self, a, repo => pull(number))
    }

    /// The open pull requests, the last active first.
    pub(super) async fn pulls(&self, a: &Access, repo: &str) -> Result<Vec<Listed>, String> {
        ask!(self, a, repo => pulls())
    }

    /// What a pull request changes, file by file, with the lines the forge takes a comment on.
    pub(super) async fn files(
        &self,
        a: &Access,
        repo: &str,
        number: u64,
    ) -> Result<Vec<FilePatch>, String> {
        ask!(self, a, repo => files(number))
    }

    /// When a commit was made.
    pub async fn commit_date(&self, a: &Access, repo: &str, sha: &str) -> Result<String, String> {
        ask!(self, a, repo => commit_date(sha))
    }

    /// The checks of the pull request, for its commit `head`.
    pub async fn checks(
        &self,
        a: &Access,
        repo: &str,
        number: u64,
        head: &str,
    ) -> Result<Vec<Check>, String> {
        let path = path_for(a, repo)?;
        match a.forge {
            Forge::GitHub => self.github.checks(&a.token, path, head).await,
            Forge::GitLab => self.gitlab.checks(&a.token, path, number, head).await,
        }
    }

    /// Every comment, the oldest first.
    pub async fn comments(
        &self,
        a: &Access,
        repo: &str,
        number: u64,
    ) -> Result<Vec<Comment>, String> {
        ask!(self, a, repo => comments(number))
    }

    /// Answers a comment in its thread, or writes in the conversation.
    pub async fn answer(
        &self,
        a: &Access,
        repo: &str,
        number: u64,
        to: Option<&str>,
        body: &str,
    ) -> Result<(), String> {
        ask!(self, a, repo => answer(number, to, body))
    }

    /// The end of the log of a job, around its errors.
    pub async fn job_log(&self, a: &Access, repo: &str, job: u64) -> Result<String, String> {
        ask!(self, a, repo => job_log(job))
    }

    // ------------------------------------------------------------------ issues

    /// The open issues that carry this label, the oldest first.
    pub(super) async fn issues(
        &self,
        a: &Access,
        repo: &str,
        label: &str,
    ) -> Result<Vec<Found>, String> {
        ask!(self, a, repo => issues(label))
    }

    /// The last time the label was put: its id, and who did it.
    pub(super) async fn labelled_by(
        &self,
        a: &Access,
        repo: &str,
        number: u64,
        label: &str,
    ) -> Result<Option<(u64, Who)>, String> {
        ask!(self, a, repo => labelled_by(number, label))
    }

    /// Whether this person can write to the repository.
    pub(super) async fn can_write(
        &self,
        a: &Access,
        repo: &str,
        who: &Who,
    ) -> Result<bool, String> {
        ask!(self, a, repo => can_write(who))
    }

    pub(super) async fn issue(
        &self,
        a: &Access,
        repo: &str,
        number: u64,
    ) -> Result<IssueText, String> {
        ask!(self, a, repo => issue(number))
    }
}

/// A pull request to open.
#[derive(Clone, Copy)]
pub struct NewPull<'a> {
    pub head: &'a str,
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_could_hide_a_path_or_an_option_are_refused() {
        for ok in [
            "acme/app",
            "a-b/c.d_e",
            "acme/.github",
            "gitlab:group/app",
            "gitlab:group/sub/team/app",
        ] {
            assert!(valid_repo(ok), "{ok}");
        }
        for bad in [
            "acme",
            "a/b/c",
            "../x",
            "a/..",
            "-a/b",
            "a/-b",
            "a b/c",
            "a/b?x",
            "",
            "gitlab:app",
            "gitlab:group/../app",
            "gitlab:group//app",
            "gitlab:group/-/app",
            "gitlab:gitlab:a/b",
            "gitlab:a/b%2Fc",
            "forgejo:a/b",
        ] {
            assert!(!valid_repo(bad), "{bad}");
        }
        for ok in ["main", "feat/x-1", "neo/ab12", "v1.2"] {
            assert!(valid_branch(ok), "{ok}");
        }
        for bad in [
            "", "-x", "a..b", "a b", "x.lock", "a$(b)", "a'b", "HEAD", "a@{1}", "a/", "/a", "a//b",
            "a;b", ".a", "a/.b", "a\nb",
        ] {
            assert!(!valid_branch(bad), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn a_token_is_not_sent_to_the_other_forge() {
        // Nothing listens there: a request would say so.
        let c = neo_store::code_config::CodeSettings {
            api_url: "http://127.0.0.1:9".into(),
            ..Default::default()
        };
        let f = Forges::new(&c);
        let a = Access {
            forge: Forge::GitLab,
            token: "t".into(),
        };
        let e = f.repo(&a, "acme/app").await.unwrap_err();
        assert_eq!(e, "this access is not for GitHub");
        let e = f.checks(&a, "acme/app", 1, "x").await.unwrap_err();
        assert_eq!(e, "this access is not for GitHub");
    }

    #[test]
    fn each_forge_has_its_addresses() {
        let f = Forges::new(&Default::default());
        assert_eq!(f.clone_url("acme/app"), "https://github.com/acme/app.git");
        assert_eq!(
            f.issue_url("acme/app", 3),
            "https://github.com/acme/app/issues/3"
        );
        let r = "gitlab:g/s/app";
        assert_eq!(f.clone_url(r), "https://gitlab.com/g/s/app.git");
        assert_eq!(f.issue_url(r, 3), "https://gitlab.com/g/s/app/-/issues/3");
        assert_eq!(shown(r), "GitLab g/s/app");
    }

    #[test]
    fn a_reason_is_read_in_every_form() {
        assert_eq!(said(&json!({"message": "no"})), "no");
        assert_eq!(said(&json!({"message": ["a", "b"]})), "[\"a\",\"b\"]");
        assert_eq!(said(&json!({"error": "x", "error_description": "y"})), "y");
        assert_eq!(said(&Value::Null), "no reason given");
    }
}
