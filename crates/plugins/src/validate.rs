//! `neo plugins validate` : contrôles d'admission STATIQUES d'un dossier de plugin.
//!
//! Écarts avec upstream, qui exécute aussi le plugin : pas de sonde de capacités (import et `register(ctx)`
//! d'un plugin Python dans un processus isolé), pas de lint de surface bureau, de remplacement du cœur ou
//! d'imports privés (spécifiques à Python et à Electron). Le scan de sécurité est à part ([`crate::scan`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::jsonout::to_python_json;
use crate::manifest::CONFIG_SCHEMA_TYPES;
use crate::portable::{load_agent_plugin, manifest_config_schema};
use crate::pyval::{repr, to_str, truthy};
use crate::version::{comparator_re, requires_neo_error, version_tuple};

#[derive(Debug, Clone, Default)]
pub struct ValidationReport {
    /// `(nom, ok, détail)`.
    pub checks: Vec<(String, bool, String)>,
    pub warnings: Vec<String>,
    /// Audit d'hôte hors-processus d'upstream : sans objet ici (toujours `None`).
    pub isolation: Option<Value>,
}

#[derive(Serialize)]
struct CheckJson<'a> {
    name: &'a str,
    ok: bool,
    detail: &'a str,
}

#[derive(Serialize)]
struct ReportJson<'a> {
    ok: bool,
    checks: Vec<CheckJson<'a>>,
    warnings: &'a [String],
    isolation: &'a Option<Value>,
}

impl ValidationReport {
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.1)
    }
    pub fn exit_code(&self) -> i32 {
        i32::from(!self.ok())
    }
    pub fn failures(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| !c.1)
            .map(|c| {
                if c.2.is_empty() {
                    c.0.clone()
                } else {
                    c.2.clone()
                }
            })
            .collect()
    }
    fn add(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        self.checks.push((name.into(), ok, detail.into()));
    }
    fn warn(&mut self, m: impl Into<String>) {
        self.warnings.push(m.into());
    }
    /// Le contrat `{ok, checks:[{name, ok, detail}], warnings, isolation}` comme valeur.
    pub fn to_json(&self) -> Value {
        json!({
            "ok": self.ok(),
            "checks": self.checks.iter().map(|(n, ok, d)| json!({"name": n, "ok": ok, "detail": d})).collect::<Vec<_>>(),
            "warnings": self.warnings,
            "isolation": self.isolation,
        })
    }
    /// Le même contrat, champs dans l'ordre d'upstream et mise en forme de `json.dumps(indent=2)`.
    pub fn to_json_text(&self) -> String {
        to_python_json(&ReportJson {
            ok: self.ok(),
            checks: self
                .checks
                .iter()
                .map(|(n, ok, d)| CheckJson {
                    name: n,
                    ok: *ok,
                    detail: d,
                })
                .collect(),
            warnings: &self.warnings,
            isolation: &self.isolation,
        })
    }
}

fn upper_snake(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z][A-Z0-9_]*$").expect("regex"))
        .is_match(s)
}

/// Validation STRICTE de `requires_neo` : contrairement au gate de chargement (permissif), une
/// clause illisible échoue l'admission, pour qu'une faute de frappe ne bloque rien en silence.
fn requires_neo_spec_valid(spec: &str) -> bool {
    spec.split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .all(|clause| {
            let target = comparator_re()
                .captures(clause)
                .map(|c| c[2].to_string())
                .unwrap_or_else(|| clause.to_string());
            version_tuple(&target).is_some()
        })
}

fn check_manifest_fields(r: &mut ValidationReport, m: &Value) {
    let missing: Vec<&str> = ["name", "version", "description"]
        .into_iter()
        .filter(|f| !m.get(f).is_some_and(truthy))
        .collect();
    if missing.is_empty() {
        r.add(
            "manifest fields",
            true,
            "name, version, description present",
        );
    } else {
        r.add(
            "manifest fields",
            false,
            format!(
                "plugin.yaml missing required field(s): {}",
                missing.join(", ")
            ),
        );
    }
}

