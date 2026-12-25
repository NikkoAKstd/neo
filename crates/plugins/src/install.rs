//! L'installeur : cloner, contrôler, analyser, PUBLIER atomiquement, enregistrer la provenance.
//!
//! Étapes, dans cet ordre : validation de la révision et de la source ; clone dans `plugins/.neo-install-*` ;
//! contrôles de l'arbre (liens, tailles, lisibilité) ; lecture du manifest ; liste de rappel ; nom sûr ; versions ;
//! analyse ; refus d'écraser ; enregistrement ; publication par `rename` avec retour arrière. Installer n'active
//! jamais. Voir `docs/fr/contributing/security/threat-model-plugins.md`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::error::{FailureClass, InstallError};
use crate::fsutil::{write_atomic_private, FileLock};
use crate::git::{clone_plugin_repo, resolve_git_executable};
use crate::jsonout::to_python_json;
use crate::listing::read_install_metadata;
use crate::manifest::SUPPORTED_MANIFEST_VERSION;
use crate::portable::read_agent_plugin_manifest;
use crate::pyval::{to_int, to_str, truthy};
use crate::remove::INSTALL_METADATA_FILE;
use crate::scan::{ScanOutcome, ScanVerdict, TreeScanner};
use crate::source::{
    canonical_source, insecure_scheme, normalize_exact_revision, repo_name_from_url,
    resolve_git_url, resolve_subdir_within, sanitize_plugin_name,
};
use crate::tree::{check_tree, ensure_tree_readable};
use crate::version::requires_neo_error;

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub identifier: String,
    /// Remplacer un plugin existant ; accepte aussi un verdict `caution` (jamais `dangerous`).
    pub force: bool,
    /// Décide seul d'un verdict `caution` (None : `force` décide).
    pub accept_caution: Option<bool>,
    /// Commit exact (40 hexadécimaux). Un pin mémorisé pour la même source est repris sans lui.
    pub reference: Option<String>,
    /// Contourne la liste de rappel du catalogue (consigné dans l'enregistrement).
    pub allow_removed: bool,
    pub clone_timeout: Duration,
}

impl InstallOptions {
    pub fn new(identifier: impl Into<String>) -> Self {
        Self {
            identifier: identifier.into(),
            force: false,
            accept_caution: None,
            reference: None,
            allow_removed: false,
            clone_timeout: Duration::from_secs(300),
        }
    }
}

/// Ce que la liste de rappel reçoit pour juger : l'identifiant donné, l'URL, les noms connus du plugin.
#[derive(Debug, Clone)]
pub struct RemovalProbe {
    pub identifier: String,
    pub git_url: String,
    pub names: Vec<String>,
}

/// Liste de rappel : `Some(raison)` si le plugin est rappelé.
pub type RemovalFn<'a> = &'a dyn Fn(&RemovalProbe) -> Option<String>;
/// Question à l'humain pour un verdict `caution` : `true` s'il accepte.
pub type ScanDecisionFn<'a> = &'a dyn Fn(&ScanOutcome) -> bool;

pub struct InstallEnv<'a> {
    pub plugins_dir: &'a Path,
    /// La version de Neo contre laquelle `requires_neo` est jugé.
    pub neo_version: &'a str,
    pub scanner: &'a dyn TreeScanner,
    /// Question à l'humain pour un verdict `caution` (None : pas de question possible, refus sans `--force`).
    pub scan_decision: Option<ScanDecisionFn<'a>>,
    /// Liste de rappel : `Some(raison)` si le plugin est rappelé.
    pub removal: Option<RemovalFn<'a>>,
}

#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub target: PathBuf,
    pub name: String,
    pub revision: String,
    pub source: String,
    pub manifest: Map<String, Value>,
    /// Un plugin existant a été remplacé.
    pub replaced: bool,
    /// Où l'ancien arbre a été conservé (réinstallation forcée), hors du dossier des plugins.
    pub backup: Option<PathBuf>,
    pub insecure_scheme: bool,
    pub warnings: Vec<String>,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static FAIL_NEXT_RECORD_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Point d'injection RÉSERVÉ AUX TESTS : la prochaine écriture de l'enregistrement d'installation, sur ce fil
/// d'exécution, échoue (pour exercer le retour arrière après la publication).
#[doc(hidden)]
pub fn fail_next_record_write_for_tests() {
    FAIL_NEXT_RECORD_WRITE.with(|c| c.set(true));
}

/// Dossier de travail `plugins/<préfixe><pid>-<n>`, supprimé à la fin quoi qu'il arrive.
struct Scratch(PathBuf);

