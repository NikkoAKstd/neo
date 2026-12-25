//! What the code mode asks of GitLab's REST API (v4), on gitlab.com or an instance of one's own: projects
//! and branches, merge requests with their pipelines, logs and discussions, and labelled issues. It answers
//! in the words of [`super::pull`] and [`super::issues`], as [`super::github`] does.
//!
//! Two things GitLab does not say, and that are asked for here: whether the author of a comment can write to
//! the project (its members tell), and which commit a pipeline is for (a merge request may run on a commit
//! made of the two branches). Notes marked internal are left out: what the agent writes may be public.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use neo_store::CodeReview;
use reqwest::Method;
use serde_json::{json, Value};

use super::forge::{
    of_gitlab, segment, text, valid_branch, valid_repo, Account, Forge, NewPull, Repo, Rest, Who,
};
use super::issues::{title, Found, IssueText};
use super::pull::{around_errors, plain, Check, Comment, Pull, Verdict, MARK, WRITER};
use super::review::{FilePatch, Listed};

/// The role from which one can push: Developer.
const DEVELOPER: u64 = 30;
/// A person seen to have, or not, the right to write is not asked about again for this long.
const RIGHTS_KEPT: Duration = Duration::from_secs(600);
/// Child pipelines whose jobs are read.
const CHILDREN: usize = 5;

pub struct GitLab {
    rest: Rest,
    /// Who can write, by project and account.
    rights: Mutex<HashMap<(String, u64), (Instant, bool)>>,
}

impl std::ops::Deref for GitLab {
    type Target = Rest;
    fn deref(&self) -> &Rest {
        &self.rest
    }
}

fn project(repo: &str) -> String {
    format!("/projects/{}", segment(repo))
}

/// A date in the form the others have, whatever its time zone.
fn utc(v: &Value) -> String {
    let at = v.as_str().unwrap_or("");
    match chrono::DateTime::parse_from_rfc3339(at) {
        Ok(t) => t
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
        Err(_) => at.to_owned(),
    }
}

/// The accounts GitLab makes for the tokens of a project or a group, and service accounts.
fn is_bot(login: &str) -> bool {
    ((login.starts_with("project_") || login.starts_with("group_")) && login.contains("_bot"))
        || login.starts_with("service_account_")
}

fn repo_from(v: &Value) -> Option<Repo> {
    let level = |of: &str| v["permissions"][of]["access_level"].as_u64().unwrap_or(0);
    let name = of_gitlab(v["path_with_namespace"].as_str()?);
    Some(Repo {
        private: v["visibility"] != "public",
        default_branch: v["default_branch"].as_str().unwrap_or("main").into(),
        description: text(&v["description"]),
        can_push: level("project_access").max(level("group_access")) >= DEVELOPER,
        name: Some(name).filter(|n| valid_repo(n))?,
    })
}

fn verdict(v: &Value) -> Verdict {
    match v["status"].as_str().unwrap_or("") {
        "success" => Verdict::Passed,
        // Allowed to fail: the pipeline goes on without it.
        "failed" if v["allow_failure"] == true => Verdict::Aside,
        "failed" => Verdict::Failed,
        "canceled" | "skipped" | "manual" => Verdict::Aside,
        _ => Verdict::Pending,
    }
}

fn job(v: &Value, under: &str) -> Check {
    let name = text(&v["name"]);
    let stage = text(&v["stage"]);
    let why = text(&v["failure_reason"]).replace('_', " ");
    Check {
        name: if under.is_empty() {
            name
        } else {
            format!("{under} / {name}")
        },
        verdict: verdict(v),
        job: v["id"].as_u64(),
        note: [stage, why]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(": "),
    }
}

