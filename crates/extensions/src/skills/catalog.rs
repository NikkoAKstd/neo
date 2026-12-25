//! Scan du dossier de skills : profondeur 2, `SKILL.md` exact, liens jamais suivis.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use super::frontmatter;
use super::{DESCRIPTION_MAX_CHARS, MAX_FILES_PER_SKILL, MAX_SKILLS, SKILL_MD_MAX_BYTES};

/// Sous-dossiers d'un skill dont les fichiers sont listés comme « liés ».
pub(crate) const LINKED_DIRS: [&str; 4] = ["references", "templates", "scripts", "assets"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMeta {
    pub name: String,
    pub description: String,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub related_skills: Vec<String>,
    /// Dossier du skill (jamais exposé au modèle ni à l'app).
    pub dir: PathBuf,
    /// `skills/<…>/SKILL.md`, relatif à la racine d'hôte.
    pub rel_path: String,
}

/// Différence entre deux catalogues (`skills.reload`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReloadDiff {
    /// `(nom, description)`.
    pub added: Vec<(String, String)>,
    pub removed: Vec<(String, String)>,
    pub unchanged: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SkillCatalog {
    skills: Vec<SkillMeta>,
    rejected: Vec<(PathBuf, String)>,
}

pub fn valid_name(n: &str) -> bool {
    let mut chars = n.chars();
    n.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Remplace sauts de ligne et caractères de contrôle par des espaces (une description
/// finit dans le prompt système : elle ne doit pas pouvoir y ouvrir un autre bloc).
pub(crate) fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

/// Sous-dossiers réels (jamais un lien) de `dir`, triés ; les liens vont dans `rejected`.
fn subdirs(dir: &Path, rejected: &mut Vec<(PathBuf, String)>) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for e in rd.flatten() {
        if is_hidden(&e.file_name()) {
            continue;
        }
        match fs::symlink_metadata(e.path()) {
            Ok(m) if m.file_type().is_symlink() => {
                rejected.push((e.path(), "symbolic link not followed".into()))
            }
            Ok(m) if m.is_dir() => out.push(e.path()),
            _ => {}
        }
    }
    out.sort();
    out
}

pub(crate) enum ReadError {
    NotRegular,
    TooLarge,
    NotUtf8,
    Io,
}

/// Lit un fichier régulier borné, sans suivre de lien. Contrôle `symlink_metadata`, puis
/// ouvre sans bloquer (une FIFO ne fige pas le fil) et vérifie que le fichier ouvert est
/// bien celui contrôlé (dev, inode) : un échange du dernier composant entre les deux est
/// refusé. Les composantes intermédiaires restent contrôlées par l'appelant ; frontière de
/// confiance : le dossier des skills appartient à l'utilisateur du serveur (0700).
pub(crate) fn read_regular(path: &Path, max: usize) -> Result<String, ReadError> {
    let md = fs::symlink_metadata(path).map_err(|_| ReadError::Io)?;
    if !md.is_file() {
        return Err(ReadError::NotRegular);
    }
    if md.len() > max as u64 {
        return Err(ReadError::TooLarge);
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = opts.open(path).map_err(|_| ReadError::Io)?;
    let opened = file.metadata().map_err(|_| ReadError::Io)?;
    if !opened.is_file() {
        return Err(ReadError::NotRegular);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != md.dev() || opened.ino() != md.ino() {
            return Err(ReadError::NotRegular);
        }
    }
    let mut buf = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| ReadError::Io)?;
    if buf.len() > max {
        return Err(ReadError::TooLarge);
    }
    String::from_utf8(buf).map_err(|_| ReadError::NotUtf8)
}

/// Fichiers réguliers de `references/`, `templates/`, `scripts/`, `assets/` (liens ignorés),
/// par dossier, triés. Le booléen vaut `true` si plus de `max` fichiers existent (la liste
/// est alors tronquée à `max`).
pub(crate) fn list_linked(dir: &Path, max: usize) -> (BTreeMap<String, Vec<String>>, bool) {
    fn walk(base: &Path, cur: &Path, depth: usize, out: &mut Vec<String>, max: usize) -> bool {
        let Ok(rd) = fs::read_dir(cur) else {
            return false;
        };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.file_name().is_some_and(is_hidden) {
                continue;
            }
            let Ok(md) = fs::symlink_metadata(&p) else {
                continue;
            };
            if md.file_type().is_symlink() {
                continue;
            }
            if md.is_file() {
                if out.len() >= max {
                    return true;
                }
                if let Ok(rel) = p.strip_prefix(base) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            } else if md.is_dir() && depth < 4 && walk(base, &p, depth + 1, out, max) {
                return true;
            }
        }
        false
    }
    let mut files = Vec::new();
    let mut exceeded = false;
    for d in LINKED_DIRS {
        let p = dir.join(d);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => {}
            _ => continue,
        }
        let remaining = max - files.len();
        let mut part = Vec::new();
        if walk(dir, &p, 0, &mut part, remaining) {
            exceeded = true;
        }
        files.extend(part);
        if exceeded {
            break;
        }
    }
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in files {
        let top = f.split('/').next().unwrap_or("").to_owned();
        map.entry(top).or_default().push(f);
    }
    (map, exceeded)
}

