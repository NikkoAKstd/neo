//! `code`: the code mode (sessions tied to a repository of GitHub or GitLab, with a disposable folder).

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Allowed values of `code.clone_depth` (0: the whole history), `.git_timeout_s` and `.keep_days`.
pub const CLONE_DEPTH_RANGE: std::ops::RangeInclusive<u32> = 0..=100_000;
pub const GIT_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 10..=1800;
pub const KEEP_DAYS_RANGE: std::ops::RangeInclusive<u32> = 1..=365;
/// Allowed values of `code.watch.interval_s` and `.max_rounds`.
pub const WATCH_INTERVAL_RANGE: std::ops::RangeInclusive<u64> = 30..=3600;
pub const WATCH_ROUNDS_RANGE: std::ops::RangeInclusive<u32> = 1..=50;
/// Allowed values of `code.issues.max_per_day` (`.interval_s`: those of the follow-up).
pub const ISSUES_PER_DAY_RANGE: std::ops::RangeInclusive<u32> = 1..=500;

/// `code.watch`: following the pull request of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodeWatchSettings {
    /// `false`: nobody can turn it on, and the pull requests followed are left alone.
    pub enabled: bool,
    /// Pause between two looks at the pull request, seconds.
    pub interval_s: u64,
    /// Turns the agent may take in a row without the person; it then waits for them.
    pub max_rounds: u32,
    /// Accounts listened to besides the people who can write to the repository: the bots that review
    /// (`name[bot]` on GitHub).
    pub authors: Vec<String>,
}

impl Default for CodeWatchSettings {
    fn default() -> Self {
        CodeWatchSettings {
            enabled: true,
            interval_s: 120,
            max_rounds: 5,
            authors: Vec::new(),
        }
    }
}

/// `code.issues`: a labelled issue opens a session. The repositories are chosen on the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodeIssueSettings {
    /// `false`: no repository is looked at, and none can be added.
    pub enabled: bool,
    /// Pause between two looks at the issues, seconds.
    pub interval_s: u64,
    /// Sessions opened for issues in 24 hours, all repositories together; the next ones wait.
    pub max_per_day: u32,
}

impl Default for CodeIssueSettings {
    fn default() -> Self {
        CodeIssueSettings {
            enabled: true,
            interval_s: 120,
            max_per_day: 10,
        }
    }
}

/// `code.gitlab`: the access to GitLab, gitlab.com or an instance of one's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodeGitLabSettings {
    /// NAME of the secret that holds the token. Empty: `GITLAB_TOKEN`.
    pub token_env: String,
    /// Id of a GitLab OAuth application (device flow, not confidential, scope `api`). Empty: no sign-in.
    pub client_id: String,
    /// Address of the instance; its API is under `/api/v4`.
    pub web_url: String,
}