/// The first note of a thread, or one of its answers; `None`: not something a person said to everyone.
fn note(v: &Value, first: Option<u64>, writer: bool) -> Option<Comment> {
    if v["system"] == true || v["internal"] == true || v["confidential"] == true {
        return None;
    }
    let body = text(&v["body"]);
    let at = &v["position"];
    let line = at["new_line"].as_u64().or_else(|| at["old_line"].as_u64());
    let path = at["new_path"].as_str().or_else(|| at["old_path"].as_str());
    let author = text(&v["author"]["username"]);
    let bot = is_bot(&author);
    Some(Comment {
        id: format!("n{}", v["id"].as_u64()?),
        // Anyone can type the mark: it proves nothing by itself.
        ours: writer && body.trim_end().ends_with(MARK),
        // A bot is listened to when the administrator names it, as on GitHub.
        association: if writer && !bot { WRITER } else { "NONE" }.into(),
        bot,
        author,
        at: utc(&v["created_at"]),
        body: body.replace(MARK, "").trim().to_owned(),
        place: match (path, line) {
            (Some(p), Some(l)) => format!("{p}:{l}"),
            (Some(p), None) => p.to_owned(),
            _ => String::new(),
        },
        parent: first.map(|n| format!("n{n}")),
        review: String::new(),
    })
}

impl GitLab {
    pub fn new(web: &str) -> GitLab {
        GitLab {
            rest: Rest::new(Forge::GitLab, &format!("{web}/api/v4"), web),
            rights: Mutex::default(),
        }
    }

    async fn get(&self, token: &str, path: &str) -> Result<Option<Value>, String> {
        self.call(token, Method::GET, path, None).await
    }

    pub async fn account(&self, token: &str) -> Result<Account, String> {
        let v = self
            .get(token, "/user")
            .await?
            .ok_or("GitLab does not know this account")?;
        let login = text(&v["username"]);
        let id = v["id"].as_u64().unwrap_or(0);
        let host = self.web.split('/').nth(2).unwrap_or("gitlab.com");
        let given = |k: &str| {
            v[k].as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        };
        Ok(Account {
            name: given("name").unwrap_or_else(|| login.clone()),
            // The one the person chose there for commits made on the web, which may be the private one.
            email: given("commit_email")
                .unwrap_or_else(|| format!("{id}-{login}@users.noreply.{host}")),
            id,
            login,
        })
    }

    pub async fn repos(&self, token: &str) -> Result<Vec<Repo>, String> {
        let path = format!(
            "/projects?membership=true&archived=false&min_access_level={DEVELOPER}\
             &order_by=last_activity_at&sort=desc"
        );
        let all = self.list(token, &path, None).await?;
        let mine = all.iter().filter_map(repo_from);
        // What was asked for: a role given by a group above is not in the answer.
        Ok(mine
            .map(|r| Repo {
                can_push: true,
                ..r
            })
            .collect())
    }

    pub async fn repo(&self, token: &str, path: &str) -> Result<Option<Repo>, String> {
        let Some(v) = self.get(token, &project(path)).await? else {
            return Ok(None);
        };
        let Some(mut r) = repo_from(&v) else {
            return Ok(None);
        };
        if v["archived"] == true {
            r.can_push = false;
        } else if !r.can_push {
            // The role may come from a group above.
            let me = self.account(token).await?;
            r.can_push = self.writes(token, path, me.id).await?;
        }
        Ok(Some(r))
    }

    pub async fn branches(
        &self,
        token: &str,
        path: &str,
        query: &str,
    ) -> Result<Vec<(String, bool)>, String> {
        let mut at = format!("{}/repository/branches", project(path));
        if !query.is_empty() {
            at.push_str(&format!("?search={}", segment(&format!("^{query}"))));
        }
        let all = self.list(token, &at, None).await?;
        Ok(all
            .iter()
            .filter_map(|b| {
                let name = b["name"].as_str().filter(|n| valid_branch(n))?;
                Some((name.to_owned(), b["protected"] == true))
            })
            .collect())
    }

    pub async fn branch_protected(
        &self,
        token: &str,
        path: &str,
        branch: &str,
    ) -> Result<Option<bool>, String> {
        let at = format!("{}/repository/branches/{}", project(path), segment(branch));
        Ok(self.get(token, &at).await?.map(|b| b["protected"] == true))
    }

    // ------------------------------------------------------------------ merge requests

    pub async fn open_pull(
        &self,
        token: &str,
        path: &str,
        head: &str,
    ) -> Result<Option<String>, String> {
        let at = format!(
            "{}/merge_requests?state=opened&source_branch={}",
            project(path),
            segment(head)
        );
        let v = self.get(token, &at).await?.unwrap_or_default();
        let all = v.as_array().cloned().unwrap_or_default();
        Ok(all
            .iter()
            // The branch of a fork may have the same name.
            .find(|m| m["source_project_id"] == m["target_project_id"])
            .and_then(|m| m["web_url"].as_str().map(str::to_owned)))
    }

