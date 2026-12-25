//! Ce que l'humain a accordé à un mod, hors de `config.yaml` et de tout outil d'agent :
//! - `plugins/mod-consent.json` : le consentement à exécuter les PANNEAUX du mod (code dans le navigateur) ;
//! - `plugins/mod-hooks.json` : les HOOKS proposés par le mod que l'humain a ajoutés.
//!
//! Comme `app-state.json`, chaque entrée est liée à l'EMPREINTE de l'arbre du plugin : si son contenu change,
//! le consentement et les hooks ne valent plus. Écrits seulement par les routes authentifiées de l'app ;
//! un fichier absent accorde RIEN ; illisible, corrompu, lien symbolique ou modifiable par d'autres : rien non plus.

use std::collections::BTreeMap;
use std::path::Path;

use neo_extensions::skills::fsutil::{read_plugin_dir, read_state_file, write_state_file};
use neo_extensions::skills::guard::content_hash;
use neo_store::hooks_config::{HookEntry, HooksSettings, MAX_HOOKS_PER_EVENT};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::manifest::{HookDecl, MAX_MOD_HOOKS};

pub const CONSENT_FILE: &str = "mod-consent.json";
pub const HOOKS_FILE: &str = "mod-hooks.json";
const MAX_BYTES: usize = 65_536;
const MAX_PLUGINS: usize = 64;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Empreinte de l'arbre du plugin ; `None` s'il ne se lit pas (liens, fichiers spéciaux).
pub fn tree_hash(dir: &Path) -> Option<String> {
    read_plugin_dir(dir).ok().map(|f| content_hash(&f))
}

fn read_doc<T: DeserializeOwned + Default>(root: &Path, file: &str) -> Result<T, String> {
    let p = root.join(file);
    let Ok(md) = std::fs::symlink_metadata(&p) else {
        return Ok(T::default());
    };
    if !md.is_file() {
        return Err(format!("{file} is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if md.permissions().mode() & 0o022 != 0 {
            return Err(format!("{file} is writable by others"));
        }
    }
    let text = read_state_file(&p, MAX_BYTES);
    if text.is_empty() {
        return Err(format!("{file} is unreadable"));
    }
    serde_json::from_str(&text).map_err(|_| format!("{file} is corrupt"))
}

fn write_doc<T: Serialize>(root: &Path, file: &str, doc: &T) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|_| "cannot prepare the plugins directory".to_owned())?;
    let text =
        serde_json::to_string_pretty(doc).map_err(|_| "cannot encode the state".to_owned())?;
    write_state_file(&root.join(file), &text).map_err(|_| format!("cannot write {file}"))
}

