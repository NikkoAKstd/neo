//! What the tests of the mode Code run on (the server's, and the terminal's): a GitHub played here (its REST API,
//! and the real `git http-backend` over a bare repository), and a runner that really runs `sh` in one folder
//! per workspace in place of the daemon.
#![allow(dead_code)]

pub mod gitlab;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use neo_tools::daemon::bytes::{is_bytes_tool, BytesRunner};
use neo_tools::daemon::server::{CallCtx, ExecCall, ToolRunner};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::Output;
use serde_json::{json, Value};

/// A key for the vault of these tests.
pub const VAULT_KEY: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
pub const TOKEN: &str = "ghp_secretOfTheTests0123456789";
pub const TOKEN_ENV: &str = "CODE_MODE_TESTS_GITHUB";
pub const REPO: &str = "acme/app";

// ------------------------------------------------------------------ the workspaces

pub struct Shell {
    pub base: PathBuf,
    pub bytes: BytesRunner,
    /// `(workspace key, tool, args)`.
    pub calls: Mutex<Vec<(String, String, Value)>>,
    /// The unit forbids namespaces: a command asked without network is refused, as the daemon does.
    pub no_isolation: std::sync::atomic::AtomicBool,
}

impl Shell {
    pub fn new(base: &Path) -> Arc<Shell> {
        let root = Arc::new(WorkspaceRoot::open(base, 1 << 30).unwrap());
        Arc::new(Shell {
            base: base.to_owned(),
            bytes: BytesRunner::new(root),
            calls: Mutex::default(),
            no_isolation: Default::default(),
        })
    }

    /// The folders of the code sessions.
    pub fn clones(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.base)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("c_"))
            .collect()
    }

    /// `n` folders are left: the daemon deletes one without an answer to wait for.
    pub async fn left(&self, n: usize) {
        for _ in 0..250 {
            if self.clones().len() == n {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(self.clones().len(), n);
    }

    pub fn clone_dir(&self) -> PathBuf {
        let all = self.clones();
        assert_eq!(all.len(), 1, "{all:?}");
        all[0].clone()
    }

    pub fn setups(&self) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let envk = calls.iter().filter(|c| c.2["envk"].is_object());
        envk.map(|c| c.2.clone()).collect()
    }
}

pub struct Runner(pub Arc<Shell>);

#[async_trait]
impl ToolRunner for Runner {
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        let s = &self.0;
        s.calls.lock().unwrap().push((
            call.session_id.clone(),
            call.tool.clone(),
            call.args.clone(),
        ));
        if is_bytes_tool(&call.tool) {
            return s.bytes.exec(call, ctx).await;
        }
        if call.tool != "shell_exec" {
            return Err("unknown_tool".into());
        }
        if call.args["net"]["mode"] == "deny"
            && s.no_isolation.load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(Output {
                ok: false,
                content: format!(
                    "cannot start /bin/sh with the {} (Operation not permitted (os error 1))",
                    neo_tools::client::ISOLATION_REFUSED
                ),
                truncated: false,
            });
        }
        let dir = s.base.join(&call.session_id);
        std::fs::create_dir_all(&dir).unwrap();
        let cmd = call.args["command"].as_str().unwrap_or("").to_owned();
        let vars = call.args["envk"]["vars"].as_object().cloned();
        let vars = vars.unwrap_or_default();
        let vars = vars.iter().map(|(k, v)| (k, v.as_str().unwrap_or("")));
        let o = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .current_dir(&dir)
            .envs(vars)
            .env("HOME", "/nonexistent")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .await
            .map_err(|e| e.to_string())?;
        let mut content = String::from_utf8_lossy(&o.stdout).into_owned();
        content.push_str(&String::from_utf8_lossy(&o.stderr));
        let code = o.status.code().unwrap_or(-1);
        content.push_str(&format!("\n[exit code {code}]"));
        Ok(Output {
            ok: code == 0,
            content,
            truncated: false,
        })
    }

    async fn drop_workspace(&self, key: &str) -> Result<(), String> {
        let _ = std::fs::remove_dir_all(self.0.base.join(key));
        Ok(())
    }
}

// ------------------------------------------------------------------ GitHub