fn check_requires_neo(r: &mut ValidationReport, m: &Value, current: &str) {
    let spec = m
        .get("requires_neo")
        .filter(|v| truthy(v))
        .map(to_str)
        .unwrap_or_default();
    let spec = spec.trim();
    if spec.is_empty() {
        r.add("requires_neo", true, "not declared");
    } else if requires_neo_spec_valid(spec) {
        r.add(
            "requires_neo",
            true,
            format!("spec {} parses", repr(&Value::String(spec.into()))),
        );
        if let Some(why) = requires_neo_error(spec, current) {
            r.warn(why);
        }
    } else {
        r.add(
            "requires_neo",
            false,
            format!("requires_neo spec {} does not parse (expected e.g. \">=0.19\" or \">=0.19, <1.0\")", repr(&Value::String(spec.into()))),
        );
    }
}

fn check_config_spec(r: &mut ValidationReport, raw: Option<&Value>) {
    let empty = raw.is_none_or(|v| {
        v.is_null()
            || v.as_array().is_some_and(Vec::is_empty)
            || v.as_object().is_some_and(|o| o.is_empty())
    });
    if empty {
        r.add("config schema", true, "not declared");
        return;
    }
    let mut problems: Vec<String> = Vec::new();
    match raw {
        Some(Value::Object(schema)) => {
            for (k, spec) in schema {
                let Value::Object(spec) = spec else {
                    problems.push(format!(
                        "config_schema.{k}: must be a mapping (e.g. {{type: str}})"
                    ));
                    continue;
                };
                if let Some(t) = spec.get("type").filter(|t| !t.is_null()) {
                    if !CONFIG_SCHEMA_TYPES.contains(&to_str(t).to_lowercase().as_str()) {
                        let mut types = CONFIG_SCHEMA_TYPES;
                        types.sort_unstable();
                        problems.push(format!(
                            "config_schema.{k}: type must be one of {}",
                            types.join("/")
                        ));
                    }
                }
                if spec
                    .get("required")
                    .is_some_and(|v| !v.is_null() && !v.is_boolean())
                {
                    problems.push(format!("config_schema.{k}: required must be a boolean"));
                }
            }
        }
        _ => problems.push("config_schema: must be a mapping of key -> spec".into()),
    }
    if problems.is_empty() {
        r.add("config schema", true, "shape valid");
    } else {
        r.add("config schema", false, problems.join("; "));
    }
}

fn check_requires_env(r: &mut ValidationReport, m: &Value) {
    let raw = m
        .get("requires_env")
        .filter(|v| truthy(v))
        .cloned()
        .unwrap_or(Value::Array(vec![]));
    let mut problems: Vec<String> = Vec::new();
    let items = match &raw {
        Value::Array(a) => a.clone(),
        _ => {
            problems.push("requires_env: must be a list".into());
            Vec::new()
        }
    };
    for (i, e) in items.iter().enumerate() {
        let name = match e {
            Value::String(s) => s.clone(),
            Value::Object(o) => o
                .get("name")
                .filter(|v| truthy(v))
                .map(to_str)
                .unwrap_or_default(),
            _ => {
                problems.push(format!("requires_env[{i}]: must be a string or mapping"));
                continue;
            }
        };
        if !upper_snake(&name) {
            problems.push(format!(
                "requires_env[{i}]: {} is not UPPER_SNAKE_CASE",
                repr(&Value::String(name))
            ));
        }
    }
    if problems.is_empty() {
        r.add("requires_env", true, "all entries UPPER_SNAKE");
    } else {
        r.add("requires_env", false, problems.join("; "));
    }
}

fn check_oauth(r: &mut ValidationReport, m: &Value) {
    if m.get("oauth")
        .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
    {
        r.add("oauth", true, "not declared");
    } else {
        r.add(
            "oauth",
            true,
            "declared (not evaluated: plugin OAuth is not supported by neo)",
        );
        r.warn("oauth: declared by the manifest but plugin OAuth clients are not supported by neo; the block is ignored");
    }
}