impl Scratch {
    fn create(plugins_dir: &Path, prefix: &str) -> Result<Scratch, InstallError> {
        fs::create_dir_all(plugins_dir).map_err(fs_err)?;
        let dir = plugins_dir.join(format!(
            "{prefix}{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).map_err(fs_err)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fs_err(e: std::io::Error) -> InstallError {
    InstallError::new(FailureClass::Filesystem, e.to_string())
}

fn manifest_err(m: String) -> InstallError {
    InstallError::new(FailureClass::ManifestInvalid, m)
}

/// Le manifest d'un candidat : natif (`plugin.yaml`), sinon portable (`plugin.json`), sinon vide. Un manifest
/// illisible ou mal formé arrête la publication.
fn read_manifest_for_install(dir: &Path) -> Result<Map<String, Value>, InstallError> {
    if let Some(file) = ["plugin.yaml", "plugin.yml"]
        .iter()
        .map(|f| dir.join(f))
        .find(|f| f.exists())
    {
        let text = fs::read_to_string(&file).map_err(|e| {
            manifest_err(format!(
                "Could not read plugin manifest {}: {e}",
                file.display()
            ))
        })?;
        let value: Value =
            serde_saphyr::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
                manifest_err(format!(
                    "Could not read plugin manifest {}: {e}",
                    file.display()
                ))
            })?;
        return match value {
            Value::Object(o) => Ok(o),
            Value::Null => Ok(Map::new()),
            _ => Err(manifest_err(format!(
                "Plugin manifest must be a mapping: {}",
                file.display()
            ))),
        };
    }
    if dir.join("plugin.json").exists() {
        return read_agent_plugin_manifest(dir)
            .map(|(m, _)| m)
            .map_err(|e| manifest_err(format!("Portable plugin manifest validation failed: {e}")));
    }
    Ok(Map::new())
}

fn looks_like_plugin_dir(dir: &Path) -> bool {
    ["plugin.yaml", "plugin.yml", "plugin.json", "__init__.py"]
        .iter()
        .any(|f| dir.join(f).exists())
}

/// Copie `*.example` vers leur vrai nom sans écraser un fichier existant (une réinstallation garde la config).
/// Rend les noms créés.
pub fn copy_example_files(dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".example") && n.len() > ".example".len())
        .collect();
    names.sort();
    let mut created = Vec::new();
    for n in names {
        let real = n.trim_end_matches(".example").to_string();
        if fs::symlink_metadata(dir.join(&real)).is_ok() {
            continue;
        }
        if fs::copy(dir.join(&n), dir.join(&real)).is_ok() {
            created.push(real);
        }
    }
    created
}

/// Écrit l'enregistrement d'installation : JSON trié, indenté, terminé par un retour à la ligne, 0600, atomique.
pub fn write_install_metadata(
    plugins_dir: &Path,
    metadata: &Map<String, Value>,
) -> Result<(), InstallError> {
    let mut text = to_python_json(metadata);
    text.push('\n');
    write_atomic_private(&plugins_dir.join(INSTALL_METADATA_FILE), text.as_bytes()).map_err(fs_err)
}

fn https_update_url(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!authority.is_empty()
        && !authority.contains('@')
        && !url.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then(|| url.trim().to_string())
}

fn name_of(manifest: &Map<String, Value>, subdir: Option<&str>, git_url: &str) -> String {
    manifest
        .get("name")
        .filter(|v| truthy(v))
        .map(to_str)
        .unwrap_or_else(|| {
            subdir
                .and_then(|s| s.trim_end_matches('/').rsplit('/').next().map(String::from))
                .unwrap_or_else(|| repo_name_from_url(git_url))
        })
}

fn check_versions(
    manifest: &Map<String, Value>,
    name: &str,
    neo_version: &str,
) -> Result<(), InstallError> {
    let mv = manifest
        .get("manifest_version")
        .and_then(to_int)
        .unwrap_or(1);
    if mv > SUPPORTED_MANIFEST_VERSION {
        return Err(InstallError::new(FailureClass::Incompatible, format!("Plugin '{name}' uses manifest_version {mv}, newer than this Neo supports ({SUPPORTED_MANIFEST_VERSION}). Update Neo to install it.")));
    }
    let spec = manifest
        .get("requires_neo")
        .filter(|v| truthy(v))
        .map(to_str)
        .unwrap_or_default();
    if let Some(why) = requires_neo_error(spec.trim(), neo_version) {
        return Err(InstallError::new(
            FailureClass::Incompatible,
            format!("Plugin '{name}' {why}. Update Neo to install it."),
        ));
    }
    Ok(())
}

