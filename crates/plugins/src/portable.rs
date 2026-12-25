//! Plugins portables « Agent Plugins v1 » : `plugin.json` + `skills/*/SKILL.md` + `mcp.json`, sans code.
//!
//! Validation fatale pour le manifest, isolée par composant pour le reste : un skill ou un serveur
//! MCP invalide devient un [`AgentPluginDiagnostic`] et n'empêche pas ses voisins.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::diag::Diagnostics;
use crate::manifest::{
    config_schema_entries, display_author, manifest_config_keys, PluginManifest, Source,
};
use crate::pyval::{repr, to_str, truthy};

pub const PLUGIN_SCHEMA_V1: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";
pub const MCP_SCHEMA_V1: &str = "https://agent-plugins.org/schemas/1.0.0/mcp.schema.json";
/// Espace de noms des extensions propres à Neo dans `plugin.json`.
pub const NEO_EXTENSION: &str = "io.github.nikkoakstd.neo";

const PLUGIN_FIELDS: [&str; 10] = [
    "$schema",
    "name",
    "version",
    "description",
    "author",
    "homepage",
    "repository",
    "license",
    "keywords",
    "extensions",
];
const AUTHOR_FIELDS: [&str; 3] = ["name", "email", "url"];
const STDIO_FIELDS: [&str; 5] = ["type", "command", "args", "env", "cwd"];
const REMOTE_FIELDS: [&str; 3] = ["type", "url", "headers"];
const SERVER_DECLARATION_KEYS: [&str; 8] = [
    "app",
    "requires",
    "liveness",
    "trust",
    "timeout",
    "costs",
    "spend_limit",
    "cost_unit",
];
/// Clés de politique d'appel : seules, elles configurent un serveur sans déclarer d'application.
const SERVER_POLICY_KEYS: [&str; 5] = ["trust", "timeout", "costs", "spend_limit", "cost_unit"];
/// Plafond d'attente de la plateforme d'upstream (`threading.TIMEOUT_MAX`), en secondes.
const TIMEOUT_MAX: f64 = 9_223_372_036.0;
/// Taille maximale lue pour `plugin.json`, `mcp.json` et un `SKILL.md` (durcissement : upstream n'en a pas).
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Échec fatal de validation du manifest portable.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct AgentPluginError(pub String);

fn fail<T>(msg: impl Into<String>) -> Result<T, AgentPluginError> {
    Err(AgentPluginError(msg.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPluginDiagnostic {
    pub scope: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct AgentPluginSkill {
    pub name: String,
    pub description: String,
    pub root: PathBuf,
    pub skill_md: PathBuf,
    pub frontmatter: Value,
}

/// Déclaration d'application d'un serveur (`app`/`requires`/`liveness`). La structure est validée ;
/// la présence de l'application n'est PAS évaluée (neo n'a pas de résolveur d'applications).
#[derive(Debug, Clone, PartialEq)]
pub struct ServerDeclaration {
    pub app: Option<Value>,
    pub requires_app: bool,
    pub min_version: Option<String>,
    pub gpu: Option<String>,
    pub liveness: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct AgentPluginPackage {
    pub name: String,
    pub version: String,
    pub description: String,
    pub root: PathBuf,
    pub data_root: PathBuf,
    pub manifest: Map<String, Value>,
    pub skills: Vec<AgentPluginSkill>,
    /// Serveurs MCP traduits au format natif (`command/args/env/cwd` ou `url/headers`).
    pub mcp_servers: BTreeMap<String, Value>,
    pub server_declarations: BTreeMap<String, ServerDeclaration>,
    pub diagnostics: Vec<AgentPluginDiagnostic>,
}

type Diags = Vec<AgentPluginDiagnostic>;

fn diag_push(d: &mut Diags, scope: impl Into<String>, message: impl Into<String>) {
    d.push(AgentPluginDiagnostic {
        scope: scope.into(),
        message: message.into(),
    });
}

// ── chemins ─────────────────────────────────────────────────────────────────

/// Équivalent de `Path.resolve(strict=False)` : suit les liens symboliques existants, normalise `..`.
pub(crate) fn resolve_lenient(path: &Path) -> PathBuf {
    let mut cur = if path.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir().unwrap_or_default()
    };
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                cur.pop();
            }
            Component::CurDir => {}
            Component::Normal(c) => {
                cur.push(c);
                if fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
                    if let Ok(real) = fs::canonicalize(&cur) {
                        cur = real;
                    }
                }
            }
            other => cur.push(other.as_os_str()),
        }
    }
    cur
}

/// Le chemin, résolu, reste-t-il dans `root` (qui doit exister) ?
fn inside(path: &Path, root: &Path) -> bool {
    fs::canonicalize(root).is_ok_and(|r| resolve_lenient(path).starts_with(r))
}

fn exists_or_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn read_text(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("file larger than {MAX_FILE_BYTES} bytes"));
    }
    let text = String::from_utf8(buf).map_err(|e| e.to_string())?;
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

