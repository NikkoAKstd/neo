//! Modèle et lecture du manifest `plugin.yaml` (v1/v2). Un champ invalide avertit et dégrade, il
//! n'empêche jamais la lecture (règle « warn, never fail » d'upstream).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::capabilities::parse_declared_capabilities;
use crate::diag::{Diagnostics, Level};
use crate::pyval::{repr, to_int, to_str, truthy, type_name};

/// Version de manifest la plus haute comprise (v1 reste supporté indéfiniment).
pub const SUPPORTED_MANIFEST_VERSION: i64 = 2;

pub const VALID_PLUGIN_KINDS: [&str; 5] = [
    "standalone",
    "backend",
    "exclusive",
    "platform",
    "model-provider",
];

const KNOWN_MANIFEST_FIELDS: [&str; 35] = [
    "name",
    "version",
    "description",
    "author",
    "requires_env",
    "provides_tools",
    "provides_hooks",
    "kind",
    "hooks",
    "label",
    "optional_env",
    "platforms",
    "external_dependencies",
    "pip_dependencies",
    "provides_browser_providers",
    "provides_web_providers",
    "manifest_version",
    "api_version",
    "requires_plugins",
    "python_dependencies",
    "config_schema",
    "license",
    "homepage",
    "tags",
    "capabilities",
    "emits",
    "listens",
    "neo",
    "depends",
    "requires_neo",
    "python_runtime",
    "provides_locales",
    "requires_auth",
    "oauth",
    "config_keys",
];

/// Types de `config_schema` connus. `secret` vit dans `.env` ; une copie dans `config.yaml` n'est
/// qu'une chaîne égarée.
pub(crate) const CONFIG_SCHEMA_TYPES: [&str; 13] = [
    "str", "string", "int", "integer", "float", "number", "bool", "boolean", "list", "array",
    "dict", "object", "secret",
];

/// D'où vient un plugin (du plus faible au plus fort : bundled, user, project).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Bundled,
    User,
    Project,
    Entrypoint,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Bundled => "bundled",
            Source::User => "user",
            Source::Project => "project",
            Source::Entrypoint => "entrypoint",
        }
    }
}

/// Genre de plugin. `Platform` (passerelle de messagerie) est reconnu mais jamais chargé :
/// la passerelle n'existe pas dans neo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum Kind {
    #[default]
    #[serde(rename = "standalone")]
    Standalone,
    #[serde(rename = "backend")]
    Backend,
    #[serde(rename = "exclusive")]
    Exclusive,
    #[serde(rename = "platform")]
    Platform,
    #[serde(rename = "model-provider")]
    ModelProvider,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Standalone => "standalone",
            Kind::Backend => "backend",
            Kind::Exclusive => "exclusive",
            Kind::Platform => "platform",
            Kind::ModelProvider => "model-provider",
        }
    }
    fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "standalone" => Kind::Standalone,
            "backend" => Kind::Backend,
            "exclusive" => Kind::Exclusive,
            "platform" => Kind::Platform,
            "model-provider" => Kind::ModelProvider,
            _ => return None,
        })
    }
}

/// Dépendance consultative `requires_plugins` (`{id, version_range}` ou simple id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dependency {
    pub id: String,
    pub version_range: Option<String>,
}

