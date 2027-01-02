//! Contrôles de l'arbre cloné AVANT toute publication : liens, fichiers spéciaux, tailles, lisibilité.
//! Plafonds provisoires alignés sur ceux du scan de plugins d'upstream (400 fichiers, 10 Mo, 1 Mo par fichier).

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::error::{FailureClass, InstallError};

pub const MAX_FILES: usize = 400;
pub const MAX_TOTAL_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

fn refuse(m: String) -> InstallError {
    InstallError::new(FailureClass::TreeRefused, m)
}

/// Parcourt l'arbre et rend `(chemin relatif en '/', contenu)` de chaque fichier ; refuse tout lien symbolique,
/// fichier spécial, `.git` imbriqué, ainsi que les arbres trop gros. Le `.git` de la racine (le nôtre) est sauté.
pub fn check_tree(root: &Path) -> Result<Vec<(String, Vec<u8>)>, InstallError> {
    let mut files = Vec::new();
    let mut total = 0u64;
    walk(root, root, &mut files, &mut total)?;
    Ok(files)
}

fn walk(
    root: &Path,
    dir: &Path,
    files: &mut Vec<(String, Vec<u8>)>,
    total: &mut u64,
) -> Result<(), InstallError> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| InstallError::new(FailureClass::Filesystem, e.to_string()))?
        .flatten()
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| InstallError::new(FailureClass::Filesystem, e.to_string()))?;
        let name = e.file_name();
        if name == ".git" {
            if dir == root && meta.is_dir() && !meta.file_type().is_symlink() {
                continue; // l'historique que git vient de créer
            }
            return Err(refuse(format!("Plugin tree contains a nested or non-directory .git entry: {rel}; refusing to install.")));
        }
        let ft = meta.file_type();
        if ft.is_symlink() {
            return Err(refuse(format!("Plugin tree contains a symbolic link: {rel}; refusing to install (links are never followed).")));
        }
        if ft.is_dir() {
            walk(root, &path, files, total)?;
        } else if ft.is_file() {
            if files.len() >= MAX_FILES {
                return Err(refuse(format!(
                    "Plugin tree has more than {MAX_FILES} files; refusing to install."
                )));
            }
            if meta.len() > MAX_FILE_BYTES {
                return Err(refuse(format!(
                    "Plugin file {rel} is larger than {MAX_FILE_BYTES} bytes; refusing to install."
                )));
            }
            *total += meta.len();
            if *total > MAX_TOTAL_BYTES {
                return Err(refuse(format!(
                    "Plugin tree is larger than {MAX_TOTAL_BYTES} bytes; refusing to install."
                )));
            }
            let mut buf = Vec::with_capacity(meta.len() as usize);
            fs::File::open(&path)
                .and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut buf))
                .map_err(|e| {
                    InstallError::new(
                        FailureClass::Permission,
                        format!(
                            "Installed file {rel} is not readable ({e}); nothing was installed."
                        ),
                    )
                })?;
            files.push((rel, buf));
        } else {
            return Err(refuse(format!(
                "Plugin tree contains a special file: {rel}; refusing to install."
            )));
        }
    }
    Ok(())
}

fn probe_readable(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        fs::read_dir(path).map(|_| ())
    } else {
        fs::File::open(path).map(|_| ())
    }
}

/// Refuse de publier un arbre que Neo ne saurait pas relire (un fichier de mode 000 ferait ignorer le
/// plugin pour toujours) : répare `u+rX` quand c'est possible, sinon échoue en nommant le correctif.
pub fn ensure_tree_readable(root: &Path, plugins_dir: &Path) -> Result<(), InstallError> {
    let mut paths = vec![root.to_path_buf()];
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                if fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
                    stack.push(p.clone());
                }
                paths.push(p);
            }
        } else {
            let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700));
            if let Ok(rd) = fs::read_dir(&d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
                        stack.push(p.clone());
                    }
                    paths.push(p);
                }
            }
        }
    }
    for p in paths {
        if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        if probe_readable(&p).is_ok() {
            continue;
        }
        if let Ok(m) = fs::metadata(&p) {
            let add = if m.is_dir() { 0o500 } else { 0o400 };
            let _ =
                fs::set_permissions(&p, fs::Permissions::from_mode(m.permissions().mode() | add));
        }
        if let Err(e) = probe_readable(&p) {
            // git's background maintenance removes its own lock files while we look.
            if e.kind() == std::io::ErrorKind::NotFound && p.starts_with(root.join(".git")) {
                continue;
            }
            let rel = p.strip_prefix(root).unwrap_or(&p).display().to_string();
            return Err(InstallError::new(
                FailureClass::Permission,
                format!(
                    "Installed file {rel} is not readable ({e}); nothing was installed. Fix permissions on {} (e.g. `chmod -R u+rX {}`) and retry.",
                    plugins_dir.display(),
                    plugins_dir.display()
                ),
            ));
        }
    }
    Ok(())
}
