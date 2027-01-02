//! Sauvegarde automatique vers un dépôt Git PRIVÉ (`backup`) et restauration.
//!
//! * **Liste blanche** : `config.yaml`, `profiles/` (âme, réglages, mémoire, skills de chaque profil), `skills/` et `commands/`.
//!   Jamais `.env`, le coffre, les jetons MCP, la base de conversations ni les caches ; ni lien symbolique, ni
//!   fichier de plus de 1 Mio, ni plus de 5000 fichiers.
//! * **Scanner de secrets** : un fichier dont le texte ressemble à un secret (clés d'API, jetons, clés privées…) n'est
//!   PAS envoyé ; son chemin est rapporté, jamais son contenu. Un fichier binaire est ignoré.
//! * **Git** : un clone de travail dans `<données>/cache/backup-repo`, jamais de `--force`. Le jeton (`token_env`, lu
//!   dans `.env`) passe par un en-tête `http.extraHeader` posé dans l'environnement de Git : jamais dans l'URL, un
//!   argument ni le dépôt.
//! * **Restauration** : le contenu du dépôt (relu et re-scanné) remplace la liste blanche ; l'ancienne version est mise
//!   de côté sous `<données>/avant-restauration-<date>/`. Un redémarrage applique la configuration restaurée.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine as _;
use neo_store::config::{read_env_secret, BackupSettings};
use serde::Serialize;

/// Ce qui est sauvegardé, relativement au dossier de données.
pub const WHITELIST: [&str; 4] = ["config.yaml", "profiles", "skills", "commands"];
/// Jamais sauvegardés, où qu'ils soient dans la liste blanche.
const NEVER: [&str; 9] = [
    ".env",
    "vault.enc",
    "mcp-tokens",
    "hooks.key",
    ".neo-envs",
    "cache",
    "neo.db",
    ".git",
    "node_modules",
];
const MAX_FILE: u64 = 1024 * 1024;
const MAX_FILES: usize = 5000;
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Default, Serialize)]
pub struct BackupStatus {
    /// Secondes Unix de la dernière tentative.
    pub at: Option<i64>,
    /// `ok`, `unchanged`, `error`.
    pub outcome: String,
    pub message: String,
    pub files: usize,
    /// Fichiers retenus par le scanner de secrets (chemins seulement).
    pub withheld: Vec<String>,
    pub commit: Option<String>,
}

pub struct Backup {
    pub data_dir: PathBuf,
    last: Mutex<BackupStatus>,
    busy: tokio::sync::Mutex<()>,
}

/// Un chemin relatif de la liste blanche, sans élément interdit ni sortie du dossier.
fn allowed(rel: &Path) -> bool {
    let mut it = rel.components();
    let Some(Component::Normal(first)) = it.next() else {
        return false;
    };
    if !WHITELIST.iter().any(|w| std::ffi::OsStr::new(w) == first) {
        return false;
    }
    rel.components().all(|c| match c {
        Component::Normal(n) => !NEVER.iter().any(|x| std::ffi::OsStr::new(x) == n),
        _ => false,
    })
}

/// Le texte ressemble-t-il à un secret ? (les formes reconnues par l'expurgation du serveur)
pub fn looks_secret(text: &str) -> bool {
    neo_core::redact::redact_patterns(text) != text
}

/// The line of `text` where what looks like a secret is, counted from 1.
pub fn secret_line(text: &str) -> Option<usize> {
    if !looks_secret(text) {
        return None;
    }
    let mut seen = String::new();
    let line = text.split_inclusive('\n').position(|l| {
        seen.push_str(l);
        looks_secret(&seen)
    });
    Some(line.map_or(1, |n| n + 1))
}

/// Why `text` cannot be saved: the line where what looks like a secret is (#163). A value saved in
/// an agent's files would be sent to the model and, once versions are kept, stay in their history.
pub fn secret_in(text: &str) -> Option<String> {
    secret_line(text).map(|n| {
        format!(
            "line {n} holds what looks like a secret: nothing was saved. Name a secret of the server instead of writing its value"
        )
    })
}

