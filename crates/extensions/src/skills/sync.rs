//! Skills fournis avec le serveur : copie vers `skills/` sans jamais écraser le travail de
//! l'utilisateur (`tools/skills_sync.py` d'upstream).
//!
//! Où sont les skills fournis ? Deux sources, toutes deux **dans le serveur ou son dossier
//! d'état**, jamais dans un dossier de l'hôte :
//! - un jeu **embarqué dans le binaire** ([`embedded_bundle`]) ;
//! - un dossier `<data_dir>/<skills.bundled.dir>` que l'installation ou l'opérateur remplit
//!   ([`load_bundle_dir`]).
//!
//! État, tous dans `skills/` sous des noms cachés (ignorés par le catalogue) :
//! - `.bundled_manifest` : `nom <TAB> empreinte d'origine <TAB> chemin`, l'empreinte de la version
//!   fournie que le serveur a posée ;
//! - `.bundled_deleted` : journal de suppression, les noms retirés volontairement (jamais
//!   re-copiés) ;
//! - `.bundled_provenance.jsonl` : une ligne par événement (copié, mis à jour, conservé…).
//!
//! Règles : un skill **nouveau** est copié et inscrit ; un skill **existant** n'est mis à jour que
//! si la version fournie a changé ET que la copie locale est encore identique à l'origine ; une
//! copie modifiée n'est jamais touchée ; un skill **supprimé** par l'utilisateur n'est jamais
//! re-copié ; un dossier du même nom créé par l'utilisateur n'est jamais écrasé.
//!
//! Écarts : pas de déplacement d'un skill renommé en amont, pas
//! de répertoires `optional-skills`, pas de marqueur `.no-bundled-skills` (réglage de config).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use super::catalog::valid_name;
use super::fsutil::{
    append_state_line, read_skill_dir, read_state_file, remove_skill_dir, valid_file_rel,
    valid_skill_rel, write_skill_dir, write_state_file, Files,
};
use super::guard::content_hash;
use super::{frontmatter, MAX_SKILLS};

pub const MANIFEST_FILE: &str = ".bundled_manifest";
pub const DELETED_FILE: &str = ".bundled_deleted";
pub const PROVENANCE_FILE: &str = ".bundled_provenance.jsonl";
const STATE_MAX: usize = 262_144;
const PROVENANCE_MAX_LINES: usize = 400;
const DELETED_MAX_LINES: usize = 1000;

/// Un skill fourni, en mémoire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledSkill {
    pub name: String,
    /// `catégorie/nom` ou `nom`.
    pub rel: String,
    pub files: Files,
}

impl BundledSkill {
    pub fn hash(&self) -> String {
        content_hash(&self.files)
    }
}

macro_rules! embedded {
    ($($rel:literal => $file:literal),* $(,)?) => {
        &[$(($rel, "SKILL.md", include_str!(concat!("../../bundled/skills/", $file)))),*]
    };
}

const EMBEDDED: &[(&str, &str, &str)] = embedded!(
    "meta/skill-writing" => "meta/skill-writing/SKILL.md",
    "meta/skill-review" => "meta/skill-review/SKILL.md",
);

/// Le jeu de skills compilé dans le binaire.
pub fn embedded_bundle() -> Vec<BundledSkill> {
    EMBEDDED
        .iter()
        .filter_map(|(rel, file, text)| {
            let name = rel.rsplit('/').next()?.to_owned();
            Some(BundledSkill {
                name,
                rel: (*rel).to_owned(),
                files: vec![((*file).to_owned(), text.as_bytes().to_vec())],
            })
        })
        .collect()
}

fn skill_name_of(files: &Files, dir_name: &str) -> String {
    files
        .iter()
        .find(|(p, _)| p == "SKILL.md")
        .and_then(|(_, b)| std::str::from_utf8(b).ok())
        .and_then(|t| frontmatter::parse(t).ok())
        .and_then(|(h, _)| h.name)
        .map(|n| n.trim().to_owned())
        .filter(|n| valid_name(n))
        .unwrap_or_else(|| dir_name.to_owned())
}

