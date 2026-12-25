//! Portée d'un plugin : pour tous les profils, ou pour certains seulement (`<data_dir>/plugins/scopes.json`).
//!
//! Le plugin reste dans le stock GLOBAL (installé par le serveur, jamais par le bac à sable des outils :
//! `docs/fr/contributing/notes/workspaces.md`) ; la portée dit quels profils voient ses **skills**. Un plugin absent
//! du fichier est pour tous. Ce qui n'est pas par profil (serveurs MCP, commandes) n'accepte pas une
//! portée restreinte : l'installation est alors refusée. Le fichier est écrit par le serveur seul (0600,
//! atomique). Illisible, corrompu ou lien symbolique : échec FERMÉ, les skills de plugins ne sont vus de
//! personne tant que le fichier n'est pas réparé.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use neo_extensions::skills::fsutil::{read_state_file, write_state_file};
use neo_store::plugins_config::valid_plugin_name;
use serde::{Deserialize, Serialize};

pub const SCOPE_FILE: &str = "scopes.json";
const MAX_BYTES: usize = 65_536;
const MAX_PROFILES: usize = 64;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Doc {
    #[serde(default)]
    version: u32,
    /// Plugin -> profils qui le voient. Absent : tous.
    #[serde(default)]
    only: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scopes {
    only: BTreeMap<String, BTreeSet<String>>,
    broken: bool,
}

pub fn path(root: &Path) -> PathBuf {
    root.join(SCOPE_FILE)
}

/// Le plugin qu'un chemin relatif de skill (`plugins/<plugin>/…`) désigne.
pub fn plugin_of_rel(rel: &str) -> Option<&str> {
    rel.strip_prefix("plugins/")?.split('/').next()
}

fn read_doc(root: &Path) -> Result<Doc, String> {
    let p = path(root);
    let Ok(md) = std::fs::symlink_metadata(&p) else {
        return Ok(Doc::default());
    };
    if !md.is_file() {
        return Err("scopes.json is not a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if md.permissions().mode() & 0o022 != 0 {
            return Err("scopes.json is writable by others".into());
        }
    }
    let text = read_state_file(&p, MAX_BYTES);
    if text.is_empty() {
        return Err("scopes.json is unreadable".into());
    }
    serde_json::from_str(&text).map_err(|_| "scopes.json is corrupt".to_string())
}

impl Scopes {
    /// Lit le fichier (bloquant, petit). Absent : tout est pour tous.
    pub fn read(root: &Path) -> Scopes {
        match read_doc(root) {
            Ok(d) => Scopes {
                only: d.only,
                broken: false,
            },
            Err(_) => Scopes {
                only: BTreeMap::new(),
                broken: true,
            },
        }
    }

    /// Ce profil voit-il les skills de ce plugin ?
    pub fn allows(&self, profile: &str, plugin: &str) -> bool {
        if self.broken {
            return false;
        }
        self.only.get(plugin).is_none_or(|s| s.contains(profile))
    }

    /// Ce profil voit-il ce skill (chemin relatif du catalogue) ? Un skill hors plugin : oui.
    pub fn allows_rel(&self, profile: &str, rel_path: &str) -> bool {
        match plugin_of_rel(rel_path) {
            Some(p) => self.allows(profile, p),
            None => true,
        }
    }

    pub fn profiles_of(&self, plugin: &str) -> Option<Vec<String>> {
        self.only.get(plugin).map(|s| s.iter().cloned().collect())
    }
}

/// Fixe la portée de `plugin` : `Some(profils)` = ceux-là seulement, `None` = tous. Écrit
/// atomiquement. Un fichier illisible n'est pas écrasé (échec).
pub fn set(root: &Path, plugin: &str, profiles: Option<&[String]>) -> Result<(), String> {
    if !valid_plugin_name(plugin) {
        return Err("invalid plugin name".into());
    }
    let mut doc = read_doc(root)?;
    match profiles {
        None => {
            doc.only.remove(plugin);
        }
        Some(list) => {
            if list.is_empty() || list.len() > MAX_PROFILES {
                return Err(format!("a scope names 1 to {MAX_PROFILES} profiles"));
            }
            for p in list {
                neo_store::profile::validate_profile_name(p)
                    .map_err(|_| "invalid profile name in the scope".to_string())?;
            }
            doc.only
                .insert(plugin.to_string(), list.iter().cloned().collect());
        }
    }
    doc.version = 1;
    std::fs::create_dir_all(root).map_err(|_| "cannot prepare the plugins directory")?;
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    write_state_file(&path(root), &text).map_err(|_| "cannot write scopes.json".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_is_everybody_restricted_is_listed_profiles_and_broken_is_nobody() {
        let d = tempfile::tempdir().unwrap();
        let s = Scopes::read(d.path());
        assert!(s.allows("coder", "sp") && s.allows_rel("x", "skills/a"));
        set(d.path(), "sp", Some(&["coder".to_string()])).unwrap();
        let s = Scopes::read(d.path());
        assert!(s.allows("coder", "sp") && !s.allows("writer", "sp"));
        assert!(s.allows("writer", "other"), "other plugins stay global");
        assert!(!s.allows_rel("writer", "plugins/sp/skills/x"));
        assert!(s.allows_rel("writer", "skills/mine"), "not a plugin skill");
        assert_eq!(s.profiles_of("sp"), Some(vec!["coder".to_string()]));
        set(d.path(), "sp", None).unwrap();
        assert!(Scopes::read(d.path()).allows("writer", "sp"));
        // Corrupt: fail closed, and never overwritten.
        std::fs::write(path(d.path()), "{nope").unwrap();
        let s = Scopes::read(d.path());
        assert!(!s.allows("coder", "sp") && !s.allows("coder", "any"));
        assert!(set(d.path(), "sp", None).is_err());
        assert!(set(d.path(), "../x", None).is_err());
        assert!(set(d.path(), "sp", Some(&[])).is_err());
        assert!(set(d.path(), "sp", Some(&["Bad Name".to_string()])).is_err());
    }
}
