//! Lectures et écritures de dossiers de skills, bornées et sans suivre de lien.
//!
//! Tout ce qui est écrit dans `skills/` passe par ici : le chemin cible est validé
//! composante par composante (jamais `..`, jamais absolu, pas de lien), l'écriture se fait dans un
//! dossier temporaire du même dossier racine puis par `rename`, et rien ne sort de la racine.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::catalog::valid_name;
use super::{MAX_FILES_PER_PLUGIN, MAX_FILES_PER_SKILL};

/// Taille maximale d'un fichier lu pour un skill (octets).
pub const READ_FILE_MAX: usize = 1_048_576;
/// Taille totale maximale d'un skill lu (octets).
pub const READ_TOTAL_MAX: usize = 8 * 1_048_576;
/// Profondeur maximale d'un chemin de fichier dans un skill.
const MAX_DEPTH: usize = 6;

pub type Files = Vec<(String, Vec<u8>)>;

/// Chemin relatif de skill valide : 1 ou 2 composantes, chacune un nom de skill (`catégorie/nom`
/// ou `nom`).
pub fn valid_skill_rel(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    (1..=2).contains(&parts.len()) && parts.iter().all(|p| valid_name(p))
}

/// Chemin d'un fichier **dans** un skill : composantes saines, jamais `..`, `.`, vide, absolu,
/// antislash ni octet nul ; fichiers cachés refusés.
pub fn valid_file_rel(rel: &str) -> bool {
    if rel.is_empty() || rel.len() > 200 || rel.contains(['\\', '\0']) || rel.starts_with('/') {
        return false;
    }
    if rel.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    parts.len() <= MAX_DEPTH
        && parts.iter().all(|c| {
            !c.is_empty()
                && *c != "."
                && *c != ".."
                && !c.starts_with('.')
                && c.chars().all(|ch| !ch.is_control())
        })
}

fn is_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// Lit un dossier de skill : fichiers réguliers (les entrées cachées sont ignorées), triés par
/// chemin. `Err` si un lien symbolique, un fichier spécial, une taille ou un nombre hors bornes
/// est rencontré : on ne copie ni ne hache jamais « à moitié ».
pub fn read_skill_dir(dir: &Path) -> Result<Files, String> {
    read_tree(dir, MAX_FILES_PER_SKILL)
}

/// Comme [`read_skill_dir`] pour un plugin entier (plusieurs skills, docs, tests) : plus de fichiers admis, mêmes
/// garde-fous sur les liens, les fichiers spéciaux et les tailles.
pub fn read_plugin_dir(dir: &Path) -> Result<Files, String> {
    read_tree(dir, MAX_FILES_PER_PLUGIN)
}

fn read_tree(dir: &Path, max_files: usize) -> Result<Files, String> {
    fn walk(
        base: &Path,
        cur: &Path,
        depth: usize,
        out: &mut Files,
        total: &mut usize,
        max_files: usize,
    ) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("directory nested too deeply".into());
        }
        let rd = fs::read_dir(cur).map_err(|_| "cannot read the directory".to_string())?;
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            {
                continue;
            }
            let md = fs::symlink_metadata(&p).map_err(|_| "cannot inspect an entry".to_string())?;
            if md.file_type().is_symlink() {
                return Err("contains a symbolic link".into());
            }
            if md.is_dir() {
                walk(base, &p, depth + 1, out, total, max_files)?;
            } else if md.is_file() {
                if out.len() >= max_files {
                    return Err(format!("more than {max_files} files"));
                }
                if md.len() as usize > READ_FILE_MAX {
                    return Err("a file is too large".into());
                }
                *total += md.len() as usize;
                if *total > READ_TOTAL_MAX {
                    return Err("the skill is too large".into());
                }
                let rel = p
                    .strip_prefix(base)
                    .map_err(|_| "path outside the skill".to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&p).map_err(|_| "cannot read a file".to_string())?;
                out.push((rel, bytes));
            } else {
                return Err("contains a special file".into());
            }
        }
        Ok(())
    }
    let md = fs::symlink_metadata(dir).map_err(|_| "no such skill directory".to_string())?;
    if !md.is_dir() || md.file_type().is_symlink() {
        return Err("not a directory".into());
    }
    let mut out = Vec::new();
    let mut total = 0;
    walk(dir, dir, 0, &mut out, &mut total, max_files)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_suffix() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("{}-{n}-{t:x}", std::process::id())
}

fn mkdir(p: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p)
}

/// Crée `p` et ses parents (0700), sans jamais suivre un lien.
pub fn mkdir_all(root: &Path, p: &Path) -> io::Result<()> {
    let rel = p
        .strip_prefix(root)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "outside the root"))?;
    let mut cur = root.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a plain directory",
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => mkdir(&cur)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn remove_tree(p: &Path) {
    let _ = fs::remove_dir_all(p);
}