/// Résultat de l'analyse d'un dossier de skill.
enum Loaded {
    Skill(SkillMeta),
    /// Masqué (plateforme) : pas une erreur.
    Hidden,
}

fn load_one(dir: &Path, category: Option<&str>, root_rel: &str) -> Result<Loaded, String> {
    let md_path = dir.join("SKILL.md");
    let text = match read_regular(&md_path, SKILL_MD_MAX_BYTES) {
        Ok(t) => t,
        Err(ReadError::NotRegular) => return Err("SKILL.md is not a regular file".into()),
        Err(ReadError::TooLarge) => {
            return Err(format!("SKILL.md larger than {SKILL_MD_MAX_BYTES} bytes"))
        }
        Err(ReadError::NotUtf8) => return Err("SKILL.md is not valid UTF-8".into()),
        Err(ReadError::Io) => return Err("SKILL.md cannot be read".into()),
    };
    let (header, body) = frontmatter::parse(&text)?;
    if let Some(p) = &header.platforms {
        if !p.0.is_empty() && !p.0.iter().any(|x| x.eq_ignore_ascii_case("linux")) {
            return Ok(Loaded::Hidden);
        }
    }
    let dir_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = header.name.map(|n| n.trim().to_owned()).unwrap_or(dir_name);
    if !valid_name(&name) {
        return Err(format!("invalid skill name: {name:?}"));
    }
    let description = header
        .description
        .map(|d| one_line(&d).trim().to_owned())
        .filter(|d| !d.is_empty())
        .or_else(|| frontmatter::first_body_line(body).map(|l| one_line(&l)))
        .unwrap_or_default();
    let description: String = description.chars().take(DESCRIPTION_MAX_CHARS).collect();
    let (_, too_many) = list_linked(dir, MAX_FILES_PER_SKILL);
    if too_many {
        return Err(format!("more than {MAX_FILES_PER_SKILL} linked files"));
    }
    Ok(Loaded::Skill(SkillMeta {
        name,
        description,
        category: category.map(str::to_owned),
        tags: header.tags.0,
        related_skills: header.related_skills.0,
        dir: dir.to_path_buf(),
        rel_path: format!("skills/{root_rel}/SKILL.md"),
    }))
}

impl SkillCatalog {
    /// Scanne `root` (le dossier `skills/`). Bloquant : à appeler dans `spawn_blocking`. Ne renvoie jamais d'erreur : un skill écarté
    /// est consigné dans [`SkillCatalog::rejected`].
    pub fn scan(root: &Path) -> SkillCatalog {
        let mut rejected: Vec<(PathBuf, String)> = Vec::new();
        // (chemin relatif trié, dossier, catégorie)
        let mut candidates: Vec<(String, PathBuf, Option<String>)> = Vec::new();
        for d in subdirs(root, &mut rejected) {
            let dname = d.file_name().unwrap().to_string_lossy().into_owned();
            if fs::symlink_metadata(d.join("SKILL.md")).is_ok() {
                candidates.push((dname, d, None));
                continue;
            }
            let cat_ok = valid_name(&dname);
            for s in subdirs(&d, &mut rejected) {
                if !cat_ok {
                    if fs::symlink_metadata(s.join("SKILL.md")).is_ok() {
                        rejected.push((s, format!("invalid category name: {dname:?}")));
                    }
                    continue;
                }
                if fs::symlink_metadata(s.join("SKILL.md")).is_ok() {
                    let sname = s.file_name().unwrap().to_string_lossy().into_owned();
                    candidates.push((format!("{dname}/{sname}"), s, Some(dname.clone())));
                }
            }
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));