/// Les fichiers à sauvegarder sous `root` : `(chemin relatif, contenu)` et les chemins retenus par le scanner.
pub fn collect(root: &Path) -> (Vec<(PathBuf, Vec<u8>)>, Vec<String>) {
    let mut files = Vec::new();
    let mut withheld = Vec::new();
    let mut stack: Vec<PathBuf> = WHITELIST.iter().map(PathBuf::from).collect();
    while let Some(rel) = stack.pop() {
        if !allowed(&rel) {
            continue;
        }
        let abs = root.join(&rel);
        let Ok(meta) = std::fs::symlink_metadata(&abs) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&abs) {
                stack.extend(rd.flatten().map(|e| rel.join(e.file_name())));
            }
        } else if meta.is_file() && meta.len() <= MAX_FILE && files.len() < MAX_FILES {
            let Ok(bytes) = std::fs::read(&abs) else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            if looks_secret(text) {
                withheld.push(rel.to_string_lossy().into_owned());
            } else {
                files.push((rel, bytes));
            }
        }
    }
    files.sort();
    withheld.sort();
    (files, withheld)
}

fn git(work: &Path, token: Option<&str>, args: &[&str]) -> Result<(bool, String), String> {
    let exe = neo_plugins::resolve_git_executable().ok_or("git is not installed")?;
    let base: BTreeMap<String, String> = std::env::vars().collect();
    let mut env = neo_plugins::noninteractive_git_env(&base);
    if let Some(t) = token {
        let n: usize = env
            .get("GIT_CONFIG_COUNT")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let b = base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{t}"));
        env.insert(format!("GIT_CONFIG_KEY_{n}"), "http.extraHeader".into());
        env.insert(
            format!("GIT_CONFIG_VALUE_{n}"),
            format!("Authorization: Basic {b}"),
        );
        env.insert("GIT_CONFIG_COUNT".into(), (n + 1).to_string());
    }
    let mut child = Command::new(exe)
        .args(args)
        .current_dir(work)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "git cannot be started".to_owned())?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > GIT_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("git timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return Err("git failed".into()),
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|_| "git failed".to_owned())?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    // Never echo a token, whatever git printed.
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        text = text.replace(t, "***");
    }
    Ok((out.status.success(), text.chars().take(400).collect()))
}

fn prepare_clone(work: &Path, cfg: &BackupSettings, token: Option<&str>) -> Result<bool, String> {
    let repo = cfg.repo.as_deref().ok_or("backup.repo is not set")?;
    std::fs::create_dir_all(work).map_err(|_| "cannot create the working clone".to_owned())?;
    if !work.join(".git").exists() {
        let (ok, m) = git(work, None, &["init", "-q", "-b", &cfg.branch])?;
        if !ok {
            return Err(format!("git init: {m}"));
        }
        let (ok, m) = git(work, None, &["remote", "add", "origin", repo])?;
        if !ok {
            return Err(format!("git remote: {m}"));
        }
    } else {
        git(work, None, &["remote", "set-url", "origin", repo])?;
    }
    // An empty remote has nothing to fetch yet: the first backup creates the branch.
    let (fetched, _) = git(work, token, &["fetch", "-q", "origin", &cfg.branch])?;
    if fetched {
        let (ok, m) = git(
            work,
            None,
            &["checkout", "-q", "-B", &cfg.branch, "FETCH_HEAD"],
        )?;
        if !ok {
            return Err(format!("git checkout: {m}"));
        }
    }
    Ok(fetched)
}

fn clear_worktree(work: &Path) {
    if let Ok(rd) = std::fs::read_dir(work) {
        for e in rd.flatten() {
            if e.file_name() == ".git" {
                continue;
            }
            let p = e.path();
            let _ = if p.is_dir() {
                std::fs::remove_dir_all(&p)
            } else {
                std::fs::remove_file(&p)
            };
        }
    }
}