fn scan_gate(
    outcome: ScanOutcome,
    opts: &InstallOptions,
    env: &InstallEnv<'_>,
) -> Result<(), InstallError> {
    let blocked = |msg: String, o: ScanOutcome| InstallError {
        class: FailureClass::ScanBlocked,
        message: msg,
        scan: Some(o),
    };
    match outcome.verdict {
        ScanVerdict::Safe => Ok(()),
        ScanVerdict::Dangerous => Err(blocked("The security scan found dangerous content; this plugin is never installed (even with --force).".into(), outcome)),
        ScanVerdict::Caution => {
            let accepted = opts.accept_caution.unwrap_or(opts.force) || env.scan_decision.is_some_and(|ask| ask(&outcome));
            if accepted {
                Ok(())
            } else {
                Err(blocked("The security scan flagged this plugin (caution). Re-run with --force only if you trust the source.".into(), outcome))
            }
        }
    }
}

/// Installe un plugin depuis Git. Voir le module pour l'ordre des étapes. Rien n'est publié si une étape échoue.
pub fn install_plugin(
    opts: &InstallOptions,
    env: &InstallEnv<'_>,
) -> Result<InstallOutcome, InstallError> {
    let mut requested = opts
        .reference
        .as_deref()
        .map(normalize_exact_revision)
        .transpose()
        .map_err(|m| InstallError::new(FailureClass::InvalidSource, m))?;
    let (git_url, subdir) = resolve_git_url(&opts.identifier)
        .map_err(|m| InstallError::new(FailureClass::InvalidSource, m))?;
    let plugins_dir = env.plugins_dir;
    fs::create_dir_all(plugins_dir).map_err(fs_err)?;
    let source = canonical_source(&git_url, subdir.as_deref());
    let old = read_install_metadata(plugins_dir)
        .map_err(|m| InstallError::new(FailureClass::Filesystem, m))?;
    // Une réinstallation de la même source épinglée garde son pin, même si le dossier a été supprimé à la main.
    if requested.is_none() {
        let pins: Vec<&Value> = old
            .values()
            .filter(|e| {
                e.get("source").and_then(Value::as_str) == Some(source.as_str())
                    && e.get("pinned") == Some(&Value::Bool(true))
            })
            .collect();
        if let [one] = pins.as_slice() {
            if let Some(rev) = one.get("revision").and_then(Value::as_str) {
                requested = Some(
                    normalize_exact_revision(rev)
                        .map_err(|m| InstallError::new(FailureClass::InvalidSource, m))?,
                );
            }
        }
    }
    if resolve_git_executable().is_none() {
        return Err(InstallError::new(
            FailureClass::GitMissing,
            "git is not installed or not in PATH.",
        ));
    }
    let scratch = Scratch::create(plugins_dir, ".neo-install-")?;
    let clone = scratch.0.join("plugin");
    let revision = clone_plugin_repo(
        &clone,
        &git_url,
        requested.as_deref(),
        subdir.as_deref(),
        opts.clone_timeout,
    )?;
    let staged = match subdir.as_deref() {
        Some(s) => resolve_subdir_within(&clone, s)?,
        None => clone.clone(),
    };
    ensure_tree_readable(&staged, plugins_dir)?;
    let files = check_tree(&staged)?;
    let manifest = read_manifest_for_install(&staged)?;
    let name = name_of(&manifest, subdir.as_deref(), &git_url);
    if !opts.allow_removed {
        if let Some(reason) = env.removal.and_then(|f| {
            f(&RemovalProbe {
                identifier: opts.identifier.clone(),
                git_url: git_url.clone(),
                names: vec![name.clone()],
            })
        }) {
            return Err(InstallError::new(FailureClass::Removed, format!("Plugin '{name}' was removed from the plugin catalog: {reason}. Use --allow-removed to install it anyway (not recommended).")));
        }
    }
    let slot = plugins_dir.join(&name);
    if !name.contains('/') && fs::symlink_metadata(&slot).is_ok_and(|m| m.file_type().is_symlink())
    {
        let real = fs::canonicalize(&slot)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        return Err(InstallError::new(FailureClass::AlreadyInstalled, format!("Plugin '{name}' is already installed outside the catalog: {} is a link to {real}. Delete that link to install this version.", slot.display())));
    }
    let target = sanitize_plugin_name(&name, plugins_dir, false).map_err(manifest_err)?;
    check_versions(&manifest, &name, env.neo_version)?;
    scan_gate(env.scanner.scan(&files), opts, env)?;
    let _owner = FileLock::acquire(&plugins_dir.join(&name)).map_err(fs_err)?;
    let prior = read_install_metadata(plugins_dir)
        .map_err(|m| InstallError::new(FailureClass::Filesystem, m))?
        .get(&name)
        .cloned();
    let exists = fs::symlink_metadata(&target).is_ok();
    if exists && !opts.force {
        return Err(InstallError::new(FailureClass::AlreadyInstalled, format!("Plugin '{name}' already exists. Use --force to reinstall it, or run `neo plugins update {name}`.")));
    }
    if exists
        && requested.is_none()
        && prior.as_ref().and_then(|p| p.get("pinned")) == Some(&Value::Bool(true))
    {
        return Err(InstallError::new(FailureClass::AlreadyInstalled, format!("Plugin '{name}' is pinned. Reinstall it with an explicit --ref <40-character commit SHA> to change its source or revision.")));
    }
    let mut record = Map::new();
    record.insert("pinned".into(), Value::Bool(requested.is_some()));
    record.insert("revision".into(), Value::String(revision.clone()));
    record.insert("source".into(), Value::String(source.clone()));
    if let Some(u) = manifest.get("update_url").filter(|v| truthy(v)) {
        let url = https_update_url(&to_str(u)).ok_or_else(|| {
            manifest_err(format!(
                "Plugin '{name}' update_url must be an https:// URL."
            ))
        })?;
        record.insert("update_url".into(), Value::String(url));
    }
    if opts.allow_removed {
        record.insert("allow_removed".into(), Value::Bool(true));
    }
    let backup = publish(
        &staged,
        &target,
        plugins_dir,
        &name,
        record,
        prior
            .as_ref()
            .and_then(|p| p.get("revision"))
            .and_then(Value::as_str),
    )?;
    let mut warnings = Vec::new();
    if !looks_like_plugin_dir(&target) {
        warnings.push(format!("{name} doesn't contain plugin.yaml, plugin.json, or __init__.py. It may not be a valid Neo plugin."));
    }
    copy_example_files(&target);
    Ok(InstallOutcome {
        target,
        name,
        revision,
        source,
        manifest,
        replaced: exists,
        backup,
        insecure_scheme: insecure_scheme(&git_url),
        warnings,
    })
}