fn read_json_object(path: &Path, label: &str) -> Result<Map<String, Value>, AgentPluginError> {
    let text = read_text(path)
        .map_err(|e| AgentPluginError(format!("{label} is not valid readable JSON: {e}")))?;
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => fail(format!("{label} must contain a JSON object")),
        Err(e) => fail(format!("{label} is not valid readable JSON: {e}")),
    }
}

fn all_str(values: impl IntoIterator<Item = impl std::borrow::Borrow<Value>>) -> bool {
    values.into_iter().all(|v| v.borrow().is_string())
}

fn str_map(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|o| o.values().all(Value::is_string))
}

// ── manifest ────────────────────────────────────────────────────────────────

fn plugin_name_ok(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?$").expect("regex"));
    (1..=64).contains(&name.chars().count())
        && !name.contains("--")
        && !name.contains("..")
        && re.is_match(name)
}

fn skill_name_ok(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").expect("regex"))
        .is_match(name)
}

fn validate_manifest(root: &Path) -> Result<(Map<String, Value>, Diags), AgentPluginError> {
    let path = root.join("plugin.json");
    if !inside(&path, root) || !path.is_file() {
        return fail("plugin.json must be a regular file within the plugin root");
    }
    let mut manifest = read_json_object(&path, "plugin.json")?;
    let mut diags = Diags::new();
    let mut unknown: Vec<String> = manifest
        .keys()
        .filter(|k| !PLUGIN_FIELDS.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    for f in unknown {
        diag_push(
            &mut diags,
            "manifest",
            format!("ignored unknown top-level field: {f}"),
        );
        manifest.remove(&f);
    }
    if manifest.get("$schema").and_then(Value::as_str) != Some(PLUGIN_SCHEMA_V1) {
        return fail("plugin.json declares an unsupported or missing Agent Plugins schema");
    }
    if !manifest
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(plugin_name_ok)
    {
        return fail("plugin.json name does not satisfy v1 constraints");
    }
    for field in [
        "version",
        "description",
        "homepage",
        "repository",
        "license",
    ] {
        if manifest.get(field).is_some_and(|v| !v.is_string()) {
            return fail(format!("plugin.json {field} must be a string"));
        }
    }
    if let Some(k) = manifest.get("keywords") {
        if !k.as_array().is_some_and(all_str) {
            return fail("plugin.json keywords must be an array of strings");
        }
    }
    if let Some(a) = manifest.get("author") {
        let Some(author) = a.as_object() else {
            return fail("plugin.json author must be an object");
        };
        if author.keys().any(|k| !AUTHOR_FIELDS.contains(&k.as_str())) || !all_str(author.values())
        {
            return fail("plugin.json author may contain only string name, email, and url fields");
        }
    }
    match manifest.get("extensions") {
        None => {}
        Some(Value::Object(ext)) => {
            if ext.values().any(|v| !v.is_object()) {
                return fail("plugin.json extension namespace values must be objects");
            }
        }
        Some(_) => {
            diag_push(
                &mut diags,
                "manifest",
                "ignored non-object extensions field",
            );
            manifest.remove("extensions");
        }
    }
    Ok((manifest, diags))
}

fn validate_root(
    plugin_root: &Path,
) -> Result<(PathBuf, Map<String, Value>, Diags), AgentPluginError> {
    let root = fs::canonicalize(plugin_root)
        .map_err(|e| AgentPluginError(format!("plugin root cannot be resolved: {e}")))?;
    if !root.is_dir() {
        return fail("plugin root must be a directory");
    }
    let (manifest, diags) = validate_manifest(&root)?;
    Ok((root, manifest, diags))
}

/// Valide seulement le `plugin.json` racine, sans découvrir les composants.
pub fn read_agent_plugin_manifest(
    plugin_root: &Path,
) -> Result<(Map<String, Value>, Vec<AgentPluginDiagnostic>), AgentPluginError> {
    let (_root, manifest, diags) = validate_root(plugin_root)?;
    Ok((manifest, diags))
}

/// `extensions.io.github.nikkoakstd.neo` d'un `plugin.json` lu, sinon `{}`.
pub fn manifest_neo_extension(manifest: &Map<String, Value>) -> Map<String, Value> {
    manifest
        .get("extensions")
        .and_then(|e| e.get(NEO_EXTENSION))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// `config_schema` brut de l'extension Neo, non validé.
pub fn manifest_config_schema(manifest: &Map<String, Value>) -> Option<Value> {
    manifest_neo_extension(manifest).remove("config_schema")
}

// ── skills ──────────────────────────────────────────────────────────────────

fn parse_skill_frontmatter(skill_md: &Path) -> Result<Value, String> {
    let content = read_text(skill_md)?;
    let content = content.trim_start_matches('\u{feff}');
    if !content.starts_with("---") {
        return Err("missing YAML frontmatter".into());
    }
    static END: OnceLock<Regex> = OnceLock::new();
    let end = END.get_or_init(|| Regex::new(r"\n---\s*\n").expect("regex"));
    let body = &content[3..];
    let m = end.find(body).ok_or("unterminated YAML frontmatter")?;
    match serde_saphyr::from_str::<Value>(&body[..m.start()]) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err("YAML frontmatter must be an object".into()),
        Err(e) => Err(format!("invalid YAML frontmatter: {e}")),
    }
}

fn valid_skill_frontmatter(fm: &Value, dir_name: &str) -> Option<&'static str> {
    let name = fm.get("name").and_then(Value::as_str);
    if name != Some(dir_name)
        || !name.is_some_and(|n| (1..=64).contains(&n.chars().count()) && skill_name_ok(n))
    {
        return Some("name must match the directory and satisfy Agent Skills constraints");
    }
    match fm.get("description").and_then(Value::as_str) {
        Some(d) if (1..=1024).contains(&d.chars().count()) => {}
        _ => return Some("description must be a non-empty string of at most 1024 characters"),
    }
    if fm.get("license").is_some_and(|v| !v.is_string()) {
        return Some("license must be a string");
    }
    if let Some(c) = fm.get("compatibility") {
        if !c
            .as_str()
            .is_some_and(|s| (1..=500).contains(&s.chars().count()))
        {
            return Some("compatibility must be a string of 1 to 500 characters");
        }
    }
    if fm.get("metadata").is_some_and(|m| !str_map(m)) {
        return Some("metadata must map string keys to string values");
    }
    if fm.get("allowed-tools").is_some_and(|v| !v.is_string()) {
        return Some("allowed-tools must be a string");
    }
    None
}