    pub async fn create_pull(
        &self,
        token: &str,
        path: &str,
        p: NewPull<'_>,
    ) -> Result<String, String> {
        let title = if p.draft {
            format!("Draft: {}", p.title)
        } else {
            p.title.to_owned()
        };
        let body = json!({"title": title, "description": p.body, "source_branch": p.head,
                          "target_branch": p.base});
        let at = format!("{}/merge_requests", project(path));
        let v = self
            .call(token, Method::POST, &at, Some(body))
            .await?
            .ok_or("GitLab refused the merge request: the token cannot open one here")?;
        v["web_url"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "GitLab opened the merge request without giving its address".into())
    }

    async fn merge_request(&self, token: &str, path: &str, number: u64) -> Result<Value, String> {
        let at = format!("{}/merge_requests/{number}", project(path));
        self.get(token, &at)
            .await?
            .ok_or_else(|| "this merge request does not exist, or the token cannot see it".into())
    }

    pub async fn pull(&self, token: &str, path: &str, number: u64) -> Result<Pull, String> {
        let v = self.merge_request(token, path, number).await?;
        let state = v["state"].as_str().unwrap_or("");
        Ok(Pull {
            title: text(&v["title"]),
            author: text(&v["author"]["username"]),
            body: text(&v["description"]),
            // `locked`: it is being merged.
            open: matches!(state, "opened" | "locked"),
            merged: state == "merged",
            draft: v["draft"] == true,
            head: text(&v["sha"]),
            base: text(&v["diff_refs"]["start_sha"]),
            base_branch: text(&v["target_branch"]),
            // `false` too while GitLab works it out.
            conflict: v["has_conflicts"] == true,
        })
    }

    pub(super) async fn pulls(&self, token: &str, path: &str) -> Result<Vec<Listed>, String> {
        let at = format!(
            "{}/merge_requests?state=opened&order_by=updated_at&per_page=100",
            project(path)
        );
        let v = self.get(token, &at).await?.unwrap_or_default();
        let all = v.as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(all
            .iter()
            .filter_map(|v| {
                Some(Listed {
                    number: v["iid"].as_u64()?,
                    title: title(&v["title"]),
                    author: text(&v["author"]["username"]),
                    draft: v["draft"] == true,
                })
            })
            .collect())
    }

    pub(super) async fn files(
        &self,
        token: &str,
        path: &str,
        number: u64,
    ) -> Result<Vec<FilePatch>, String> {
        let at = format!("{}/merge_requests/{number}/diffs", project(path));
        let all = self.list(token, &at, None).await?;
        let t = |v: &Value| v.as_str().unwrap_or("").to_owned();
        Ok(all
            .iter()
            .map(|v| FilePatch::new(&t(&v["new_path"]), &t(&v["old_path"]), &t(&v["diff"])))
            .collect())
    }

    /// One thread per comment, then the opening words. What went is taken out of `r`: after a failure, only the
    /// rest is to be sent again. (Draft notes would go at once, but with those the person is writing there.)
    pub(super) async fn send_review(
        &self,
        token: &str,
        path: &str,
        r: &mut CodeReview,
    ) -> Result<(), String> {
        const NO: &str = "GitLab refused the comment: the token cannot write one here";
        let of = format!("{}/merge_requests/{}", project(path), r.number);
        // The commits its diff was made of, when it was read: others may have been pushed since.
        let versions = self.get(token, &format!("{of}/versions")).await?;
        let versions = versions.unwrap_or_default();
        let all = versions.as_array().map(Vec::as_slice).unwrap_or_default();
        let read = all.iter().find(|v| v["head_commit_sha"] == r.head.as_str());
        let read =
            read.ok_or("the pull request has changed: fetch it, then read the draft again")?;
        while let Some(c) = r.comments.first() {
            let mut position = json!({
                "position_type": "text",
                "base_sha": read["base_commit_sha"], "start_sha": read["start_commit_sha"],
                "head_sha": r.head,
                "old_path": c.old_path, "new_path": c.path,
            });
            // A line that did not change is named by both.
            for (k, n) in [("old_line", c.old), ("new_line", c.new)] {
                if let Some(n) = n {
                    position[k] = json!(n);
                }
            }
            let body = json!({"body": c.body, "position": position});
            self.call(
                token,
                Method::POST,
                &format!("{of}/discussions"),
                Some(body),
            )
            .await?
            .ok_or(NO)?;
            r.comments.remove(0);
        }
        if !r.summary.is_empty() {
            let body = json!({"body": r.summary});
            self.call(token, Method::POST, &format!("{of}/notes"), Some(body))
                .await?
                .ok_or(NO)?;
            r.summary.clear();
        }
        Ok(())
    }