/// Représentation lue d'un `plugin.yaml` (ou d'un `plugin.json` portable).
#[derive(Debug, Clone, Serialize)]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub requires_env: Vec<Value>,
    pub provides_tools: Vec<String>,
    pub provides_hooks: Vec<String>,
    pub source: Source,
    pub path: Option<PathBuf>,
    pub kind: Kind,
    /// Valeur brute de `kind:` dans le manifest (absente : `None`), avant normalisation : le statut
    /// « actif par défaut » d'un fournisseur de modèles dépend de l'écriture exacte.
    pub kind_declared: Option<String>,
    /// Clé de registre issue du chemin, utilisée par `plugins.enabled/disabled` :
    /// `disk-cleanup` (plat) ou `image_gen/openai` (catégorie). Vide : le nom.
    pub key: String,
    pub requires_neo: String,
    pub portable: bool,
    /// `plugin-data/<data_namespace>` d'un plugin portable.
    pub data_namespace: String,
    /// Capacités déclarées (ids connus) : consentement, pas autorisation.
    pub capabilities: Vec<String>,
    pub manifest_version: i64,
    pub api_version: Option<i64>,
    pub requires_plugins: Vec<Dependency>,
    /// Déclarées, validées, jamais installées automatiquement.
    pub python_dependencies: Vec<String>,
    pub config_schema: Map<String, Value>,
    pub license: String,
    pub homepage: String,
    pub tags: Vec<String>,
    pub emits: Vec<String>,
    pub listens: Vec<String>,
    pub provides_locales: Vec<String>,
    pub locale_metadata: Map<String, Value>,
    /// Chemins pointés (≥ 2 segments) de sections de `config.yaml` que le plugin lit.
    pub config_keys: Vec<String>,
}

impl PluginManifest {
    /// Manifest minimal (utile aux tests et aux sources sans fichier).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: String::new(),
            description: String::new(),
            author: String::new(),
            requires_env: Vec::new(),
            provides_tools: Vec::new(),
            provides_hooks: Vec::new(),
            source: Source::User,
            path: None,
            kind: Kind::Standalone,
            kind_declared: None,
            key: String::new(),
            requires_neo: String::new(),
            portable: false,
            data_namespace: String::new(),
            capabilities: Vec::new(),
            manifest_version: 1,
            api_version: None,
            requires_plugins: Vec::new(),
            python_dependencies: Vec::new(),
            config_schema: Map::new(),
            license: String::new(),
            homepage: String::new(),
            tags: Vec::new(),
            emits: Vec::new(),
            listens: Vec::new(),
            provides_locales: Vec::new(),
            locale_metadata: Map::new(),
            config_keys: Vec::new(),
        }
    }
}

/// Identifiant de registre : la clé issue du chemin, sinon le nom.
pub fn manifest_key(m: &PluginManifest) -> &str {
    if m.key.is_empty() {
        &m.name
    } else {
        &m.key
    }
}

// ── aides de lecture tolérante ──────────────────────────────────────────────

/// `data[field]` quand il est absent ou du bon type ; avertit et rend `None` sinon.
pub(crate) fn field_of_type<'a>(
    data: &'a Map<String, Value>,
    key: &str,
    field: &str,
    ok: fn(&Value) -> bool,
    what: &str,
    diag: &mut Diagnostics,
) -> Option<&'a Value> {
    match data.get(field) {
        None | Some(Value::Null) => None,
        Some(v) if ok(v) => Some(v),
        Some(_) => {
            diag.warn(format!("Plugin {key}: {field} must be {what}; ignoring"));
            None
        }
    }
}

fn is_array(v: &Value) -> bool {
    v.is_array()
}
fn is_object(v: &Value) -> bool {
    v.is_object()
}

/// Convertit chaque élément de la liste `field` ; un élément refusé avertit et est sauté.
fn manifest_list<T>(
    data: &Map<String, Value>,
    key: &str,
    field: &str,
    what: &str,
    coerce: impl Fn(&Value) -> Option<T>,
    warn: &str,
    diag: &mut Diagnostics,
) -> Vec<T> {
    let mut out = Vec::new();
    if let Some(Value::Array(items)) = field_of_type(data, key, field, is_array, what, diag) {
        for item in items {
            match coerce(item) {
                Some(c) => out.push(c),
                None => diag.warn(warn.replacen("{key}", key, 1).replacen(
                    "{item}",
                    &repr(item),
                    1,
                )),
            }
        }
    }
    out
}

fn config_key_path(item: &Value) -> Option<String> {
    let s = item.as_str()?;
    let parts: Vec<&str> = s.trim().split('.').collect();
    (parts.len() >= 2 && parts.iter().all(|p| !p.is_empty())).then(|| parts.join("."))
}