/// Une sauvegarde : copie filtrée dans le clone, commit, envoi.
pub fn run_blocking(data_dir: &Path, cfg: &BackupSettings) -> BackupStatus {
    let mut st = BackupStatus {
        at: Some(crate::clock::now_secs_f64() as i64),
        outcome: "error".into(),
        ..BackupStatus::default()
    };
    let token = cfg
        .token_env
        .as_deref()
        .and_then(|n| read_env_secret(data_dir, n))
        .filter(|t| !t.is_empty());
    if cfg.token_env.is_some() && token.is_none() {
        st.message = "the token variable (backup.token_env) is not set".into();
        return st;
    }
    let work = data_dir.join("cache").join("backup-repo");
    let step = (|| -> Result<(), String> {
        prepare_clone(&work, cfg, token.as_deref())?;
        clear_worktree(&work);
        let (files, withheld) = collect(data_dir);
        for (rel, bytes) in &files {
            let dst = work.join(rel);
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d).map_err(|_| "cannot write the working clone")?;
            }
            std::fs::write(&dst, bytes).map_err(|_| "cannot write the working clone")?;
        }
        st.files = files.len();
        st.withheld = withheld;
        let (ok, m) = git(&work, None, &["add", "-A"])?;
        if !ok {
            return Err(format!("git add: {m}"));
        }
        let (_, status) = git(&work, None, &["status", "--porcelain"])?;
        if status.trim().is_empty() {
            st.outcome = "unchanged".into();
            return Ok(());
        }
        let (ok, m) = git(
            &work,
            None,
            &[
                "-c",
                "user.name=Neo backup",
                "-c",
                "user.email=neo-backup@localhost",
                "commit",
                "-q",
                "-m",
                "Neo backup",
            ],
        )?;
        if !ok {
            return Err(format!("git commit: {m}"));
        }
        let (ok, m) = git(
            &work,
            token.as_deref(),
            &[
                "push",
                "-q",
                "origin",
                &format!("HEAD:refs/heads/{}", cfg.branch),
            ],
        )?;
        if !ok {
            return Err(format!("git push: {m}"));
        }
        st.commit = git(&work, None, &["rev-parse", "--short", "HEAD"])
            .ok()
            .map(|(_, c)| c.trim().to_owned());
        st.outcome = "ok".into();
        Ok(())
    })();
    if let Err(m) = step {
        st.outcome = "error".into();
        st.message = m;
    }
    st
}

/// Restaure la liste blanche depuis le dépôt ; renvoie le dossier où l'ancienne version a été mise de côté.
pub fn restore_blocking(data_dir: &Path, cfg: &BackupSettings) -> Result<(PathBuf, usize), String> {
    let token = cfg
        .token_env
        .as_deref()
        .and_then(|n| read_env_secret(data_dir, n))
        .filter(|t| !t.is_empty());
    if cfg.token_env.is_some() && token.is_none() {
        return Err("the token variable (backup.token_env) is not set".into());
    }
    let work = data_dir.join("cache").join("backup-repo");
    if !prepare_clone(&work, cfg, token.as_deref())? {
        return Err("the repository has no backup on this branch yet".into());
    }
    // Everything that comes back is judged again: whitelist, no link, no secret.
    let (files, withheld) = collect(&work);
    if !withheld.is_empty() {
        return Err(format!(
            "the backup holds file(s) that look like secrets ({}): nothing restored",
            withheld.join(", ")
        ));
    }
    if files.is_empty() {
        return Err("the backup holds no file of the whitelist".into());
    }
    let stamp = crate::clock::now_secs_f64() as i64;
    let aside = data_dir.join(format!("avant-restauration-{stamp}"));
    std::fs::create_dir_all(&aside).map_err(|_| "cannot create the safety folder".to_owned())?;
    for w in WHITELIST {
        let cur = data_dir.join(w);
        if cur.exists() {
            std::fs::rename(&cur, aside.join(w))
                .map_err(|_| "cannot set the current files aside".to_owned())?;
        }
    }
    for (rel, bytes) in &files {
        let dst = data_dir.join(rel);
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(|_| "cannot write the restored files".to_owned())?;
        }
        std::fs::write(&dst, bytes).map_err(|_| "cannot write the restored files".to_owned())?;
    }
    Ok((aside, files.len()))
}