    pub async fn commit_date(&self, token: &str, path: &str, sha: &str) -> Result<String, String> {
        let at = format!("{}/repository/commits/{}", project(path), segment(sha));
        let v = self.get(token, &at).await?;
        Ok(v.map(|v| utc(&v["committed_date"])).unwrap_or_default())
    }

    /// Whether a pipeline ran for this commit, or for its merge with the target branch.
    async fn is_for(
        &self,
        token: &str,
        path: &str,
        pipeline: &Value,
        head: &str,
    ) -> Result<bool, String> {
        let sha = pipeline["sha"].as_str().unwrap_or("");
        if sha == head {
            return Ok(true);
        }
        let on_merge = pipeline["ref"]
            .as_str()
            .is_some_and(|r| r.starts_with("refs/merge-requests/"));
        if !on_merge {
            return Ok(false);
        }
        let at = format!("{}/repository/commits/{}", project(path), segment(sha));
        let v = self.get(token, &at).await?.unwrap_or_default();
        Ok(v["parent_ids"]
            .as_array()
            .is_some_and(|l| l.iter().any(|p| p == head)))
    }

    /// The jobs of the last pipeline, and of the child pipelines that do not pass.
    pub async fn checks(
        &self,
        token: &str,
        path: &str,
        number: u64,
        head: &str,
    ) -> Result<Vec<Check>, String> {
        let v = self.merge_request(token, path, number).await?;
        let last = &v["head_pipeline"];
        let Some(id) = last["id"].as_u64() else {
            return Ok(Vec::new());
        };
        // Just after a push, the last pipeline is still that of the commit before.
        if !self.is_for(token, path, last, head).await? {
            return Ok(Vec::new());
        }
        let of = format!("{}/pipelines", project(path));
        let jobs = self.list(token, &format!("{of}/{id}/jobs"), None).await?;
        let mut out: Vec<Check> = jobs.iter().map(|j| job(j, "")).collect();
        let mut children = 0;
        for b in self
            .list(token, &format!("{of}/{id}/bridges"), None)
            .await?
        {
            let mut c = job(&b, "");
            // Its number is not that of a job with a log.
            c.job = None;
            let down = &b["downstream_pipeline"];
            let here = down["project_id"].is_u64() && down["project_id"] == last["project_id"];
            let child = down["id"].as_u64().filter(|_| here && children < CHILDREN);
            match (c.verdict, child) {
                (Verdict::Failed | Verdict::Pending, Some(child)) => {
                    children += 1;
                    let jobs = self
                        .list(token, &format!("{of}/{child}/jobs"), None)
                        .await?;
                    out.extend(jobs.iter().map(|j| job(j, &c.name)));
                    // The jobs say the same, one by one.
                    if !out.iter().any(|j| {
                        j.verdict == c.verdict && j.name.starts_with(&format!("{} / ", c.name))
                    }) {
                        out.push(c);
                    }
                }
                _ => {
                    if let Some(url) = down["web_url"].as_str() {
                        c.note = url.to_owned();
                    }
                    out.push(c);
                }
            }
        }
        // It failed, or goes on, for a reason no job tells: its file is not valid, another service…
        let whole = verdict(last);
        if matches!(whole, Verdict::Failed | Verdict::Pending)
            && !out.iter().any(|c| c.verdict == whole)
        {
            let why = text(&last["yaml_errors"]);
            out.push(Check {
                name: "pipeline".into(),
                verdict: whole,
                job: None,
                note: if why.is_empty() {
                    text(&last["web_url"])
                } else {
                    why.chars().take(600).collect()
                },
            });
        }
        Ok(out)
    }

    async fn discussions(
        &self,
        token: &str,
        path: &str,
        number: u64,
    ) -> Result<Vec<Value>, String> {
        let at = format!("{}/merge_requests/{number}/discussions", project(path));
        self.list(token, &at, None).await
    }

