//! Git pour l'installation : environnement isolé et non interactif, délai sur chaque étape réseau, clone
//! (complet, partiel avec checkout parcimonieux, épinglé à un commit), expurgation des identifiants.
//!
//! Rien du dépôt cloné n'est exécuté : configuration globale et système vides, aucun hook (`core.hooksPath`),
//! pas de `fsmonitor`, pas de sous-modules, pas de transport `ext::`, vérification des objets reçus.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::error::{FailureClass, InstallError};
use crate::source::scrub_git_url;

const MAX_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
const CLONE_TIMEOUT_HINT: &str =
    "On a slow connection, raise plugins.clone_timeout_seconds in config.yaml.";

#[derive(Debug, Clone)]
pub struct GitOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

#[derive(Debug)]
pub enum GitError {
    Timeout,
    Io(String),
}

/// `git` dans le `PATH` (puis les emplacements usuels). Un `git` malveillant dans le `PATH` est hors périmètre.
pub fn resolve_git_executable() -> Option<PathBuf> {
    static GIT: OnceLock<Option<PathBuf>> = OnceLock::new();
    GIT.get_or_init(|| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        dirs.extend(["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
        dirs.into_iter()
            .map(|d| d.join("git"))
            .find(|p| p.is_file())
    })
    .clone()
}

/// L'environnement de tout appel interne à Git : jamais d'invite, configuration de l'utilisateur et du dépôt
/// neutralisée, hooks et `fsmonitor` coupés. Une configuration injectée par l'appelant est supprimée.
pub fn noninteractive_git_env(base: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut env = base.clone();
    env.retain(|k, _| {
        !(k == "GIT_CONFIG_PARAMETERS"
            || k == "GIT_CONFIG_COUNT"
            || k.starts_with("GIT_CONFIG_KEY_")
            || k.starts_with("GIT_CONFIG_VALUE_")
            || [
                "GIT_DIR",
                "GIT_WORK_TREE",
                "GIT_INDEX_FILE",
                "GIT_OBJECT_DIRECTORY",
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                "GIT_NAMESPACE",
            ]
            .contains(&k.as_str()))
    });
    let set = |env: &mut BTreeMap<String, String>, k: &str, v: &str| {
        env.insert(k.to_string(), v.to_string());
    };
    set(&mut env, "GIT_TERMINAL_PROMPT", "0");
    set(&mut env, "GCM_INTERACTIVE", "Never");
    set(&mut env, "GIT_CONFIG_GLOBAL", "/dev/null");
    set(&mut env, "GIT_CONFIG_SYSTEM", "/dev/null");
    set(&mut env, "GIT_CONFIG_NOSYSTEM", "1");
    set(&mut env, "GIT_PAGER", "cat");
    set(&mut env, "PAGER", "cat");
    set(&mut env, "GIT_EDITOR", "true");
    let mut config: Vec<(&str, &str)> = vec![
        ("core.hooksPath", "/dev/null"),
        ("core.fsmonitor", "false"),
        ("protocol.ext.allow", "never"),
        ("submodule.recurse", "false"),
        ("transfer.fsckObjects", "true"),
        ("core.protectNTFS", "true"),
        ("core.protectHFS", "true"),
    ];
    // ssh ignore l'entrée standard fermée et ouvre /dev/tty : BatchMode le fait échouer au lieu de demander.
    if !env.contains_key("GIT_SSH_COMMAND") {
        config.push(("core.sshCommand", "ssh -o BatchMode=yes"));
    }
    set(&mut env, "GIT_CONFIG_COUNT", &config.len().to_string());
    for (i, (k, v)) in config.iter().enumerate() {
        set(&mut env, &format!("GIT_CONFIG_KEY_{i}"), k);
        set(&mut env, &format!("GIT_CONFIG_VALUE_{i}"), v);
    }
    env
}

fn read_capped(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut r).take(MAX_OUTPUT_BYTES).read_to_end(&mut buf);
        let mut sink = [0u8; 8192];
        while r.read(&mut sink).is_ok_and(|n| n > 0) {} // vide le reste : Git ne doit pas bloquer sur un tube plein
        String::from_utf8_lossy(&buf).into_owned()
    })
}

