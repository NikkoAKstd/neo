//! `neo commit` on real repositories, with a fake model asked by this machine's engine. With `--server` and
//! a person who answers: `tests/remote.rs`.
#![cfg(unix)]

use std::io::Write;
use std::path::Path;
use std::process::Command;

use neo_testkit::{FakeLlm, Scripted};

fn text(t: &str) -> Scripted {
    Scripted::Text(vec![t.into()])
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {o:?}");
    String::from_utf8(o.stdout).unwrap()
}

/// A repository with one commit, `a.txt` changed and staged.
fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "-q"]);
    for (k, v) in [
        ("user.name", "T"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false"),
    ] {
        git(d.path(), &["config", k, v]);
    }
    std::fs::write(d.path().join("a.txt"), "one\n").unwrap();
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-qm", "chore: first"]);
    std::fs::write(d.path().join("a.txt"), "one\ntwo\n").unwrap();
    git(d.path(), &["add", "."]);
    d
}

fn subjects(dir: &Path) -> String {
    git(dir, &["log", "--format=%s"])
}

/// The binary, with its data folder and a model that answers `script`.
struct Here {
    home: tempfile::TempDir,
    fake: FakeLlm,
}

impl Here {
    fn new(script: Vec<Scripted>) -> Here {
        let fake = FakeLlm::start(script);
        let home = tempfile::tempdir().unwrap();
        let config = format!(
            "llm:\n  base_url: {}/v1\n  model: fake-model\n  api_key_env: FAKE_KEY\n",
            fake.base_url
        );
        std::fs::write(home.path().join("config.yaml"), config).unwrap();
        Here { home, fake }
    }

    fn neo(&self, dir: &Path, args: &[&str]) -> (i32, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_neo"))
            .arg("commit")
            .args(args)
            .current_dir(dir)
            .env("NEO_HOME", self.home.path())
            .env("FAKE_KEY", "k")
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            o.status.code().unwrap(),
            String::from_utf8(o.stdout).unwrap(),
            String::from_utf8(o.stderr).unwrap(),
        )
    }

    /// What the model read, last.
    fn read(&self) -> String {
        let r = self.fake.requests().pop().expect("the model was asked");
        r["messages"][1]["content"].as_str().unwrap().to_owned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn print_writes_the_message_and_commits_nothing() {
    let (d, h) = (repo(), Here::new(vec![text("```\nfeat: add two\n```")]));
    std::fs::write(d.path().join(".env"), "API_TOKEN=hunter2hunter2\n").unwrap();
    git(d.path(), &["add", "-f", ".env"]);
    // The names to hide are told from the top, whatever the folder and the configuration.
    git(d.path(), &["config", "diff.relative", "true"]);
    std::fs::create_dir(d.path().join("sub")).unwrap();
    let (code, out, err) = h.neo(&d.path().join("sub"), &["--print", "closes", "#12"]);
    assert_eq!((code, out.as_str()), (0, "feat: add two\n"), "{err}");
    assert_eq!(subjects(d.path()), "chore: first\n");
    let read = h.read();
    for seen in ["+two", "chore: first", "closes #12", ".env", "not shown"] {
        assert!(read.contains(seen), "{seen}: {read}");
    }
    assert!(!read.contains("hunter2"), "{read}");
}

#[tokio::test(flavor = "multi_thread")]
async fn yes_commits_what_is_staged_and_all_takes_the_followed_files() {
    let d = repo();
    let h = Here::new(vec![text("feat: add two\n\nBecause."), text("feat: three")]);
    std::fs::write(d.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(d.path().join("new.txt"), "not followed\n").unwrap();
    let (code, _, err) = h.neo(d.path(), &["--yes"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        git(d.path(), &["log", "-1", "--format=%B"]).trim(),
        "feat: add two\n\nBecause."
    );
    assert!(!h.read().contains("three"), "only the staged part is told");
    let (code, _, err) = h.neo(d.path(), &["-a", "-y"]);
    assert_eq!(code, 0, "{err}");
    assert!(h.read().contains("+three"));
    assert_eq!(
        subjects(d.path()),
        "feat: three\nfeat: add two\nchore: first\n"
    );
    assert_eq!(git(d.path(), &["status", "--porcelain"]), "?? new.txt\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_says_why_and_the_model_is_not_asked() {
    let (d, h) = (repo(), Here::new(vec![]));
    let (code, _, err) = h.neo(d.path(), &[]);
    assert!(code == 1 && err.contains("--yes"), "{err}");
    git(d.path(), &["reset", "-q"]);
    let (code, _, err) = h.neo(d.path(), &["-y"]);
    assert!(code == 1 && err.contains("nothing is staged"), "{err}");
    let out = tempfile::tempdir().unwrap();
    let (code, _, err) = h.neo(out.path(), &["-y"]);
    assert!(code == 1 && err.contains("not a git repository"), "{err}");
    assert!(h.fake.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_that_refuses_is_obeyed() {
    use std::os::unix::fs::PermissionsExt;
    let (d, h) = (repo(), Here::new(vec![text("bad message")]));
    let hook = d.path().join(".git/hooks/commit-msg");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho 'hook says no' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, _, err) = h.neo(d.path(), &["-y"]);
    assert!(code == 1 && err.contains("hook says no"), "{err}");
    assert_eq!(subjects(d.path()), "chore: first\n");
}

/// The first commit has nothing to be compared with.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_commit_of_a_repository() {
    let (d, h) = (repo(), Here::new(vec![text("feat: start")]));
    std::fs::remove_dir_all(d.path().join(".git")).unwrap();
    git(d.path(), &["init", "-q"]);
    git(d.path(), &["config", "user.name", "T"]);
    git(d.path(), &["config", "user.email", "t@example.com"]);
    git(d.path(), &["config", "commit.gpgsign", "false"]);
    git(d.path(), &["add", "."]);
    let (code, _, err) = h.neo(d.path(), &["-a", "-y"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(subjects(d.path()), "feat: start\n");
}

#[test]
fn every_shell_gets_a_script_that_knows_the_commands() {
    for (shell, mark) in [
        ("bash", "complete -F _neo"),
        ("zsh", "#compdef neo"),
        ("fish", "complete -c neo"),
    ] {
        let o = Command::new(env!("CARGO_BIN_EXE_neo"))
            .args(["completion", shell])
            .output()
            .unwrap();
        let script = String::from_utf8(o.stdout).unwrap();
        assert!(o.status.success() && script.contains(mark), "{shell}");
        assert!(script.contains("import-home") && script.contains("continue"));
        // Its syntax, when the shell is here.
        if let Ok(mut c) = Command::new(shell)
            .arg("-n")
            .stdin(std::process::Stdio::piped())
            .spawn()
        {
            c.stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            assert!(c.wait().unwrap().success(), "{shell} refuses the script");
        }
    }
}
