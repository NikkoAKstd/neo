//! Découverte : lecture des dossiers de plugins, précédence des sources, règle de l'imposteur.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::diag::Diagnostics;
use crate::manifest::{manifest_key, parse_manifest_file, PluginManifest, Source};
use crate::portable::portable_plugin_manifest;

/// Dossiers que des dépôts multi-harnais livrent pour d'AUTRES agents (un `plugin.json` par harnais) :
/// ce `plugin.json` n'est pas un manifest Agent Plugins v1 et ne validerait jamais.
pub const FOREIGN_HARNESS_MANIFEST_DIRS: [&str; 5] = [
    ".claude-plugin",
    ".codex-plugin",
    ".cursor-plugin",
    ".devin-plugin",
    ".kimi-plugin",
];

/// Catégories fournies (bundled) qui ont leur propre découverte.
pub const BUNDLED_EXCLUDED_CATEGORIES: [&str; 6] = [
    "memory",
    "context_engine",
    "model-providers",
    "cron_providers",
    "computer_use",
    "config_backends",
];

/// Les racines scrutées, du plus faible au plus fort. Le dossier de projet n'est renseigné que si
/// `NEO_ENABLE_PROJECT_PLUGINS` est vrai : jamais de plugin de projet par défaut.
#[derive(Debug, Clone)]
pub struct DiscoveryRoots {
    pub bundled: Option<PathBuf>,
    pub user: PathBuf,
    pub project: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScanOptions<'a> {
    /// Noms ignorés au niveau supérieur seulement.
    pub skip_names: &'a [&'a str],
    pub prefix: &'a str,
    pub depth: usize,
}

/// Valeurs vraies d'une variable d'environnement booléenne (`1`, `true`, `yes`, `on`).
pub fn project_plugins_enabled(env_value: Option<&str>) -> bool {
    env_value
        .is_some_and(|v| ["1", "true", "yes", "on"].contains(&v.trim().to_lowercase().as_str()))
}

/// Noms de dossiers jamais pris pour des plugins : caches `__x__` (qui peuvent lever des erreurs
/// de permission) et dossiers d'autres harnais.
pub fn is_skipped_plugin_dir(name: &str) -> bool {
    (name.starts_with("__") && name.ends_with("__"))
        || FOREIGN_HARNESS_MANIFEST_DIRS.contains(&name)
        // dossiers de travail de l'installeur (restes d'un arrêt brutal) : jamais des plugins
        || name.starts_with(".neo-install-")
        || name.starts_with(".neo-replaced-")
}

/// Lit les manifests sous `path` : `<racine>/<nom>/plugin.yaml` (clé `nom`) ou
/// `<racine>/<cat>/<nom>/plugin.yaml` (clé `cat/nom` ; un dossier sans manifest est parcouru un
/// niveau de plus, profondeur plafonnée à deux). `plugin.json` portable accepté à côté du YAML.
pub fn scan_directory(path: &Path, source: Source, diag: &mut Diagnostics) -> Vec<PluginManifest> {
    scan_directory_with(path, source, &ScanOptions::default(), diag)
}

pub fn scan_directory_with(
    path: &Path,
    source: Source,
    opts: &ScanOptions<'_>,
    diag: &mut Diagnostics,
) -> Vec<PluginManifest> {
    let mut manifests = Vec::new();
    if !path.is_dir() {
        return manifests;
    }
    let mut children: Vec<PathBuf> = match fs::read_dir(path) {
        Ok(rd) => rd.filter_map(Result::ok).map(|e| e.path()).collect(),
        Err(e) => {
            diag.warn(format!(
                "Skipping unreadable plugin directory {}: {e}",
                path.display()
            ));
            return manifests;
        }
    };
    children.sort();
    for child in children {
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_skipped_plugin_dir(&name) {
            diag.debug(format!(
                "Skipping {} (dunder or foreign-harness manifest dir)",
                child.display()
            ));
            continue;
        }
        match fs::metadata(&child) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => continue,
            Err(e) => {
                // un seul plugin illisible ne doit pas interrompre la découverte des autres
                diag.warn(format!(
                    "Skipping unreadable plugin directory {}: {e}",
                    child.display()
                ));
                continue;
            }
        }
        if opts.depth == 0 && opts.skip_names.contains(&name.as_str()) {
            continue;
        }
        let manifest_file = ["plugin.yaml", "plugin.yml"]
            .iter()
            .map(|f| child.join(f))
            .find(|f| f.exists());
        let portable_file = child.join("plugin.json");
        let has_portable = fs::symlink_metadata(&portable_file).is_ok();
        if let Some(file) = manifest_file {
            if let Some(m) = parse_manifest_file(&file, &child, source, opts.prefix, diag) {
                manifests.push(m);
            }
        } else if has_portable {
            match portable_plugin_manifest(&child, source, opts.prefix, diag) {
                Ok(m) => manifests.push(m),
                Err(e) => diag.warn(format!("Failed to parse {}: {e}", portable_file.display())),
            }
        } else if opts.depth >= 1 {
            diag.debug(format!(
                "Skipping {} (no plugin.yaml, depth cap reached)",
                child.display()
            ));
        } else {
            let sub_prefix = if opts.prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{name}", opts.prefix)
            };
            let sub = ScanOptions {
                skip_names: &[],
                prefix: &sub_prefix,
                depth: opts.depth + 1,
            };
            manifests.extend(scan_directory_with(&child, source, &sub, diag));
        }
    }
    manifests
}