    pub async fn comments(
        &self,
        token: &str,
        path: &str,
        number: u64,
    ) -> Result<Vec<Comment>, String> {
        let mut out = Vec::new();
        for d in self.discussions(token, path, number).await? {
            let notes = d["notes"].as_array().cloned().unwrap_or_default();
            let first = notes.first().and_then(|n| n["id"].as_u64());
            for v in &notes {
                let after = first.filter(|f| v["id"].as_u64() != Some(*f));
                out.extend(self.heard(token, path, v, after).await?);
            }
        }
        out.retain(|c| !c.body.is_empty());
        out.sort_by(|a, b| a.at.cmp(&b.at));
        Ok(out)
    }

    /// A note, with what its author may do.
    async fn heard(
        &self,
        token: &str,
        path: &str,
        v: &Value,
        first: Option<u64>,
    ) -> Result<Option<Comment>, String> {
        // Before asking: most notes are GitLab's own.
        if note(v, first, false).is_none() {
            return Ok(None);
        }
        let id = v["author"]["id"].as_u64().unwrap_or(0);
        Ok(note(v, first, self.known_writer(token, path, id).await?))
    }

    pub async fn answer(
        &self,
        token: &str,
        path: &str,
        number: u64,
        to: Option<&str>,
        body: &str,
    ) -> Result<(), String> {
        let of = format!("{}/merge_requests/{number}", project(path));
        let at = match to {
            None => format!("{of}/notes"),
            Some(id) => {
                let gone = "this comment does not exist on this merge request";
                let n: u64 = id
                    .strip_prefix('n')
                    .and_then(|n| n.parse().ok())
                    .ok_or(gone)?;
                let all = self.discussions(token, path, number).await?;
                let thread = all
                    .iter()
                    .find(|d| {
                        d["notes"]
                            .as_array()
                            .is_some_and(|l| l.iter().any(|v| v["id"] == n))
                    })
                    .and_then(|d| d["id"].as_str())
                    .ok_or(gone)?;
                format!("{of}/discussions/{}/notes", segment(thread))
            }
        };
        let body = json!({"body": format!("{body}\n\n{MARK}")});
        self.call(token, Method::POST, &at, Some(body))
            .await?
            .ok_or("GitLab refused the comment: the token cannot write one here")?;
        Ok(())
    }

    pub async fn job_log(&self, token: &str, path: &str, job: u64) -> Result<String, String> {
        let at = format!("{}/jobs/{job}/trace", project(path));
        Ok(tidy_trace(&self.log(token, &at).await?))
    }

    // ------------------------------------------------------------------ people and issues

    /// Whether this account can write to the project, by itself or through a group.
    async fn writes(&self, token: &str, path: &str, id: u64) -> Result<bool, String> {
        if id == 0 {
            return Ok(false);
        }
        let at = format!("{}/members/all/{id}", project(path));
        let v = self.get(token, &at).await?.unwrap_or_default();
        Ok(v["access_level"].as_u64().unwrap_or(0) >= DEVELOPER
            && v["state"].as_str().unwrap_or("active") == "active")
    }

