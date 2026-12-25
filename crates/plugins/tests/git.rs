//! Couche Git de l'installation : environnement isolé, délais, clone (complet, partiel, épinglé), expurgation
//! des identifiants. Les dépôts des tests sont locaux (`file://`) : aucun accès réseau hors boucle locale.
#![cfg(unix)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::git::{commit_all, init_repo};
use neo_plugins::{
    clone_plugin_repo, git_head_revision, noninteractive_git_env, resolve_git_executable, run_git,
    safe_git_error, scrub_cloned_origin, verify_checked_out, FailureClass, GitError, GitOutput,
};

fn env_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn git() -> std::path::PathBuf {
    resolve_git_executable().expect("git est requis pour ces tests")
}

#[test]
fn the_git_environment_is_isolated_from_user_and_repo_config() {
    let base = env_of(&[
        ("HOME", "/home/me"),
        ("PATH", "/usr/bin"),
        ("GIT_CONFIG_PARAMETERS", "'core.pager=evil'"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "alias.x"),
        ("GIT_CONFIG_VALUE_0", "!evil"),
        ("GIT_DIR", "/elsewhere"),
        ("GIT_WORK_TREE", "/w"),
        ("GIT_INDEX_FILE", "/i"),
        ("GIT_OBJECT_DIRECTORY", "/o"),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", "/a"),
    ]);
    let e = noninteractive_git_env(&base);
    for (k, v) in [
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GCM_INTERACTIVE", "Never"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_PAGER", "cat"),
        ("PAGER", "cat"),
        ("GIT_EDITOR", "true"),
    ] {
        assert_eq!(e.get(k).map(String::as_str), Some(v), "{k}");
    }
    for k in [
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        assert!(!e.contains_key(k), "{k} doit être retiré");
    }
    // la configuration injectée par l'appelant disparaît ; la nôtre la remplace
    let count: usize = e["GIT_CONFIG_COUNT"].parse().unwrap();
    let pairs: BTreeMap<String, String> = (0..count)
        .map(|i| {
            (
                e[&format!("GIT_CONFIG_KEY_{i}")].clone(),
                e[&format!("GIT_CONFIG_VALUE_{i}")].clone(),
            )
        })
        .collect();
    assert!(!pairs.contains_key("alias.x"));
    for (k, v) in [
        ("core.hooksPath", "/dev/null"),
        ("core.fsmonitor", "false"),
        ("protocol.ext.allow", "never"),
        ("submodule.recurse", "false"),
        ("transfer.fsckObjects", "true"),
    ] {
        assert_eq!(pairs.get(k).map(String::as_str), Some(v), "{k}");
    }
    assert_eq!(
        pairs.get("core.sshCommand").map(String::as_str),
        Some("ssh -o BatchMode=yes")
    );
    assert_eq!(
        e["HOME"], "/home/me",
        "le reste de l'environnement est gardé"
    );
    // un GIT_SSH_COMMAND explicite de l'utilisateur garde la priorité
    let with_ssh = noninteractive_git_env(&env_of(&[("GIT_SSH_COMMAND", "ssh -i key")]));
    assert!(!(0..with_ssh["GIT_CONFIG_COUNT"].parse().unwrap())
        .any(|i: usize| with_ssh[&format!("GIT_CONFIG_KEY_{i}")] == "core.sshCommand"));
}

#[test]
fn a_slow_git_step_is_killed_after_the_timeout() {
    let tmp = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let r = run_git(
        &git(),
        tmp.path(),
        &["-c", "alias.slow=!sleep 30", "slow"],
        Duration::from_millis(500),
    );
    assert!(matches!(r, Err(GitError::Timeout)), "{r:?}");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn git_never_waits_for_input() {
    // un serveur local qui exige un mot de passe : sans GIT_TERMINAL_PROMPT=0 git attendrait sur le terminal
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten().take(4) {
            let mut s = s;
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let tmp = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let r = clone_plugin_repo(
        &tmp.path().join("plugin"),
        &format!("http://127.0.0.1:{port}/r.git"),
        None,
        None,
        Duration::from_secs(30),
    );
    let e = r.unwrap_err();
    assert_eq!(e.class, FailureClass::CloneFailed);
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn git_errors_never_echo_source_credentials() {
    let source = "https://user:secret@example.com/owner/repo.git?token=secret";
    let out = GitOutput {
        code: Some(1),
        stdout: String::new(),
        stderr: format!("fatal: unable to access '{source}': connection failed"),
    };
    let e = safe_git_error(&out, source);
    assert!(!e.contains("secret") && !e.contains("user:"), "{e}");
    assert!(e.contains("https://example.com/owner/repo.git"), "{e}");
    // même sans l'URL exacte : les identifiants d'une URL http(s) croisée dans la sortie sont masqués
    let out = GitOutput {
        code: Some(1),
        stdout: "see https://bob:hunter2@host.example/x".into(),
        stderr: String::new(),
    };
    assert!(!safe_git_error(&out, "").contains("hunter2"));
}

#[test]
fn the_cloned_origin_never_keeps_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    let dirty = "https://user:secret@example.com/owner/repo.git?token=secret";
    run(&repo, &["remote", "add", "origin", dirty]);
    scrub_cloned_origin(&repo, dirty).unwrap();
    assert_eq!(
        run(&repo, &["remote", "get-url", "origin"]).trim(),
        "https://example.com/owner/repo.git"
    );
    assert!(!fs::read_to_string(repo.join(".git/config"))
        .unwrap()
        .contains("secret"));
}

fn run(dir: &Path, args: &[&str]) -> String {
    let o = Command::new(git())
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn source_repo(tmp: &Path, files: &[(&str, &str)]) -> (String, String) {
    let repo = tmp.join("src");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    for (p, c) in files {
        let f = repo.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, c).unwrap();
    }
    let sha = commit_all(&repo, "one");
    (format!("file://{}", repo.display()), sha)
}

#[test]
fn a_plain_clone_returns_the_head_sha_and_checks_the_tree_out() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, sha) = source_repo(tmp.path(), &[("plugin.yaml", "name: a\n")]);
    let dest = tmp.path().join("clone/plugin");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let head = clone_plugin_repo(&dest, &url, None, None, Duration::from_secs(60)).unwrap();
    assert_eq!(head, sha);
    assert_eq!(
        fs::read_to_string(dest.join("plugin.yaml")).unwrap(),
        "name: a\n"
    );
    assert_eq!(git_head_revision(&dest).unwrap(), sha);
}

