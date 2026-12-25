//! Formes JSON des plugins lues par l'app (`AgentPluginRow`, `PluginCatalogEntry`,
//! `plugins.manage list`). Aucun chemin d'hôte : `path` est relatif (`plugins/<nom>`), l'app n'en
//! garde que le dernier composant.

use serde_json::{json, Value};

use super::service::CatalogEntry;
use super::{PluginRow, Status};

fn nonempty(s: &str) -> Value {
    if s.is_empty() {
        Value::Null
    } else {
        json!(s)
    }
}

/// Plugins installés depuis Git (CLI, outil `plugin_install`, marketplace) : ils n'ont pas d'entrée
/// dans le verrou mais un enregistrement d'installation.
pub fn git_installed(root: &std::path::Path) -> std::collections::BTreeSet<String> {
    neo_plugins::read_install_metadata(root)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

/// Comme [`row_json`], et `can_remove` aussi pour un plugin installé depuis Git.
pub fn row_json_git(
    r: &PluginRow,
    removable: bool,
    git: &std::collections::BTreeSet<String>,
) -> Value {
    let mut v = row_json(r, removable);
    if removable && git.contains(&r.name) {
        v["can_remove"] = json!(true);
    }
    v
}

pub fn row_json(r: &PluginRow, removable: bool) -> Value {
    let m = r.manifest.as_ref();
    let problems: Vec<String> = r
        .problems
        .iter()
        .take(8)
        .map(|p| p.chars().filter(|c| !c.is_control()).take(200).collect())
        .collect();
    let mcp: Vec<String> = m
        .map(|m| m.mcp_servers.keys().cloned().collect())
        .unwrap_or_default();
    json!({
        "name": r.name,
        "key": r.name,
        "version": m.map_or(Value::Null, |m| nonempty(&m.version)),
        "description": m.map_or(String::new(), |m| m.description.clone()),
        "author": m.map_or(Value::Null, |m| nonempty(&m.author)),
        "license": m.map_or(Value::Null, |m| nonempty(&m.license)),
        "source": "user",
        "runtime_status": r.status.runtime(),
        // Clé ajoutée : d'où vient l'activation, `null` quand le plugin n'est pas actif.
        "enabled_by": match (&r.status, r.enabled_by) {
            (Status::Enabled, Some(by)) => json!(by.as_str()),
            _ => Value::Null,
        },
        "app_activated_at": match (&r.status, r.app_activated_at) {
            (Status::Enabled, Some(t)) => json!(t),
            _ => Value::Null,
        },
        "status_reason": match &r.status {
            Status::Inactive(why) => json!(why.chars().take(200).collect::<String>()),
            _ => Value::Null,
        },
        "can_remove": removable && r.lock.is_some(),
        // Suppression dure (`DELETE …?force=true`) : possible pour tout plugin dès que l'installation est permise.
        "can_force_remove": removable,
        "can_update_git": false,
        "path": format!("plugins/{}", r.name),
        "auth_required": false,
        "auth_command": Value::Null,
        "installed_from": r.lock.as_ref().map_or(Value::Null, |l| json!(l.source)),
        "provides": {
            "skills": m.is_some_and(|m| m.skills_dir.is_some()),
            "mcp_servers": mcp,
            "slash_commands": m.map_or(Vec::new(), |m| m.slash_commands.clone()),
            // Parties d'un mod d'interface : `theme`, `status`, `toasts`, `panels`, `hooks`.
            "mod": m.map_or(Vec::new(), |m| {
                let f = &m.mod_files;
                [
                    ("theme", f.theme.is_some()),
                    ("status", f.status.is_some()),
                    ("toasts", f.toasts.is_some()),
                    ("panels", !f.panels.is_empty()),
                    ("hooks", !f.hooks.is_empty()),
                ]
                .into_iter()
                .filter(|(_, on)| *on)
                .map(|(k, _)| k)
                .collect()
            }),
        },
        "requires_env": m.map_or(Vec::new(), |m| m.requires_env.clone()),
        "requires_plugins": m.map_or(Vec::new(), |m| m.requires_plugins.clone()),
        "unsupported": m.map_or(Vec::new(), |m| m.unsupported.clone()),
        "problems": problems,
        "settings_schema": [],
    })
}

pub fn catalog_json(e: &CatalogEntry) -> Value {
    json!({
        "name": e.name,
        "identifier": e.identifier,
        "title": Value::Null,
        "description": e.description,
        "tier": if e.trusted { "verified" } else { "community" },
        "capability_summary": "",
        "installed": e.installed,
        "update_available": e.update_available,
        "maintainer": "",
        "category": e.category,
        "version": e.version,
        "repo": e.repo,
        "capabilities": {
            "provides_tools": [], "provides_hooks": [], "provides_middleware": [], "requires_env": [],
        },
        "platforms": [],
        "known_issues": [],
    })
}
