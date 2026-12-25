//! `neo plugins doctor` : vérifications statiques d'UN plugin (manifest, déclarations v2, dépendances).
//! Upstream importe le plugin et compare ses enregistrements réels aux déclarations ; ici rien du plugin
//! n'est exécuté (pas de niveau 3), le rapport le dit.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::diag::Diagnostics;
use crate::discovery::{is_skipped_plugin_dir, DiscoveryRoots};
use crate::manifest::{
    parse_manifest_file, PluginManifest, Source, CONFIG_SCHEMA_TYPES, SUPPORTED_MANIFEST_VERSION,
};
use crate::portable::portable_plugin_manifest;
use crate::pyval::{repr, to_str};

const STAGING_SKIPPED: [&str; 3] = [".git", "__pycache__", ".pytest_cache"];

fn has_manifest(p: &Path) -> bool {
    ["plugin.yaml", "plugin.yml", "plugin.json"]
        .iter()
        .any(|f| fs::symlink_metadata(p.join(f)).is_ok())
}

fn candidate_dirs(path: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(path)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.retain(|c| {
        let name = c
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        c.is_dir() && !STAGING_SKIPPED.contains(&name.as_str()) && !is_skipped_plugin_dir(&name)
    });
    v.sort();
    v
}

/// Une catégorie : un dossier sans manifest dont TOUS les sous-dossiers candidats en ont un. Un dépôt de
/// plugin à côté d'autres dossiers (`tests/`) n'en est pas une.
fn category_plugins(path: &Path) -> Vec<PathBuf> {
    let c = candidate_dirs(path);
    if !c.is_empty() && c.iter().all(|d| has_manifest(d)) {
        c
    } else {
        Vec::new()
    }
}