/// Publie `staged` à la place de `target` et inscrit `record`, sous le verrou de l'enregistrement. Un échec laisse
/// l'état d'avant (ancien arbre restauré, nouvel arbre retiré). L'ancien arbre n'est conservé (hors du dossier des
/// plugins) qu'après le succès complet.
fn publish(
    staged: &Path,
    target: &Path,
    plugins_dir: &Path,
    name: &str,
    record: Map<String, Value>,
    old_revision: Option<&str>,
) -> Result<Option<PathBuf>, InstallError> {
    let _lock = FileLock::acquire(&plugins_dir.join(INSTALL_METADATA_FILE)).map_err(fs_err)?;
    let mut metadata = read_install_metadata(plugins_dir)
        .map_err(|m| InstallError::new(FailureClass::Filesystem, m))?;
    let aside = Scratch::create(plugins_dir, ".neo-replaced-")?;
    let old_slot = aside.0.join("old");
    let had_old = fs::symlink_metadata(target).is_ok();
    if had_old {
        fs::rename(target, &old_slot).map_err(fs_err)?;
    }
    let rollback = |why: InstallError| -> InstallError {
        let _ = fs::remove_dir_all(target);
        if had_old {
            let _ = fs::rename(&old_slot, target);
        }
        why
    };
    if let Err(e) = fs::rename(staged, target) {
        return Err(rollback(fs_err(e)));
    }
    metadata.insert(name.to_string(), Value::Object(record));
    let injected = FAIL_NEXT_RECORD_WRITE.with(|c| c.replace(false));
    let written = if injected {
        Err(fs_err(std::io::Error::other(
            "injected record write failure",
        )))
    } else {
        write_install_metadata(plugins_dir, &metadata)
    };
    if let Err(e) = written {
        return Err(rollback(e));
    }
    if !had_old {
        return Ok(None);
    }
    let home = plugins_dir.parent().unwrap_or(plugins_dir);
    let dest = home.join("plugins-backup").join(format!(
        "{name}-{}",
        old_revision
            .map(|r| r.chars().take(8).collect::<String>())
            .unwrap_or_else(|| "old".into())
    ));
    let _ = fs::remove_dir_all(&dest);
    if fs::create_dir_all(home.join("plugins-backup")).is_ok()
        && fs::rename(&old_slot, &dest).is_ok()
    {
        Ok(Some(dest))
    } else {
        Ok(None) // Scratch supprime l'ancien arbre en sortant
    }
}