/// `config_keys` validés d'un manifest ; une entrée mal formée avertit et est sautée.
pub(crate) fn manifest_config_keys(
    data: &Map<String, Value>,
    key: &str,
    diag: &mut Diagnostics,
) -> Vec<String> {
    manifest_list(
        data, key, "config_keys", "a list of dotted config paths", config_key_path,
        "Plugin {key}: config_keys entry {item} must be a dotted path at least two levels deep; skipping",
        diag,
    )
}

fn dependency_entry(item: &Value) -> Option<Dependency> {
    match item {
        Value::String(s) => Some(Dependency {
            id: s.clone(),
            version_range: None,
        }),
        Value::Object(o) => {
            let id = o.get("id")?.as_str().filter(|s| !s.is_empty())?;
            let version_range = match o.get("version_range") {
                None | Some(Value::Null) => None,
                Some(v) => Some(to_str(v)),
            };
            Some(Dependency {
                id: id.to_string(),
                version_range,
            })
        }
        _ => None,
    }
}

/// `config_schema` (clé -> {type?, default?, description?, …}) ne gardant que les entrées-mappings.
/// Partagé par `plugin.yaml` et `plugin.json`.
pub(crate) fn config_schema_entries(
    key: &str,
    raw: Option<&Value>,
    diag: &mut Diagnostics,
) -> Map<String, Value> {
    let mut schema = Map::new();
    let Some(Value::Object(raw)) = raw else {
        return schema;
    };
    for (skey, spec) in raw {
        let Value::Object(spec_map) = spec else {
            diag.warn(format!(
                "Plugin {key}: config_schema entry '{skey}' must be a mapping (e.g. {{type: str}}); skipping"
            ));
            continue;
        };
        if let Some(stype) = spec_map.get("type").filter(|t| !t.is_null()) {
            if !CONFIG_SCHEMA_TYPES.contains(&to_str(stype).to_lowercase().as_str()) {
                diag.warn(format!(
                    "Plugin {key}: config_schema key '{skey}' declares unknown type {} (known: {}); \
                     type check will be skipped for it",
                    repr(stype),
                    CONFIG_SCHEMA_TYPES.iter().collect::<BTreeSet<_>>().into_iter().copied().collect::<Vec<_>>().join(", ")
                ));
            }
        }
        schema.insert(skey.clone(), spec.clone());
    }
    schema
}

/// Avertissements actionnables « réglages vs `config_schema` » (jamais bloquants).
pub fn validate_config_schema(plugin_id: &str, schema: &Value, settings: &Value) -> Vec<String> {
    let (Value::Object(schema), Value::Object(settings)) = (schema, settings) else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (skey, spec) in schema {
        let Value::Object(spec) = spec else { continue };
        let Some(value) = settings.get(skey) else {
            if spec.get("required").is_some_and(truthy) && !spec.contains_key("default") {
                warnings.push(format!(
                    "plugins.entries.{plugin_id}.settings.{skey} is required by the plugin's config_schema but is not set"
                ));
            }
            continue;
        };
        let Some(stype) = spec.get("type").filter(|t| truthy(t)) else {
            continue;
        };
        let stype_s = to_str(stype);
        let matches = match stype_s.to_lowercase().as_str() {
            "str" | "string" | "secret" => value.is_string(),
            "int" | "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
            "float" | "number" => value.is_number(),
            "bool" | "boolean" => value.is_boolean(),
            "list" | "array" => value.is_array(),
            "dict" | "object" => value.is_object(),
            _ => continue, // type inconnu : vérification sautée
        };
        if !matches {
            warnings.push(format!(
                "plugins.entries.{plugin_id}.settings.{skey} should be {stype_s} (got {})",
                type_name(value)
            ));
        }
    }
    warnings
}

// ── provides_locales ────────────────────────────────────────────────────────

fn language_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z]{2,3}(-[a-z0-9]{2,8})*$").expect("regex"))
}

fn normalize_language_id(v: &Value) -> String {
    v.as_str()
        .map(|s| s.trim().to_lowercase().replace('_', "-"))
        .unwrap_or_default()
}

