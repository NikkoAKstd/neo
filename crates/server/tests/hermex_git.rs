//! L'onglet Git de hermex : `/api/fs/git-root` et `/api/git/*`, sur un VRAI dépôt git (le faux démon
//! exécute `sh -c` dans le dossier de la racine, comme le démon le fait avec son confinement).
//! Le confinement lui-même est testé côté démon ; ici : les formes de réponse, les écritures, les
//! refus (push, arbre entier) et l'impossibilité d'injecter une commande par un nom de fichier.
#![cfg(unix)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_core::roots::{RootMode, RootSpec};
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

/// Runs real git in `dir`, with an identity and no global configuration.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git is installed");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct Fixture {
    srv: Srv,
    dir: PathBuf,
    _tmp: tempfile::TempDir,
}

/// A repository with one commit (`a.txt`, `src/lib.rs`) served as the root `proj`.
async fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("proj").canonicalize().unwrap_or_else(|_| {
        std::fs::create_dir_all(tmp.path().join("proj")).unwrap();
        tmp.path().join("proj").canonicalize().unwrap()
    });
    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "fn main() {}\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "initial"]);

    let root = RootSpec {
        name: "proj".into(),
        path: dir.to_str().unwrap().into(),
        mode: RootMode::Rw,
    };
    let srv = start_with(vec![], |c| c.tools.roots = vec![root]).await;
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "roots_info".into(),
        (
            true,
            json!({"roots": [{"name": "proj", "mode": "rw", "os_readonly": false}]}).to_string(),
        ),
    );
    srv.daemon
        .runner
        .host_dirs
        .lock()
        .unwrap()
        .insert("proj".into(), dir.clone());
    Fixture {
        srv,
        dir,
        _tmp: tmp,
    }
}

