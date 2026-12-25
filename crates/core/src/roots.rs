//! Racines de l'hôte accessibles aux outils : déclaration, validation, préfixe virtuel.
//!
//! Partagé par le serveur (`tools.roots` de config.yaml) et par le démon d'outils (fichier de
//! racines, arguments `--root`) : les deux appliquent EXACTEMENT les mêmes règles, et le démon
//! les refait quoi que le serveur ait vérifié.
//!
//! Une racine = un nom court (`projects`), un chemin absolu normalisé de l'hôte et un mode
//! (`ro` par défaut, ou `rw`). Les outils l'adressent par un préfixe virtuel `@nom[/relatif]` ;
//! le chemin réel n'apparaît jamais dans les échanges avec le modèle.

use serde::{Deserialize, Serialize};

/// Nombre maximal de racines déclarées.
pub const MAX_ROOTS: usize = 16;
/// Longueur maximale du nom d'une racine.
pub const ROOT_NAME_MAX: usize = 32;
/// Longueur maximale du chemin d'une racine, en octets.
pub const ROOT_PATH_MAX: usize = 512;
/// Nombre maximal de composants du chemin d'une racine.
pub const ROOT_COMPONENTS_MAX: usize = 32;
/// Taille maximale du fichier de racines du démon, en octets.
pub const ROOTS_FILE_MAX: usize = 16 * 1024;
/// Premier caractère du préfixe virtuel.
pub const VIRTUAL_PREFIX: char = '@';
/// Forme absolue du préfixe pour l'app et les `cwd` de projets (`/host/<nom>[/rel]`), cohérente avec
/// les chemins `/workspace` déjà servis par `/api/fs` : un projet ne range une session que par un
/// chemin absolu.
pub const HOST_ALIAS: &str = "/host";
/// Nom réservé : l'espace de travail privé de la session (`@workspace/...`).
pub const WORKSPACE_NAME: &str = "workspace";

/// Chemins système et d'état qui ne peuvent être ni une racine ni sous une racine.
const FORBIDDEN_UNDER: [&str; 18] = [
    "/etc",
    "/proc",
    "/sys",
    "/dev",
    "/boot",
    "/bin",
    "/sbin",
    "/usr",
    "/lib",
    "/lib64",
    "/root",
    "/run",
    "/var/lib/neo",
    "/var/lib/neo-tools",
    "/var/lib/neo-mcp",
    // Installations d'avant le renommage : ce qui n'a pas encore été déplacé reste protégé.
    "/var/lib/hermes-rust",
    "/var/lib/hermes-tools",
    "/var/lib/hermes-mcp",
];

/// Chemins qui ne peuvent pas être une racine eux-mêmes (ils CONTIENNENT des chemins interdits
/// ou tous les dossiers personnels), mais dont un sous-dossier est permis.
const FORBIDDEN_EXACT: [&str; 6] = ["/", "/home", "/var", "/var/lib", "/mnt", "/media"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RootMode {
    /// Lecture seule : imposée par le démon, jamais par le serveur seul.
    #[default]
    Ro,
    Rw,
}

impl RootMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RootMode::Ro => "ro",
            RootMode::Rw => "rw",
        }
    }

    pub fn parse(s: &str) -> Option<RootMode> {
        match s {
            "ro" => Some(RootMode::Ro),
            "rw" => Some(RootMode::Rw),
            _ => None,
        }
    }

    /// Le mode le plus restrictif des deux (`ro` l'emporte).
    pub fn min(self, other: RootMode) -> RootMode {
        if self == RootMode::Ro || other == RootMode::Ro {
            RootMode::Ro
        } else {
            RootMode::Rw
        }
    }
}

/// Une racine déclarée. `mode` vaut `ro` quand il est absent.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootSpec {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub mode: RootMode,
}

/// Nom valide : `[a-z][a-z0-9_-]{0,31}`, et différent de `workspace`.
pub fn check_root_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    if name.len() > ROOT_NAME_MAX
        || !first_ok
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "root name must match [a-z][a-z0-9_-]{{0,{}}}",
            ROOT_NAME_MAX - 1
        ));
    }
    if name == WORKSPACE_NAME {
        return Err(format!("root name `{WORKSPACE_NAME}` is reserved"));
    }
    Ok(())
}

/// Composants d'un chemin absolu déjà normalisé (sans `.`, `..`, `//`, ni `/` final).
fn components(path: &str) -> Vec<&str> {
    path.split('/').filter(|c| !c.is_empty()).collect()
}