fn discover_skills(root: &Path, diags: &mut Diags) -> Vec<AgentPluginSkill> {
    let skills_root = root.join("skills");
    if !exists_or_symlink(&skills_root) {
        return Vec::new();
    }
    if !inside(&skills_root, root) || !skills_root.is_dir() {
        diag_push(diags, "skills", "skills must be an in-root directory");
        return Vec::new();
    }
    let mut children: Vec<PathBuf> = match fs::read_dir(&skills_root) {
        Ok(rd) => rd.filter_map(Result::ok).map(|e| e.path()).collect(),
        Err(e) => {
            diag_push(diags, "skills", format!("cannot list skills: {e}"));
            return Vec::new();
        }
    };
    children.sort_by_key(|p| p.file_name().map(|n| n.to_os_string()));
    let mut skills = Vec::new();
    for child in children {
        let skill_md = child.join("SKILL.md");
        if !child.is_dir() || !skill_md.exists() {
            continue;
        }
        let dir_name = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let outcome: Result<Value, String> = if !inside(&skill_md, root) || !skill_md.is_file() {
            Err("SKILL.md must be a regular in-root file".into())
        } else {
            parse_skill_frontmatter(&skill_md)
                .map_err(|e| format!("invalid SKILL.md: {e}"))
                .and_then(|fm| match valid_skill_frontmatter(&fm, &dir_name) {
                    Some(err) => Err(err.to_string()),
                    None => Ok(fm),
                })
        };
        match outcome {
            Err(e) => diag_push(diags, format!("skill:{dir_name}"), e),
            Ok(fm) => {
                let (Ok(skill_root), Ok(md)) =
                    (fs::canonicalize(&child), fs::canonicalize(&skill_md))
                else {
                    diag_push(
                        diags,
                        format!("skill:{dir_name}"),
                        "SKILL.md cannot be resolved",
                    );
                    continue;
                };
                skills.push(AgentPluginSkill {
                    description: fm["description"].as_str().unwrap_or_default().to_string(),
                    name: dir_name,
                    root: skill_root,
                    skill_md: md,
                    frontmatter: fm,
                });
            }
        }
    }
    skills
}

// ── MCP ─────────────────────────────────────────────────────────────────────

fn expand(value: &str, plugin_root: &Path, data_root: &Path) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\$\{(PLUGIN_ROOT|PLUGIN_DATA)\}").expect("regex"));
    re.replace_all(value, |c: &regex::Captures| {
        if &c[1] == "PLUGIN_ROOT" {
            plugin_root.to_string_lossy().into_owned()
        } else {
            data_root.to_string_lossy().into_owned()
        }
    })
    .into_owned()
}

