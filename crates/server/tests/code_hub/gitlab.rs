//! A GitLab played here: its REST API (v4) for one project in nested groups, in the form gitlab.com answers,
//! its sign-in by a code, and the same `git http-backend`.

use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use serde_json::{json, Value};

use super::{git, Hub};

pub const TOKEN: &str = "glpat-secretOfTheTests0123";
pub const TOKEN_ENV: &str = "CODE_MODE_TESTS_GITLAB";
pub const PATH: &str = "acme/shop/app";
pub const REPO: &str = "gitlab:acme/shop/app";
/// The commit a pipeline ran on: the merge of the two branches.
const MERGED: &str = "abababababababababababababababababababab";

fn not_found() -> Response {
    let why = json!({"message": "404 Not found"});
    (StatusCode::NOT_FOUND, Json(why)).into_response()
}

/// Without `%2F` and the like (the crate that does it is not one of the terminal's).
fn decoded(s: &str) -> String {
    let mut parts = s.split('%');
    let mut out = parts.next().unwrap_or("").to_owned();
    for p in parts {
        let byte = u8::from_str_radix(&p[..2], 16).unwrap();
        out.push(char::from(byte));
        out.push_str(&p[2..]);
    }
    out
}

/// `ann` can write, by her group; `eve` is nobody here; the bot is that of a token of the project.
pub fn author(login: &str) -> Value {
    let id = match login {
        "octo" => 7,
        "ann" => 2,
        "eve" => 3,
        "tri" => 5,
        _ => 4,
    };
    json!({"id": id, "username": login, "name": login, "state": "active"})
}

impl Hub {
    pub async fn start_gitlab() -> Arc<Hub> {
        Hub::play(true, PATH).await
    }

    pub async fn answer_as_gitlab(
        &self,
        m: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let path = uri.path();
        if path.starts_with(&format!("/{PATH}.git/")) {
            let basic = base64::engine::general_purpose::STANDARD.encode(format!("oauth2:{TOKEN}"));
            if !auth.eq_ignore_ascii_case(&format!("basic {basic}")) {
                self.strangers.lock().unwrap().push(path.to_owned());
                return StatusCode::UNAUTHORIZED.into_response();
            }
            return self.backend(m, &uri, &headers, body).await;
        }
        if path == "/oauth/authorize_device" {
            return Json(json!({"device_code": "dev1", "user_code": "0A44L90H",
                "verification_uri": "https://gitlab.com/oauth/device",
                "verification_uri_complete": "https://gitlab.com/oauth/device?user_code=0A44L90H",
                "expires_in": 300, "interval": 1}))
            .into_response();
        }
        if path == "/oauth/token" {
            return self.grant(&String::from_utf8_lossy(&body));
        }
        if auth != format!("Bearer {TOKEN}") {
            self.strangers.lock().unwrap().push(path.to_owned());
            let why = json!({"message": "401 Unauthorized"});
            return (StatusCode::UNAUTHORIZED, Json(why)).into_response();
        }
        let project = json!({"id": 12, "path_with_namespace": PATH, "visibility": "private",
            "default_branch": "main", "description": "The shop", "archived": false,
            // The role comes from the group above: it is not said here.
            "permissions": {"project_access": null, "group_access": null}});
        let encoded = PATH.replace('/', "%2F");
        let Some(rest) = path.strip_prefix("/api/v4/") else {
            return not_found();
        };
        let of = format!("projects/{encoded}");
        if rest == "user" {
            return Json(
                json!({"id": 7, "username": "octo", "name": "Octo Cat", "commit_email": ""}),
            )
            .into_response();
        }
        if rest == "projects" {
            return Json(json!([project])).into_response();
        }
        if rest == of {
            return Json(project).into_response();
        }
        match rest.strip_prefix(&format!("{of}/")) {
            Some(at) => self.project(&m, at, uri.query().unwrap_or(""), &body),
            None => not_found(),
        }
    }

    /// A sign-in, then its renewals: each refresh token serves once. `talk.lasts`: the seconds of a token.
    fn grant(&self, form: &str) -> Response {
        let refused =
            |why: &str| (StatusCode::BAD_REQUEST, Json(json!({"error": why}))).into_response();
        let mut talk = self.talk.lock().unwrap();
        let n = talk["renewed"].as_u64().unwrap_or(0);
        if form.contains("refresh_token=") {
            if !form.contains(&format!("refresh_token=again{n}&")) || talk["revoked"] == true {
                return refused("invalid_grant");
            }
            talk["renewed"] = json!(n + 1);
        }
        let next = talk["renewed"].as_u64().unwrap_or(0);
        let lasts = talk["lasts"].as_u64().unwrap_or(7200);
        Json(
            json!({"access_token": TOKEN, "token_type": "Bearer", "expires_in": lasts,
            "refresh_token": format!("again{next}"), "scope": "api"}),
        )
        .into_response()
    }