fn under(path: &str, base: &str) -> bool {
    path == base || path.strip_prefix(base).is_some_and(|r| r.starts_with('/'))
}

/// Est-ce un chemin interdit comme racine (ou sous une racine) ? Utilisé aussi sur le chemin
/// canonique d'une racine par le démon (un lien symbolique ne peut pas viser un chemin système).
pub fn is_forbidden_root_path(path: &str) -> bool {
    FORBIDDEN_EXACT.contains(&path) || FORBIDDEN_UNDER.iter().any(|f| under(path, f))
}

/// Chemin valide : absolu, normalisé (pas de `.`, `..`, `//`, `/` final), sans caractère de
/// contrôle ni NUL, borné en longueur et en profondeur, hors chemins système ou d'état.
pub fn check_root_path(path: &str) -> Result<(), String> {
    if path.len() > ROOT_PATH_MAX {
        return Err(format!("root path is longer than {ROOT_PATH_MAX} bytes"));
    }
    if !path.starts_with('/') {
        return Err("root path must be absolute".to_string());
    }
    if path.chars().any(|c| c.is_control()) {
        return Err("root path contains a control character".to_string());
    }
    if path == "/" {
        return Err("`/` cannot be a root".to_string());
    }
    if path.ends_with('/') || path.contains("//") {
        return Err("root path must be normalized (no `//`, no trailing `/`)".to_string());
    }
    let comps = components(path);
    if comps.contains(&"..") {
        return Err("root path must not contain `..`".to_string());
    }
    if comps.contains(&".") {
        return Err("root path must be normalized (no `.` segment)".to_string());
    }
    if comps.len() > ROOT_COMPONENTS_MAX {
        return Err(format!(
            "root path has more than {ROOT_COMPONENTS_MAX} components"
        ));
    }
    if comps.iter().any(|c| c.len() > 255) {
        return Err("a component of the root path is too long".to_string());
    }
    if is_forbidden_root_path(path) {
        return Err(
            "this path is a system, state or home-wide directory and cannot be a root".to_string(),
        );
    }
    Ok(())
}

pub fn check_root(spec: &RootSpec) -> Result<(), String> {
    check_root_name(&spec.name)?;
    check_root_path(&spec.path)
}

/// Valide la liste entière : bornes, noms uniques, chemins uniques, aucune imbrication (une racine
/// ne peut ni contenir ni être contenue par une autre : le préfixe virtuel resterait ambigu).
pub fn check_roots(roots: &[RootSpec]) -> Result<(), String> {
    if roots.len() > MAX_ROOTS {
        return Err(format!("at most {MAX_ROOTS} roots"));
    }
    for (i, r) in roots.iter().enumerate() {
        check_root(r).map_err(|e| format!("root `{}`: {e}", shown_name(&r.name)))?;
        for o in &roots[..i] {
            if o.name == r.name {
                return Err(format!("duplicate root name `{}`", r.name));
            }
            if o.path == r.path {
                return Err(format!(
                    "roots `{}` and `{}` have the same path",
                    o.name, r.name
                ));
            }
            if under(&r.path, &o.path) || under(&o.path, &r.path) {
                return Err(format!("roots `{}` and `{}` are nested", o.name, r.name));
            }
        }
    }
    Ok(())
}

/// Nom court pour un message : borné, sans caractère de contrôle.
fn shown_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(ROOT_NAME_MAX)
        .collect()
}

/// `nom:mode:/chemin` (argument `--root` du démon, ligne du fichier de racines).
pub fn parse_root_line(line: &str) -> Result<RootSpec, String> {
    let mut it = line.splitn(3, ':');
    let (Some(name), Some(mode), Some(path)) = (it.next(), it.next(), it.next()) else {
        return Err("expected name:mode:/absolute/path".to_string());
    };
    let Some(mode) = RootMode::parse(mode) else {
        return Err("mode must be `ro` or `rw`".to_string());
    };
    let spec = RootSpec {
        name: name.to_string(),
        path: path.to_string(),
        mode,
    };
    check_root(&spec)?;
    Ok(spec)
}

/// Contenu du fichier de racines : une racine par ligne (`nom:mode:/chemin`), `#` commentaire,
/// lignes vides ignorées. Liste vérifiée en entier.
pub fn parse_roots_file(text: &str) -> Result<Vec<RootSpec>, String> {
    if text.len() > ROOTS_FILE_MAX {
        return Err(format!("roots file is larger than {ROOTS_FILE_MAX} bytes"));
    }
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        out.push(parse_root_line(t).map_err(|e| format!("line {}: {e}", i + 1))?);
    }
    check_roots(&out)?;
    Ok(out)
}