fn is_plugin_id(raw: &str) -> bool {
    let p = Path::new(raw);
    !raw.is_empty()
        && !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn names_of(dirs: &[PathBuf]) -> String {
    dirs.iter()
        .filter_map(|d| d.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Résout un chemin explicite ou un identifiant de plugin installé/fourni. Un identifiant installé gagne
/// sur un dossier local homonyme. Une catégorie d'un seul plugin désigne ce plugin ; de plusieurs, erreur.
pub fn resolve_plugin_path(
    target: &str,
    cwd: &Path,
    roots: &DiscoveryRoots,
) -> Result<PathBuf, String> {
    let raw = if target.is_empty() { "." } else { target };
    if is_plugin_id(raw) {
        let installed = std::iter::once(&roots.user)
            .chain(roots.bundled.iter())
            .map(|r| r.join(raw))
            .find(|p| p.is_dir() && has_manifest(p));
        if let Some(p) = installed {
            return fs::canonicalize(p).map_err(|e| e.to_string());
        }
    }
    let path = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        cwd.join(raw)
    };
    if !path.is_dir() {
        return Err(format!("No plugin found at or named '{raw}'."));
    }
    if has_manifest(&path) {
        return fs::canonicalize(path).map_err(|e| e.to_string());
    }
    let cat = category_plugins(&path);
    match cat.len() {
        1 => fs::canonicalize(&cat[0]).map_err(|e| e.to_string()),
        0 => {
            let inside: Vec<PathBuf> = candidate_dirs(&path)
                .into_iter()
                .filter(|d| has_manifest(d))
                .collect();
            Err(match inside.first() {
                Some(p) => format!(
                    "{} holds no plugin.yaml, plugin.yml or plugin.json. Run doctor on the plugin directory inside it: {}.",
                    path.display(),
                    p.display()
                ),
                None => format!("{} holds no plugin.yaml, plugin.yml or plugin.json.", path.display()),
            })
        }
        n => Err(format!(
            "{} is a category that holds {n} plugins ({}); run doctor on one of them.",
            path.display(),
            names_of(&cat)
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingLevel {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct DoctorReport {
    pub path: PathBuf,
    pub manifest: Option<PluginManifest>,
    pub findings: Vec<(FindingLevel, String)>,
}

impl DoctorReport {
    pub fn ok(&self) -> bool {
        self.findings.iter().all(|f| f.0 != FindingLevel::Error)
    }
    fn error(&mut self, m: impl Into<String>) {
        self.findings.push((FindingLevel::Error, m.into()));
    }
    fn warning(&mut self, m: impl Into<String>) {
        self.findings.push((FindingLevel::Warning, m.into()));
    }
    pub fn format_text(&self) -> String {
        let mut lines = vec![format!("Plugin Doctor: {}", self.path.display())];
        if let Some(m) = &self.manifest {
            let v = if m.version.is_empty() {
                "(no version)"
            } else {
                m.version.as_str()
            };
            lines.push(format!("  manifest: {} {v} ({})", m.name, m.kind.as_str()));
        }
        for (level, msg) in &self.findings {
            lines.push(format!(
                "  {}: {msg}",
                if *level == FindingLevel::Error {
                    "ERROR"
                } else {
                    "WARN"
                }
            ));
        }
        if self.ok() {
            lines.push(
                "  OK: manifest parsing and static checks passed (no plugin code was run)".into(),
            );
        }
        lines.join("\n")
    }
}

fn check_declared_lists(report: &mut DoctorReport, dir: &Path) {
    let Some(file) = ["plugin.yaml", "plugin.yml"]
        .iter()
        .map(|f| dir.join(f))
        .find(|f| f.is_file())
    else {
        return;
    };
    let Ok(text) = fs::read_to_string(file) else {
        return;
    };
    let Ok(raw) = serde_saphyr::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return;
    };
    for key in ["provides_hooks", "provides_tools"] {
        match raw.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::Array(a)) => {
                if a.iter().any(|i| !i.is_string()) {
                    report.error(format!("{key} entries must be strings"));
                }
            }
            Some(_) => report.error(format!("{key} must be a list")),
        }
    }
}

fn check_manifest_v2(report: &mut DoctorReport, m: &PluginManifest) {
    if m.manifest_version > SUPPORTED_MANIFEST_VERSION {
        report.warning(format!(
            "manifest_version {} is newer than this Neo supports ({SUPPORTED_MANIFEST_VERSION}); unknown fields are ignored",
            m.manifest_version
        ));
    }
    if let Some(a) = m.api_version.filter(|a| *a < 1) {
        report.warning(format!(
            "api_version {a} is not a valid API generation (>= 1)"
        ));
    }
    for dep in &m.requires_plugins {
        if let Some(vr) = dep.version_range.as_deref().filter(|v| !v.is_empty()) {
            report.warning(format!(
                "requires plugin '{}' ({vr}) — version ranges are advisory; a missing dependency logs a warning at load",
                dep.id
            ));
        }
    }
    for req in &m.python_dependencies {
        if !(req.contains('<') || req.contains("==") || req.contains("~=")) {
            report.warning(format!(
                "python_dependencies entry '{req}' has no upper bound — pin an upper bound (e.g. 'pkg>=1.0,<2') per the dependency policy"
            ));
        }
    }
    for (k, spec) in &m.config_schema {
        if let Some(t) = spec.get("type").filter(|t| !t.is_null()) {
            if !CONFIG_SCHEMA_TYPES.contains(&to_str(t).to_lowercase().as_str()) {
                report.warning(format!(
                    "config_schema key '{k}' declares unknown type {}",
                    repr(t)
                ));
            }
        }
    }
}

/// Vérifie statiquement le plugin désigné par `target` (chemin ou identifiant). `cwd` résout les chemins
/// relatifs ; `current_version` est inutilisé pour l'instant (réservé au contrôle de `requires_neo`).
pub fn doctor_plugin(
    target: &str,
    _current_version: &str,
    cwd: &Path,
    roots: &DiscoveryRoots,
) -> DoctorReport {
    let mut report = DoctorReport {
        path: PathBuf::from(if target.is_empty() { "." } else { target }),
        manifest: None,
        findings: Vec::new(),
    };
    let dir = match resolve_plugin_path(target, cwd, roots) {
        Ok(d) => d,
        Err(e) => {
            report.error(e);
            return report;
        }
    };
    report.path = dir.clone();
    let prefix = String::new();
    let mut diag = Diagnostics::default();
    let yaml = ["plugin.yaml", "plugin.yml"]
        .iter()
        .map(|f| dir.join(f))
        .find(|f| f.exists());
    let manifest = if let Some(file) = yaml {
        parse_manifest_file(&file, &dir, Source::User, &prefix, &mut diag)
    } else {
        match portable_plugin_manifest(&dir, Source::User, &prefix, &mut diag) {
            Ok(m) => Some(m),
            Err(e) => {
                report.error(format!("plugin.json failed validation: {e}"));
                return report;
            }
        }
    };
    let Some(manifest) = manifest else {
        for d in diag.warnings() {
            report.error(d.message.clone());
        }
        return report;
    };
    check_declared_lists(&mut report, &dir);
    check_manifest_v2(&mut report, &manifest);
    report.manifest = Some(manifest);
    report
}
