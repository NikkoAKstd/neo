//! Manifeste `plugin.yaml` (format de `hermes_cli/plugins_manifest.py`, réduit à ce que ce serveur
//! sait faire : des skills et des serveurs MCP, jamais du code).
//!
//! Champs lus : `manifest_version`, `name`, `version`, `description`, `author`, `license`,
//! `homepage`, `requires_env`, `requires_plugins`, `skills`, `slash_commands`, `mcp_servers`.
//! Les champs d'upstream qui désignent du code ou des API Python (`provides_tools`, `hooks`,
//! `pip_dependencies`, `config_schema`…) sont **reconnus et ignorés** (listés dans `unsupported`) :
//! rien n'est jamais exécuté. Tout autre champ est ignoré aussi (listé dans `unknown`).
//!
//! Règles de sécurité appliquées ici :
//! - le nom du dossier est celui du manifeste ;
//! - un serveur MCP de plugin garde `require_approval: true` (la valeur du manifeste est ignorée) ;
//! - ses références `${NOM}` ne peuvent viser que `NEO_PLUGIN_<NOM>_*` (jamais une clé du
//!   serveur) ; son URL `https` ne vise ni une adresse IP ni un nom local.

use std::collections::BTreeMap;

use neo_store::config::{validate_mcp_server, McpServerEntry};
use neo_store::plugins_config::valid_plugin_name;
use serde_json::Value;

pub const MANIFEST_FILE: &str = "plugin.yaml";
pub const MANIFEST_MAX_BYTES: usize = 32_768;
/// Version de schéma que ce serveur comprend. Plus récente : refusée (un champ de sécurité
/// pourrait avoir changé de sens ; upstream charge avec un avertissement).
pub const SUPPORTED_MANIFEST_VERSION: u64 = 2;
pub const MAX_MCP_PER_PLUGIN: usize = 4;
pub const MAX_REQUIRES: usize = 16;
pub const MAX_SLASH: usize = 32;

/// Champs d'upstream reconnus mais sans effet ici.
const UPSTREAM_UNSUPPORTED: [&str; 28] = [
    "provides_tools",
    "provides_hooks",
    "hooks",
    "kind",
    "pip_dependencies",
    "python_dependencies",
    "external_dependencies",
    "provides_browser_providers",
    "provides_web_providers",
    "provides_locales",
    "requires_auth",
    "oauth",
    "config_schema",
    "config_keys",
    "capabilities",
    "emits",
    "listens",
    "neo",
    "depends",
    "requires_neo",
    "python_runtime",
    "api_version",
    "optional_env",
    "platforms",
    "label",
    "tags",
    "middleware",
    "provides_middleware",
];

const KNOWN: [&str; 14] = [
    "manifest_version",
    "name",
    "version",
    "description",
    "author",
    "license",
    "homepage",
    "requires_env",
    "requires_plugins",
    "skills",
    "slash_commands",
    "mcp_servers",
    "bootstrap",
    "mod",
];

/// Sources de données qu'un panneau peut demander (servies par la WebUI, en lecture seule).
pub const PANEL_SOURCES: [&str; 2] = ["session", "theme"];
pub const MAX_PANELS: usize = 4;
pub const MAX_MOD_HOOKS: usize = 4;
/// Événements qu'un mod peut proposer en hook (jamais `pre_llm_call`, jamais de réécriture d'arguments).
pub const MOD_HOOK_EVENTS: [&str; 6] = [
    "pre_tool_call",
    "post_tool_call",
    "turn_end",
    "session_start",
    "session_end",
    "post_compact",
];

/// Un panneau déclaré : une page HTML AUTONOME du dossier du plugin, jouée dans une iframe isolée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelDecl {
    pub id: String,
    pub title: String,
    /// Chemin relatif d'un `*.html` du dossier du plugin.
    pub entry: String,
    /// Sources de données demandées (sous-ensemble de [`PANEL_SOURCES`]).
    pub data: Vec<String>,
}