fn parse_provides_locales(
    raw: Option<&Value>,
    key: &str,
    diag: &mut Diagnostics,
) -> (Vec<String>, Map<String, Value>) {
    let mut ids: Vec<String> = Vec::new();
    let mut meta = Map::new();
    let Some(raw) = raw.filter(|v| !v.is_null()) else {
        return (ids, meta);
    };
    let items: Vec<Value> = match raw {
        Value::String(_) | Value::Object(_) => vec![raw.clone()],
        Value::Array(a) => a.clone(),
        other => {
            diag.warn(format!(
                "Plugin {key}: provides_locales must be a list of language ids, got {}",
                type_name(other)
            ));
            return (ids, meta);
        }
    };
    for item in &items {
        let mut entry = Map::new();
        let lang = if let Value::Object(o) = item {
            if let Some(e) = o
                .get("endonym")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|e| !e.is_empty())
            {
                entry.insert("endonym".into(), Value::String(e.into()));
            }
            if let Some(r) = o.get("rtl") {
                entry.insert("rtl".into(), Value::Bool(truthy(r)));
            }
            normalize_language_id(o.get("id").unwrap_or(&Value::Null))
        } else {
            normalize_language_id(item)
        };
        if !language_id_re().is_match(&lang) {
            diag.warn(format!(
                "Plugin {key}: ignoring invalid provides_locales entry {}",
                repr(item)
            ));
            continue;
        }
        if ids.contains(&lang) {
            diag.warn(format!(
                "Plugin {key}: duplicate provides_locales entry '{lang}'"
            ));
            continue;
        }
        if !entry.is_empty() {
            meta.insert(lang.clone(), Value::Object(entry));
        }
        ids.push(lang);
    }
    (ids, meta)
}

// ── kind ────────────────────────────────────────────────────────────────────

/// Genre impliqué par des marqueurs du source (lecture de texte, rien n'est exécuté) : fournisseur de
/// mémoire, de planificateur cron ou de « computer use » -> `exclusive` ; `register_provider` +
/// `ProviderProfile` -> `model-provider`. Ces genres ont leur propre découverte.
fn detect_kind_from_source(src: &str) -> Option<Kind> {
    const EXCLUSIVE: [&str; 6] = [
        "register_memory_provider",
        "MemoryProvider",
        "register_cron_scheduler",
        "CronScheduler",
        "register_computer_use_provider",
        "ComputerUseProvider",
    ];
    if EXCLUSIVE.iter().any(|m| src.contains(m)) {
        Some(Kind::Exclusive)
    } else if src.contains("register_provider") && src.contains("ProviderProfile") {
        Some(Kind::ModelProvider)
    } else {
        None
    }
}

fn read_head(path: &Path, limit_chars: usize) -> String {
    let Ok(bytes) = fs::read(path) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    text.trim_start_matches('\u{feff}')
        .chars()
        .take(limit_chars)
        .collect()
}

fn manifest_kind(
    data: &Map<String, Value>,
    key: &str,
    plugin_dir: &Path,
    diag: &mut Diagnostics,
) -> Kind {
    let raw = data.get("kind");
    let mut kind = match raw {
        Some(Value::String(s)) => match Kind::parse(s.trim().to_lowercase().as_str()) {
            Some(k) => k,
            None => {
                diag.warn(format!(
                    "Plugin {key}: unknown kind '{s}' (valid: {}); treating as 'standalone'",
                    sorted_kinds()
                ));
                Kind::Standalone
            }
        },
        Some(other) if !other.is_null() => {
            diag.warn(format!(
                "Plugin {key}: unknown kind {} (valid: {}); treating as 'standalone'",
                repr(other),
                sorted_kinds()
            ));
            Kind::Standalone
        }
        _ => Kind::Standalone,
    };
    let init = plugin_dir.join("__init__.py");
    if kind == Kind::Standalone && !data.contains_key("kind") && init.exists() {
        if let Some(detected) = detect_kind_from_source(&read_head(&init, 8192)) {
            kind = detected;
            diag.debug(format!(
                "Plugin {key}: detected {}, treating as kind='{}'",
                detected.as_str(),
                detected.as_str()
            ));
        }
    }
    kind
}