fn resolve_scoped_path(
    value: &str,
    plugin_root: &Path,
    data_root: &Path,
    expand_placeholders: bool,
) -> Result<PathBuf, String> {
    let expanded = if expand_placeholders {
        expand(value, plugin_root, data_root)
    } else {
        value.to_string()
    };
    let (base, candidate): (&Path, PathBuf) = if value.starts_with("./") {
        (plugin_root, plugin_root.join(&expanded[2..]))
    } else if value == "${PLUGIN_ROOT}" || value.starts_with("${PLUGIN_ROOT}/") {
        (plugin_root, PathBuf::from(&expanded))
    } else if value == "${PLUGIN_DATA}" || value.starts_with("${PLUGIN_DATA}/") {
        (data_root, PathBuf::from(&expanded))
    } else {
        return Err("path must start with ./, ${PLUGIN_ROOT}, or ${PLUGIN_DATA}".into());
    };
    let resolved = resolve_lenient(&candidate);
    if resolved.starts_with(resolve_lenient(base)) {
        Ok(resolved)
    } else {
        Err("path escapes its resolved root".into())
    }
}

fn validate_headers(headers: Option<&Value>) -> bool {
    match headers {
        None | Some(Value::Null) => true,
        Some(Value::Object(h)) => {
            static RE: OnceLock<Regex> = OnceLock::new();
            let re =
                RE.get_or_init(|| Regex::new(r"^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$").expect("regex"));
            let lower: BTreeSet<String> = h.keys().map(|k| k.to_lowercase()).collect();
            h.keys().all(|k| re.is_match(k))
                && lower.len() == h.len()
                && h.values()
                    .all(|v| v.as_str().is_some_and(|s| !s.contains(['\r', '\n'])))
        }
        Some(_) => false,
    }
}

/// URL MCP distante (Agent Plugins v1 §7.2.1) : http(s) absolu, sans identifiants ni fragment ;
/// HTTP seulement vers `localhost` ou une adresse de bouclage. Pas d'expansion.
fn validate_remote_url(url: Option<&Value>) -> Result<String, String> {
    let Some(url) = url.and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err("url must be a non-empty string".into());
    };
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("url must not contain whitespace or control characters".into());
    }
    let (scheme, rest) = match url.split_once(':') {
        Some((s, r))
            if !s.is_empty()
                && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
        {
            (s.to_ascii_lowercase(), r)
        }
        _ => (String::new(), url),
    };
    if scheme != "http" && scheme != "https" {
        return Err("url scheme must be http or https".into());
    }
    let (netloc, tail) = match rest.strip_prefix("//") {
        Some(r) => {
            let end = r.find(['/', '?', '#']).unwrap_or(r.len());
            (&r[..end], &r[end..])
        }
        None => ("", rest),
    };
    if netloc.contains('@') {
        return Err("url must not contain user information".into());
    }
    if tail
        .split_once('#')
        .is_some_and(|(_, frag)| !frag.is_empty())
    {
        return Err("url must not contain a fragment".into());
    }
    let host = if let Some(inner) = netloc.strip_prefix('[') {
        inner.split(']').next().unwrap_or("")
    } else {
        netloc.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    if host.is_empty() {
        return Err("url must have a host".into());
    }
    if scheme == "http"
        && host != "localhost"
        && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    {
        return Err("non-loopback url must use https".into());
    }
    Ok(url.to_string())
}

fn unknown_keys(config: &Map<String, Value>, allowed: &[&str]) -> bool {
    config.keys().any(|k| !allowed.contains(&k.as_str()))
}

fn translate_remote(config: &Map<String, Value>) -> Result<Value, String> {
    if unknown_keys(config, &REMOTE_FIELDS) {
        return Err("unknown remote field".into());
    }
    let url = validate_remote_url(config.get("url"))?;
    if !validate_headers(config.get("headers")) {
        return Err("invalid headers".into());
    }
    let mut out = Map::new();
    out.insert("url".into(), Value::String(url));
    out.insert("strict_redirect_headers".into(), Value::Bool(true));
    if let Some(h) = config.get("headers").filter(|h| truthy(h)) {
        out.insert("headers".into(), h.clone());
    }
    Ok(Value::Object(out))
}

