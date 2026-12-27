//! Met le commit compilé dans `NEO_GIT_COMMIT` (lu par `GET /api/health`), pour savoir quelle
//! version tourne réellement sur un hôte. Sans `git` (ou hors dépôt) : `unknown`.
//!
//! Met aussi la version affichée partout dans `NEO_VERSION` (`neo_server::VERSION`) : le numéro de
//! Cargo.toml pour une release, sinon une version de développement, car ce numéro est ancien sur
//! les branches (docs/contributing/ci-cd.md).

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())
        .flatten()
        .map(|s| s.trim().to_owned())
}

/// Une release telle quelle ; sinon `NEO_BUILD_VERSION` (Docker, sans `.git`), puis
/// `scripts/build-version.sh`, et à défaut le numéro de Cargo.toml suivi de `-dev`.
fn version() -> String {
    let number = std::env::var("CARGO_PKG_VERSION").expect("cargo sets it");
    println!("cargo:rerun-if-env-changed=NEO_BUILD_VERSION");
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    println!("cargo:rerun-if-changed=../../scripts/build-version.sh");
    let manifest = std::fs::read_to_string("../../Cargo.toml").unwrap_or_default();
    if manifest.lines().any(|l| l == "release = true") {
        return number;
    }
    let given = std::env::var("NEO_BUILD_VERSION").unwrap_or_default();
    if !given.is_empty() {
        let known = |c: char| c.is_ascii_alphanumeric() || "-+.".contains(c);
        assert!(
            given.starts_with(|c: char| c.is_ascii_digit()) && given.chars().all(known),
            "NEO_BUILD_VERSION is not a version: {given}"
        );
        return given;
    }
    Command::new("bash")
        .arg("../../scripts/build-version.sh")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|v| v.trim().to_owned())
        .unwrap_or_else(|| format!("{number}-dev"))
}

fn main() {
    println!("cargo:rustc-env=NEO_VERSION={}", version());
    // De nouveaux tags changent la version sans changer de commit. Un chemin absent relancerait ce script à chaque fois.
    for tags in ["../../.git/refs/tags", "../../.git/packed-refs"] {
        if std::path::Path::new(tags).exists() {
            println!("cargo:rerun-if-changed={tags}");
        }
    }
    let commit = git(&["rev-parse", "--short=12", "HEAD"])
        .filter(|c| !c.is_empty())
        .map(|c| {
            // Des fichiers suivis modifiés : ce binaire n'est pas exactement ce commit.
            let dirty = git(&["status", "--porcelain", "--untracked-files=no"])
                .is_some_and(|s| !s.is_empty());
            if dirty {
                format!("{c}+dirty")
            } else {
                c
            }
        })
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=NEO_GIT_COMMIT={commit}");
    // Un commit ou un changement de branche ajoute une ligne à ce journal.
    println!("cargo:rerun-if-changed=../../.git/logs/HEAD");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=build.rs");
}
