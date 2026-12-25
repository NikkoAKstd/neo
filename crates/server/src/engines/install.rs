//! Installation d'un harnais depuis l'interface (administrateur), sans toucher au système : dans un dossier du
//! serveur, `<home>/engines/<type>/`, par `npm install --prefix` quand la CLI existe sur npm, sinon (Kimi) dans un
//! venv Python depuis son dépôt GitHub. Le serveur préfère ce programme local quand `command` est vide ou porte le
//! nom par défaut ; un chemin explicite dans `command` gagne toujours.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use neo_store::config::{
    PROVIDER_KIND_ENGINE_CODEX, PROVIDER_KIND_ENGINE_COPILOT, PROVIDER_KIND_ENGINE_KIMI,
    PROVIDER_KIND_ENGINE_OPENCODE,
};
use tokio::process::Command;

const INSTALL_TTL: Duration = Duration::from_secs(600);
const KIMI_REPO: &str = "git+https://github.com/MoonshotAI/kimi-cli";

/// Le nom du programme d'un type de harnais.
pub fn default_program(kind: &str) -> &'static str {
    match kind {
        PROVIDER_KIND_ENGINE_CODEX => "codex",
        PROVIDER_KIND_ENGINE_KIMI => "kimi",
        PROVIDER_KIND_ENGINE_COPILOT => "copilot",
        PROVIDER_KIND_ENGINE_OPENCODE => "opencode",
        _ => "claude",
    }
}

/// Le paquet npm de la CLI, s'il y en a un.
pub fn npm_package(kind: &str) -> Option<&'static str> {
    match kind {
        PROVIDER_KIND_ENGINE_CODEX => Some("@openai/codex"),
        PROVIDER_KIND_ENGINE_COPILOT => Some("@github/copilot"),
        PROVIDER_KIND_ENGINE_OPENCODE => Some("opencode-ai"),
        PROVIDER_KIND_ENGINE_KIMI => None,
        _ => Some("@anthropic-ai/claude-code"),
    }
}

/// D'où vient l'installation : « npm » ou « github ».
pub fn source(kind: &str) -> &'static str {
    if npm_package(kind).is_some() {
        "npm"
    } else {
        "github"
    }
}

fn dir(home: &Path, kind: &str) -> PathBuf {
    home.join("engines").join(kind)
}

fn local_bin(home: &Path, kind: &str) -> PathBuf {
    let d = dir(home, kind);
    if npm_package(kind).is_some() {
        d.join("node_modules/.bin").join(default_program(kind))
    } else {
        d.join("venv/bin").join(default_program(kind))
    }
}

/// Le dossier des programmes installés par le serveur pour ce type de harnais, s'il existe : à mettre devant `PATH`
/// des processus du harnais, pour que ses propres commandes (`which claude`, une sous-commande) trouvent sa CLI.
pub fn bin_dir(home: &Path, kind: &str) -> Option<PathBuf> {
    let local = local_bin(home, kind);
    local
        .is_file()
        .then(|| local.parent().map(Path::to_path_buf))
        .flatten()
}

/// Le programme à lancer : `command` s'il est explicite, sinon l'installation locale si elle existe, sinon le nom
/// par défaut (cherché dans `PATH`).
pub fn resolve(home: &Path, kind: &str, command: &str) -> String {
    let d = default_program(kind);
    if !command.is_empty() && command != d {
        return command.to_owned();
    }
    let local = local_bin(home, kind);
    if local.is_file() {
        return local.to_string_lossy().into_owned();
    }
    d.to_owned()
}

/// Le programme est-il présent (chemin existant, ou nom trouvé dans `PATH`) ?
pub fn installed(home: &Path, kind: &str, command: &str) -> bool {
    let prog = resolve(home, kind, command);
    if prog.contains('/') {
        return Path::new(&prog).is_file();
    }
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(&prog).is_file()))
        .unwrap_or(false)
}

fn tail(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    let t = lines[lines.len().saturating_sub(4)..].join(" | ");
    let t: String = t.chars().filter(|c| !c.is_control()).take(300).collect();
    neo_core::redact::redact_patterns(&t)
}