async fn call(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(f: &Fixture, uri: &str) -> (StatusCode, Value) {
    call(&f.srv, "GET", uri, None).await
}

async fn post(f: &Fixture, uri: &str, body: Value) -> (StatusCode, Value) {
    call(&f.srv, "POST", uri, Some(body)).await
}

fn paths(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn git_root_is_the_repository_seen_from_the_root_or_a_subfolder() {
    let f = fixture().await;
    let (st, body) = get(&f, "/api/fs/git-root?path=/host/proj").await;
    assert_eq!(
        (st, &body),
        (StatusCode::OK, &json!({"root": "/host/proj"}))
    );
    let (_, body) = get(&f, "/api/fs/git-root?path=/host/proj/src").await;
    assert_eq!(body, json!({"root": "/host/proj"}));
    // The virtual spelling answers in the virtual spelling.
    let (_, body) = get(&f, "/api/fs/git-root?path=@proj/src").await;
    assert_eq!(body, json!({"root": "@proj"}));
    // The real path of the root (or below it), as hermex stores a project's folder: answered in
    // the `/host/…` spelling, never with the real path.
    let real = f.dir.to_str().unwrap();
    let (_, body) = get(&f, &format!("/api/fs/git-root?path={real}/src")).await;
    assert_eq!(body, json!({"root": "/host/proj"}));
    let (_, s) = get(&f, &format!("/api/git/status?path={real}")).await;
    assert_eq!(s["branch"], "main");
    // Not a served root, or a folder that does not exist: not a repository, never an error.
    for p in ["/host/other", "/etc", "/workspace/x", "/host/proj/nope"] {
        let (st, body) = get(&f, &format!("/api/fs/git-root?path={p}")).await;
        assert_eq!((st, body), (StatusCode::OK, json!({"root": null})), "{p}");
    }
    let (st, _) = get(&f, "/api/fs/git-root").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn status_counts_staged_unstaged_and_untracked_files() {
    let f = fixture().await;
    std::fs::write(f.dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(f.dir.join("b.txt"), "new\n").unwrap();
    git(&f.dir, &["add", "b.txt"]);
    std::fs::write(f.dir.join("c.txt"), "x\ny\nz\n").unwrap();

    let (st, s) = get(&f, "/api/git/status?path=/host/proj").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s["branch"], "main");
    assert_eq!(s["defaultBranch"], "main");
    assert_eq!(
        (s["detached"].clone(), s["ahead"].clone()),
        (json!(false), json!(0))
    );
    assert_eq!(s["changed"], 3);
    assert_eq!(s["staged"], 1);
    assert_eq!(s["unstaged"], 2, "a modified file and an untracked one");
    assert_eq!(s["untracked"], 1);
    assert_eq!(s["conflicted"], 0);
    let rows = s["files"].as_array().unwrap();
    let row = |p: &str| rows.iter().find(|r| r["path"] == p).unwrap().clone();
    assert_eq!(row("b.txt")["staged"], true);
    assert_eq!(row("a.txt")["unstaged"], true);
    assert_eq!(row("c.txt")["untracked"], true);

    // Outside any repository or root: `null`, as the upstream answers.
    let (st, body) = get(&f, "/api/git/status?path=/host/other").await;
    assert_eq!((st, body), (StatusCode::OK, Value::Null));
}

#[tokio::test]
async fn review_list_and_diffs_show_every_kind_of_change() {
    let f = fixture().await;
    std::fs::write(f.dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(f.dir.join("b.txt"), "new\n").unwrap();
    git(&f.dir, &["add", "b.txt"]);
    std::fs::write(f.dir.join("c.txt"), "x\ny\nz\n").unwrap();

    let (_, l) = get(&f, "/api/git/review/list?path=/host/proj&scope=uncommitted").await;
    assert_eq!(l["base"], Value::Null);
    assert_eq!(paths(&l["files"]), ["a.txt", "b.txt", "c.txt"]);
    let rows = l["files"].as_array().unwrap();
    assert_eq!(
        (rows[0]["status"].clone(), rows[0]["added"].clone()),
        (json!("M"), json!(1))
    );
    assert_eq!(
        (rows[1]["status"].clone(), rows[1]["staged"].clone()),
        (json!("A"), json!(true))
    );
    assert_eq!(
        (rows[2]["status"].clone(), rows[2]["added"].clone()),
        (json!("?"), json!(3)),
        "an untracked file counts its lines"
    );

    let (_, d) = get(&f, "/api/git/review/diff?path=/host/proj&file=a.txt").await;
    let text = d["diff"].as_str().unwrap();
    assert!(
        text.contains("+two") && text.contains("--- a/a.txt"),
        "{text}"
    );
    let (_, d) = get(
        &f,
        "/api/git/review/diff?path=/host/proj&file=b.txt&staged=true",
    )
    .await;
    assert!(d["diff"].as_str().unwrap().contains("+++ b/b.txt"));
    // An untracked file reads as an all-added file, both ways.
    let (_, d) = get(&f, "/api/git/review/diff?path=/host/proj&file=c.txt").await;
    assert!(d["diff"].as_str().unwrap().contains("+z"), "{d}");
    let (_, d) = get(&f, "/api/git/file-diff?path=/host/proj&file=c.txt").await;
    assert!(d["diff"].as_str().unwrap().contains("+z"), "{d}");
    // A tracked, clean file has no file-diff.
    let (_, d) = get(&f, "/api/git/file-diff?path=/host/proj&file=src/lib.rs").await;
    assert_eq!(d["diff"], "");

    let (st, _) = get(&f, "/api/git/review/diff?path=/host/proj&file=../x").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = get(&f, "/api/git/review/diff?path=/host/proj").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_branch_and_last_turn_scopes_compare_against_a_base() {
    let f = fixture().await;
    let (_, h) = get(&f, "/api/git/review/rev-parse?path=/host/proj").await;
    let head = h["sha"].as_str().unwrap().to_owned();
    assert_eq!(head.len(), 40);

    git(&f.dir, &["switch", "-q", "-c", "feature"]);
    std::fs::write(f.dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    git(&f.dir, &["commit", "-q", "-am", "more"]);
    std::fs::write(f.dir.join("new.txt"), "n\n").unwrap();

    let (_, l) = get(&f, "/api/git/review/list?path=/host/proj&scope=branch").await;
    assert_eq!(l["base"], head.as_str(), "the merge base with main");
    assert_eq!(paths(&l["files"]), ["a.txt"]);
    assert_eq!(l["files"][0]["added"], 2);
    let (_, d) = get(
        &f,
        "/api/git/review/diff?path=/host/proj&file=a.txt&scope=branch",
    )
    .await;
    assert!(d["diff"].as_str().unwrap().contains("+three"));

    let uri = format!("/api/git/review/list?path=/host/proj&scope=lastTurn&base={head}");
    let (_, l) = get(&f, &uri).await;
    assert_eq!(l["base"], head.as_str());
    assert_eq!(
        paths(&l["files"]),
        ["a.txt", "new.txt"],
        "tracked changes and new files"
    );
    let uri = format!("/api/git/review/diff?path=/host/proj&file=a.txt&scope=lastTurn&base={head}");
    let (_, d) = get(&f, &uri).await;
    assert!(d["diff"].as_str().unwrap().contains("+three"));

    // Without a base, a turn has nothing to compare; an option-looking base is refused.
    let (_, l) = get(&f, "/api/git/review/list?path=/host/proj&scope=lastTurn").await;
    assert_eq!(l, json!({"files": [], "base": null}));
    let (st, _) = get(
        &f,
        "/api/git/review/list?path=/host/proj&scope=lastTurn&base=--output=x",
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn staging_unstaging_reverting_and_committing_change_the_repository() {
    let f = fixture().await;
    let dir = &f.dir;
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("new.txt"), "n\n").unwrap();
    let p = "/host/proj";

    let (st, b) = post(
        &f,
        "/api/git/review/stage",
        json!({"path": p, "file": ":(literal)new.txt"}),
    )
    .await;
    assert_eq!((st, b), (StatusCode::OK, json!({"ok": true})));
    assert_eq!(git(dir, &["diff", "--cached", "--name-only"]), "new.txt");
    let (st, _) = post(
        &f,
        "/api/git/review/unstage",
        json!({"path": p, "file": "new.txt"}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(git(dir, &["diff", "--cached", "--name-only"]), "");

    // Revert puts a tracked file back and removes an untracked one.
    let (st, _) = post(
        &f,
        "/api/git/review/revert",
        json!({"path": p, "file": "a.txt"}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");
    let (st, _) = post(
        &f,
        "/api/git/review/revert",
        json!({"path": p, "file": "new.txt"}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!dir.join("new.txt").exists());
    // The whole tree is never reverted.
    std::fs::write(dir.join("keep.txt"), "mine\n").unwrap();
    let (st, b) = post(&f, "/api/git/review/revert", json!({"path": p})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{b}");
    assert!(dir.join("keep.txt").exists());

    // Commit: what is staged, or everything when nothing is.
    std::fs::write(dir.join("a.txt"), "second\n").unwrap();
    git(dir, &["add", "a.txt"]);
    let (st, b) = post(
        &f,
        "/api/git/review/commit",
        json!({"path": p, "message": "only a"}),
    )
    .await;
    assert_eq!((st, b), (StatusCode::OK, json!({"ok": true})));
    assert_eq!(git(dir, &["log", "-1", "--format=%s"]), "only a");
    assert_eq!(
        git(dir, &["show", "--name-only", "--format=", "HEAD"]),
        "a.txt"
    );
    assert_eq!(git(dir, &["status", "--porcelain"]), "?? keep.txt");
    let (st, _) = post(
        &f,
        "/api/git/review/commit",
        json!({"path": p, "message": "all the rest"}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(git(dir, &["status", "--porcelain"]), "");

    // Nothing to commit is git's own refusal, not a crash.
    let (st, b) = post(
        &f,
        "/api/git/review/commit",
        json!({"path": p, "message": "empty"}),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        b["detail"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("nothing"),
        "{b}"
    );
    // Bad input.
    for body in [
        json!({"path": p}),
        json!({"path": p, "message": "  "}),
        json!({"message": "x"}),
    ] {
        let (st, _) = post(&f, "/api/git/review/commit", body).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }
    let (st, _) = post(
        &f,
        "/api/git/review/stage",
        json!({"path": p, "file": "/etc/passwd"}),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = post(
        &f,
        "/api/git/review/stage",
        json!({"path": "/host/other", "file": "x"}),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_commit_with_push_is_refused_before_it_commits_and_push_is_never_available() {
    let f = fixture().await;
    std::fs::write(f.dir.join("a.txt"), "changed\n").unwrap();
    let before = git(&f.dir, &["rev-parse", "HEAD"]);
    let (st, b) = post(
        &f,
        "/api/git/review/commit",
        json!({"path": "/host/proj", "message": "x", "push": true}),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(b["detail"]
        .as_str()
        .unwrap()
        .contains("Push is not available"));
    assert_eq!(
        git(&f.dir, &["rev-parse", "HEAD"]),
        before,
        "nothing was committed"
    );
    for route in ["push", "create-pr"] {
        let (st, _) = post(
            &f,
            &format!("/api/git/review/{route}"),
            json!({"path": "/host/proj"}),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{route}");
    }
    // Without `gh`: nothing to ship, no pull request.
    let (_, b) = get(&f, "/api/git/review/ship-info?path=/host/proj").await;
    assert_eq!(b, json!({"ghReady": false, "pr": null}));
    let (_, b) = get(&f, "/api/git/gh-auth").await;
    assert_eq!(b, json!({"available": false, "authenticated": false}));
    let (_, b) = post(
        &f,
        "/api/git/review/pr-list",
        json!({"path": "/host/proj", "branches": ["x"]}),
    )
    .await;
    assert_eq!(b, json!({"ghReady": false, "prs": []}));
}

#[tokio::test]
async fn branches_list_local_ones_and_switch_between_them() {
    let f = fixture().await;
    git(&f.dir, &["branch", "feature"]);
    let (_, b) = get(&f, "/api/git/branches?path=/host/proj").await;
    let rows = b["branches"].as_array().unwrap();
    let find = |n: &str| rows.iter().find(|r| r["name"] == n).unwrap().clone();
    assert_eq!(rows.len(), 2, "{b}");
    assert_eq!(find("main")["checkedOut"], true);
    assert_eq!(find("main")["isDefault"], true);
    assert_eq!(
        find("main")["worktreePath"],
        "/host/proj",
        "never a real path"
    );
    assert_eq!(find("feature")["checkedOut"], false);
    assert_eq!(find("feature")["isRemote"], false);

    let (_, b) = get(&f, "/api/git/base-branches?path=/host/proj").await;
    assert_eq!(b["branches"].as_array().unwrap().len(), 2);
    let (_, t) = get(&f, "/api/git/worktrees?path=/host/proj").await;
    assert_eq!(t["worktrees"][0]["path"], "/host/proj");
    assert_eq!(t["worktrees"][0]["isMain"], true);

    let (st, b) = post(
        &f,
        "/api/git/branch/switch",
        json!({"path": "/host/proj", "branch": "feature"}),
    )
    .await;
    assert_eq!((st, b), (StatusCode::OK, json!({"branch": "feature"})));
    assert_eq!(git(&f.dir, &["branch", "--show-current"]), "feature");
    // The name is rewritten like the upstream does, and an unknown or option-like one fails clean.
    let (st, b) = post(
        &f,
        "/api/git/branch/switch",
        json!({"path": "/host/proj", "branch": "--detach"}),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{b}");
    assert_eq!(git(&f.dir, &["branch", "--show-current"]), "feature");
    let (st, _) = post(
        &f,
        "/api/git/branch/switch",
        json!({"path": "/host/proj", "branch": ""}),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn commit_context_shows_what_will_be_committed() {
    let f = fixture().await;
    std::fs::write(f.dir.join("a.txt"), "one\nmore\n").unwrap();
    std::fs::write(f.dir.join("new.txt"), "n\n").unwrap();
    let (_, c) = get(&f, "/api/git/review/commit-context?path=/host/proj").await;
    let diff = c["diff"].as_str().unwrap();
    assert!(diff.contains("+more"), "{diff}");
    assert!(
        diff.contains("# New (untracked) files:") && diff.contains("#   new.txt"),
        "{diff}"
    );
    assert_eq!(c["recent"], "initial");

    // Once something is staged, only that is what will be committed.
    git(&f.dir, &["add", "new.txt"]);
    let (_, c) = get(&f, "/api/git/review/commit-context?path=/host/proj").await;
    let diff = c["diff"].as_str().unwrap();
    assert!(
        diff.contains("+++ b/new.txt") && !diff.contains("+more"),
        "{diff}"
    );
}

#[tokio::test]
async fn a_hostile_file_name_or_message_never_runs_as_a_command() {
    let f = fixture().await;
    let evil = "it's$(touch pwned).txt";
    std::fs::write(f.dir.join(evil), "x\n").unwrap();
    std::fs::write(f.dir.join("tab\there.txt"), "y\n").unwrap();

    let (_, l) = get(&f, "/api/git/review/list?path=/host/proj").await;
    let listed = paths(&l["files"]);
    assert!(listed.contains(&evil.to_owned()), "{listed:?}");
    assert!(listed.contains(&"tab\there.txt".to_owned()), "{listed:?}");

    let (st, _) = post(
        &f,
        "/api/git/review/stage",
        json!({"path": "/host/proj", "file": evil}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(git(&f.dir, &["diff", "--cached", "--name-only"]), evil);

    let message = "x'; touch pwned2; echo '";
    let (st, _) = post(
        &f,
        "/api/git/review/commit",
        json!({"path": "/host/proj", "message": message}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(git(&f.dir, &["log", "-1", "--format=%s"]), message);
    for marker in ["pwned", "pwned2"] {
        assert!(
            !f.dir.join(marker).exists(),
            "{marker} was created by a command injection"
        );
    }

    // A branch or a ref can't smuggle an option or a shell.
    let (st, _) = get(&f, "/api/git/review/rev-parse?path=/host/proj&ref=--help").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = get(
        &f,
        "/api/git/review/rev-parse?path=/host/proj&ref=a;touch%20pwned3",
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(!f.dir.join("pwned3").exists());
}

#[tokio::test]
async fn the_git_routes_need_a_login() {
    let f = fixture().await;
    for (method, uri) in [
        ("GET", "/api/git/status?path=/host/proj"),
        ("GET", "/api/fs/git-root?path=/host/proj"),
        ("POST", "/api/git/review/commit"),
        ("POST", "/api/git/review/push"),
    ] {
        let resp = router(f.srv.state.clone())
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
}