/// Écrit les fichiers de `files` dans `<root>/<rel>`. `replace` : un dossier existant est
/// remplacé (l'ancien est mis de côté puis supprimé, et rétabli en cas d'échec) ; sinon, un
/// dossier existant est une erreur. Tous les chemins de fichiers sont validés avant la moindre
/// écriture ; `rel` est validé et ses composantes ne sont jamais des liens.
pub fn write_skill_dir(root: &Path, rel: &str, files: &Files, replace: bool) -> Result<(), String> {
    if !valid_skill_rel(rel) {
        return Err("invalid skill path".into());
    }
    if files.is_empty() || files.len() > MAX_FILES_PER_SKILL {
        return Err("invalid number of files".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for (p, b) in files {
        if !valid_file_rel(p) || !seen.insert(p.as_str()) {
            return Err(format!("invalid or duplicate file path: {p}"));
        }
        if b.len() > READ_FILE_MAX {
            return Err("a file is too large".into());
        }
    }
    let dest = root.join(rel);
    let parent = dest.parent().ok_or("invalid skill path")?.to_path_buf();
    if !root.exists() {
        fs::create_dir_all(root).map_err(|e| format!("cannot create the skills directory: {e}"))?;
    }
    mkdir_all(root, &parent).map_err(|e| format!("cannot prepare the directory: {e}"))?;
    let exists = fs::symlink_metadata(&dest).is_ok();
    if exists && (!replace || is_symlink(&dest)) {
        return Err("the skill already exists".into());
    }
    let tmp = root.join(format!(".tmp-{}", unique_suffix()));
    mkdir(&tmp).map_err(|e| format!("cannot create a staging directory: {e}"))?;
    let staged: io::Result<()> = (|| {
        for (p, b) in files {
            let target = tmp.join(p);
            if let Some(d) = target.parent() {
                mkdir_all(&tmp, d)?;
            }
            write_new(&target, b)?;
        }
        Ok(())
    })();
    if let Err(e) = staged {
        remove_tree(&tmp);
        return Err(format!("cannot write the skill: {e}"));
    }
    if exists {
        let old = root.join(format!(".old-{}", unique_suffix()));
        if let Err(e) = fs::rename(&dest, &old) {
            remove_tree(&tmp);
            return Err(format!("cannot replace the skill: {e}"));
        }
        if let Err(e) = fs::rename(&tmp, &dest) {
            let _ = fs::rename(&old, &dest);
            remove_tree(&tmp);
            return Err(format!("cannot replace the skill: {e}"));
        }
        remove_tree(&old);
    } else if let Err(e) = fs::rename(&tmp, &dest) {
        remove_tree(&tmp);
        return Err(format!("cannot create the skill: {e}"));
    }
    Ok(())
}

/// Supprime `<root>/<rel>` (un dossier réel, jamais un lien) et le dossier de catégorie s'il
/// devient vide. `Ok(false)` : il n'existait pas.
pub fn remove_skill_dir(root: &Path, rel: &str) -> Result<bool, String> {
    if !valid_skill_rel(rel) {
        return Err("invalid skill path".into());
    }
    let dest = root.join(rel);
    match fs::symlink_metadata(&dest) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        Ok(_) => return Err("not a plain skill directory".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    }
    // Les composantes de catégorie ne doivent pas être des liens.
    if let Some(parent) = dest.parent() {
        if parent != root && is_symlink(parent) {
            return Err("the category is a symbolic link".into());
        }
    }
    fs::remove_dir_all(&dest).map_err(|e| format!("cannot remove the skill: {e}"))?;
    if let Some(parent) = dest.parent() {
        if parent != root {
            let _ = fs::remove_dir(parent); // seulement s'il est vide
        }
    }
    Ok(true)
}

/// Écrit un petit fichier d'état (manifeste, journal) de façon atomique, 0600.
pub fn write_state_file(path: &Path, text: &str) -> io::Result<()> {
    if is_symlink(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "state file is a symbolic link",
        ));
    }
    let tmp = path.with_extension(format!("tmp-{}", unique_suffix()));
    write_new(&tmp, text.as_bytes())?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Lit un fichier d'état borné ; absent, illisible ou trop gros : texte vide.
pub fn read_state_file(path: &Path, max: usize) -> String {
    super::catalog::read_regular(path, max).unwrap_or_default()
}

/// Ajoute une ligne à un fichier d'état (bornée par `max_lines` : les plus anciennes sautent).
pub fn append_state_line(path: &Path, line: &str, max_lines: usize) -> io::Result<()> {
    let mut text = read_state_file(path, 1_048_576);
    text.push_str(line);
    text.push('\n');
    let lines: Vec<&str> = text.lines().collect();
    let kept = if lines.len() > max_lines {
        &lines[lines.len() - max_lines..]
    } else {
        &lines[..]
    };
    let mut out = kept.join("\n");
    out.push('\n');
    write_state_file(path, &out)
}