// ---------------------------------------------------------------- panneaux

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Consent {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    panels: BTreeMap<String, Granted>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Granted {
    hash: String,
    granted_at: u64,
}

/// Le consentement aux panneaux de `name` vaut-il pour l'arbre actuel ?
pub fn panels_consented(root: &Path, name: &str) -> bool {
    let Ok(c) = read_doc::<Consent>(root, CONSENT_FILE) else {
        return false;
    };
    match (c.panels.get(name), tree_hash(&root.join(name))) {
        (Some(g), Some(h)) => g.hash == h,
        _ => false,
    }
}

pub fn grant_panels(root: &Path, name: &str) -> Result<(), String> {
    let mut c: Consent = read_doc(root, CONSENT_FILE)?;
    let hash = tree_hash(&root.join(name)).ok_or("the plugin folder cannot be read")?;
    if !c.panels.contains_key(name) && c.panels.len() >= MAX_PLUGINS {
        return Err("too many mods with consent".into());
    }
    c.version = 1;
    c.panels.insert(
        name.to_owned(),
        Granted {
            hash,
            granted_at: now(),
        },
    );
    write_doc(root, CONSENT_FILE, &c)
}

pub fn revoke_panels(root: &Path, name: &str) -> Result<(), String> {
    let mut c: Consent = read_doc(root, CONSENT_FILE)?;
    if c.panels.remove(name).is_some() {
        write_doc(root, CONSENT_FILE, &c)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- hooks

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approved {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    approved: BTreeMap<String, ApprovedPlugin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovedPlugin {
    hash: String,
    approved_at: u64,
    hooks: Vec<StoredHook>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredHook {
    pub event: String,
    pub command: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub matcher: Option<String>,
    #[serde(default)]
    pub timeout_s: Option<u64>,
}

impl From<&HookDecl> for StoredHook {
    fn from(h: &HookDecl) -> Self {
        StoredHook {
            event: h.event.clone(),
            command: h.command.clone(),
            tools: h.tools.clone(),
            matcher: h.matcher.clone(),
            timeout_s: h.timeout_s,
        }
    }
}

/// `decl` est-il ajouté, pour l'arbre actuel du plugin ?
pub fn hook_approved(root: &Path, name: &str, decl: &HookDecl) -> bool {
    let Ok(a) = read_doc::<Approved>(root, HOOKS_FILE) else {
        return false;
    };
    let (Some(e), Some(h)) = (a.approved.get(name), tree_hash(&root.join(name))) else {
        return false;
    };
    e.hash == h && e.hooks.contains(&StoredHook::from(decl))
}

/// Ajoute le hook (texte pris du MANIFESTE validé, jamais du client). Un arbre qui a changé efface d'abord
/// les hooks déjà ajoutés : ils portaient sur l'ancien contenu.
pub fn approve_hook(root: &Path, name: &str, decl: &HookDecl) -> Result<(), String> {
    let mut a: Approved = read_doc(root, HOOKS_FILE)?;
    let hash = tree_hash(&root.join(name)).ok_or("the plugin folder cannot be read")?;
    if !a.approved.contains_key(name) && a.approved.len() >= MAX_PLUGINS {
        return Err("too many mods with hooks".into());
    }
    let e = a
        .approved
        .entry(name.to_owned())
        .or_insert_with(|| ApprovedPlugin {
            hash: hash.clone(),
            approved_at: now(),
            hooks: Vec::new(),
        });
    if e.hash != hash {
        e.hash = hash;
        e.hooks.clear();
    }
    let stored = StoredHook::from(decl);
    if !e.hooks.contains(&stored) {
        if e.hooks.len() >= MAX_MOD_HOOKS {
            return Err(format!("at most {MAX_MOD_HOOKS} hooks per mod"));
        }
        e.hooks.push(stored);
    }
    e.approved_at = now();
    a.version = 1;
    write_doc(root, HOOKS_FILE, &a)
}

pub fn remove_hook(root: &Path, name: &str, decl: &HookDecl) -> Result<(), String> {
    let mut a: Approved = read_doc(root, HOOKS_FILE)?;
    let stored = StoredHook::from(decl);
    let Some(e) = a.approved.get_mut(name) else {
        return Ok(());
    };
    let n = e.hooks.len();
    e.hooks.retain(|h| *h != stored);
    if e.hooks.len() == n {
        return Ok(());
    }
    if e.hooks.is_empty() {
        a.approved.remove(name);
    }
    write_doc(root, HOOKS_FILE, &a)
}

/// Les hooks à ajouter à `hooks.*` au démarrage : ceux d'un plugin ACTIF dont l'arbre n'a pas changé depuis
/// l'ajout. Un plugin désactivé, modifié ou absent n'en apporte aucun.
pub fn approved_for_startup(
    data_dir: &Path,
    settings: &neo_store::plugins_config::PluginsSettings,
    allow_launchers: bool,
) -> Vec<(String, StoredHook)> {
    let root = super::plugins_root(data_dir);
    let Ok(a) = read_doc::<Approved>(&root, HOOKS_FILE) else {
        return Vec::new();
    };
    if a.approved.is_empty() {
        return Vec::new();
    }
    let loaded = super::load_for(data_dir, settings, allow_launchers);
    let mut out = Vec::new();
    for (name, e) in &a.approved {
        let active = loaded
            .rows
            .iter()
            .any(|r| &r.name == name && r.status == super::Status::Enabled);
        if active && tree_hash(&root.join(name)).as_deref() == Some(e.hash.as_str()) {
            out.extend(e.hooks.iter().cloned().map(|h| (name.clone(), h)));
        }
    }
    out
}

/// Ajoute les hooks de mods à `hooks` (plafond par événement : le surplus est ignoré). Rend le nombre ajouté.
pub fn merge_into(hooks: &mut HooksSettings, mod_hooks: &[(String, StoredHook)]) -> usize {
    let mut added = 0;
    for (_, h) in mod_hooks {
        let list = match h.event.as_str() {
            "pre_tool_call" => &mut hooks.pre_tool_call,
            "post_tool_call" => &mut hooks.post_tool_call,
            "turn_end" => &mut hooks.turn_end,
            "session_start" => &mut hooks.session_start,
            "session_end" => &mut hooks.session_end,
            "post_compact" => &mut hooks.post_compact,
            _ => continue,
        };
        if list.len() >= MAX_HOOKS_PER_EVENT {
            continue;
        }
        list.push(HookEntry {
            command: h.command.clone(),
            tools: h.tools.clone(),
            matcher: h.matcher.clone(),
            timeout_s: h.timeout_s,
        });
        added += 1;
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(root: &Path, name: &str, extra: &str) {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("plugin.yaml"),
            format!("name: {name}\nversion: 1\ndescription: x\n{extra}"),
        )
        .unwrap();
    }

    fn decl(cmd: &str) -> HookDecl {
        HookDecl {
            event: "turn_end".into(),
            command: cmd.into(),
            tools: vec![],
            matcher: None,
            timeout_s: None,
        }
    }

    #[test]
    fn consent_follows_the_tree() {
        let t = tempfile::tempdir().unwrap();
        plugin(t.path(), "m", "");
        assert!(!panels_consented(t.path(), "m"));
        grant_panels(t.path(), "m").unwrap();
        assert!(panels_consented(t.path(), "m"));
        std::fs::write(t.path().join("m/extra.txt"), "x").unwrap();
        assert!(
            !panels_consented(t.path(), "m"),
            "a changed tree loses the consent"
        );
        grant_panels(t.path(), "m").unwrap();
        revoke_panels(t.path(), "m").unwrap();
        assert!(!panels_consented(t.path(), "m"));
    }

    #[test]
    fn a_corrupt_or_loose_state_grants_nothing() {
        let t = tempfile::tempdir().unwrap();
        plugin(t.path(), "m", "");
        grant_panels(t.path(), "m").unwrap();
        std::fs::write(t.path().join(CONSENT_FILE), "{").unwrap();
        assert!(!panels_consented(t.path(), "m"));
        assert!(
            grant_panels(t.path(), "m").is_err(),
            "a corrupt file is not overwritten"
        );
    }

    #[test]
    fn hooks_are_added_removed_and_bound_to_the_tree() {
        let t = tempfile::tempdir().unwrap();
        plugin(t.path(), "m", "");
        let (a, b) = (decl("echo a"), decl("echo b"));
        assert!(!hook_approved(t.path(), "m", &a));
        approve_hook(t.path(), "m", &a).unwrap();
        approve_hook(t.path(), "m", &a).unwrap(); // idempotent
        assert!(hook_approved(t.path(), "m", &a) && !hook_approved(t.path(), "m", &b));
        remove_hook(t.path(), "m", &a).unwrap();
        assert!(!hook_approved(t.path(), "m", &a));
        approve_hook(t.path(), "m", &a).unwrap();
        std::fs::write(t.path().join("m/new.txt"), "x").unwrap();
        assert!(
            !hook_approved(t.path(), "m", &a),
            "a changed tree drops the hooks"
        );
        approve_hook(t.path(), "m", &b).unwrap(); // l'arbre a changé : repart de zéro
        assert!(hook_approved(t.path(), "m", &b) && !hook_approved(t.path(), "m", &a));
    }

    #[test]
    fn merge_respects_the_per_event_cap() {
        let mut h = HooksSettings::default();
        let many: Vec<(String, StoredHook)> = (0..6)
            .map(|i| {
                (
                    "m".to_owned(),
                    StoredHook::from(&decl(&format!("echo {i}"))),
                )
            })
            .collect();
        assert_eq!(merge_into(&mut h, &many), MAX_HOOKS_PER_EVENT);
        assert_eq!(h.turn_end.len(), MAX_HOOKS_PER_EVENT);
        let mut bad = StoredHook::from(&decl("x"));
        bad.event = "pre_llm_call".into();
        assert_eq!(
            merge_into(&mut HooksSettings::default(), &[("m".into(), bad)]),
            0
        );
    }
}