    /// [`GitLab::writes`], remembered for a while: the same people speak in a merge request.
    async fn known_writer(&self, token: &str, path: &str, id: u64) -> Result<bool, String> {
        let key = (path.to_lowercase(), id);
        let lock = || self.rights.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, yes)) = lock()
            .get(&key)
            .filter(|(at, _)| at.elapsed() < RIGHTS_KEPT)
        {
            return Ok(*yes);
        }
        let yes = self.writes(token, path, id).await?;
        let mut m = lock();
        if m.len() > 4096 {
            m.clear();
        }
        m.insert(key, (Instant::now(), yes));
        Ok(yes)
    }

    pub(super) async fn can_write(
        &self,
        token: &str,
        path: &str,
        who: &Who,
    ) -> Result<bool, String> {
        self.writes(token, path, who.id).await
    }

    pub(super) async fn issues(
        &self,
        token: &str,
        path: &str,
        label: &str,
    ) -> Result<Vec<Found>, String> {
        // A confidential one is left out: the merge request would tell it.
        let at = format!(
            "{}/issues?state=opened&confidential=false&order_by=created_at&sort=asc&labels={}",
            project(path),
            segment(label)
        );
        let all = self.list(token, &at, None).await?;
        Ok(all
            .iter()
            .filter(|v| v["confidential"] != true)
            .filter_map(|v| {
                Some(Found {
                    number: v["iid"].as_u64()?,
                    title: title(&v["title"]),
                    updated: text(&v["updated_at"]),
                })
            })
            .collect())
    }

    pub(super) async fn labelled_by(
        &self,
        token: &str,
        path: &str,
        number: u64,
        label: &str,
    ) -> Result<Option<(u64, Who)>, String> {
        let at = format!("{}/issues/{number}/resource_label_events", project(path));
        let events = self.list(token, &at, None).await?;
        Ok(labelled(&events, label))
    }

    pub(super) async fn issue(
        &self,
        token: &str,
        path: &str,
        number: u64,
    ) -> Result<IssueText, String> {
        let at = format!("{}/issues/{number}", project(path));
        let gone = "this issue does not exist, or the token cannot see it";
        let v = self.get(token, &at).await?.ok_or(gone)?;
        if v["confidential"] == true {
            return Err("this issue is confidential: it is not read here".into());
        }
        let notes = format!("{at}/notes?sort=asc&order_by=created_at");
        let mut comments = Vec::new();
        for n in self.list(token, &notes, None).await? {
            comments.extend(self.heard(token, path, &n, None).await?);
        }
        let by = v["author"]["id"].as_u64().unwrap_or(0);
        let writer = self.known_writer(token, path, by).await?;
        let labels = v["labels"].as_array().cloned().unwrap_or_default();
        Ok(IssueText {
            state: match v["state"].as_str() {
                Some("opened") => "open".into(),
                _ => text(&v["state"]),
            },
            title: text(&v["title"]),
            author: text(&v["author"]["username"]),
            association: if writer { WRITER } else { "NONE" }.into(),
            labels: labels.iter().map(text).collect(),
            body: text(&v["description"]),
            comments,
        })
    }
}