fn translate_stdio(
    config: &Map<String, Value>,
    plugin_root: &Path,
    data_root: &Path,
    create_data: bool,
) -> Result<Value, String> {
    if unknown_keys(config, &STDIO_FIELDS) {
        return Err("unknown stdio field".into());
    }
    let Some(command) = config
        .get("command")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty() && !c.contains('\0'))
    else {
        return Err("command must be a non-empty executable token".into());
    };
    let command = if command.starts_with("./") {
        resolve_scoped_path(command, plugin_root, data_root, false)?
            .to_string_lossy()
            .into_owned()
    } else if command.chars().any(char::is_whitespace) {
        return Err("command must contain one executable token".into());
    } else if command.contains(['/', '\\']) || command == "." || command == ".." {
        return Err("command must be a bare executable or begin with ./".into());
    } else {
        command.to_string()
    };
    let args = match config.get("args") {
        None => Vec::new(),
        Some(Value::Array(a)) if all_str(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        Some(_) => return Err("args must be an array of strings".into()),
    };
    let env = match config.get("env") {
        None => Map::new(),
        Some(v) if str_map(v) => v.as_object().cloned().unwrap_or_default(),
        Some(_) => return Err("env must map string keys to string values".into()),
    };
    if env.contains_key("PLUGIN_ROOT") || env.contains_key("PLUGIN_DATA") {
        return Err("PLUGIN_ROOT and PLUGIN_DATA are reserved".into());
    }
    let cwd_path = match config.get("cwd") {
        None => plugin_root.to_path_buf(),
        Some(Value::String(c)) => resolve_scoped_path(c, plugin_root, data_root, true)?,
        Some(_) => return Err("cwd must be a string".into()),
    };
    if create_data {
        fs::create_dir_all(data_root).map_err(|e| e.to_string())?;
        // Le client MCP lance le serveur dans ce cwd : seuls les descendants du dossier de données sont
        // créés ; la racine du plugin appartient au paquet et n'est jamais rendue inscriptible ici.
        if cwd_path.starts_with(data_root) {
            fs::create_dir_all(&cwd_path).map_err(|e| e.to_string())?;
        }
    }
    let mut env_out = Map::new();
    for (k, v) in &env {
        env_out.insert(
            k.clone(),
            Value::String(expand(
                v.as_str().unwrap_or_default(),
                plugin_root,
                data_root,
            )),
        );
    }
    env_out.insert(
        "PLUGIN_ROOT".into(),
        Value::String(plugin_root.to_string_lossy().into_owned()),
    );
    env_out.insert(
        "PLUGIN_DATA".into(),
        Value::String(data_root.to_string_lossy().into_owned()),
    );
    let mut out = Map::new();
    out.insert("command".into(), Value::String(command));
    out.insert(
        "args".into(),
        Value::Array(
            args.iter()
                .map(|a| Value::String(expand(a, plugin_root, data_root)))
                .collect(),
        ),
    );
    out.insert("env".into(), Value::Object(env_out));
    out.insert(
        "cwd".into(),
        Value::String(cwd_path.to_string_lossy().into_owned()),
    );
    Ok(Value::Object(out))
}

fn reject_sse(server: &Map<String, Value>) -> Result<Value, String> {
    if unknown_keys(server, &REMOTE_FIELDS)
        || server
            .get("url")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        || !validate_headers(server.get("headers"))
    {
        return Err("invalid remote entry".into());
    }
    Err("portable sse transport is not supported".into())
}

/// Serveurs MCP traduits d'un `mcp.json` de paquet. `create_data` crée le dossier de données des
/// serveurs stdio (faux pour une simple sonde, qui ne doit rien écrire).
pub fn discover_mcp(
    root: &Path,
    data_root: &Path,
    create_data: bool,
    diags: &mut Vec<AgentPluginDiagnostic>,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let mcp_path = root.join("mcp.json");
    if !exists_or_symlink(&mcp_path) {
        return out;
    }
    let servers = (|| -> Result<Map<String, Value>, String> {
        if !inside(&mcp_path, root) || !mcp_path.is_file() {
            return Err("mcp.json must be a regular in-root file".into());
        }
        let mut config = read_json_object(&mcp_path, "mcp.json").map_err(|e| e.0)?;
        let keys: BTreeSet<&str> = config.keys().map(String::as_str).collect();
        if keys != BTreeSet::from(["$schema", "mcpServers"]) {
            return Err("mcp.json has an invalid top-level shape".into());
        }
        if config.get("$schema").and_then(Value::as_str) != Some(MCP_SCHEMA_V1) {
            return Err("mcp.json declares an unsupported schema".into());
        }
        match config.remove("mcpServers") {
            Some(Value::Object(s)) => Ok(s),
            _ => Err("mcpServers must be an object".into()),
        }
    })();
    let servers = match servers {
        Ok(s) => s,
        Err(e) => {
            diag_push(diags, "mcp", e);
            return out;
        }
    };
    for (name, server) in &servers {
        let result = (|| -> Result<Value, String> {
            let Some(server) = server.as_object().filter(|_| !name.is_empty()) else {
                return Err("invalid server entry".into());
            };
            match server.get("type").and_then(Value::as_str) {
                Some("stdio") => translate_stdio(server, root, data_root, create_data),
                Some("streamable-http") => translate_remote(server),
                Some("sse") => reject_sse(server),
                _ => Err("unknown MCP server type".into()),
            }
        })();
        match result {
            Ok(v) => {
                out.insert(name.clone(), v);
            }
            Err(e) => diag_push(diags, format!("mcp:{name}"), e),
        }
    }
    out
}

// ── extensions Neo par serveur ───────────────────────────────────────────

fn raw_servers(manifest: &Map<String, Value>) -> Result<Map<String, Value>, AgentPluginError> {
    match manifest_neo_extension(manifest).get("servers") {
        None => Ok(Map::new()),
        Some(Value::Object(s)) => Ok(s.clone()),
        Some(_) => fail(format!(
            "extension '{NEO_EXTENSION}'.servers must be an object"
        )),
    }
}