/// Désignation d'un chemin d'outil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Virtual<'a> {
    /// Pas de préfixe : un chemin relatif à l'espace de travail de la session.
    Plain(&'a str),
    /// `@workspace[/rel]` : l'espace de travail, explicitement.
    Workspace(&'a str),
    /// `@nom[/rel]` : une racine (le nom n'est pas vérifié ici).
    Root { name: &'a str, rel: &'a str },
}

/// Découpe `@nom[/rel]`. Un chemin sans `@` initial, ou dont le nom n'a pas la forme d'un nom
/// de racine, reste `Plain` (`@types/node` d'un projet JavaScript n'est pas un préfixe).
pub fn split_virtual(path: &str) -> Virtual<'_> {
    let Some(rest) = path.strip_prefix(VIRTUAL_PREFIX) else {
        return Virtual::Plain(path);
    };
    let (name, rel) = match rest.split_once('/') {
        Some((n, r)) => (n, r),
        None => (rest, ""),
    };
    if name == WORKSPACE_NAME {
        return Virtual::Workspace(rel);
    }
    if check_root_name(name).is_err() {
        return Virtual::Plain(path);
    }
    Virtual::Root { name, rel }
}

/// `/host/<nom>[/rel]` -> `(nom, rel)` ; `None` pour tout autre chemin ou un nom mal formé.
pub fn split_alias(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix(HOST_ALIAS)?.strip_prefix('/')?;
    let (name, rel) = match rest.split_once('/') {
        Some((n, r)) => (n, r),
        None => (rest, ""),
    };
    check_root_name(name).ok()?;
    Some((name, rel))
}

/// `chemin` est-il la racine `base` elle-même ou dessous (segments entiers) ? Renvoie le chemin
/// relatif normalisé (`""` pour la racine). `None` si `chemin` n'est pas absolu, contient `..`
/// ou sort de `base`.
pub fn rel_under(base: &str, path: &str) -> Option<String> {
    if !path.starts_with('/') {
        return None;
    }
    let mut comps = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => return None,
            c => comps.push(c),
        }
    }
    let base_comps = components(base);
    if comps.len() < base_comps.len() || comps[..base_comps.len()] != base_comps[..] {
        return None;
    }
    Some(comps[base_comps.len()..].join("/"))
}

/// Forme virtuelle `@nom[/rel]`.
pub fn virtual_path(name: &str, rel: &str) -> String {
    if rel.is_empty() || rel == "." {
        format!("{VIRTUAL_PREFIX}{name}")
    } else {
        format!("{VIRTUAL_PREFIX}{name}/{rel}")
    }
}