    fn project(&self, m: &Method, at: &str, query: &str, body: &[u8]) -> Response {
        let talk = self.talk.lock().unwrap().clone();
        let list = |k: &str| Json(talk.get(k).cloned().unwrap_or(json!([]))).into_response();
        let head = |branch: &str| git(&self.bare(), &["rev-parse", branch]);
        if m == Method::POST {
            let mut v: Value = serde_json::from_slice(body).unwrap();
            if at == "merge_requests" {
                v["web_url"] = json!(format!("https://gitlab.com/{PATH}/-/merge_requests/1"));
                v["source_project_id"] = json!(12);
                v["target_project_id"] = json!(12);
                self.pulls.lock().unwrap().push(v.clone());
                return (StatusCode::CREATED, Json(v)).into_response();
            }
            let text = match v["position"].is_object() {
                true => v.to_string(),
                false => v["body"].as_str().unwrap().to_owned(),
            };
            // `talk.refuses`: a comment on this line is.
            if talk["refuses"].is_u64() && v["position"]["new_line"] == talk["refuses"] {
                let why = json!({"message": "400 Bad request - Note line_code can't be blank"});
                return (StatusCode::BAD_REQUEST, Json(why)).into_response();
            }
            self.answers.lock().unwrap().push((at.to_owned(), text));
            return (StatusCode::CREATED, Json(json!({"id": 1}))).into_response();
        }
        if let Some(id) = at.strip_prefix("members/all/") {
            let level = match id {
                "7" => 40,
                "2" | "4" => 30,
                "5" => 20,
                _ => return not_found(),
            };
            return Json(
                json!({"id": id.parse::<u64>().unwrap(), "access_level": level, "state": "active"}),
            )
            .into_response();
        }
        if let Some(b) = at.strip_prefix("repository/branches/") {
            let b = decoded(b);
            return match self.branches().contains(&b) {
                true => Json(json!({"name": b, "protected": b == "main"})).into_response(),
                false => not_found(),
            };
        }
        if let Some(sha) = at.strip_prefix("repository/commits/") {
            let parents = if sha == MERGED {
                json!([
                    head("main"),
                    talk["ran_on"]
                        .as_str()
                        .map_or_else(|| head(&self.work_branch()), str::to_owned)
                ])
            } else {
                json!([])
            };
            return Json(json!({"id": sha, "parent_ids": parents,
                "committed_date": "2026-01-01T02:00:00.000+02:00"}))
            .into_response();
        }
        match at {
            "repository/branches" => {
                let start = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("search="))
                    .map(decoded)
                    .unwrap_or_default();
                let start = start.trim_start_matches('^');
                Json(json!(self
                    .branches()
                    .iter()
                    .filter(|b| b.starts_with(start))
                    .map(|b| json!({"name": b, "protected": b == "main"}))
                    .collect::<Vec<_>>()))
                .into_response()
            }
            "merge_requests" => Json(json!(*self.pulls.lock().unwrap())).into_response(),
            "merge_requests/1" => {
                let sha = self.head_of_pull(&talk);
                let mut v = json!({"iid": 1, "title": "The work", "state": "opened", "draft": false,
                    "sha": sha, "target_branch": "main", "has_conflicts": false,
                    "detailed_merge_status": "ci_must_pass",
                    "diff_refs": {"base_sha": "b", "start_sha": "b", "head_sha": sha},
                    "head_pipeline": talk["pipeline"]});
                if let Some(more) = talk["pull"].as_object() {
                    v.as_object_mut().unwrap().extend(more.clone());
                }
                Json(v).into_response()
            }
            "merge_requests/1/discussions" => list("discussions"),
            "merge_requests/1/diffs" => list("diffs"),
            "merge_requests/1/versions" => Json(json!([
                {"id": 2, "head_commit_sha": "later", "base_commit_sha": "c", "start_commit_sha": "c"},
                {"id": 1, "head_commit_sha": self.head_of_pull(&talk), "base_commit_sha": "b", "start_commit_sha": "b"},
            ]))
            .into_response(),
            "pipelines/50/jobs" => list("jobs"),
            "pipelines/50/bridges" => list("bridges"),
            "pipelines/51/jobs" => list("child_jobs"),
            "jobs/9/trace" => "2026-01-02T03:04:05.123456Z 01O test a ... FAILED\n2026-01-02T03:04:05.123456Z 00O section_end:1:step_script\r\n2026-01-02T03:04:05.123456Z 00O Uploading artifacts\n2026-01-02T03:04:05.123456Z 00O ERROR: Job failed: exit code 1\n".into_response(),
            "issues" => {
                let asked = ["state=opened", "labels=neo", "confidential=false"]
                    .iter()
                    .all(|q| query.contains(q));
                Json(if asked && talk["issue"].is_object() {
                    json!([talk["issue"]])
                } else {
                    json!([])
                })
                .into_response()
            }
            "issues/7" => Json(talk["issue"].clone()).into_response(),
            "issues/7/notes" => list("issue_notes"),
            "issues/7/resource_label_events" => list("events"),
            _ => not_found(),
        }
    }

    /// The pipeline of the merge request, which ran on the merge of its two branches.
    pub fn pipeline(status: &str) -> Value {
        json!({"id": 50, "project_id": 12, "sha": MERGED, "ref": "refs/merge-requests/1/merge",
            "status": status, "source": "merge_request_event", "yaml_errors": null,
            "web_url": "https://gitlab.com/acme/shop/app/-/pipelines/50"})
    }
}