/// Lit un dossier de skills fournis (profondeur 2, comme le catalogue). Les entrées invalides
/// (lien, taille, nom) sont écartées et listées dans le second résultat. Borné : au plus
/// [`MAX_SKILLS`] skills.
pub fn load_bundle_dir(dir: &Path) -> (Vec<BundledSkill>, Vec<String>) {
    let mut out: Vec<BundledSkill> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let Ok(md) = fs::symlink_metadata(dir) else {
        return (out, skipped);
    };
    if !md.is_dir() || md.file_type().is_symlink() {
        skipped.push("bundle directory is not a plain directory".into());
        return (out, skipped);
    }
    let mut level1: Vec<_> = fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    level1.sort();
    for p1 in level1 {
        let n1 = p1
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if n1.starts_with('.') || !fs::symlink_metadata(&p1).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let candidates: Vec<(String, std::path::PathBuf)> =
            if fs::symlink_metadata(p1.join("SKILL.md")).is_ok() {
                vec![(n1.clone(), p1.clone())]
            } else {
                let mut subs: Vec<_> = fs::read_dir(&p1)
                    .map(|rd| rd.flatten().map(|e| e.path()).collect())
                    .unwrap_or_default();
                subs.sort();
                subs.into_iter()
                    .filter(|s| fs::symlink_metadata(s.join("SKILL.md")).is_ok())
                    .map(|s| {
                        let n2 = s
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        (format!("{n1}/{n2}"), s)
                    })
                    .collect()
            };
        for (rel, path) in candidates {
            if !valid_skill_rel(&rel) {
                skipped.push(format!("invalid skill path: {rel}"));
                continue;
            }
            if out.len() >= MAX_SKILLS {
                skipped.push(format!("more than {MAX_SKILLS} bundled skills"));
                return (out, skipped);
            }
            match read_skill_dir(&path) {
                Ok(files) => {
                    let dir_name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
                    let name = skill_name_of(&files, &dir_name);
                    if out.iter().any(|b| b.name == name || b.rel == rel) {
                        skipped.push(format!("duplicate bundled skill: {name}"));
                    } else {
                        out.push(BundledSkill { name, rel, files });
                    }
                }
                Err(e) => skipped.push(format!("{rel}: {e}")),
            }
        }
    }
    (out, skipped)
}

/// Le jeu complet : embarqué, puis dossier ; en cas de même nom, le dossier de l'opérateur gagne.
pub fn merge_bundles(embedded: Vec<BundledSkill>, dir: Vec<BundledSkill>) -> Vec<BundledSkill> {
    let mut by_name: BTreeMap<String, BundledSkill> = BTreeMap::new();
    for b in embedded.into_iter().chain(dir) {
        by_name.insert(b.name.clone(), b);
    }
    by_name.into_values().collect()
}

// ------------------------------------------------------------------ état

/// `nom -> (empreinte d'origine, chemin)`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Manifest(pub BTreeMap<String, (String, String)>);

impl Manifest {
    pub fn read(root: &Path) -> Manifest {
        let mut m = BTreeMap::new();
        for line in read_state_file(&root.join(MANIFEST_FILE), STATE_MAX).lines() {
            let mut it = line.splitn(3, '\t');
            let (Some(name), Some(hash), Some(rel)) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            if valid_name(name) && valid_skill_rel(rel) && !hash.is_empty() {
                m.insert(name.to_owned(), (hash.to_owned(), rel.to_owned()));
            }
        }
        Manifest(m)
    }

    fn write(&self, root: &Path) -> std::io::Result<()> {
        let mut s = String::new();
        for (n, (h, r)) in &self.0 {
            s.push_str(&format!("{n}\t{h}\t{r}\n"));
        }
        write_state_file(&root.join(MANIFEST_FILE), &s)
    }
}

