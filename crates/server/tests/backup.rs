//! Sauvegarde vers un dépôt Git (ici un dépôt nu local) : liste blanche, scanner de secrets, rien de plus à l'envoi,
//! restauration avec mise de côté.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;

use neo_server::backup::{restore_blocking, run_blocking};
use neo_store::config::BackupSettings;

fn w(root: &Path, p: &str, t: &str) {
    let f = root.join(p);
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(f, t).unwrap();
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn backup_pushes_the_whitelist_only_then_restores_it() {
    if neo_plugins::resolve_git_executable().is_none() {
        return;
    }
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    let data = tempfile::tempdir().unwrap();
    let d = data.path();
    w(d, "config.yaml", "llm:\n  model: x\n");
    w(d, "profiles/a/SOUL.md", "Tu es sobre.");
    w(
        d,
        "profiles/a/memories/MEMORY.md",
        "clé ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
    );
    w(d, ".env", "OPEN_ROUTER_KEY=sk-secret");
    w(d, "neo.db", "binary");
    let cfg = BackupSettings {
        repo: Some(format!("file://{}", remote.path().display())),
        ..BackupSettings::default()
    };

    let st = run_blocking(d, &cfg);
    assert_eq!(st.outcome, "ok", "{st:?}");
    assert_eq!(st.files, 2);
    assert_eq!(st.withheld, vec!["profiles/a/memories/MEMORY.md"]);
    let files = git(remote.path(), &["ls-tree", "-r", "--name-only", "main"]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        vec!["config.yaml", "profiles/a/SOUL.md"]
    );

    // Nothing changed: no new commit.
    assert_eq!(run_blocking(d, &cfg).outcome, "unchanged");

    // Lose the soul, then restore: it comes back and the previous state is kept aside.
    w(d, "profiles/a/SOUL.md", "ALTÉRÉ");
    let (aside, n) = restore_blocking(d, &cfg).unwrap();
    assert_eq!(n, 2);
    assert_eq!(
        std::fs::read_to_string(d.join("profiles/a/SOUL.md")).unwrap(),
        "Tu es sobre."
    );
    assert_eq!(
        std::fs::read_to_string(aside.join("profiles/a/SOUL.md")).unwrap(),
        "ALTÉRÉ"
    );
    assert!(d.join(".env").exists(), "secrets are never touched");
}

#[test]
fn backup_settings_are_validated() {
    let mut c = neo_store::config::Config::default_for(Path::new("/tmp/x"));
    c.backup.repo = Some("https://github.com/me/save.git".into());
    c.backup.token_env = Some("BACKUP_TOKEN".into());
    c.validate().unwrap();
    for f in [
        |b: &mut BackupSettings| b.repo = Some("http://example.com/x.git".into()),
        |b: &mut BackupSettings| b.repo = Some("https://u:p@example.com/x.git".into()),
        |b: &mut BackupSettings| b.token_env = Some("ghp_secret value".into()),
        |b: &mut BackupSettings| b.branch = "../x".into(),
        |b: &mut BackupSettings| b.interval_h = 0,
    ] {
        let mut b = c.clone();
        f(&mut b.backup);
        assert!(b.validate().is_err());
    }
    let mut b = c.clone();
    b.backup.repo = None;
    b.backup.enabled = true;
    assert!(b.validate().is_err());
}