/// Manifests des dossiers dans l'ordre de découverte complète (bundled, utilisateur, projet opt-in),
/// sans rien charger ni modifier : les sondes de démarrage partagent ainsi les règles de précédence.
pub fn collect_directory_manifests(
    roots: &DiscoveryRoots,
    diag: &mut Diagnostics,
) -> Vec<PluginManifest> {
    let mut manifests = Vec::new();
    if let Some(b) = &roots.bundled {
        let opts = ScanOptions {
            skip_names: &BUNDLED_EXCLUDED_CATEGORIES,
            ..ScanOptions::default()
        };
        manifests.extend(scan_directory_with(b, Source::Bundled, &opts, diag));
    }
    manifests.extend(scan_directory(&roots.user, Source::User, diag));
    match &roots.project {
        Some(p) => manifests.extend(scan_directory(p, Source::Project, diag)),
        None => diag.debug("Project plugins disabled (set NEO_ENABLE_PROJECT_PLUGINS=1 to enable)"),
    }
    manifests
}

/// Les sources plus fortes gagnent à collision de clé (projet > utilisateur > bundled) : une copie
/// homonyme sous `<home>/plugins/<nom>` est la façon documentée de surcharger un plugin fourni. Un
/// manifest utilisateur/projet qui revendique la clé d'un plugin fourni depuis un dossier de NOM
/// DIFFÉRENT est un imposteur, pas une surcharge : il est ignoré avec un avertissement, pour que
/// `neo plugins enable <clé>` n'active jamais un autre code sous le nom d'un plugin fourni.
pub fn resolve_manifest_winners(
    manifests: Vec<PluginManifest>,
    diag: &mut Diagnostics,
) -> BTreeMap<String, PluginManifest> {
    let mut winners: BTreeMap<String, PluginManifest> = BTreeMap::new();
    for manifest in manifests {
        let key = manifest_key(&manifest).to_string();
        if let Some(shadowed) = winners.get(&key) {
            if shadowed.source == Source::Bundled
                && matches!(manifest.source, Source::User | Source::Project)
            {
                let dir = |m: &PluginManifest| {
                    m.path
                        .as_deref()
                        .and_then(Path::file_name)
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                };
                let (own_dir, bundled_dir) = (dir(&manifest), dir(shadowed));
                if !own_dir.is_empty() && !bundled_dir.is_empty() && own_dir != bundled_dir {
                    diag.warn(format!(
                        "Ignoring {} plugin at {}: its manifest name '{key}' is a bundled plugin's key but the \
                         directory is named '{own_dir}'; rename the directory to '{bundled_dir}' to override the bundled plugin",
                        manifest.source.as_str(),
                        manifest.path.as_deref().map(|p| p.display().to_string()).unwrap_or_default(),
                    ));
                    continue;
                }
                diag.info(format!(
                    "Plugin '{key}' at {} ({}) shadows the bundled copy at {}",
                    manifest
                        .path
                        .as_deref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    manifest.source.as_str(),
                    shadowed
                        .path
                        .as_deref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                ));
            }
        }
        winners.insert(key, manifest);
    }
    winners
}