/// Les noms retirés volontairement.
pub fn deleted_names(root: &Path) -> BTreeSet<String> {
    read_state_file(&root.join(DELETED_FILE), STATE_MAX)
        .lines()
        .map(|l| l.split('\t').next().unwrap_or("").to_owned())
        .filter(|n| valid_name(n))
        .collect()
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn provenance(root: &Path, event: &str, skill: &str, hash: &str) {
    let line = serde_json::json!({"at": now_s(), "event": event, "skill": skill, "hash": hash});
    let _ = append_state_line(
        &root.join(PROVENANCE_FILE),
        &line.to_string(),
        PROVENANCE_MAX_LINES,
    );
}

/// Un skill supprimé (par l'utilisateur ou l'agent, avec approbation) : s'il est d'origine fournie,
/// son nom entre au journal de suppression et il ne sera plus jamais re-copié. Rend `true` si le
/// skill était d'origine fournie.
pub fn note_deleted(root: &Path, name: &str) -> bool {
    let manifest = Manifest::read(root);
    if !manifest.0.contains_key(name) {
        return false;
    }
    let _ = append_state_line(
        &root.join(DELETED_FILE),
        &format!("{name}\t{}", now_s()),
        DELETED_MAX_LINES,
    );
    provenance(root, "deleted_by_user", name, "");
    true
}

/// Le skill `name` vient-il du jeu fourni (inscrit au manifeste) ?
pub fn is_bundled(root: &Path, name: &str) -> bool {
    Manifest::read(root).0.contains_key(name)
}

/// Résultat d'une synchronisation.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub copied: Vec<String>,
    pub updated: Vec<String>,
    /// Inchangés (à jour, ou bien version fournie identique).
    pub unchanged: usize,
    /// Copie locale modifiée : jamais touchée.
    pub user_modified: Vec<String>,
    /// Supprimés volontairement : jamais re-copiés.
    pub deleted_kept: Vec<String>,
    /// Un skill de l'utilisateur porte déjà ce chemin : conservé.
    pub conflicts: Vec<String>,
    /// Retirés du manifeste (plus fournis et plus de copie).
    pub cleaned: Vec<String>,
    pub failed: Vec<String>,
    pub total_bundled: usize,
}