async fn step(home: &Path, prog: &str, args: &[&str], what: &str) -> Result<(), String> {
    let mut c = Command::new(prog);
    c.args(args)
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("npm_config_cache", home.join("engines/.npm-cache"))
        .env("PIP_CACHE_DIR", home.join("engines/.pip-cache"))
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Ok(p) = std::env::var("PATH") {
        c.env("PATH", p);
    }
    #[cfg(unix)]
    unsafe {
        c.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
    let out = match tokio::time::timeout(INSTALL_TTL, c.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(_)) => return Err(format!("{prog} could not be started (is it installed?)")),
        Err(_) => return Err(format!("{what} took too long and was stopped")),
    };
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed: {}", tail(&out.stderr)))
    }
}

/// Retire l'installation locale d'un type de harnais (`<home>/engines/<type>/`), quand le dernier harnais de ce
/// type est supprimé. Un programme installé hors de Neo (`PATH`, chemin explicite) n'est jamais touché.
/// `true` si un dossier a été retiré.
pub fn uninstall(home: &Path, kind: &str) -> std::io::Result<bool> {
    let d = dir(home, kind);
    match std::fs::symlink_metadata(&d) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
        // Un lien à la place du dossier : on retire le lien, jamais ce qu'il désigne.
        Ok(m) if !m.is_dir() => std::fs::remove_file(&d).map(|()| true),
        Ok(_) => std::fs::remove_dir_all(&d).map(|()| true),
    }
}

/// Installe (ou met à jour) la CLI du type donné ; rend le chemin du programme.
pub async fn install(home: &Path, kind: &str) -> Result<String, String> {
    let d = dir(home, kind);
    std::fs::create_dir_all(&d)
        .map_err(|_| "the install folder could not be created".to_owned())?;
    let ds = d.to_string_lossy().into_owned();
    if let Some(pkg) = npm_package(kind) {
        let spec = format!("{pkg}@latest");
        step(
            home,
            "npm",
            &[
                "install",
                "--prefix",
                &ds,
                "--no-audit",
                "--no-fund",
                "--loglevel=error",
                &spec,
            ],
            "npm install",
        )
        .await?;
    } else {
        let venv = d.join("venv").to_string_lossy().into_owned();
        step(home, "python3", &["-m", "venv", &venv], "python venv").await?;
        let pip = format!("{venv}/bin/pip");
        step(
            home,
            &pip,
            &["install", "--upgrade", "--no-input", "--quiet", KIMI_REPO],
            "pip install",
        )
        .await?;
    }
    let bin = local_bin(home, kind);
    if bin.is_file() {
        Ok(bin.to_string_lossy().into_owned())
    } else {
        Err("the install finished but the program was not found".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_command_wins_and_the_local_copy_replaces_the_default_name() {
        let t = std::env::temp_dir().join(format!("neo-inst-{}", std::process::id()));
        let kind = "engine-claude-code";
        assert_eq!(resolve(&t, kind, ""), "claude");
        let bin = local_bin(&t, kind);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        assert_eq!(resolve(&t, kind, ""), bin.to_string_lossy());
        assert_eq!(resolve(&t, kind, "claude"), bin.to_string_lossy());
        assert_eq!(resolve(&t, kind, "/opt/claude"), "/opt/claude");
        assert!(installed(&t, kind, ""));
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn uninstall_removes_only_the_local_copy() {
        let t = std::env::temp_dir().join(format!("neo-uninst-{}", std::process::id()));
        let kind = "engine-codex";
        assert!(!uninstall(&t, kind).unwrap(), "nothing installed yet");
        let bin = local_bin(&t, kind);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        std::fs::create_dir_all(dir(&t, "engine-kimi")).unwrap();
        assert!(uninstall(&t, kind).unwrap());
        assert!(!dir(&t, kind).exists());
        assert!(
            dir(&t, "engine-kimi").is_dir(),
            "another kind is left alone"
        );
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn only_kimi_comes_from_github() {
        assert_eq!(source("engine-kimi"), "github");
        assert_eq!(source("engine-codex"), "npm");
        assert_eq!(source("engine-claude-code"), "npm");
    }
}