/// Lance `git <args>` dans `cwd`, entrée standard fermée, sortie bornée, tué (avec ses enfants) après `timeout`.
pub fn run_git(
    exe: &Path,
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<GitOutput, GitError> {
    let base: BTreeMap<String, String> = std::env::vars().collect();
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(noninteractive_git_env(&base))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| GitError::Io(e.to_string()))?;
    let out = read_capped(child.stdout.take().expect("stdout"));
    let err = read_capped(child.stderr.take().expect("stderr"));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= timeout => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(GitError::Io(e.to_string())),
        }
    };
    let Some(status) = status else {
        #[cfg(unix)]
        // SAFETY : tue le groupe de processus que nous avons créé (git et ses enfants).
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = out.join();
        let _ = err.join();
        return Err(GitError::Timeout);
    };
    Ok(GitOutput {
        code: status.code(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// Sortie de Git exploitable sans identifiants : l'URL source est remplacée par sa version expurgée et tout
/// `http(s)://utilisateur:secret@` croisé est masqué.
pub fn safe_git_error(out: &GitOutput, source_url: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)(https?://)[^/\s@']+@").expect("regex"));
    let raw = if out.stderr.trim().is_empty() {
        out.stdout.trim()
    } else {
        out.stderr.trim()
    };
    let mut text = raw.to_string();
    if !source_url.is_empty() {
        text = text.replace(source_url, &scrub_git_url(source_url));
    }
    re.replace_all(&text, "$1").into_owned()
}

fn git_or_fail(
    exe: &Path,
    repo: &Path,
    args: &[&str],
    prefix: &str,
    source_url: &str,
    timeout: Duration,
) -> Result<GitOutput, InstallError> {
    match run_git(exe, repo, args, timeout) {
        Ok(o) if o.success() => Ok(o),
        Ok(o) => Err(InstallError::new(
            FailureClass::CloneFailed,
            format!("{prefix}{}", safe_git_error(&o, source_url)),
        )),
        Err(GitError::Timeout) => Err(InstallError::new(
            FailureClass::CloneFailed,
            format!(
                "Git {} timed out after {} seconds. {CLONE_TIMEOUT_HINT}",
                args.first().copied().unwrap_or("command"),
                timeout.as_secs()
            ),
        )),
        Err(GitError::Io(e)) => Err(InstallError::new(
            FailureClass::CloneFailed,
            format!("{prefix}{e}"),
        )),
    }
}

fn exe() -> Result<PathBuf, InstallError> {
    resolve_git_executable().ok_or_else(|| {
        InstallError::new(
            FailureClass::GitMissing,
            "git is not installed or not in PATH.",
        )
    })
}

/// Le SHA de `HEAD` d'un dépôt.
pub fn git_head_revision(repo: &Path) -> Result<String, InstallError> {
    let out = git_or_fail(
        &exe()?,
        repo,
        &["rev-parse", "HEAD"],
        "Could not determine installed Git revision:\n",
        "",
        Duration::from_secs(15),
    )?;
    Ok(out.stdout.trim().to_lowercase())
}

/// Le COMMIT qu'une révision désigne, étiquettes annotées pelées : l'objet étiquette d'un pin a un SHA propre,
/// pas celui du commit sur lequel Git se détache. Sans résultat, la révision est rendue telle quelle (la
/// garde de non-concordance se déclenchera).
pub fn git_resolve_commit(repo: &Path, revision: &str) -> String {
    let Ok(exe) = exe() else {
        return revision.to_string();
    };
    let arg = format!("{revision}^{{commit}}");
    match run_git(
        &exe,
        repo,
        &["rev-parse", "--verify", "--quiet", &arg],
        Duration::from_secs(15),
    ) {
        Ok(o) if o.success() && !o.stdout.trim().is_empty() => o.stdout.trim().to_lowercase(),
        _ => revision.to_string(),
    }
}

/// Le HEAD obtenu doit être EXACTEMENT le commit demandé.
pub fn verify_checked_out(actual: &str, requested_commit: &str) -> Result<(), InstallError> {
    if actual == requested_commit {
        Ok(())
    } else {
        Err(InstallError::new(FailureClass::CloneFailed, format!("Checked-out revision '{actual}' does not match requested commit '{requested_commit}'.")))
    }
}

/// Assure que les identifiants du clone ne survivent pas dans `.git/config`.
pub fn scrub_cloned_origin(repo: &Path, git_url: &str) -> Result<(), InstallError> {
    let scrubbed = scrub_git_url(git_url);
    if scrubbed != git_url {
        git_or_fail(
            &exe()?,
            repo,
            &["remote", "set-url", "origin", &scrubbed],
            "Could not sanitize installed Git remote:\n",
            git_url,
            Duration::from_secs(15),
        )?;
    }
    Ok(())
}

/// Checkout parcimonieux d'un seul dossier, écrit en fichier `info/sparse-checkout` classique.
fn restrict_checkout_to_subdir(repo: &Path, subdir: &str) -> Result<(), InstallError> {
    git_or_fail(
        &exe()?,
        repo,
        &["config", "core.sparseCheckout", "true"],
        "Could not enable sparse checkout:\n",
        "",
        Duration::from_secs(15),
    )?;
    let file = repo.join(".git").join("info").join("sparse-checkout");
    std::fs::create_dir_all(file.parent().expect("parent"))
        .map_err(|e| InstallError::new(FailureClass::Filesystem, e.to_string()))?;
    let mut escaped = String::new();
    for c in subdir.trim_matches('/').chars() {
        if matches!(c, '\\' | '*' | '?' | '[') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    std::fs::write(file, format!("/{escaped}/\n"))
        .map_err(|e| InstallError::new(FailureClass::Filesystem, e.to_string()))
}

fn checkout_exact_revision(
    repo: &Path,
    revision: &str,
    source_url: &str,
    timeout: Duration,
) -> Result<(), InstallError> {
    let exe = exe()?;
    git_or_fail(
        &exe,
        repo,
        &["fetch", "--depth", "1", "origin", revision],
        &format!("Git commit '{revision}' could not be fetched:\n"),
        source_url,
        timeout,
    )?;
    git_or_fail(
        &exe,
        repo,
        &["checkout", "--detach", revision],
        &format!("Git checkout of commit '{revision}' failed:\n"),
        source_url,
        timeout,
    )?;
    verify_checked_out(
        &git_head_revision(repo)?,
        &git_resolve_commit(repo, revision),
    )
}

/// Clone superficiel de `git_url` dans `tmp_clone` (détaché à `revision` si donnée), identifiants expurgés de
/// l'origine, et rend le SHA de HEAD. Avec `subdir` : clone partiel sans blobs et checkout parcimonieux de ce
/// dossier (un plugin d'un monorepo ne télécharge pas tout le dépôt).
pub fn clone_plugin_repo(
    tmp_clone: &Path,
    git_url: &str,
    revision: Option<&str>,
    subdir: Option<&str>,
    timeout: Duration,
) -> Result<String, InstallError> {
    let exe = exe()?;
    let dest = tmp_clone.to_string_lossy().into_owned();
    let mut args: Vec<&str> = vec!["clone", "--depth", "1"];
    if subdir.is_some() {
        args.push("--filter=blob:none");
    }
    if revision.is_some() || subdir.is_some() {
        args.push("--no-checkout");
    }
    args.extend(["--template=", "--", git_url, &dest]);
    let parent = tmp_clone.parent().unwrap_or_else(|| Path::new("."));
    match run_git(&exe, parent, &args, timeout) {
        Ok(o) if o.success() => {}
        Ok(o) => {
            return Err(InstallError::new(
                FailureClass::CloneFailed,
                format!(
                    "Could not download the plugin from {}. Check the address, check your internet connection, or note that private repositories are not supported yet.\nDetails: {}",
                    scrub_git_url(git_url),
                    safe_git_error(&o, git_url)
                ),
            ));
        }
        Err(GitError::Timeout) => {
            return Err(InstallError::new(
                FailureClass::CloneFailed,
                format!(
                    "Git clone timed out after {} seconds. {CLONE_TIMEOUT_HINT}",
                    timeout.as_secs()
                ),
            ));
        }
        Err(GitError::Io(e)) => return Err(InstallError::new(FailureClass::CloneFailed, e)),
    }
    scrub_cloned_origin(tmp_clone, git_url)?;
    if let Some(s) = subdir {
        restrict_checkout_to_subdir(tmp_clone, s)?;
    }
    if let Some(r) = revision {
        checkout_exact_revision(tmp_clone, r, git_url, timeout)?;
    } else if subdir.is_some() {
        git_or_fail(
            &exe,
            tmp_clone,
            &["checkout", "HEAD"],
            "Git checkout of the plugin subdirectory failed:\n",
            git_url,
            timeout,
        )?;
    }
    git_head_revision(tmp_clone)
}