fn server_obj_mut<'a>(
    servers: &'a mut BTreeMap<String, Value>,
    name: &str,
) -> &'a mut Map<String, Value> {
    servers
        .get_mut(name)
        .and_then(Value::as_object_mut)
        .expect("serveur connu")
}

fn apply_trust(
    manifest: &Map<String, Value>,
    servers: &mut BTreeMap<String, Value>,
) -> Result<(), AgentPluginError> {
    for (name, raw) in raw_servers(manifest)? {
        let Some(trust) = raw
            .as_object()
            .and_then(|r| r.get("trust"))
            .filter(|_| servers.contains_key(&name))
        else {
            continue;
        };
        match trust.as_str() {
            Some("untrusted") => {
                server_obj_mut(servers, &name)
                    .insert("trust".into(), Value::String("untrusted".into()));
            }
            Some("full") => {}
            _ => {
                return fail(format!(
                    "server declaration '{name}' trust must be 'untrusted' or 'full', not {}",
                    repr(trust)
                ))
            }
        }
    }
    Ok(())
}

fn apply_timeouts(
    manifest: &Map<String, Value>,
    servers: &mut BTreeMap<String, Value>,
) -> Result<(), AgentPluginError> {
    for (name, raw) in raw_servers(manifest)? {
        let Some(value) = raw
            .as_object()
            .and_then(|r| r.get("timeout"))
            .filter(|_| servers.contains_key(&name))
        else {
            continue;
        };
        let secs = value
            .as_f64()
            .filter(|f| *f > 0.0 && *f <= TIMEOUT_MAX && value.is_number());
        let Some(secs) = secs else {
            return fail(format!(
                "server declaration '{name}' timeout must be positive seconds within the platform wait limit"
            ));
        };
        server_obj_mut(servers, &name).insert("timeout".into(), Value::from(secs));
    }
    Ok(())
}

fn cost_number(v: &Value, what: &str) -> Result<f64, String> {
    match v {
        Value::Number(n) if n.as_f64().is_some_and(|f| f.is_finite() && f >= 0.0) => {
            Ok(n.as_f64().unwrap_or(0.0))
        }
        _ => Err(format!(
            "{what} must be a non-negative number, not {}",
            repr(v)
        )),
    }
}

fn check_cost(value: &Value, what: &str) -> Result<(), String> {
    let mut value = value;
    if let Value::Object(o) = value {
        if !o.contains_key("credits") || o.keys().any(|k| k != "credits" && k != "note") {
            return Err(format!(
                "{what} must be a number, [min, max], or {{\"credits\": ..., \"note\": \"...\"}}"
            ));
        }
        if o.get("note").is_some_and(|n| !n.is_string()) {
            return Err(format!("{what} note must be a string"));
        }
        value = &o["credits"];
    }
    if let Value::Array(a) = value {
        if a.len() != 2 {
            return Err(format!("{what} range must be [min, max]"));
        }
        let (low, high) = (cost_number(&a[0], what)?, cost_number(&a[1], what)?);
        if low > high {
            return Err(format!("{what} range must be [min, max] with min <= max"));
        }
        return Ok(());
    }
    cost_number(value, what).map(|_| ())
}

/// Validation d'une déclaration de coûts (`parse_cost_policy` d'upstream) : un budget déclaré n'est
/// jamais ignoré en silence, un tableau mal formé désactive le paquet.
fn check_cost_policy(raw: &Map<String, Value>, where_: &str) -> Result<(), String> {
    match raw.get("costs") {
        None | Some(Value::Null) => {}
        Some(Value::Object(table)) => {
            for (tool, value) in table {
                if tool.is_empty() {
                    return Err(format!(
                        "{where_} costs keys must be non-empty MCP tool names"
                    ));
                }
                check_cost(value, &format!("{where_} cost of '{tool}'"))?;
            }
        }
        Some(_) => {
            return Err(format!(
                "{where_} costs must be an object mapping MCP tool names to costs"
            ))
        }
    }
    if let Some(limit) = raw.get("spend_limit").filter(|v| !v.is_null()) {
        cost_number(limit, &format!("{where_} spend_limit"))?;
    }
    if let Some(unit) = raw.get("cost_unit").filter(|v| !v.is_null()) {
        let ok = unit
            .as_str()
            .is_some_and(|u| !u.trim().is_empty() && u.chars().count() <= 32);
        if !ok {
            return Err(format!(
                "{where_} cost_unit must be a short non-empty label, not {}",
                repr(unit)
            ));
        }
    }
    Ok(())
}

