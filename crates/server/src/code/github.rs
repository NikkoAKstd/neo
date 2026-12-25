//! What the code mode asks of GitHub's REST API: the repositories and branches to choose from, the pull
//! request. The rest is in [`super::pull`] and [`super::issues`].

use reqwest::Method;
use serde_json::{json, Value};

use super::forge::{
    segment, valid_branch, valid_repo, Account, NewPull, Repo, Rest, MAX_PAGES, PER_PAGE,
};

pub struct GitHub(pub(super) Rest);

impl std::ops::Deref for GitHub {
    type Target = Rest;
    fn deref(&self) -> &Rest {
        &self.0
    }
}

fn repo_from(v: &Value) -> Option<Repo> {
    Some(Repo {
        name: v["full_name"].as_str().filter(|n| valid_repo(n))?.into(),
        private: v["private"].as_bool().unwrap_or(false),
        default_branch: v["default_branch"].as_str().unwrap_or("main").into(),
        description: v["description"].as_str().unwrap_or("").into(),
        can_push: v["permissions"]["push"].as_bool().unwrap_or(false),
    })
}

impl GitHub {
    pub async fn account(&self, token: &str) -> Result<Account, String> {
        let v = self
            .call(token, Method::GET, "/user", None)
            .await?
            .ok_or("GitHub does not know this account")?;
        let login = v["login"].as_str().unwrap_or("").to_owned();
        let id = v["id"].as_u64().unwrap_or(0);
        Ok(Account {
            name: v["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(&login)
                .to_owned(),
            email: format!("{id}+{login}@users.noreply.github.com"),
            id,
            login,
        })
    }

    /// Every repository the token may reach, the ones pushed to last first.
    pub async fn repos(&self, token: &str) -> Result<Vec<Repo>, String> {
        let all = self.list(token, "/user/repos?sort=pushed", None).await?;
        Ok(all.iter().filter_map(repo_from).collect())
    }

    pub async fn repo(&self, token: &str, name: &str) -> Result<Option<Repo>, String> {
        let v = self
            .call(token, Method::GET, &format!("/repos/{name}"), None)
            .await?;
        Ok(v.as_ref().and_then(repo_from))
    }

    /// The branches, and whether each is protected; `query`: only those that start with it (their
    /// protection is then unknown, said `false`).
    pub async fn branches(
        &self,
        token: &str,
        repo: &str,
        query: &str,
    ) -> Result<Vec<(String, bool)>, String> {
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let path = if query.is_empty() {
                format!("/repos/{repo}/branches?per_page={PER_PAGE}&page={page}")
            } else {
                format!(
                    "/repos/{repo}/git/matching-refs/heads/{}?per_page={PER_PAGE}&page={page}",
                    segment(query)
                )
            };
            let v = self
                .call(token, Method::GET, &path, None)
                .await?
                .ok_or("this repository does not exist, or the token cannot see it")?;
            let list = v.as_array().cloned().unwrap_or_default();
            out.extend(list.iter().filter_map(|b| {
                let name = b["name"]
                    .as_str()
                    .or_else(|| b["ref"].as_str()?.strip_prefix("refs/heads/"))?;
                valid_branch(name)
                    .then(|| (name.to_owned(), b["protected"].as_bool().unwrap_or(false)))
            }));
            if list.len() < PER_PAGE {
                break;
            }
        }
        Ok(out)
    }

    /// Whether the branch is protected; `None`: no such branch.
    pub async fn branch_protected(
        &self,
        token: &str,
        repo: &str,
        branch: &str,
    ) -> Result<Option<bool>, String> {
        let path = format!("/repos/{repo}/branches/{}", segment(branch));
        let v = self.call(token, Method::GET, &path, None).await?;
        Ok(v.map(|b| b["protected"].as_bool().unwrap_or(false)))
    }

    /// The address of the open pull request of `head`, if there is one.
    pub async fn open_pull(
        &self,
        token: &str,
        repo: &str,
        head: &str,
    ) -> Result<Option<String>, String> {
        let owner = repo.split('/').next().unwrap_or("");
        let path = format!(
            "/repos/{repo}/pulls?state=open&head={}",
            segment(&format!("{owner}:{head}"))
        );
        let v = self.call(token, Method::GET, &path, None).await?;
        Ok(v.and_then(|l| l[0]["html_url"].as_str().map(str::to_owned)))
    }

    pub async fn create_pull(
        &self,
        token: &str,
        repo: &str,
        p: NewPull<'_>,
    ) -> Result<String, String> {
        let req = json!({"title": p.title, "body": p.body, "head": p.head, "base": p.base, "draft": p.draft});
        let v = self
            .call(
                token,
                Method::POST,
                &format!("/repos/{repo}/pulls"),
                Some(req),
            )
            .await?
            .ok_or("GitHub refused the pull request: the token cannot open one here")?;
        v["html_url"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "GitHub opened the pull request without giving its address".into())
    }
}