/// Le `cwd` d'une session désigne-t-il une racine ? Accepte la forme virtuelle (`@nom[/rel]`) et
/// le chemin réel de la racine (ou sous elle), tel que le client le range dans un projet.
/// Renvoie la forme virtuelle. Un `..` ou un nom inconnu : `None` (simple étiquette).
pub fn cwd_to_virtual(roots: &[RootSpec], cwd: &str) -> Option<String> {
    let cwd = cwd.trim();
    match split_virtual(cwd) {
        Virtual::Root { name, rel } => {
            let r = roots.iter().find(|r| r.name == name)?;
            if rel.split('/').any(|c| c == "..") {
                return None;
            }
            let rel: Vec<&str> = rel
                .split('/')
                .filter(|c| !c.is_empty() && *c != ".")
                .collect();
            Some(virtual_path(&r.name, &rel.join("/")))
        }
        Virtual::Workspace(_) => None,
        Virtual::Plain(p) => {
            if let Some((name, rel)) = split_alias(p) {
                if let Some(r) = roots.iter().find(|r| r.name == name) {
                    if rel.split('/').any(|c| c == "..") {
                        return None;
                    }
                    let rel: Vec<&str> = rel
                        .split('/')
                        .filter(|c| !c.is_empty() && *c != ".")
                        .collect();
                    return Some(virtual_path(&r.name, &rel.join("/")));
                }
            }
            roots
                .iter()
                .find_map(|r| rel_under(&r.path, p).map(|rel| virtual_path(&r.name, &rel)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, path: &str, mode: RootMode) -> RootSpec {
        RootSpec {
            name: name.into(),
            path: path.into(),
            mode,
        }
    }

    #[test]
    fn names_and_paths_are_strict() {
        assert!(check_root_name("projects").is_ok());
        for bad in [
            "",
            "Projects",
            "1a",
            "a b",
            "a/b",
            "workspace",
            &"a".repeat(33),
        ] {
            assert!(check_root_name(bad).is_err(), "{bad}");
        }
        assert!(check_root_path("/srv/projects").is_ok());
        for bad in [
            "srv",
            "/",
            "/srv/",
            "/srv//x",
            "/srv/./x",
            "/srv/../etc",
            "/etc",
            "/etc/x",
            "/home",
            "/var/lib/neo",
            "/srv/a\nb",
            "/proc/self",
        ] {
            assert!(check_root_path(bad).is_err(), "{bad:?}");
        }
        assert!(check_root_path("/home/me/projects").is_ok());
    }

    #[test]
    fn lists_refuse_duplicates_and_nesting() {
        let a = spec("a", "/srv/a", RootMode::Ro);
        let b = spec("b", "/srv/b", RootMode::Rw);
        assert!(check_roots(&[a.clone(), b.clone()]).is_ok());
        assert!(check_roots(&[a.clone(), spec("a", "/srv/c", RootMode::Ro)]).is_err());
        assert!(check_roots(&[a.clone(), spec("c", "/srv/a", RootMode::Ro)]).is_err());
        assert!(check_roots(&[a.clone(), spec("c", "/srv/a/sub", RootMode::Ro)]).is_err());
        assert!(check_roots(&[spec("c", "/srv", RootMode::Ro), a]).is_err());
        // `/srv/ab` n'est pas sous `/srv/a` (segments entiers).
        assert!(check_roots(&[
            spec("a", "/srv/a", RootMode::Ro),
            spec("ab", "/srv/ab", RootMode::Ro)
        ])
        .is_ok());
        let many: Vec<RootSpec> = (0..=MAX_ROOTS)
            .map(|i| spec(&format!("r{i}"), &format!("/srv/r{i}"), RootMode::Ro))
            .collect();
        assert!(check_roots(&many).is_err());
    }

    #[test]
    fn file_and_line_parsing() {
        let t = "# commentaire\n\nprojects:ro:/srv/projects\nscratch:rw:/srv/with space\n";
        let r = parse_roots_file(t).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].path, "/srv/with space");
        assert_eq!(r[1].mode, RootMode::Rw);
        for bad in ["projects:x:/srv/p", "projects:/srv/p", "p:ro:srv", "p:ro:/"] {
            assert!(parse_root_line(bad).is_err(), "{bad}");
        }
        assert!(parse_roots_file("a:ro:/srv/a\na:rw:/srv/b").is_err());
        assert!(parse_roots_file(&"#".repeat(ROOTS_FILE_MAX + 1)).is_err());
    }

    #[test]
    fn virtual_split() {
        assert_eq!(split_virtual("a/b"), Virtual::Plain("a/b"));
        assert_eq!(
            split_virtual("@projects/x/y"),
            Virtual::Root {
                name: "projects",
                rel: "x/y"
            }
        );
        assert_eq!(
            split_virtual("@projects"),
            Virtual::Root {
                name: "projects",
                rel: ""
            }
        );
        assert_eq!(split_virtual("@workspace/f"), Virtual::Workspace("f"));
        // Pas un nom de racine : un chemin ordinaire.
        assert_eq!(split_virtual("@Types/node"), Virtual::Plain("@Types/node"));
        assert_eq!(split_virtual("@/x"), Virtual::Plain("@/x"));
    }

    #[test]
    fn cwd_designates_a_root_only_when_declared() {
        let roots = [spec("projects", "/srv/projects", RootMode::Rw)];
        let to = |c: &str| cwd_to_virtual(&roots, c);
        assert_eq!(to("@projects").as_deref(), Some("@projects"));
        assert_eq!(to("@projects/a/b/").as_deref(), Some("@projects/a/b"));
        assert_eq!(to("/srv/projects").as_deref(), Some("@projects"));
        assert_eq!(
            to("/srv/projects/app/src").as_deref(),
            Some("@projects/app/src")
        );
        assert_eq!(to("/srv/projects2"), None);
        assert_eq!(to("/srv/projects/../etc"), None);
        assert_eq!(to("@projects/../x"), None);
        assert_eq!(to("@other"), None);
        assert_eq!(to("/home/me/proj"), None);
        assert_eq!(to("@workspace"), None);
        assert_eq!(to("/host/projects").as_deref(), Some("@projects"));
        assert_eq!(to("/host/projects/a/b").as_deref(), Some("@projects/a/b"));
        assert_eq!(to("/host/projects/../x"), None);
        assert_eq!(to("/host/other/a"), None);
        assert_eq!(to(""), None);
    }
}