        let mut skills: Vec<SkillMeta> = Vec::new();
        for (rel, dir, cat) in candidates {
            match load_one(&dir, cat.as_deref(), &rel) {
                Ok(Loaded::Hidden) => {}
                Ok(Loaded::Skill(meta)) => {
                    if skills.iter().any(|s| s.name == meta.name) {
                        rejected.push((dir, format!("duplicate skill name: {}", meta.name)));
                    } else if skills.len() >= MAX_SKILLS {
                        rejected.push((dir, format!("more than {MAX_SKILLS} skills")));
                    } else {
                        skills.push(meta);
                    }
                }
                Err(reason) => rejected.push((dir, reason)),
            }
        }
        skills.sort_by(|a, b| (&a.category, &a.name).cmp(&(&b.category, &b.name)));
        SkillCatalog { skills, rejected }
    }

    /// Ajoute les skills d'un plugin actif (scannés dans son dossier). Un nom déjà pris (skill de
    /// l'utilisateur ou d'un autre plugin) l'emporte : le skill du plugin est écarté. Le chemin
    /// relatif montré devient `plugins/<plugin>/…` : ces skills ne sont jamais modifiables par
    /// l'agent (`skill_manage`), seul un humain change un plugin.
    pub fn absorb_plugin(&mut self, plugin: &str, other: SkillCatalog) {
        for mut s in other.skills {
            if self.skills.iter().any(|k| k.name == s.name) {
                self.rejected.push((
                    s.dir,
                    format!("duplicate skill name: {} (plugin skill dropped)", s.name),
                ));
            } else if self.skills.len() >= MAX_SKILLS {
                self.rejected
                    .push((s.dir, format!("more than {MAX_SKILLS} skills")));
            } else {
                let rest = s
                    .rel_path
                    .strip_prefix("skills/")
                    .unwrap_or(&s.rel_path)
                    .to_owned();
                s.rel_path = format!("plugins/{plugin}/{rest}");
                self.skills.push(s);
            }
        }
        self.rejected.extend(other.rejected);
        self.skills
            .sort_by(|a, b| (&a.category, &a.name).cmp(&(&b.category, &b.name)));
    }

    /// Skills visibles, triés par `(catégorie, nom)` (sans catégorie d'abord).
    pub fn skills(&self) -> &[SkillMeta] {
        &self.skills
    }

    /// Skills et dossiers écartés, avec la raison.
    pub fn rejected(&self) -> &[(PathBuf, String)] {
        &self.rejected
    }

    pub fn get(&self, name: &str) -> Option<&SkillMeta> {
        self.skills.iter().find(|s| s.name == name)
    }

    /// `SKILL.md` du skill `name` (lecture bornée, sans suivi de lien) et son chemin relatif à
    /// la racine d'hôte. `None` si le nom est inconnu ou le fichier illisible. Le nom ne sert
    /// que de clé dans le catalogue : il n'est jamais joint à un chemin.
    pub fn skill_md(&self, name: &str) -> Option<(String, String)> {
        let meta = self.get(name)?;
        let text = read_regular(&meta.dir.join("SKILL.md"), SKILL_MD_MAX_BYTES).ok()?;
        Some((text, meta.rel_path.clone()))
    }

    /// Copie du catalogue limitée aux skills dont `enabled(nom)` est vrai.
    pub fn filter_enabled(&self, enabled: impl Fn(&str) -> bool) -> SkillCatalog {
        SkillCatalog {
            skills: self
                .skills
                .iter()
                .filter(|s| enabled(&s.name))
                .cloned()
                .collect(),
            rejected: self.rejected.clone(),
        }
    }

    /// Ce qui change en passant de `self` à `newer`.
    pub fn diff(&self, newer: &SkillCatalog) -> ReloadDiff {
        let mut d = ReloadDiff::default();
        for s in &newer.skills {
            if self.get(&s.name).is_some() {
                d.unchanged.push(s.name.clone());
            } else {
                d.added.push((s.name.clone(), s.description.clone()));
            }
        }
        for s in &self.skills {
            if newer.get(&s.name).is_none() {
                d.removed.push((s.name.clone(), s.description.clone()));
            }
        }
        d
    }
}

/// `true` si `p` ne contient que des composantes normales (pas de `..`, racine, préfixe).
pub(crate) fn only_normal_components(p: &Path) -> bool {
    p.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}
