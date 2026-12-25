//! Sauvegardes de skills avant toute écriture de l'agent ou du curateur (`.backups/` du dossier
//! de skills, caché du catalogue). Restauration possible, bornée à [`KEEP_PER_SKILL`] versions.

use std::fs;
use std::path::Path;

use super::catalog::valid_name;
use super::fsutil::{
    mkdir_all, read_skill_dir, remove_skill_dir, valid_skill_rel, write_skill_dir,
};

pub const BACKUPS_DIR: &str = ".backups";
/// Versions gardées par skill.
pub const KEEP_PER_SKILL: usize = 5;

fn ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Sauvegarde `<root>/<rel>` et rend l'identifiant de la sauvegarde. Le chemin du skill est
/// gardé à côté pour pouvoir le recréer s'il a été supprimé.
pub fn create(root: &Path, rel: &str, name: &str) -> Result<String, String> {
    if !valid_skill_rel(rel) || !valid_name(name) {
        return Err("invalid skill".into());
    }
    let files = read_skill_dir(&root.join(rel))?;
    let base = root.join(BACKUPS_DIR);
    let dir = base.join(name);
    mkdir_all(root, &dir).map_err(|e| format!("cannot prepare the backup directory: {e}"))?;
    let mut n = 0u32;
    let id = loop {
        let id = format!("{}-{n}", ms());
        if !dir.join(&id).exists() {
            break id;
        }
        n += 1;
    };
    // Les sauvegardes d'un skill vivent dans `.backups/<nom>/<id>/` ; `write_skill_dir` valide
    // les chemins relatifs (2 composantes : nom puis id).
    let backups_root = base;
    write_skill_dir(&backups_root, &format!("{name}/{id}"), &files, false)?;
    fs::write(dir.join(format!("{id}.rel")), rel)
        .map_err(|e| format!("cannot record the path: {e}"))?;
    prune(&dir);
    Ok(id)
}

fn prune(dir: &Path) {
    let mut ids = ids_in(dir);
    ids.sort();
    while ids.len() > KEEP_PER_SKILL {
        let old = ids.remove(0);
        let _ = fs::remove_dir_all(dir.join(&old));
        let _ = fs::remove_file(dir.join(format!("{old}.rel")));
    }
}

fn ids_in(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| valid_id(n))
                .collect()
        })
        .unwrap_or_default()
}

/// Identifiants des sauvegardes de `name`, la plus récente d'abord.
pub fn list(root: &Path, name: &str) -> Vec<String> {
    if !valid_name(name) {
        return Vec::new();
    }
    let mut ids = ids_in(&root.join(BACKUPS_DIR).join(name));
    ids.sort();
    ids.reverse();
    ids
}

/// Rétablit la sauvegarde `id` de `name` à son chemin d'origine (une sauvegarde de l'état actuel
/// est prise d'abord, s'il y en a un). Rend le chemin du skill.
pub fn restore(root: &Path, name: &str, id: &str) -> Result<String, String> {
    if !valid_name(name) || !valid_id(id) {
        return Err("invalid backup".into());
    }
    let dir = root.join(BACKUPS_DIR).join(name);
    let rel = fs::read_to_string(dir.join(format!("{id}.rel")))
        .map_err(|_| "no such backup".to_string())?;
    let rel = rel.trim().to_owned();
    if !valid_skill_rel(&rel) {
        return Err("the backup records an invalid path".into());
    }
    let files = read_skill_dir(&dir.join(id)).map_err(|e| format!("unreadable backup: {e}"))?;
    if root.join(&rel).exists() {
        create(root, &rel, name)?;
    }
    write_skill_dir(root, &rel, &files, true)?;
    Ok(rel)
}

/// Supprime les sauvegardes d'un skill (il a été désinstallé pour de bon).
pub fn forget(root: &Path, name: &str) {
    if valid_name(name) {
        let _ = remove_skill_dir(&root.join(BACKUPS_DIR), name);
    }
}