pub struct Hub {
    /// Plays GitLab instead ([`gitlab`]).
    pub gitlab: bool,
    /// The path of its repository.
    pub path: &'static str,
    pub dir: tempfile::TempDir,
    pub addr: std::net::SocketAddr,
    pub pulls: Mutex<Vec<Value>>,
    /// What GitHub says of the pull request 1: `checks`, `comments`, `line_comments`, `reviews`, `pull`.
    pub talk: Mutex<Value>,
    /// What was written on it: `(path, body)`.
    pub answers: Mutex<Vec<(String, String)>>,
    /// Requests that came without the token.
    pub strangers: Mutex<Vec<String>>,
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .envs([
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@example.com"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@example.com"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

impl Hub {
    pub async fn start() -> Arc<Hub> {
        Hub::play(false, REPO).await
    }

    pub async fn play(gitlab: bool, path: &'static str) -> Arc<Hub> {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join(format!("{path}.git"));
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        // What GitHub allows.
        git(&bare, &["config", "http.receivepack", "true"]);
        git(
            &bare,
            &["config", "uploadpack.allowReachableSHA1InWant", "true"],
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = Arc::new(Hub {
            gitlab,
            path,
            dir,
            addr: listener.local_addr().unwrap(),
            pulls: Mutex::default(),
            talk: Mutex::new(json!({})),
            answers: Mutex::default(),
            strangers: Mutex::default(),
        });
        for n in 1..=3 {
            hub.commit("main", &format!("f{n}.txt"), "one\n");
        }
        hub.commit("feature", "feature.txt", "x\n");
        let h = hub.clone();
        let app = axum::Router::new().fallback(
            move |m: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let h = h.clone();
                async move {
                    if h.gitlab {
                        h.answer_as_gitlab(m, uri, headers, body).await
                    } else {
                        h.answer(m, uri, headers, body).await
                    }
                }
            },
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        hub
    }

    /// The server of a test works with this forge, and has no access to the other.
    pub fn is_for(&self, c: &mut neo_store::config::Config) {
        let url = format!("http://{}", self.addr);
        c.code.token_env = "CODE_MODE_TESTS_NOT_SET".into();
        c.code.gitlab.token_env = "CODE_MODE_TESTS_NOT_SET".into();
        if self.gitlab {
            c.code.gitlab.web_url = url;
            c.code.gitlab.token_env = gitlab::TOKEN_ENV.into();
        } else {
            c.code.api_url.clone_from(&url);
            c.code.web_url = url;
            c.code.token_env = TOKEN_ENV.into();
        }
    }

    pub fn bare(&self) -> PathBuf {
        self.dir.path().join(format!("{}.git", self.path))
    }

    /// Someone else pushes a commit.
    pub fn commit(&self, branch: &str, file: &str, text: &str) {
        let bare = self.bare();
        let work = tempfile::tempdir().unwrap();
        let w = work.path();
        git(w, &["init", "-q", "-b", branch]);
        let url = bare.to_string_lossy().into_owned();
        for from in [branch, "main"] {
            let has = Command::new("git")
                .args(["rev-parse", "-q", "--verify", &format!("refs/heads/{from}")])
                .current_dir(&bare)
                .output()
                .unwrap()
                .status
                .success();
            if has {
                git(w, &["pull", "-q", &url, from]);
                break;
            }
        }
        std::fs::write(w.join(file), text).unwrap();
        git(w, &["add", "-A"]);
        git(w, &["commit", "-q", "-m", &format!("add {file}")]);
        git(
            w,
            &["push", "-q", &url, &format!("HEAD:refs/heads/{branch}")],
        );
    }

    pub fn branches(&self) -> Vec<String> {
        let args = ["for-each-ref", "--format=%(refname:short)", "refs/heads"];
        git(&self.bare(), &args)
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The branch made by Neo.
    pub fn work_branch(&self) -> String {
        let all = self.branches();
        let mine: Vec<&String> = all.iter().filter(|b| b.starts_with("neo/")).collect();
        assert_eq!(mine.len(), 1, "{all:?}");
        mine[0].clone()
    }

    pub fn log(&self, branch: &str) -> Vec<String> {
        git(&self.bare(), &["log", "--format=%s", branch])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    pub async fn answer(&self, m: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let path = uri.path();
        if path.starts_with("/acme/app.git/") {
            let basic =
                base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{TOKEN}"));
            if !auth.eq_ignore_ascii_case(&format!("basic {basic}")) {
                self.strangers.lock().unwrap().push(path.to_owned());
                return StatusCode::UNAUTHORIZED.into_response();
            }
            return self.backend(m, &uri, &headers, body).await;
        }
        if path == "/storage/log" {
            // Another host in reality: the token has no business there.
            let clean = auth.is_empty() && uri.query() == Some("sig=1");
            let log = "2026-01-02T03:04:05.1234567Z test a ... FAILED\n2026-01-02T03:04:05.1234567Z ##[error]exit code 1\n";
            return if clean { log } else { "the token leaked" }.into_response();
        }
        if path == "/login/device/code" {
            return Json(json!({"device_code": "dev1", "user_code": "ABCD-1234", "verification_uri": "https://github.com/login/device", "interval": 1, "expires_in": 900})).into_response();
        }
        if path == "/login/oauth/access_token" {
            return Json(json!({"access_token": TOKEN})).into_response();
        }
        if auth != format!("Bearer {TOKEN}") {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"message": "Bad credentials"})),
            )
                .into_response();
        }
        let repo = json!({"full_name": REPO, "private": true, "default_branch": "main", "description": "The app", "permissions": {"push": true}});
        match (m, path) {
            (Method::GET, "/user") => {
                Json(json!({"login": "octo", "id": 7, "name": "Octo Cat"})).into_response()
            }
            (Method::GET, "/user/repos") => Json(json!([repo])).into_response(),
            (Method::GET, "/repos/acme/app") => Json(repo).into_response(),
            (Method::GET, "/repos/acme/app/branches") => Json(json!(self
                .branches()
                .iter()
                .map(|b| json!({"name": b, "protected": b == "main"}))
                .collect::<Vec<_>>()))
            .into_response(),
            (Method::GET, p) if p.starts_with("/repos/acme/app/branches/") => {
                let b = p.rsplit('/').next().unwrap();
                if self.branches().iter().any(|x| x == b) {
                    Json(json!({"name": b, "protected": b == "main"})).into_response()
                } else {
                    StatusCode::NOT_FOUND.into_response()
                }
            }
            // The issue 7 as `talk.issue` says it: labelled by `labeler`, whose right is `right`.
            (Method::GET, "/repos/acme/app/issues") => {
                let talk = self.talk.lock().unwrap().clone();
                let q = uri.query().unwrap_or("");
                let asked = q.contains("state=open") && q.contains("labels=neo");
                let list = if asked && talk["issue"].is_object() {
                    json!([
                        {"number": 6, "title": "A pull request", "pull_request": {"url": "x"}, "updated_at": "t"},
                        talk["issue"],
                    ])
                } else {
                    json!([])
                };
                Json(list).into_response()
            }
            (Method::GET, "/repos/acme/app/pulls") => {
                Json(json!(*self.pulls.lock().unwrap())).into_response()
            }
            (Method::POST, "/repos/acme/app/pulls") => {
                let mut v: Value = serde_json::from_slice(&body).unwrap();
                v["html_url"] = json!("https://github.com/acme/app/pull/1");
                self.pulls.lock().unwrap().push(v.clone());
                (StatusCode::CREATED, Json(v)).into_response()
            }
            (m, p) => self.pull_one(m, p, &body, &headers),
        }
    }

    /// The pull request 1, whose head is the work branch.
    fn pull_one(&self, m: Method, path: &str, body: &[u8], headers: &HeaderMap) -> Response {
        let talk = self.talk.lock().unwrap().clone();
        let list = |k: &str| Json(talk.get(k).cloned().unwrap_or(json!([]))).into_response();
        let Some(path) = path.strip_prefix("/repos/acme/app/") else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if m == Method::POST {
            let v: Value = serde_json::from_slice(body).unwrap();
            // A review: with its comments.
            let text = match v["comments"].is_array() {
                true => v.to_string(),
                false => v["body"].as_str().unwrap().to_owned(),
            };
            self.answers.lock().unwrap().push((path.to_owned(), text));
            return (StatusCode::CREATED, Json(json!({"id": 1}))).into_response();
        }
        match path {
            "pulls/1" => {
                let head = self.head_of_pull(&talk);
                let mut v = json!({"title": "The work", "state": "open", "merged": false,
                    "mergeable": true, "mergeable_state": "unstable",
                    "head": {"sha": head}, "base": {"sha": "b", "ref": "main"}});
                if let Some(more) = talk["pull"].as_object() {
                    v.as_object_mut().unwrap().extend(more.clone());
                }
                Json(v).into_response()
            }
            "issues/1/comments" => list("comments"),
            "issues/7" => Json(talk["issue"].clone()).into_response(),
            "issues/7/comments" => list("issue_comments"),
            "issues/7/events" => list("events"),
            p if p.starts_with("collaborators/") && p.ends_with("/permission") => {
                let who = p.split('/').nth(1).unwrap();
                match talk["rights"][who].as_str() {
                    Some(r) => Json(json!({"permission": r})).into_response(),
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }
            "pulls/1/comments" => list("line_comments"),
            "pulls/1/reviews" => list("reviews"),
            "pulls/1/files" => list("files"),
            "pulls/comments/12" => Json(json!({"id": 12, "in_reply_to_id": 11,
                "pull_request_url": "https://api.github.com/repos/acme/app/pulls/1"}))
            .into_response(),
            "actions/jobs/9/logs" => {
                // As another host, so that the client must drop the token.
                let port = headers["host"]
                    .to_str()
                    .unwrap()
                    .rsplit(':')
                    .next()
                    .unwrap();
                let to = format!("http://localhost:{port}/storage/log?sig=1");
                (StatusCode::FOUND, [("location", to)]).into_response()
            }
            p if p.ends_with("/check-runs") => {
                if talk["no_checks_right"] == true {
                    let why = json!({"message": "Resource not accessible"});
                    return (StatusCode::FORBIDDEN, Json(why)).into_response();
                }
                Json(json!({"check_runs": talk["checks"]})).into_response()
            }
            p if p.ends_with("/status") => Json(json!({"statuses": []})).into_response(),
            "actions/runs" => Json(json!({"workflow_runs": [{"id": 5}]})).into_response(),
            "actions/runs/5/jobs" => Json(json!({"jobs": talk["checks"]})).into_response(),
            p if p.starts_with("commits/") => Json(json!({"commit": {"committer":
                {"date": "2026-01-01T00:00:00Z"}}}))
            .into_response(),
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }

    /// The work branch, or the pull request of someone else (`talk.stranger`).
    fn head_of_pull(&self, talk: &Value) -> String {
        match talk["stranger"].as_str() {
            Some(sha) => sha.to_owned(),
            None => git(&self.bare(), &["rev-parse", &self.work_branch()]),
        }
    }

    /// Someone without a branch here writes `text` in `file` for the pull request 1.
    pub fn stranger(&self, file: &str, text: &str) -> String {
        let kept = match self.gitlab {
            true => "refs/merge-requests/1/head",
            false => "refs/pull/1/head",
        };
        self.commit("stranger", file, text);
        let bare = self.bare();
        let sha = git(&bare, &["rev-parse", "stranger"]);
        git(&bare, &["update-ref", kept, &sha]);
        self.talk.lock().unwrap()["stranger"] = json!(sha);
        sha
    }

    /// The CGI program git ships.
    pub async fn backend(
        &self,
        m: Method,
        uri: &Uri,
        headers: &HeaderMap,
        body: Bytes,
    ) -> Response {
        use tokio::io::AsyncWriteExt;
        let exec = git(self.dir.path(), &["--exec-path"]);
        let h = |n: &str| {
            headers
                .get(n)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned()
        };
        let mut child = tokio::process::Command::new(format!("{exec}/git-http-backend"))
            .env("GIT_PROJECT_ROOT", self.dir.path())
            .env("GIT_HTTP_EXPORT_ALL", "1")
            .env("PATH_INFO", uri.path())
            .env("QUERY_STRING", uri.query().unwrap_or(""))
            .env("REQUEST_METHOD", m.as_str())
            .env("CONTENT_TYPE", h("content-type"))
            .env("CONTENT_LENGTH", body.len().to_string())
            .env("HTTP_CONTENT_ENCODING", h("content-encoding"))
            .env("GIT_PROTOCOL", h("git-protocol"))
            .env("REMOTE_USER", "octo")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        tokio::spawn(async move {
            let _ = stdin.write_all(&body).await;
        });
        let out = child.wait_with_output().await.unwrap().stdout;
        let cut = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let mut r = Response::builder();
        for l in String::from_utf8_lossy(&out[..cut]).lines() {
            let (k, v) = l.split_once(':').unwrap();
            if k.eq_ignore_ascii_case("status") {
                r = r.status(v.trim()[..3].parse::<u16>().unwrap());
            } else {
                r = r.header(k, v.trim());
            }
        }
        r.body(Body::from(out[cut + 4..].to_vec())).unwrap()
    }
}