/// The last time the label was put: its id, and who did it. An event about a label deleted since names none.
fn labelled(events: &[Value], label: &str) -> Option<(u64, Who)> {
    events
        .iter()
        .filter(|e| e["action"] == "add")
        .filter(|e| {
            e["label"]["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(label))
        })
        .filter_map(|e| {
            let who = Who {
                login: text(&e["user"]["username"]),
                id: e["user"]["id"].as_u64().unwrap_or(0),
            };
            Some((e["id"].as_u64()?, who))
        })
        .max_by_key(|e| e.0)
}

/// The lines of a job, up to the end of its own script: the runner then keeps the caches and the artifacts,
/// which would fill the end of the log.
fn tidy_trace(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut script_end = None;
    for l in raw.lines() {
        // `2026-01-02T03:04:05.123456Z 00O text`; `00O+`: goes on with the line before.
        let (more, l) = match l.split_once(' ') {
            Some((t, rest)) if t.len() >= 20 && t.ends_with('Z') && t.as_bytes()[10] == b'T' => {
                match (rest.as_bytes(), rest.get(4..)) {
                    ([a, b, b'O' | b'E', c @ (b' ' | b'+'), ..], Some(text))
                        if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() =>
                    {
                        (*c == b'+', text)
                    }
                    _ => (false, rest),
                }
            }
            _ => (false, l),
        };
        if ["step_script", "build_script"]
            .iter()
            .any(|s| l.contains("section_end:") && l.contains(s))
        {
            script_end = Some(lines.len());
        }
        // A carriage return starts the line again: what was under it is not seen.
        let seen = l.split('\r').map(plain).rfind(|p| !p.is_empty());
        let seen = seen.unwrap_or_default();
        if seen.starts_with("section_start:") || seen.starts_with("section_end:") {
            continue;
        }
        match lines.last_mut().filter(|_| more) {
            Some(last) => last.push_str(&seen),
            None => lines.push(seen),
        }
    }
    let end = lines.iter().rfind(|l| l.starts_with("ERROR: Job failed"));
    let end = end.cloned();
    if let Some(n) = script_end {
        lines.truncate(n);
        lines.extend(end);
    }
    around_errors(&lines, |l| l.starts_with("ERROR: "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trace_ends_with_the_script_and_not_with_the_runner() {
        // The form of a log of gitlab.com.
        let at = "2026-12-24T14:33:06.949539Z ";
        let raw = [
            format!("{at}00O section_start:1798122477:step_script\r\u{1b}[0K"),
            format!("{at}00O+\u{1b}[0K\u{1b}[36;1mExecuting the script\u{1b}[0;m\u{1b}[0;m"),
            format!("{at}01O $ make test"),
            format!("{at}01O 10%\r50%\r100%"),
            format!("{at}01E \u{1b}[31mpanier.test.js: expected 3\u{1b}[0;m"),
            format!("{at}00O section_end:1798122787:step_script\r\u{1b}[0K"),
            format!("{at}00O+section_start:1798122787:upload_artifacts\r\u{1b}[0K"),
            format!("{at}01O Uploading artifacts... 201 Created"),
            format!("{at}00O section_end:1798122787:upload_artifacts\r\u{1b}[0K"),
            format!("{at}00O \u{1b}[31;1mERROR: Job failed: exit code 2\u{1b}[0;m"),
        ]
        .join("\n");
        assert_eq!(
            tidy_trace(&raw),
            "Executing the script\n$ make test\n100%\npanier.test.js: expected 3\nERROR: Job failed: exit code 2"
        );
        // Without times, as older runners write it, and without sections.
        assert_eq!(tidy_trace("a\nERROR: Job failed\n"), "a\nERROR: Job failed");
        assert_eq!(tidy_trace("é"), "é");
    }

    #[test]
    fn a_job_that_may_fail_asks_for_nothing() {
        let v = |status: &str, may: bool| verdict(&json!({"status": status, "allow_failure": may}));
        assert_eq!(v("success", false), Verdict::Passed);
        assert_eq!(v("failed", false), Verdict::Failed);
        assert_eq!(v("failed", true), Verdict::Aside);
        assert_eq!(v("manual", false), Verdict::Aside);
        for s in ["created", "pending", "running", "waiting_for_resource"] {
            assert_eq!(v(s, false), Verdict::Pending, "{s}");
        }
    }

    #[test]
    fn who_speaks_and_to_whom() {
        let said = |more: Value| {
            let mut v = json!({"id": 5, "body": "Rename it", "system": false,
                "author": {"id": 2, "username": "ann"}, "created_at": "2026-01-02T01:00:00.123+02:00"});
            v.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            v
        };
        let c = note(&said(json!({})), None, true).unwrap();
        assert!(c.trusted(&[]) && !c.ours && !c.bot);
        assert_eq!(
            (c.id.as_str(), c.at.as_str()),
            ("n5", "2026-01-01T23:00:00Z")
        );
        assert!(!note(&said(json!({})), None, false).unwrap().trusted(&[]));
        // GitLab's own words, and those for the team only.
        for k in ["system", "internal", "confidential"] {
            assert!(note(&said(json!({k: true})), None, true).is_none(), "{k}");
        }
        let marked = said(json!({"body": format!("done\n\n{MARK}")}));
        assert!(note(&marked, None, true).unwrap().ours);
        assert!(!note(&marked, None, false).unwrap().ours);
        // A bot of the project can write: it is heard when it is named.
        let bot = json!({"author": {"id": 3, "username": "project_12_bot_ab"}});
        let c = note(&said(bot), Some(4), true).unwrap();
        assert!(c.bot && !c.trusted(&[]) && c.trusted(&["project_12_bot_ab".into()]));
        assert_eq!(c.parent.as_deref(), Some("n4"));
        let on = json!({"position": {"new_path": "a.rs", "new_line": null, "old_path": "a.rs", "old_line": 3}});
        assert_eq!(note(&said(on), None, true).unwrap().place, "a.rs:3");
    }

    #[test]
    fn the_last_labelling_counts() {
        let e = |id: u64, action: &str, label: Value| json!({"id": id, "action": action, "label": label, "user": {"id": id, "username": "u"}});
        let events = [
            e(1, "add", json!({"name": "neo"})),
            e(2, "remove", json!({"name": "neo"})),
            e(3, "add", json!({"name": "Neo"})),
            e(4, "add", json!({"name": "bug"})),
            e(5, "add", Value::Null),
        ];
        assert_eq!(labelled(&events, "neo").unwrap().0, 3);
        assert!(labelled(&events, "other").is_none());
    }
}