/// Synchronise `bundle` vers `root` (le dossier `skills/`). Bloquant ; ne panique pas ; une
/// erreur d'un skill est consignée dans `failed` et n'arrête pas les autres. Idempotent.
pub fn sync_bundled(root: &Path, bundle: &[BundledSkill]) -> SyncReport {
    let mut r = SyncReport {
        total_bundled: bundle.len(),
        ..SyncReport::default()
    };
    if fs::create_dir_all(root).is_err() {
        r.failed.push("cannot create the skills directory".into());
        return r;
    }
    let mut manifest = Manifest::read(root);
    let deleted = deleted_names(root);
    for b in bundle {
        if !valid_name(&b.name)
            || !valid_skill_rel(&b.rel)
            || b.files.iter().any(|(p, _)| !valid_file_rel(p))
        {
            r.failed.push(format!("{}: invalid bundled skill", b.name));
            continue;
        }
        if deleted.contains(&b.name) {
            r.deleted_kept.push(b.name.clone());
            continue;
        }
        let bundled_hash = b.hash();
        let dest = root.join(&b.rel);
        let on_disk = fs::symlink_metadata(&dest);
        let exists = on_disk.is_ok();
        let is_plain_dir = on_disk
            .as_ref()
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        match manifest.0.get(&b.name).cloned() {
            None => {
                if exists {
                    // Jamais d'écrasement d'un dossier existant ; on ne l'adopte que s'il est
                    // octet pour octet la version fournie.
                    let same = is_plain_dir
                        && read_skill_dir(&dest).is_ok_and(|f| content_hash(&f) == bundled_hash);
                    if same {
                        manifest
                            .0
                            .insert(b.name.clone(), (bundled_hash.clone(), b.rel.clone()));
                        r.unchanged += 1;
                    } else {
                        r.conflicts.push(b.name.clone());
                        provenance(root, "kept_local_same_name", &b.name, "");
                    }
                } else {
                    match write_skill_dir(root, &b.rel, &b.files, false) {
                        Ok(()) => {
                            manifest
                                .0
                                .insert(b.name.clone(), (bundled_hash.clone(), b.rel.clone()));
                            r.copied.push(b.name.clone());
                            provenance(root, "copied", &b.name, &bundled_hash);
                        }
                        Err(e) => r.failed.push(format!("{}: {e}", b.name)),
                    }
                }
            }
            Some((origin, rel)) => {
                if !exists {
                    // Dans le manifeste mais absent du disque : supprimé par l'utilisateur.
                    let _ = append_state_line(
                        &root.join(DELETED_FILE),
                        &format!("{}\t{}", b.name, now_s()),
                        DELETED_MAX_LINES,
                    );
                    provenance(root, "deleted_by_user", &b.name, "");
                    r.deleted_kept.push(b.name.clone());
                } else if rel != b.rel {
                    // Le skill a changé de chemin en amont : on ne déplace rien.
                    r.user_modified.push(b.name.clone());
                } else if bundled_hash == origin {
                    r.unchanged += 1;
                } else {
                    let user_hash = if is_plain_dir {
                        read_skill_dir(&dest).map(|f| content_hash(&f)).ok()
                    } else {
                        None
                    };
                    if user_hash.as_deref() == Some(origin.as_str()) {
                        match write_skill_dir(root, &b.rel, &b.files, true) {
                            Ok(()) => {
                                manifest
                                    .0
                                    .insert(b.name.clone(), (bundled_hash.clone(), b.rel.clone()));
                                r.updated.push(b.name.clone());
                                provenance(root, "updated", &b.name, &bundled_hash);
                            }
                            Err(e) => r.failed.push(format!("{}: {e}", b.name)),
                        }
                    } else {
                        r.user_modified.push(b.name.clone());
                        provenance(root, "kept_user_modified", &b.name, "");
                    }
                }
            }
        }
    }
    // Plus fournis : l'entrée sort du manifeste quand aucune copie ne reste.
    let provided: BTreeSet<&str> = bundle.iter().map(|b| b.name.as_str()).collect();
    let stale: Vec<String> = manifest
        .0
        .iter()
        .filter(|(n, (_, rel))| {
            !provided.contains(n.as_str()) && fs::symlink_metadata(root.join(rel)).is_err()
        })
        .map(|(n, _)| n.clone())
        .collect();
    for n in stale {
        manifest.0.remove(&n);
        provenance(root, "cleaned", &n, "");
        r.cleaned.push(n);
    }
    if let Err(e) = manifest.write(root) {
        r.failed.push(format!("manifest: {e}"));
    }
    r
}

/// Remplace la copie locale par la version fournie (`neo skills reset --restore`) : efface la
/// copie, la suppression volontaire et l'inscription, puis recopie. Erreur si le skill n'est pas
/// dans le jeu fourni.
pub fn reset_bundled(root: &Path, bundle: &[BundledSkill], name: &str) -> Result<(), String> {
    let b = bundle
        .iter()
        .find(|b| b.name == name)
        .ok_or("this skill is not part of the bundled set")?;
    let mut manifest = Manifest::read(root);
    manifest.0.remove(name);
    let kept: String = read_state_file(&root.join(DELETED_FILE), STATE_MAX)
        .lines()
        .filter(|l| l.split('\t').next() != Some(name))
        .map(|l| format!("{l}\n"))
        .collect();
    write_state_file(&root.join(DELETED_FILE), &kept).map_err(|e| e.to_string())?;
    manifest.write(root).map_err(|e| e.to_string())?;
    let _ = remove_skill_dir(root, &b.rel)?;
    write_skill_dir(root, &b.rel, &b.files, false)?;
    manifest.0.insert(b.name.clone(), (b.hash(), b.rel.clone()));
    manifest.write(root).map_err(|e| e.to_string())?;
    provenance(root, "reset", name, &b.hash());
    Ok(())
}