/// Un `plugin.yaml` sans rien à côté que Neo sache charger s'installe « avec succès » et ne fait
/// rien. Au format d'upstream (`__init__.py`, `desktop/plugin.js`, `plugin.json`, langue) s'ajoutent
/// les charges utiles propres à neo : `skills/` et `mcp_servers` du manifest.
fn check_loadable(r: &mut ValidationReport, dir: &Path, m: &Value) {
    let mut present: Vec<String> = ["__init__.py", "desktop/plugin.js", "plugin.json"]
        .into_iter()
        .filter(|rel| dir.join(rel).is_file())
        .map(String::from)
        .collect();
    if m.get("provides_locales").is_some_and(truthy) && dir.join("locales").is_dir() {
        present.push("locales/ (language pack)".into());
    }
    if dir.join("skills").is_dir() {
        present.push("skills/ (skills)".into());
    }
    if m.get("mcp_servers")
        .and_then(Value::as_object)
        .is_some_and(|o| !o.is_empty())
    {
        present.push("mcp_servers (MCP servers)".into());
    }
    if m.get("mod")
        .and_then(Value::as_object)
        .is_some_and(|o| !o.is_empty())
    {
        present.push("mod (interface mod: theme, status line, toasts)".into());
    }
    if present.is_empty() {
        r.add(
            "loadable",
            false,
            "nothing to load: no __init__.py, desktop/plugin.js, plugin.json, skills/, mcp_servers, mod or provides_locales + locales/ beside plugin.yaml",
        );
    } else {
        r.add("loadable", true, format!("entry: {}", present.join(", ")));
    }
}

fn requirement_ok(req: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*\s*(\[[A-Za-z0-9._,\s-]*\])?\s*(@\s*\S+|([<>=!~]=?\s*[^\s,;]+(\s*,\s*[<>=!~]=?\s*[^\s,;]+)*)?)\s*(;.*)?$").expect("regex")
    })
    .is_match(req)
}

