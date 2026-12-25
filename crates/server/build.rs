//! Met le commit compilé dans `NEO_GIT_COMMIT` (lu par `GET /api/health`), pour savoir quelle
//! version tourne réellement sur un hôte. Sans `git` (ou hors dépôt) : `unknown`.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())
        .flatten()
        .map(|s| s.trim().to_owned())
}

fn main() {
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