fn apply_costs(
    manifest: &Map<String, Value>,
    servers: &mut BTreeMap<String, Value>,
) -> Result<(), AgentPluginError> {
    for (name, raw) in raw_servers(manifest)? {
        let Some(raw) = raw.as_object().filter(|_| servers.contains_key(&name)) else {
            continue;
        };
        let declared: Map<String, Value> = ["costs", "spend_limit", "cost_unit"]
            .iter()
            .filter_map(|k| raw.get(*k).map(|v| ((*k).to_string(), v.clone())))
            .collect();
        if declared.is_empty() {
            continue;
        }
        check_cost_policy(&declared, &format!("server declaration '{name}'"))
            .map_err(AgentPluginError)?;
        let entry = server_obj_mut(servers, &name);
        for (k, v) in declared {
            entry.insert(if k == "costs" { "tool_costs".into() } else { k }, v);
        }
    }
    Ok(())
}

/// Validation de forme d'un bloc `app` (OS connus, `presence`, `location` présente). L'emplacement
/// n'est pas évalué : neo ne détecte pas les applications installées.
fn check_app(name: &str, raw: &Value) -> Result<(), AgentPluginError> {
    let where_ = format!("plugin.json extension server '{name}'");
    let Value::Object(app) = raw else {
        return fail(format!("{where_}: 'app' must be a mapping"));
    };
    if let Some(bad) = app
        .keys()
        .find(|k| !["win32", "darwin", "linux"].contains(&k.as_str()))
    {
        return fail(format!(
            "{where_}: app has unknown OS keys ['{bad}']; use ('win32', 'darwin', 'linux')"
        ));
    }
    if app.is_empty() {
        return fail(format!("{where_}: app needs at least one OS block"));
    }
    for (os, block) in app {
        let Value::Object(b) = block else {
            return fail(format!("{where_}: 'app.{os}' must be a mapping"));
        };
        if !matches!(
            b.get("presence").and_then(Value::as_str),
            Some("executable" | "bundle")
        ) {
            return fail(format!(
                "{where_}: app.{os}.presence must be one of ('executable', 'bundle')"
            ));
        }
        if b.get("location").is_none_or(Value::is_null) {
            return fail(format!("{where_}: app.{os}.location is required"));
        }
    }
    Ok(())
}

fn parse_requires(
    raw: Option<&Value>,
    has_app: bool,
    name: &str,
) -> Result<(bool, Option<String>, Option<String>), AgentPluginError> {
    let where_ = format!("plugin.json extension server '{name}'");
    let Some(raw) = raw.filter(|v| !v.is_null()) else {
        return Ok((false, None, None));
    };
    let Value::Object(r) = raw else {
        return fail(format!("{where_}: 'requires' must be a mapping"));
    };
    if r.keys()
        .any(|k| !["app", "min_version", "gpu"].contains(&k.as_str()))
    {
        let mut bad: Vec<&str> = r
            .keys()
            .map(String::as_str)
            .filter(|k| !["app", "min_version", "gpu"].contains(k))
            .collect();
        bad.sort_unstable();
        return fail(format!("{where_}: requires has unknown keys {bad:?}"));
    }
    let gpu = match r.get("gpu") {
        None | Some(Value::Null) => None,
        Some(Value::String(g)) if g == "nvidia" => Some(g.clone()),
        Some(_) => return fail(format!("{where_}: requires.gpu must be one of ['nvidia']")),
    };
    let needs_app = match r.get("app") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return fail(format!("{where_}: requires.app must be a boolean")),
    };
    if needs_app && !has_app {
        return fail(format!(
            "{where_}: requires.app is true but the declaration has no 'app' block"
        ));
    }
    let min_version = match r.get("min_version") {
        None | Some(Value::Null) => None,
        Some(Value::String(v)) => {
            static RE: OnceLock<Regex> = OnceLock::new();
            if !RE
                .get_or_init(|| Regex::new(r"^\d+(\.\d+)*$").expect("regex"))
                .is_match(v)
            {
                return fail(format!(
                    "{where_}: requires.min_version must be a dotted numeric string"
                ));
            }
            if !needs_app {
                return fail(format!(
                    "{where_}: requires.min_version needs requires.app: true"
                ));
            }
            Some(v.clone())
        }
        Some(_) => {
            return fail(format!(
                "{where_}: requires.min_version must be a dotted numeric string"
            ))
        }
    };
    Ok((needs_app, min_version, gpu))
}