/// Un hook PROPOSÉ : il n'entre dans la configuration qu'après un clic de l'humain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDecl {
    pub event: String,
    pub command: String,
    pub tools: Vec<String>,
    pub matcher: Option<String>,
    pub timeout_s: Option<u64>,
}

/// Contenu d'un mod d'interface (section `mod:`) : trois `*.json`, des panneaux et des hooks proposés.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModFiles {
    pub theme: Option<String>,
    pub status: Option<String>,
    pub toasts: Option<String>,
    pub panels: Vec<PanelDecl>,
    pub hooks: Vec<HookDecl>,
}

impl ModFiles {
    pub fn is_empty(&self) -> bool {
        self.theme.is_none()
            && self.status.is_none()
            && self.toasts.is_none()
            && self.panels.is_empty()
            && self.hooks.is_empty()
    }
}

fn plain_id(s: &str, max: usize) -> bool {
    let b = s.as_bytes();
    (1..=max).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Chemin relatif d'un `*.html` : composantes simples, ni `..`, ni caché, ni absolu.
fn html_path(s: &str) -> bool {
    s.len() <= 100
        && s.ends_with(".html")
        && s.split('/').all(|c| {
            !c.is_empty()
                && !c.starts_with('.')
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

fn mod_panels(v: &Value) -> Result<Vec<PanelDecl>, String> {
    let Some(list) = v.get("panels").filter(|x| !x.is_null()) else {
        return Ok(Vec::new());
    };
    let arr = list.as_array().ok_or("mod.panels must be a list")?;
    if arr.len() > MAX_PANELS {
        return Err(format!("mod.panels has at most {MAX_PANELS} entries"));
    }
    let mut out: Vec<PanelDecl> = Vec::new();
    for p in arr {
        let o = p.as_object().ok_or("mod.panels entries must be mappings")?;
        if let Some(k) = o
            .keys()
            .find(|k| !["id", "title", "entry", "data"].contains(&k.as_str()))
        {
            return Err(format!("mod.panels: unknown key `{}`", one_line(k, 24)));
        }
        let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let id = text("id");
        if !plain_id(&id, 24) {
            return Err("mod.panels: `id` must be 1 to 24 characters among a-z, 0-9, -".into());
        }
        if out.iter().any(|x| x.id == id) {
            return Err(format!("mod.panels: duplicate id `{id}`"));
        }
        let title = text("title");
        if title.trim().is_empty()
            || title.chars().count() > 40
            || title.chars().any(char::is_control)
        {
            return Err("mod.panels: `title` must be 1 to 40 plain characters".into());
        }
        let entry = text("entry");
        if !html_path(&entry) {
            return Err("mod.panels: `entry` must be a relative path to a .html file".into());
        }
        let mut data = Vec::new();
        for d in o
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let d = d.as_str().ok_or("mod.panels: `data` holds source names")?;
            if !PANEL_SOURCES.contains(&d) {
                return Err(format!(
                    "mod.panels: unknown data source `{}` (known: {})",
                    one_line(d, 24),
                    PANEL_SOURCES.join(", ")
                ));
            }
            if !data.iter().any(|x| x == d) {
                data.push(d.to_owned());
            }
        }
        out.push(PanelDecl {
            id,
            title,
            entry,
            data,
        });
    }
    Ok(out)
}

fn mod_hooks(v: &Value) -> Result<Vec<HookDecl>, String> {
    let Some(list) = v.get("hooks").filter(|x| !x.is_null()) else {
        return Ok(Vec::new());
    };
    let arr = list.as_array().ok_or("mod.hooks must be a list")?;
    if arr.len() > MAX_MOD_HOOKS {
        return Err(format!("mod.hooks has at most {MAX_MOD_HOOKS} entries"));
    }
    let mut out = Vec::new();
    for h in arr {
        let o = h.as_object().ok_or("mod.hooks entries must be mappings")?;
        if let Some(k) = o
            .keys()
            .find(|k| !["event", "command", "tools", "matcher", "timeout_s"].contains(&k.as_str()))
        {
            return Err(format!("mod.hooks: unknown key `{}`", one_line(k, 24)));
        }
        let event = o.get("event").and_then(Value::as_str).unwrap_or("");
        if !MOD_HOOK_EVENTS.contains(&event) {
            return Err(format!(
                "mod.hooks: `event` must be one of {}",
                MOD_HOOK_EVENTS.join(", ")
            ));
        }
        let command = o
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if command.is_empty() || command.len() > 1024 || command.contains(['\n', '\r', '\0']) {
            return Err(
                "mod.hooks: `command` must be one non-empty line of at most 1024 bytes".into(),
            );
        }
        let tools = str_list(o.get("tools"), "mod.hooks.tools", 16)?;
        let matcher = match o.get("matcher").filter(|m| !m.is_null()) {
            None => None,
            Some(Value::String(m)) if !m.trim().is_empty() && m.len() <= 200 => Some(m.clone()),
            Some(_) => return Err("mod.hooks: `matcher` must be a short string".into()),
        };
        let timeout_s = match o.get("timeout_s").filter(|t| !t.is_null()) {
            None => None,
            Some(t) => match t.as_u64().filter(|t| (1..=30).contains(t)) {
                Some(t) => Some(t),
                None => return Err("mod.hooks: `timeout_s` is 1..=30".into()),
            },
        };
        out.push(HookDecl {
            event: event.to_owned(),
            command: command.to_owned(),
            tools,
            matcher,
            timeout_s,
        });
    }
    Ok(out)
}

fn mod_file(v: &Value, key: &str) -> Result<Option<String>, String> {
    match v.get(key).filter(|x| !x.is_null()) {
        None => Ok(None),
        Some(Value::String(f)) => {
            let ok = f.len() <= 64
                && f.ends_with(".json")
                && f.len() > 5
                && !f.starts_with('.')
                && f.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
            if ok {
                Ok(Some(f.clone()))
            } else {
                Err(format!(
                    "mod.{key} must be one plain file name ending in .json"
                ))
            }
        }
        Some(_) => Err(format!("mod.{key} must be a file name")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    pub manifest_version: u64,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub license: String,
    pub homepage: String,
    pub requires_env: Vec<String>,
    pub requires_plugins: Vec<String>,
    /// Dossier des skills (un seul composant), `None` : aucun.
    pub skills_dir: Option<String>,
    pub slash_commands: Vec<String>,
    /// Fichier Markdown du dossier du plugin (un seul composant, `*.md`) dont le texte est ajouté au
    /// message système de CHAQUE tour tant que le plugin est actif : il survit donc à la compaction du
    /// contexte (le message système n'est jamais compacté). `None` : aucun.
    pub bootstrap: Option<String>,
    /// Mod d'interface (thème, ligne d'état, toasts), vide si la section `mod:` est absente.
    pub mod_files: ModFiles,
    /// Entrées déjà normalisées (`require_approval` forcé), par clé du manifeste.
    pub mcp_servers: BTreeMap<String, McpServerEntry>,
    /// Champs d'upstream reconnus et sans effet.
    pub unsupported: Vec<String>,
    /// Champs inconnus (ignorés).
    pub unknown: Vec<String>,
    /// Avertissements non bloquants (valeur ignorée, entrée corrigée).
    pub warnings: Vec<String>,
}

/// Le préfixe des variables d'environnement qu'un plugin peut nommer.
pub fn env_prefix(plugin: &str) -> String {
    format!("NEO_PLUGIN_{}_", plugin.to_uppercase().replace('-', "_"))
}

/// Nom effectif d'un serveur MCP d'un plugin : `<plugin>_<clé>` (32 caractères au plus).
pub fn mcp_name(plugin: &str, key: &str) -> String {
    format!("{plugin}_{key}")
}

fn valid_server_key(k: &str) -> bool {
    let b = k.as_bytes();
    (1..=16).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn valid_env_name(n: &str) -> bool {
    let b = n.as_bytes();
    (1..=64).contains(&b.len())
        && (b[0].is_ascii_uppercase() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
}

fn valid_version(v: &str) -> bool {
    (1..=32).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

fn one_line(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(max)
        .collect()
}

fn string_of(v: &Value) -> Option<&str> {
    v.as_str()
}

/// `author` : un texte ou `{name, email, url}` (comme upstream).
fn author_of(v: &Value) -> String {
    match v {
        Value::String(s) => one_line(s, 100),
        Value::Object(m) => {
            let parts: Vec<&str> = ["name", "email", "url"]
                .iter()
                .filter_map(|k| m.get(*k).and_then(Value::as_str))
                .collect();
            one_line(&parts.join(", "), 100)
        }
        _ => String::new(),
    }
}

/// Hôte (minuscules) d'une URL `https://`, `None` si elle n'est pas de la forme sûre.
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains(['@', ' ', '\\', '[', ']']) {
        return None;
    }
    let host = match authority.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        Some(_) => return None,
        None => authority,
    };
    Some(host.to_ascii_lowercase())
}

/// Un hôte de serveur MCP de plugin : un nom de domaine public en apparence (au moins deux
/// étiquettes, pas d'adresse IP, pas de suffixe local). La vraie protection réseau reste celle du
/// client MCP ; ceci écarte ce qu'un manifeste n'a aucune raison de viser.
fn plugin_host_ok(host: &str) -> bool {
    if host.len() > 253 || !host.contains('.') {
        return false;
    }
    if host.ends_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return false;
    }
    !(host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".localdomain")
        || host.ends_with(".lan")
        || host.ends_with(".home.arpa"))
}

/// Noms `${NOM}` cités dans une valeur ; `Err` si une référence est mal formée.
fn refs_of(value: &str) -> Result<Vec<String>, String> {
    let names = std::cell::RefCell::new(Vec::new());
    neo_store::config::resolve_refs(value, |n| {
        names.borrow_mut().push(n.to_owned());
        Some(String::new())
    })?;
    Ok(names.into_inner())
}

/// Contrôle et normalise un serveur MCP d'un plugin.
fn check_server(
    plugin: &str,
    key: &str,
    raw: &Value,
    allow_launchers: bool,
    warnings: &mut Vec<String>,
) -> Result<McpServerEntry, String> {
    if !valid_server_key(key) {
        return Err(format!(
            "mcp_servers key `{}` must match ^[a-z0-9][a-z0-9-]{{0,15}}$",
            one_line(key, 20)
        ));
    }
    let mut e: McpServerEntry = serde_json::from_value(raw.clone())
        .map_err(|_| format!("mcp_servers.{key}: unknown or malformed field"))?;
    // OAuth, élicitation et sampling ne se déclarent pas dans un manifeste (seul
    // l'humain, dans son propre `mcp_servers`, les active) ; refusés, pas ignorés.
    if e.auth.is_some() || e.elicitation || e.sampling {
        return Err(format!(
            "mcp_servers.{key}: auth, elicitation and sampling cannot be set by a plugin"
        ));
    }
    if !e.files.write.is_empty() {
        return Err(format!(
            "mcp_servers.{key}: files.write cannot be set by a plugin"
        ));
    }
    if !e.require_approval {
        warnings.push(format!(
            "mcp_servers.{key}: require_approval: false is ignored (a plugin's tools always ask)"
        ));
    }
    e.require_approval = true;
    let name = mcp_name(plugin, key);
    validate_mcp_server(&name, &e, allow_launchers)
        .map_err(|m| format!("mcp_servers.{key}: {m}"))?;
    if let Some(url) = &e.url {
        let host = https_host(url)
            .filter(|h| plugin_host_ok(h))
            .ok_or_else(|| {
                format!("mcp_servers.{key}: url must be https://<public domain name> (no address, no local name)")
            })?;
        let _ = host;
    }
    let prefix = env_prefix(plugin);
    let values = e
        .headers
        .values()
        .chain(e.env.values())
        .chain(e.args.iter());
    for v in values {
        for n in refs_of(v).map_err(|m| format!("mcp_servers.{key}: {m}"))? {
            if !n.starts_with(&prefix) {
                return Err(format!(
                    "mcp_servers.{key}: a plugin may only reference variables named {prefix}*"
                ));
            }
        }
    }
    Ok(e)
}

fn str_list(v: Option<&Value>, what: &str, max: usize) -> Result<Vec<String>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    if v.is_null() {
        return Ok(Vec::new());
    }
    let arr = v
        .as_array()
        .ok_or_else(|| format!("{what} must be a list"))?;
    if arr.len() > max {
        return Err(format!("{what} has at most {max} entries"));
    }
    arr.iter()
        .map(|x| {
            string_of(x)
                .map(str::to_owned)
                .ok_or_else(|| format!("{what} entries must be text"))
        })
        .collect()
}

/// Analyse un `plugin.yaml`. `dir_name` : le nom du dossier, qui doit être celui du manifeste.
pub fn parse(text: &str, dir_name: &str, allow_launchers: bool) -> Result<Manifest, String> {
    if text.trim().is_empty() {
        return Err("plugin.yaml is missing, empty or unreadable".into());
    }
    if text.len() > MANIFEST_MAX_BYTES {
        return Err("plugin.yaml is too large".into());
    }
    let doc: Value =
        serde_saphyr::from_str(text).map_err(|_| "plugin.yaml is not valid YAML".to_string())?;
    let Some(map) = doc.as_object() else {
        // Upstream refuse une liste avec un message dédié ; ici une seule raison nette.
        return Err("plugin.yaml must be a mapping".into());
    };
    let mut m = Manifest::default();
    let version_field = map.get("manifest_version");
    m.manifest_version = match version_field {
        None | Some(Value::Null) => 1,
        Some(v) => v
            .as_u64()
            .filter(|n| *n >= 1)
            .ok_or("manifest_version must be a positive integer")?,
    };
    if m.manifest_version > SUPPORTED_MANIFEST_VERSION {
        return Err(format!(
            "manifest_version {} is newer than this server understands ({SUPPORTED_MANIFEST_VERSION})",
            m.manifest_version
        ));
    }
    let name = map
        .get("name")
        .and_then(Value::as_str)
        .ok_or("plugin.yaml has no `name`")?;
    if !valid_plugin_name(name) {
        return Err("plugin name must match ^[a-z0-9][a-z0-9-]{0,14}$".into());
    }
    if name != dir_name {
        return Err("the manifest name differs from the folder name".into());
    }
    m.name = name.to_owned();
    if let Some(v) = map.get("version").filter(|v| !v.is_null()) {
        let s = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return Err("version must be text".into()),
        };
        if !valid_version(&s) {
            return Err("version must be 1 to 32 characters among letters, digits . - +".into());
        }
        m.version = s;
    }
    m.description = map
        .get("description")
        .and_then(Value::as_str)
        .map(|s| one_line(s, 300))
        .unwrap_or_default();
    m.author = map.get("author").map(author_of).unwrap_or_default();
    m.license = map
        .get("license")
        .and_then(Value::as_str)
        .map(|s| one_line(s, 40))
        .unwrap_or_default();
    if let Some(h) = map.get("homepage").and_then(Value::as_str) {
        if h.len() <= 200 && https_host(h).is_some() {
            m.homepage = h.to_owned();
        } else {
            m.warnings
                .push("homepage must be an https URL: ignored".into());
        }
    }
    m.requires_env = str_list(map.get("requires_env"), "requires_env", MAX_REQUIRES)?;
    let prefix = env_prefix(name);
    for n in &m.requires_env {
        if !valid_env_name(n) || !n.starts_with(&prefix) {
            return Err(format!(
                "requires_env: names must be upper-case and start with {prefix}"
            ));
        }
    }
    // `requires_plugins` : texte ou `{id, version_range}` (la plage est ignorée).
    if let Some(v) = map.get("requires_plugins").filter(|v| !v.is_null()) {
        let arr = v.as_array().ok_or("requires_plugins must be a list")?;
        if arr.len() > MAX_REQUIRES {
            return Err("requires_plugins has too many entries".into());
        }
        for item in arr {
            let id = match item {
                Value::String(s) => Some(s.as_str()),
                Value::Object(o) => o.get("id").and_then(Value::as_str),
                _ => None,
            }
            .ok_or("requires_plugins entries must be a name or {id}")?;
            if !valid_plugin_name(id) {
                return Err("requires_plugins: invalid plugin name".into());
            }
            if id == name {
                return Err("a plugin cannot require itself".into());
            }
            if !m.requires_plugins.iter().any(|p| p == id) {
                m.requires_plugins.push(id.to_owned());
            }
        }
    }
    m.skills_dir = match map.get("skills").filter(|v| !v.is_null()) {
        None => None,
        Some(Value::String(d)) => {
            if !neo_store::skills_config::plain_dir_name(d) {
                return Err("skills must be one plain directory name".into());
            }
            Some(d.clone())
        }
        Some(_) => return Err("skills must be a directory name".into()),
    };
    m.bootstrap = match map.get("bootstrap").filter(|v| !v.is_null()) {
        None => None,
        Some(Value::String(f)) => {
            let ok = f.len() <= 64
                && f.ends_with(".md")
                && f.len() > 3
                && !f.starts_with('.')
                && f.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
            if !ok {
                return Err("bootstrap must be one plain file name ending in .md".into());
            }
            Some(f.clone())
        }
        Some(_) => return Err("bootstrap must be a file name".into()),
    };
    if let Some(v) = map.get("mod").filter(|v| !v.is_null()) {
        let o = v.as_object().ok_or("mod must be a mapping")?;
        if let Some(k) = o
            .keys()
            .find(|k| !["theme", "status", "toasts", "panels", "hooks"].contains(&k.as_str()))
        {
            return Err(format!("mod: unknown key `{}`", one_line(k, 24)));
        }
        m.mod_files = ModFiles {
            theme: mod_file(v, "theme")?,
            status: mod_file(v, "status")?,
            toasts: mod_file(v, "toasts")?,
            panels: mod_panels(v)?,
            hooks: mod_hooks(v)?,
        };
    }
    m.slash_commands = str_list(map.get("slash_commands"), "slash_commands", MAX_SLASH)?;
    for c in &m.slash_commands {
        if !neo_extensions::skills::valid_name(c) {
            return Err("slash_commands: invalid skill name".into());
        }
    }
    if let Some(v) = map.get("mcp_servers").filter(|v| !v.is_null()) {
        let servers = v.as_object().ok_or("mcp_servers must be a mapping")?;
        if servers.len() > MAX_MCP_PER_PLUGIN {
            return Err(format!(
                "mcp_servers has at most {MAX_MCP_PER_PLUGIN} entries"
            ));
        }
        for (k, raw) in servers {
            let e = check_server(name, k, raw, allow_launchers, &mut m.warnings)?;
            m.mcp_servers.insert(k.clone(), e);
        }
    }
    for k in map.keys() {
        if KNOWN.contains(&k.as_str()) {
            continue;
        }
        if UPSTREAM_UNSUPPORTED.contains(&k.as_str()) {
            m.unsupported.push(k.clone());
        } else {
            m.unknown.push(one_line(k, 32));
        }
    }
    m.unsupported.sort();
    m.unknown.sort();
    m.unknown.truncate(16);
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert!(plugin_host_ok("mcp.example.com"));
        assert!(!plugin_host_ok("localhost"));
        assert!(!plugin_host_ok("10.0.0.1"));
        assert!(!plugin_host_ok("printer.local"));
        assert_eq!(
            https_host("https://a.example.com:8443/x").as_deref(),
            Some("a.example.com")
        );
        assert!(https_host("https://u@a.example.com/").is_none());
        assert!(https_host("http://a.example.com/").is_none());
    }

    #[test]
    fn a_plugin_cannot_write_outside_the_folder_of_its_server() {
        let server = |files: serde_json::Value| {
            let raw = serde_json::json!({"command": "/usr/bin/foo", "files": files});
            check_server("p", "a", &raw, false, &mut vec![])
        };
        assert!(server(serde_json::json!({"read": ["/srv/docs"]})).is_ok());
        let e = server(serde_json::json!({"write": ["/srv/out"]})).unwrap_err();
        assert!(e.contains("files.write cannot be set by a plugin"), "{e}");
    }
}