#[test]
fn a_missing_repository_is_a_clone_failure_with_a_clear_message() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("c")).unwrap();
    let e = clone_plugin_repo(
        &tmp.path().join("c/plugin"),
        "file:///nonexistent/repo",
        None,
        None,
        Duration::from_secs(30),
    )
    .unwrap_err();
    assert_eq!(e.class, FailureClass::CloneFailed);
    assert!(
        e.message
            .starts_with("Could not download the plugin from file:///nonexistent/repo."),
        "{}",
        e.message
    );
}

#[test]
fn an_exact_revision_checks_out_that_old_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, first) = source_repo(tmp.path(), &[("v.txt", "one")]);
    let repo = tmp.path().join("src");
    fs::write(repo.join("v.txt"), "two").unwrap();
    let second = commit_all(&repo, "two");
    assert_ne!(first, second);
    let dest = tmp.path().join("c/plugin");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let head = clone_plugin_repo(&dest, &url, Some(&first), None, Duration::from_secs(60)).unwrap();
    assert_eq!(head, first);
    assert_eq!(fs::read_to_string(dest.join("v.txt")).unwrap(), "one");
}

#[test]
fn an_annotated_tag_pin_installs_at_its_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, commit) = source_repo(tmp.path(), &[("v.txt", "one")]);
    let repo = tmp.path().join("src");
    run(
        &repo,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "tag",
            "-a",
            "v1",
            "-m",
            "release",
        ],
    );
    let tag_object = run(&repo, &["rev-parse", "v1"]).trim().to_string();
    assert_ne!(tag_object, commit, "l'objet étiquette n'est pas le commit");
    let dest = tmp.path().join("c/plugin");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    assert_eq!(
        clone_plugin_repo(
            &dest,
            &url,
            Some(&tag_object),
            None,
            Duration::from_secs(60)
        )
        .unwrap(),
        commit
    );
}

#[test]
fn a_subdirectory_clone_materialises_only_that_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, _) = source_repo(
        tmp.path(),
        &[
            ("plugins/foo/plugin.yaml", "name: foo\n"),
            ("other/big.txt", "x"),
            ("root.txt", "r"),
        ],
    );
    let dest = tmp.path().join("c/plugin");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    clone_plugin_repo(
        &dest,
        &url,
        None,
        Some("plugins/foo"),
        Duration::from_secs(60),
    )
    .unwrap();
    assert!(dest.join("plugins/foo/plugin.yaml").is_file());
    assert!(
        !dest.join("other").exists(),
        "le reste du dépôt n'est pas extrait"
    );
    // un nom de dossier avec des caractères spéciaux de motif ne s'étend pas
    assert!(!dest.join("root.txt").exists());
}

#[test]
fn an_unknown_revision_is_a_fetch_failure_not_a_silent_head() {
    let tmp = tempfile::tempdir().unwrap();
    let (url, _) = source_repo(tmp.path(), &[("a", "1")]);
    let dest = tmp.path().join("c/plugin");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let e = clone_plugin_repo(
        &dest,
        &url,
        Some(&"a".repeat(40)),
        None,
        Duration::from_secs(60),
    )
    .unwrap_err();
    assert_eq!(e.class, FailureClass::CloneFailed);
    assert!(e.message.contains("could not be fetched"), "{}", e.message);
}

#[test]
fn the_checked_out_head_must_be_exactly_the_requested_commit() {
    let a = "a".repeat(40);
    assert!(verify_checked_out(&a, &a).is_ok());
    let e = verify_checked_out(&a, &"b".repeat(40)).unwrap_err();
    assert_eq!(e.class, FailureClass::CloneFailed);
    assert!(
        e.message.contains("does not match requested commit"),
        "{}",
        e.message
    );
}
