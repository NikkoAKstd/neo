//! `neo update` : cherche, télécharge, vérifie et installe la dernière release GitHub.
//!
//! Tout le travail est fait par `deploy/get.sh`, le script que `curl … | bash` utilise aussi pour la première
//! installation : une seule implémentation. Le script est EMBARQUÉ dans ce binaire (il n'est pas téléchargé à
//! chaque appel : ce qui s'exécute est ce que cette version a été construite avec), écrit dans un fichier
//! temporaire 0700 puis lancé avec `bash`, avec la version courante pour décider s'il y a quelque chose à faire.
//! L'archive téléchargée est vérifiée (somme de contrôle de la release, puis `SHA256SUMS` interne) avant tout.

use crate::{cli_err, Result};

/// Le script d'installation de cette version.
pub const GET_SCRIPT: &str = include_str!("../../../deploy/get.sh");

/// Arguments du script pour une commande `update` : jamais d'interpolation dans un shell, un argument par élément.
pub fn script_args(
    check: bool,
    tag: Option<&str>,
    force: bool,
    download_only: bool,
    install_args: &[String],
) -> Result<Vec<String>> {
    let mut a = Vec::new();
    if check {
        a.push("--check".to_owned());
    }
    if let Some(t) = tag {
        let ok = t.len() <= 32
            && t.starts_with('v')
            && t[1..].starts_with(|c: char| c.is_ascii_digit())
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
        if !ok {
            return Err(cli_err("--tag: a release like v0.21.3"));
        }
        a.push("--tag".to_owned());
        a.push(t.to_owned());
    }
    if force {
        a.push("--force".to_owned());
    }
    if download_only {
        a.push("--download-only".to_owned());
    }
    if !install_args.is_empty() {
        a.push("--".to_owned());
        a.extend(install_args.iter().cloned());
    }
    Ok(a)
}

/// `neo update`. Rend le code de sortie du script.
pub fn run(
    check: bool,
    tag: Option<String>,
    force: bool,
    download_only: bool,
    install_args: Vec<String>,
) -> Result<u8> {
    use std::io::Write;

    let args = script_args(check, tag.as_deref(), force, download_only, &install_args)?;
    let dir = private_dir()?;
    let path = dir.join("get.sh");
    let result = (|| -> Result<std::process::ExitStatus> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode_0700()
            .open(&path)
            .map_err(|e| cli_err(format!("cannot write the update script: {e}")))?;
        f.write_all(GET_SCRIPT.as_bytes())
            .map_err(|e| cli_err(format!("cannot write the update script: {e}")))?;
        drop(f);
        let mut bash = std::process::Command::new("bash");
        bash.arg(&path)
            .args(&args)
            .env("NEO_CURRENT_VERSION", env!("CARGO_PKG_VERSION"));
        // Installé par Homebrew : le script renvoie à `brew upgrade` au lieu d'écraser.
        let exe = std::env::current_exe().and_then(std::fs::canonicalize);
        if exe.is_ok_and(|e| e.to_string_lossy().contains("/Cellar/neo/")) {
            bash.env("NEO_INSTALL_KIND", "homebrew");
        }
        bash.status()
            .map_err(|e| cli_err(format!("cannot run bash: {e}")))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    let status = result?;
    Ok(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1))
}

/// A new folder under the temp dir, mode 0700, that did not exist (`create` fails on an existing path).
fn private_dir() -> Result<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    for i in 0..8u32 {
        let p = std::env::temp_dir().join(format!("neo-update-{}-{nanos}-{i}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(cli_err(format!("cannot create a temporary folder: {e}"))),
        }
    }
    Err(cli_err("cannot create a temporary folder"))
}

trait Mode0700 {
    fn mode_0700(&mut self) -> &mut Self;
}
impl Mode0700 for std::fs::OpenOptions {
    fn mode_0700(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.mode(0o700)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_script_is_the_deploy_one_and_parses() {
        assert!(GET_SCRIPT.starts_with("#!/usr/bin/env bash"));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("get.sh");
        std::fs::write(&p, GET_SCRIPT).unwrap();
        let ok = std::process::Command::new("bash")
            .arg("-n")
            .arg(&p)
            .status()
            .unwrap();
        assert!(ok.success());
    }

    #[test]
    fn arguments_are_passed_one_by_one() {
        let a = script_args(
            true,
            Some("v0.21.3"),
            true,
            false,
            &["--tailscale-login".into(), "a b".into()],
        )
        .unwrap();
        assert_eq!(
            a,
            [
                "--check",
                "--tag",
                "v0.21.3",
                "--force",
                "--",
                "--tailscale-login",
                "a b"
            ]
        );
        assert!(script_args(false, None, false, false, &[])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_hostile_tag_is_refused() {
        for t in [
            "latest",
            "v1;rm",
            "v",
            "v1 2",
            "../v1",
            &format!("v1{}", "0".repeat(40)),
        ] {
            assert!(
                script_args(false, Some(t), false, false, &[]).is_err(),
                "{t}"
            );
        }
    }
}