fn sorted_kinds() -> String {
    let mut k = VALID_PLUGIN_KINDS;
    k.sort_unstable();
    k.join(", ")
}

// ── manifest v2 ─────────────────────────────────────────────────────────────

struct V2Fields {
    manifest_version: i64,
    api_version: Option<i64>,
    requires_plugins: Vec<Dependency>,
    python_dependencies: Vec<String>,
    config_schema: Map<String, Value>,
    license: String,
    homepage: String,
    tags: Vec<String>,
    config_keys: Vec<String>,
}

fn parse_v2_fields(data: &Map<String, Value>, key: &str, diag: &mut Diagnostics) -> V2Fields {
    let mv_raw = data
        .get("manifest_version")
        .cloned()
        .unwrap_or(Value::from(1));
    let mv = to_int(&mv_raw).unwrap_or_else(|| {
        diag.warn(format!(
            "Plugin {key}: manifest_version {} is not an integer; treating as 1",
            repr(&mv_raw)
        ));
        1
    });
    if mv > SUPPORTED_MANIFEST_VERSION {
        diag.warn(format!(
            "Plugin {key}: manifest_version {mv} is newer than this Neo supports ({SUPPORTED_MANIFEST_VERSION}); \
             loading anyway and ignoring unknown fields"
        ));
    }
    let api_version = match data.get("api_version") {
        None | Some(Value::Null) => None,
        Some(raw) => to_int(raw).or_else(|| {
            diag.warn(format!(
                "Plugin {key}: api_version {} is not an integer; ignoring",
                repr(raw)
            ));
            None
        }),
    };
    let requires_plugins = manifest_list(
        data, key, "requires_plugins", "a list", dependency_entry,
        "Plugin {key}: requires_plugins entry {item} must be a plugin id string or a {id, version_range} mapping; skipping",
        diag,
    );
    let python_dependencies = manifest_list(
        data, key, "python_dependencies", "a list of requirement strings",
        |i| i.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from),
        "Plugin {key}: python_dependencies entry {item} must be a non-empty requirement string; skipping",
        diag,
    );
    let schema_raw = field_of_type(data, key, "config_schema", is_object, "a mapping", diag);
    let config_schema = config_schema_entries(key, schema_raw, diag);
    let tags = field_of_type(data, key, "tags", is_array, "a list", diag)
        .and_then(Value::as_array)
        .map(|a| a.iter().map(to_str).collect())
        .unwrap_or_default();
    let config_keys = manifest_config_keys(data, key, diag);
    let known: BTreeSet<&str> = KNOWN_MANIFEST_FIELDS.iter().copied().collect();
    let unknown: Vec<&str> = {
        let mut u: Vec<&str> = data
            .keys()
            .map(String::as_str)
            .filter(|k| !known.contains(k))
            .collect();
        u.sort_unstable();
        u
    };
    if !unknown.is_empty() {
        let level = if mv >= 2 {
            Level::Warning
        } else {
            Level::Debug
        };
        diag.push(level, format!(
            "Plugin {key}: unknown manifest field(s) ignored: {} (newer manifest schema or typo; plugin still loads)",
            unknown.join(", ")
        ));
    }
    V2Fields {
        manifest_version: mv,
        api_version,
        requires_plugins,
        python_dependencies,
        config_schema,
        license: data
            .get("license")
            .filter(|v| truthy(v))
            .map(to_str)
            .unwrap_or_default(),
        homepage: data
            .get("homepage")
            .filter(|v| truthy(v))
            .map(to_str)
            .unwrap_or_default(),
        tags,
        config_keys,
    }
}

/// Auteur affichable : chaîne telle quelle, ou `name, email, url` d'un mapping.
pub(crate) fn display_author(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::Object(o)) => ["name", "email", "url"]
            .iter()
            .filter_map(|f| o.get(*f).filter(|v| truthy(v)).map(to_str))
            .collect::<Vec<_>>()
            .join(", "),
        Some(other) => to_str(other),
    }
}