impl Default for CodeGitLabSettings {
    fn default() -> Self {
        CodeGitLabSettings {
            token_env: String::new(),
            client_id: String::new(),
            web_url: "https://gitlab.com".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodeSettings {
    /// `false`: no code mode, for anyone.
    pub enabled: bool,
    /// NAME of the secret that holds the GitHub token (`.env`, environment or vault). Empty:
    /// `GITHUB_TOKEN`, then `GH_TOKEN`. The sign-in of a user comes before it.
    pub token_env: String,
    /// Client id of a GitHub OAuth app (device flow): the screen then offers to sign in with GitHub.
    /// Not a secret. Empty: no sign-in, only the token above.
    pub client_id: String,
    /// Commits of history a fresh clone brings; 0: all of it.
    pub clone_depth: u32,
    /// Longest a clone or a push may take, seconds.
    pub git_timeout_s: u64,
    /// The folder of a session unused for this many days is destroyed when all its work is pushed
    /// (it is cloned again if the session goes on).
    pub keep_days: u32,
    /// Prefix of the branches made for a session.
    pub branch_prefix: String,
    /// Addresses of GitHub (change both for GitHub Enterprise Server).
    pub api_url: String,
    pub web_url: String,
    pub gitlab: CodeGitLabSettings,
    pub watch: CodeWatchSettings,
    pub issues: CodeIssueSettings,
}

impl Default for CodeSettings {
    fn default() -> Self {
        CodeSettings {
            enabled: true,
            token_env: String::new(),
            client_id: String::new(),
            clone_depth: 50,
            git_timeout_s: 300,
            keep_days: 14,
            branch_prefix: "neo/".into(),
            api_url: "https://api.github.com".into(),
            web_url: "https://github.com".into(),
            gitlab: CodeGitLabSettings::default(),
            watch: CodeWatchSettings::default(),
            issues: CodeIssueSettings::default(),
        }
    }
}

/// `https://…`, or `http://` on this machine (tests, a local relay).
fn address_ok(url: &str) -> bool {
    let plain = !url.is_empty()
        && url.len() <= 200
        && !url.ends_with('/')
        && !url.contains(['@', '?', '#', ' ', '\'', '"', '\\'])
        && !url.chars().any(char::is_control);
    plain && (url.starts_with("https://") || url.starts_with("http://127.0.0.1:"))
}

/// The id of an OAuth application. Not a secret.
fn client_ok(id: &str) -> bool {
    id.len() <= 100 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
}

fn token_name_ok(name: &str) -> bool {
    name.is_empty() || crate::secrets::valid_secret_name(name)
}

/// A prefix git accepts in a branch name: `neo/`.
fn prefix_ok(p: &str) -> bool {
    p.len() <= 40
        && p.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !p.contains("..")
        && !p.contains("//")
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
}

impl CodeSettings {
    /// The variables that may hold the shared GitHub token, first one set wins.
    pub fn token_names(&self) -> Vec<&str> {
        match (self.enabled, self.token_env.as_str()) {
            (false, _) => Vec::new(),
            (true, "") => vec!["GITHUB_TOKEN", "GH_TOKEN"],
            (true, name) => vec![name],
        }
    }

    /// The variable that may hold the shared GitLab token.
    pub fn gitlab_token_names(&self) -> Vec<&str> {
        match (self.enabled, self.gitlab.token_env.as_str()) {
            (false, _) => Vec::new(),
            (true, "") => vec!["GITLAB_TOKEN"],
            (true, name) => vec![name],
        }
    }

    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        for (ok, why) in [
            (
                token_name_ok(&self.token_env),
                "code.token_env must be the NAME of a variable, not the token",
            ),
            (
                client_ok(&self.client_id),
                "code.client_id is not a GitHub client id",
            ),
            (
                token_name_ok(&self.gitlab.token_env),
                "code.gitlab.token_env must be the NAME of a variable, not the token",
            ),
            (
                client_ok(&self.gitlab.client_id),
                "code.gitlab.client_id is not the id of a GitLab application",
            ),
            (
                address_ok(&self.gitlab.web_url),
                "code.gitlab.web_url must be an https address without a final /",
            ),
            (
                CLONE_DEPTH_RANGE.contains(&self.clone_depth),
                "code.clone_depth must be in 0..=100000",
            ),
            (
                GIT_TIMEOUT_RANGE.contains(&self.git_timeout_s),
                "code.git_timeout_s must be in 10..=1800",
            ),
            (
                KEEP_DAYS_RANGE.contains(&self.keep_days),
                "code.keep_days must be in 1..=365",
            ),
            (
                prefix_ok(&self.branch_prefix),
                "code.branch_prefix is not a branch prefix (example: neo/)",
            ),
            (
                WATCH_INTERVAL_RANGE.contains(&self.watch.interval_s),
                "code.watch.interval_s must be in 30..=3600",
            ),
            (
                WATCH_ROUNDS_RANGE.contains(&self.watch.max_rounds),
                "code.watch.max_rounds must be in 1..=50",
            ),
            (
                WATCH_INTERVAL_RANGE.contains(&self.issues.interval_s),
                "code.issues.interval_s must be in 30..=3600",
            ),
            (
                ISSUES_PER_DAY_RANGE.contains(&self.issues.max_per_day),
                "code.issues.max_per_day must be in 1..=500",
            ),
            (
                self.watch.authors.len() <= 50
                    && self.watch.authors.iter().all(|a| {
                        let name = a.strip_suffix("[bot]").unwrap_or(a);
                        (1..=60).contains(&name.len())
                            && name.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
                            })
                    }),
                "code.watch.authors must be account names",
            ),
            (
                address_ok(&self.api_url) && address_ok(&self.web_url),
                "code.api_url and code.web_url must be https addresses without a final /",
            ),
        ] {
            if !ok {
                return Err(ConfigError::Invalid(why.into()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_or_an_unsafe_address_is_refused() {
        assert!(CodeSettings::default().validate().is_ok());
        let bad = |f: fn(&mut CodeSettings)| {
            let mut c = CodeSettings::default();
            f(&mut c);
            c.validate().is_err()
        };
        assert!(bad(|c| c.token_env = "ghp_a-b".into()));
        assert!(bad(|c| c.web_url = "http://github.com".into()));
        assert!(bad(|c| c.api_url = "https://user@api.github.com".into()));
        assert!(bad(|c| c.gitlab.token_env = "glpat-a_b".into()));
        assert!(bad(|c| c.gitlab.client_id = "a b".into()));
        assert!(bad(|c| c.gitlab.web_url = "https://gitlab.com/".into()));
        assert!(!bad(
            |c| c.gitlab.web_url = "https://forge.example.com/gitlab".into()
        ));
        assert!(bad(|c| c.branch_prefix = "../".into()));
        assert!(bad(|c| c.branch_prefix = "-x/".into()));
        assert!(bad(|c| c.keep_days = 0));
        assert!(bad(|c| c.watch.interval_s = 1));
        assert!(bad(|c| c.issues.max_per_day = 0));
        assert!(bad(|c| c.issues.interval_s = 5));
        assert!(bad(|c| c.watch.authors = vec!["a b".into()]));
        let bot = |c: &mut CodeSettings| c.watch.authors = vec!["reviewer[bot]".into()];
        assert!(!bad(bot));
    }
}