/// Dépendances déclarées : forme seulement, jamais installées (neo n'a pas d'environnement Python).
fn check_python_dependencies(r: &mut ValidationReport, m: &Value) {
    if m.get("python_runtime").and_then(Value::as_str) == Some("external") {
        r.add(
            "python dependencies",
            true,
            "external runtime (plugin manages its own)",
        );
        return;
    }
    let raw = m.get("python_dependencies").filter(|v| truthy(v));
    let mut reqs: Vec<String> = Vec::new();
    if let Some(raw) = raw {
        let Some(items) = raw.as_array() else {
            r.add(
                "python dependencies",
                false,
                "declaration invalid: python_dependencies must be a list of requirement strings",
            );
            return;
        };
        for i in items {
            match i.as_str().map(str::trim) {
                Some(s) if requirement_ok(s) => reqs.push(s.into()),
                _ => {
                    r.add(
                        "python dependencies",
                        false,
                        format!(
                            "declaration invalid: {} is not a valid requirement",
                            repr(i)
                        ),
                    );
                    return;
                }
            }
        }
    }
    let urls: Vec<&String> = reqs.iter().filter(|q| q.contains('@')).collect();
    if !urls.is_empty() {
        r.warn(format!(
            "python dependencies: direct URL requirement(s) are never installed by neo; use a plugin-owned external runtime: {}",
            urls.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    let installable = reqs.len() - urls.len();
    r.add(
        "python dependencies",
        true,
        if reqs.is_empty() {
            "none declared".to_string()
        } else {
            format!("{installable} requirements from manifest")
        },
    );
}

fn number_text(v: &Value) -> String {
    v.to_string()
}

fn scratch_dir() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "neo-plugin-validate-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

fn validate_portable(r: &mut ValidationReport, dir: &Path) {
    let data = scratch_dir();
    let loaded = load_agent_plugin(dir, &data);
    let _ = fs::remove_dir_all(&data);
    let package = match loaded {
        Ok(p) => p,
        Err(e) => {
            r.add(
                "portable manifest",
                false,
                format!("plugin.json failed validation: {e}"),
            );
            return;
        }
    };
    for d in &package.diagnostics {
        r.warn(if d.scope.is_empty() {
            d.message.clone()
        } else {
            format!("{}: {}", d.scope, d.message)
        });
    }
    r.add(
        "portable manifest",
        true,
        "plugin.json parses (Agent Plugins v1)",
    );
    let name = package
        .manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    r.add(
        "manifest fields",
        !name.is_empty(),
        if name.is_empty() {
            "plugin.json missing required 'name'"
        } else {
            "name present"
        },
    );
    check_config_spec(r, manifest_config_schema(&package.manifest).as_ref());
    for (server, cfg) in &package.mcp_servers {
        if cfg.get("trust").and_then(Value::as_str) == Some("untrusted") {
            r.add(
                &format!("server trust: {server}"),
                true,
                "untrusted (Neo asks before every write-capable tool call)",
            );
        }
        if let Some(costs) = cfg
            .get("tool_costs")
            .and_then(Value::as_object)
            .filter(|c| !c.is_empty())
        {
            let limit = cfg.get("spend_limit").filter(|v| truthy(v));
            let unit = cfg
                .get("cost_unit")
                .filter(|v| truthy(v))
                .map(to_str)
                .unwrap_or_else(|| "credits".into());
            let tail = match limit {
                Some(l) => format!("spend limit {} {unit} per chat", number_text(l)),
                None => "no spend limit".into(),
            };
            r.add(
                &format!("server costs: {server}"),
                true,
                format!("{} costed tool(s), {tail}", costs.len()),
            );
        }
    }
    for server in package.server_declarations.keys() {
        r.add(
            &format!("server availability: {server}"),
            true,
            "not evaluated (neo does not detect installed applications)",
        );
    }
}

/// Contrôles d'admission d'un dossier de plugin. `current_version` : la version de Neo contre laquelle
/// `requires_neo` est jugé.
pub fn validate_plugin_dir(dir: &Path, current_version: &str) -> ValidationReport {
    let mut r = ValidationReport::default();
    if !dir.is_dir() {
        r.add(
            "plugin directory",
            false,
            format!("{} is not a directory", dir.display()),
        );
        return r;
    }
    let manifest_file = ["plugin.yaml", "plugin.yml"]
        .iter()
        .map(|f| dir.join(f))
        .find(|f| f.is_file());
    let Some(manifest_file) = manifest_file else {
        // Paquet portable : seulement s'il n'y a pas de manifest natif (le natif gagne).
        if dir.join("plugin.json").is_file() {
            validate_portable(&mut r, dir);
        } else {
            r.add(
                "manifest",
                false,
                "no plugin.yaml (or portable plugin.json) in the plugin directory",
            );
        }
        return r;
    };
    let text = match fs::read_to_string(&manifest_file) {
        Ok(t) => t,
        Err(e) => {
            r.add(
                "manifest",
                false,
                format!("plugin.yaml failed to parse: {e}"),
            );
            return r;
        }
    };
    let manifest: Value = match serde_saphyr::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(e) => {
            r.add(
                "manifest",
                false,
                format!("plugin.yaml failed to parse: {e}"),
            );
            return r;
        }
    };
    if !manifest.is_object() {
        r.add("manifest", false, "plugin.yaml must be a mapping");
        return r;
    }
    r.add("manifest", true, "plugin.yaml parses");
    check_manifest_fields(&mut r, &manifest);
    check_requires_neo(&mut r, &manifest, current_version);
    check_config_spec(&mut r, manifest.get("config_schema"));
    check_requires_env(&mut r, &manifest);
    check_oauth(&mut r, &manifest);
    check_loadable(&mut r, dir, &manifest);
    check_python_dependencies(&mut r, &manifest);
    r
}