fn string_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().map(to_str).collect(),
        _ => Vec::new(),
    }
}

// ── lecture ─────────────────────────────────────────────────────────────────

/// Lit un `plugin.yaml` ; `None` (avec avertissement) si le fichier est illisible ou n'est pas un mapping.
pub fn parse_manifest_file(
    manifest_file: &Path,
    plugin_dir: &Path,
    source: Source,
    prefix: &str,
    diag: &mut Diagnostics,
) -> Option<PluginManifest> {
    match fs::read(manifest_file)
        .map_err(|e| e.to_string())
        .and_then(|b| String::from_utf8(b).map_err(|e| format!("not valid UTF-8: {e}")))
    {
        Ok(text) => parse_manifest_text(&text, manifest_file, plugin_dir, source, prefix, diag),
        Err(e) => {
            diag.warn(format!("Failed to parse {}: {e}", manifest_file.display()));
            None
        }
    }
}

/// Comme [`parse_manifest_file`], sur le texte déjà lu (`manifest_file` ne sert qu'aux messages).
pub fn parse_manifest_text(
    text: &str,
    manifest_file: &Path,
    plugin_dir: &Path,
    source: Source,
    prefix: &str,
    diag: &mut Diagnostics,
) -> Option<PluginManifest> {
    let text = text.trim_start_matches('\u{feff}');
    let value: Value = match serde_saphyr::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            diag.warn(format!("Failed to parse {}: {e}", manifest_file.display()));
            return None;
        }
    };
    let data = match value {
        Value::Object(o) => o,
        v if !truthy(&v) => Map::new(),
        other => {
            diag.warn(format!(
                "Failed to parse {}: top level must be a mapping, got {} (#14066)",
                manifest_file.display(),
                type_name(&other)
            ));
            return None;
        }
    };
    let dir_name = plugin_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match data.get("name") {
        None | Some(Value::Null) => dir_name.clone(),
        Some(Value::String(s)) => s.clone(),
        Some(other) if other.is_number() || other.is_boolean() => to_str(other),
        Some(other) => {
            diag.warn(format!(
                "Failed to parse {}: name must be a string, got {}",
                manifest_file.display(),
                type_name(other)
            ));
            return None;
        }
    };
    let key = if prefix.is_empty() {
        name.clone()
    } else {
        format!("{prefix}/{dir_name}")
    };
    let kind = manifest_kind(&data, &key, plugin_dir, diag);
    let (provides_locales, locale_metadata) =
        parse_provides_locales(data.get("provides_locales"), &key, diag);
    let capabilities = parse_declared_capabilities(data.get("capabilities"), &name, diag);
    let v2 = parse_v2_fields(&data, &key, diag);
    let hooks = if data.contains_key("provides_hooks") {
        data.get("provides_hooks")
    } else {
        data.get("hooks")
    };
    Some(PluginManifest {
        version: data.get("version").map(to_str).unwrap_or_default(),
        description: data.get("description").map(to_str).unwrap_or_default(),
        author: display_author(data.get("author")),
        requires_env: data
            .get("requires_env")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        provides_tools: string_list(data.get("provides_tools")),
        provides_hooks: string_list(hooks),
        source,
        path: Some(plugin_dir.to_path_buf()),
        kind,
        kind_declared: data.get("kind").filter(|v| !v.is_null()).map(to_str),
        key,
        requires_neo: data
            .get("requires_neo")
            .filter(|v| truthy(v))
            .map(to_str)
            .unwrap_or_default()
            .trim()
            .to_string(),
        portable: false,
        data_namespace: String::new(),
        capabilities,
        manifest_version: v2.manifest_version,
        api_version: v2.api_version,
        requires_plugins: v2.requires_plugins,
        python_dependencies: v2.python_dependencies,
        config_schema: v2.config_schema,
        license: v2.license,
        homepage: v2.homepage,
        tags: v2.tags,
        emits: string_list(data.get("emits")),
        listens: string_list(data.get("listens")),
        provides_locales,
        locale_metadata,
        config_keys: v2.config_keys,
        name,
    })
}