impl Backup {
    pub fn new(data_dir: PathBuf) -> Backup {
        Backup {
            data_dir,
            last: Mutex::default(),
            busy: tokio::sync::Mutex::new(()),
        }
    }

    pub fn status(&self) -> BackupStatus {
        self.last.lock().unwrap().clone()
    }

    /// Une sauvegarde maintenant (une seule à la fois).
    pub async fn run(&self, cfg: &BackupSettings) -> BackupStatus {
        let Ok(_g) = self.busy.try_lock() else {
            return BackupStatus {
                outcome: "error".into(),
                message: "a backup is already running".into(),
                ..BackupStatus::default()
            };
        };
        let (dir, c) = (self.data_dir.clone(), cfg.clone());
        let st = tokio::task::spawn_blocking(move || run_blocking(&dir, &c))
            .await
            .unwrap_or_else(|_| BackupStatus {
                outcome: "error".into(),
                message: "the backup crashed".into(),
                ..BackupStatus::default()
            });
        *self.last.lock().unwrap() = st.clone();
        st
    }

    pub async fn restore(&self, cfg: &BackupSettings) -> Result<(PathBuf, usize), String> {
        let _g = self
            .busy
            .try_lock()
            .map_err(|_| "a backup is running".to_owned())?;
        let (dir, c) = (self.data_dir.clone(), cfg.clone());
        tokio::task::spawn_blocking(move || restore_blocking(&dir, &c))
            .await
            .map_err(|_| "the restore crashed".to_owned())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_stops_a_save_and_says_which_line() {
        assert_eq!(secret_in("Be kind.\nBe brief."), None);
        let why = secret_in("Be kind.\nkey: sk-abcdefghijklmnopqrstuvwxyz0123456789\n").unwrap();
        assert!(why.starts_with("line 2 "), "{why}");
        assert!(!why.contains("sk-abc"), "{why}");
    }

    #[test]
    fn only_the_whitelist_is_collected_and_secrets_are_withheld() {
        let d = tempfile::tempdir().unwrap();
        let w = |p: &str, t: &str| {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        };
        w("config.yaml", "llm:\n  model: x\n");
        w("profiles/a/SOUL.md", "Tu es sobre.");
        w(
            "profiles/a/memories/MEMORY.md",
            "clé ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5 oubliée",
        );
        w("profiles/a/.env", "X=1");
        w("profiles/a/cache/x.txt", "cache");
        w(".env", "OPEN_ROUTER_KEY=sk-secret");
        w("vault.enc", "x");
        w("neo.db", "x");
        w("other/file.txt", "x");
        std::fs::write(d.path().join("profiles/a/blob.bin"), [0xff, 0xfe, 0x00]).unwrap();
        let (files, withheld) = collect(d.path());
        let names: Vec<String> = files
            .iter()
            .map(|f| f.0.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["config.yaml", "profiles/a/SOUL.md"]);
        assert_eq!(withheld, vec!["profiles/a/memories/MEMORY.md"]);
    }

    #[test]
    fn paths_outside_the_whitelist_are_refused() {
        assert!(allowed(Path::new("config.yaml")));
        assert!(allowed(Path::new("profiles/a/SOUL.md")));
        assert!(!allowed(Path::new("../etc/passwd")));
        assert!(!allowed(Path::new("/etc/passwd")));
        assert!(!allowed(Path::new("profiles/a/.env")));
        assert!(!allowed(Path::new(".env")));
    }
}