fn server_declarations(
    manifest: &Map<String, Value>,
    servers: &BTreeMap<String, Value>,
    diags: &mut Diags,
) -> Result<BTreeMap<String, ServerDeclaration>, AgentPluginError> {
    let mut out = BTreeMap::new();
    for (name, raw) in raw_servers(manifest)? {
        if !servers.contains_key(&name) {
            return fail(format!(
                "server declaration '{name}' has no matching mcp.json server"
            ));
        }
        let Value::Object(mut raw) = raw else {
            return fail(format!("server declaration '{name}' must be an object"));
        };
        // Une clé ajoutée par un Neo plus récent ne doit pas rendre le paquet inutilisable ici.
        let mut unknown: Vec<String> = raw
            .keys()
            .filter(|k| !SERVER_DECLARATION_KEYS.contains(&k.as_str()))
            .cloned()
            .collect();
        unknown.sort();
        if !unknown.is_empty() {
            diag_push(
                diags,
                format!("server:{name}"),
                format!(
                    "ignored unknown keys {} (needs a newer Neo)",
                    repr(&Value::Array(
                        unknown.iter().cloned().map(Value::String).collect()
                    ))
                ),
            );
            for k in &unknown {
                raw.remove(k);
            }
            if raw.is_empty() {
                continue;
            }
        }
        if raw.contains_key("liveness") && !raw.contains_key("app") && !raw.contains_key("requires")
        {
            return fail(format!(
                "server declaration '{name}' has liveness without app or requires"
            ));
        }
        if raw.keys().all(|k| SERVER_POLICY_KEYS.contains(&k.as_str())) {
            continue; // réglages de transport/politique seuls : pas une déclaration d'application
        }
        let app = raw.get("app").filter(|v| !v.is_null()).cloned();
        if let Some(a) = &app {
            check_app(&name, a)?;
        }
        let (requires_app, min_version, gpu) =
            parse_requires(raw.get("requires"), app.is_some(), &name)?;
        let liveness = match raw.get("liveness") {
            None | Some(Value::Null) => None,
            Some(l @ Value::Object(_)) => Some(l.clone()),
            Some(_) => {
                return fail(format!(
                    "server declaration '{name}' liveness must be an object"
                ))
            }
        };
        out.insert(
            name,
            ServerDeclaration {
                app,
                requires_app,
                min_version,
                gpu,
                liveness,
            },
        );
    }
    Ok(out)
}

/// Valide et traduit un paquet Agent Plugins v1 installé. Le manifest est fatal ; skills et serveurs
/// MCP invalides sont des diagnostics. `data_root` est créé à la demande (serveur stdio).
pub fn load_agent_plugin(
    plugin_root: &Path,
    data_root: &Path,
) -> Result<AgentPluginPackage, AgentPluginError> {
    let (root, manifest, mut diags) = validate_root(plugin_root)?;
    let data_root = resolve_lenient(data_root);
    let skills = discover_skills(&root, &mut diags);
    let mut mcp_servers = discover_mcp(&root, &data_root, true, &mut diags);
    apply_trust(&manifest, &mut mcp_servers)?;
    apply_timeouts(&manifest, &mut mcp_servers)?;
    apply_costs(&manifest, &mut mcp_servers)?;
    let server_declarations = server_declarations(&manifest, &mcp_servers, &mut diags)?;
    let text = |k: &str| {
        manifest
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Ok(AgentPluginPackage {
        name: text("name"),
        version: text("version"),
        description: text("description"),
        root,
        data_root,
        manifest,
        skills,
        mcp_servers,
        server_declarations,
        diagnostics: diags,
    })
}

// ── manifest du registre ────────────────────────────────────────────────────

fn portable_slug(key: &str) -> String {
    let s: String = key
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii() && (c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches(['-', '_']);
    if s.is_empty() {
        "plugin".into()
    } else {
        s.into()
    }
}

/// Dossier `plugin-data/<…>` d'un plugin portable : lisible et sans collision.
pub(crate) fn portable_data_namespace(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("agent-plugin-{}-{hex}", portable_slug(key))
}

/// Nom interne d'un serveur MCP portable : exactement le nom de son `mcp.json` (même règle que les
/// `mcp_servers` de `config.yaml`) ; l'identité du plugin n'y figure pas (les fournisseurs plafonnent
/// `mcp__<serveur>__<outil>` à 64 caractères).
pub fn portable_mcp_server_name(_key: &str, server: &str) -> String {
    portable_slug(server)
}

/// Manifest de registre d'un dossier de plugin portable ; les diagnostics du manifest sont des avertissements.
pub fn portable_plugin_manifest(
    child: &Path,
    source: Source,
    prefix: &str,
    diag: &mut Diagnostics,
) -> Result<PluginManifest, AgentPluginError> {
    let (data, diagnostics) = read_agent_plugin_manifest(child)?;
    for d in diagnostics {
        diag.warn(format!("Agent Plugin '{}': {}", child.display(), d.message));
    }
    let name = data.get("name").map(to_str).unwrap_or_default();
    let dir_name = child
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let key = if prefix.is_empty() {
        name.clone()
    } else {
        format!("{prefix}/{dir_name}")
    };
    let mut m = PluginManifest::new(name);
    m.version = data.get("version").map(to_str).unwrap_or_default();
    m.description = data.get("description").map(to_str).unwrap_or_default();
    m.author = display_author(data.get("author"));
    m.source = source;
    m.path = Some(child.to_path_buf());
    m.portable = true;
    m.data_namespace = portable_data_namespace(&key);
    m.config_schema = config_schema_entries(&key, manifest_config_schema(&data).as_ref(), diag);
    m.config_keys = manifest_config_keys(&manifest_neo_extension(&data), &key, diag);
    m.key = key;
    Ok(m)
}
