//! Marketplaces de plugins : catalogues parcourus depuis la WebUI, installation d'une entrée.
//!
//! Deux formats de catalogue :
//! - **Hermes Agent** (`plugin-catalog/<nom>.yaml` dans `NousResearch/hermes-agent`) : chaque entrée donne
//!   `repo`, `subdir` et un `sha` épinglé. Les ~1000 fichiers se lisent dans un clone partiel
//!   (sans blobs, checkout du seul dossier `plugin-catalog`), gardé en cache une heure.
//! - **Claude Code** (`.claude-plugin/marketplace.json`) : un JSON, lu sur `raw.githubusercontent.com`
//!   ou à l'adresse HTTPS d'une source personnalisée. Les sources `github`, `url`, `git-subdir` et les
//!   chemins relatifs sont installables ; `command`, `npm` et le reste sont signalés non pris en charge.
//!
//! Deux sources sont intégrées (`hermes`, `claude-code`) ; l'utilisateur en ajoute depuis la WebUI
//! (`<données>/plugins/marketplaces.json`, écrit seulement par les routes authentifiées : ni l'agent ni
//! `config.yaml` n'y touchent). Une source personnalisée est **non vérifiée** : ses entrées demandent une
//! confirmation explicite à l'installation.
//!
//! L'installation réutilise l'installeur Git de la CLI (`neo_plugins::install_plugin`) : clone borné,
//! commit épinglé quand l'entrée en donne un, analyse statique (`dangerous` refusé, `caution` refusé faute
//! de question possible), jamais d'activation. Elle exige `plugins.install.enabled` (fermé par défaut).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use neo_extensions::skills::fsutil::{read_state_file, write_state_file};
use neo_store::plugins_config::PluginsSettings;
use neo_store::skills_config::{valid_repo, valid_source_id, HUB_FIXED_HOSTS};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::skills_hub::{FetchTransport, HubTransport};

pub const BUILTIN_HERMES: &str = "hermes";
pub const BUILTIN_CLAUDE: &str = "claude-code";
pub const MAX_CUSTOM: usize = 8;
const FILE: &str = "marketplaces.json";
const FILE_MAX_BYTES: usize = 65_536;
const JSON_MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 5000;
const YAML_MAX_BYTES: u64 = 64 * 1024;
const CACHE_TTL: Duration = Duration::from_secs(600);
const CLONE_TTL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpError {
    /// 403 : l'installation est fermée.
    Closed(String),
    /// 400.
    Invalid(String),
    /// 404.
    NotFound(String),
    /// 409.
    Conflict(String),
    /// 422 : le plugin n'est pas installable tel quel (format non pris en charge, scan `dangerous`).
    Refused(String),
    /// 409 : l'analyse a signalé le plugin (`caution`) ; les constats sont montrés, et l'humain peut accepter
    /// (`accept_caution`). Jamais pour un verdict `dangerous`.
    Caution(String, Vec<CautionFinding>),
    /// 502.
    Network(String),
}

impl MpError {
    pub fn message(&self) -> &str {
        match self {
            MpError::Closed(m)
            | MpError::Invalid(m)
            | MpError::NotFound(m)
            | MpError::Conflict(m)
            | MpError::Refused(m)
            | MpError::Caution(m, _)
            | MpError::Network(m) => m,
        }
    }
}

/// Un constat de l'analyse, tel que l'humain le lit avant d'accepter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CautionFinding {
    pub severity: String,
    pub file: String,
    pub line: u32,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Hermes,
    Claude,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Hermes => "hermes",
            Format::Claude => "claude",
        }
    }
}

/// Une marketplace : intégrée ou ajoutée par l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub label: String,
    pub format: Format,
    /// `propriétaire/dépôt` GitHub.
    #[serde(default)]
    pub repo: String,
    #[serde(default = "main_ref", rename = "ref")]
    pub git_ref: String,
    /// Adresse HTTPS d'un `marketplace.json` (format Claude, hors GitHub).
    #[serde(default)]
    pub url: String,
    #[serde(skip)]
    pub builtin: bool,
}

fn main_ref() -> String {
    "main".into()
}

impl Source {
    fn builtins() -> Vec<Source> {
        vec![
            Source {
                id: BUILTIN_HERMES.into(),
                label: "Hermes Agent".into(),
                format: Format::Hermes,
                repo: "NousResearch/hermes-agent".into(),
                git_ref: "main".into(),
                url: String::new(),
                builtin: true,
            },
            Source {
                id: BUILTIN_CLAUDE.into(),
                label: "Claude Code".into(),
                format: Format::Claude,
                repo: "anthropics/claude-plugins-official".into(),
                git_ref: "main".into(),
                url: String::new(),
                builtin: true,
            },
        ]
    }

    /// Ce que l'interface affiche comme provenance.
    pub fn origin(&self) -> String {
        if self.url.is_empty() {
            format!("github.com/{}", self.repo)
        } else {
            self.url.clone()
        }
    }

    fn json_url(&self) -> String {
        if self.url.is_empty() {
            format!(
                "https://raw.githubusercontent.com/{}/{}/.claude-plugin/marketplace.json",
                self.repo, self.git_ref
            )
        } else {
            self.url.clone()
        }
    }

    fn git_url(&self) -> String {
        format!("https://github.com/{}.git", self.repo)
    }

    /// Hôte HTTPS d'une source `url`.
    fn url_host(&self) -> Option<String> {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_lowercase))
    }
}

fn valid_ref(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && !s.contains("..")
        && !s.starts_with(['/', '-'])
        && !s.ends_with('/')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

/// Adresse d'un `marketplace.json` personnalisé : https, hôte nommé, ni identifiants ni fragment.
fn valid_https_url(s: &str) -> bool {
    if s.len() > 300 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    url::Url::parse(s).is_ok_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none()
            && u.host_str().is_some_and(|h| h.contains('.'))
            && u.host().is_some_and(|h| matches!(h, url::Host::Domain(_)))
    })
}

/// Valide une source personnalisée ajoutée depuis l'app.
pub fn validate_custom(s: &Source) -> Result<(), String> {
    if !valid_source_id(&s.id) {
        return Err("id: 1 to 32 characters among a-z, 0-9 and -".into());
    }
    if s.id == BUILTIN_HERMES || s.id == BUILTIN_CLAUDE {
        return Err("id: reserved for a built-in marketplace".into());
    }
    let label: String = s.label.chars().filter(|c| !c.is_control()).collect();
    if label.trim().is_empty() || label.chars().count() > 60 {
        return Err("label: 1 to 60 characters".into());
    }
    if !valid_ref(&s.git_ref) {
        return Err("ref: not a valid branch, tag or commit".into());
    }
    match (s.repo.is_empty(), s.url.is_empty()) {
        (false, true) => {
            if !valid_repo(&s.repo) {
                return Err("repo: expected `owner/repository`".into());
            }
        }
        (true, false) => {
            if s.format == Format::Hermes {
                return Err(
                    "a Hermes Agent-format marketplace is a GitHub repository (`repo`)".into(),
                );
            }
            if !valid_https_url(&s.url) {
                return Err("url: expected an https address of a marketplace.json".into());
            }
        }
        _ => return Err("give exactly one of `repo` or `url`".into()),
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Official,
    Verified,
    Community,
    /// Source ajoutée par l'utilisateur : rien n'a été relu.
    Unverified,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Official => "official",
            Tier::Verified => "verified",
            Tier::Community => "community",
            Tier::Unverified => "unverified",
        }
    }

    fn parse(s: &str) -> Tier {
        match s.trim().to_ascii_lowercase().as_str() {
            "official" => Tier::Official,
            "verified" => Tier::Verified,
            _ => Tier::Community,
        }
    }
}

/// D'où le plugin s'installe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    Git {
        url: String,
        subdir: Option<String>,
        /// Commit exact (40 hexadécimaux) : installation épinglée.
        sha: Option<String>,
        git_ref: Option<String>,
    },
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub marketplace: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub version: String,
    pub tier: Tier,
    pub author: String,
    pub homepage: String,
    /// Contrainte de version de Neo (`>=0.21.6`), vide si aucune.
    pub requires_neo: String,
    pub install: Install,
}

fn clip(s: &str, n: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(n)
        .collect()
}

fn valid_entry_name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Chemin de dépôt sûr : relatif, sans `..`, caractères prévisibles.
fn safe_subdir(s: &str) -> Option<String> {
    let t = s.trim().trim_start_matches("./").trim_matches('/');
    if t.is_empty() {
        return None;
    }
    (t.len() <= 200
        && !t
            .split('/')
            .any(|p| p.is_empty() || p == ".." || p == "." || p.starts_with('-'))
        && t.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b' ' | b'+')
        }))
    .then(|| t.to_owned())
}

/// Un dépôt Git installable : `https://…` ou `owner/repo`. Jamais `ssh`, `file`, `http`.
fn git_remote(s: &str) -> Option<String> {
    if s.starts_with("https://") {
        return (valid_https_url(s) || valid_https_url(s.trim_end_matches(".git")))
            .then(|| s.to_owned());
    }
    valid_repo(s).then(|| format!("https://github.com/{s}.git"))
}

#[derive(Deserialize)]
struct HermesYaml {
    name: String,
    #[serde(default)]
    repo: String,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    subdir: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    maintainer: String,
    #[serde(default)]
    tier: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    docs_url: String,
    #[serde(default, alias = "requires_hermes")]
    requires_neo: String,
}

/// Une entrée `plugin-catalog/<nom>.yaml` ; `None` si elle est inutilisable.
pub fn parse_hermes_entry(source: &Source, text: &str) -> Option<Entry> {
    let y: HermesYaml = serde_saphyr::from_str(text).ok()?;
    if !valid_entry_name(&y.name) {
        return None;
    }
    let install = match (git_remote(&y.repo), is_sha(&y.sha)) {
        (Some(url), true) => Install::Git {
            url,
            subdir: safe_subdir(&y.subdir),
            sha: Some(y.sha.to_ascii_lowercase()),
            git_ref: None,
        },
        _ => Install::Unsupported("the catalog entry has no usable repository or commit".into()),
    };
    Some(Entry {
        marketplace: source.id.clone(),
        name: y.name,
        description: clip(&y.description, 600),
        category: clip(&y.category, 40),
        version: clip(&y.version, 40),
        tier: if source.builtin {
            Tier::parse(&y.tier)
        } else {
            Tier::Unverified
        },
        author: clip(&y.maintainer, 80),
        homepage: if valid_https_url(&y.docs_url) {
            y.docs_url
        } else {
            String::new()
        },
        requires_neo: clip(&y.requires_neo, 40),
        install,
    })
}

fn claude_install(source: &Source, plugin_source: &Value) -> Install {
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let sha_of = |v: &Value| {
        Some(text(v, "sha"))
            .filter(|s| is_sha(s))
            .map(|s| s.to_ascii_lowercase())
    };
    let ref_of = |v: &Value| Some(text(v, "ref")).filter(|r| valid_ref(r));
    match plugin_source {
        Value::String(rel) => {
            if source.repo.is_empty() {
                return Install::Unsupported(
                    "a relative path needs a GitHub marketplace repository".into(),
                );
            }
            match safe_subdir(rel) {
                Some(sub) => Install::Git {
                    url: source.git_url(),
                    subdir: Some(sub),
                    sha: None,
                    git_ref: Some(source.git_ref.clone()),
                },
                None if rel.trim().trim_matches('.').trim_matches('/').is_empty() => Install::Git {
                    url: source.git_url(),
                    subdir: None,
                    sha: None,
                    git_ref: Some(source.git_ref.clone()),
                },
                None => Install::Unsupported("unsafe relative path".into()),
            }
        }
        Value::Object(_) => {
            let kind = text(plugin_source, "source");
            match kind.as_str() {
                "github" | "url" | "git-subdir" => {
                    let raw = if kind == "github" {
                        text(plugin_source, "repo")
                    } else {
                        text(plugin_source, "url")
                    };
                    let Some(url) = git_remote(&raw) else {
                        return Install::Unsupported(
                            "the plugin repository is not an https Git address".into(),
                        );
                    };
                    let subdir = if kind == "git-subdir" {
                        match safe_subdir(&text(plugin_source, "path")) {
                            Some(s) => Some(s),
                            None => return Install::Unsupported("unsafe subdirectory".into()),
                        }
                    } else {
                        None
                    };
                    Install::Git {
                        url,
                        subdir,
                        sha: sha_of(plugin_source),
                        git_ref: ref_of(plugin_source),
                    }
                }
                other => Install::Unsupported(format!(
                    "source type `{}` is not supported",
                    clip(other, 24)
                )),
            }
        }
        _ => Install::Unsupported("no usable source".into()),
    }
}

/// Un `marketplace.json` de Claude Code.
pub fn parse_claude(source: &Source, text: &str) -> Result<Vec<Entry>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the catalog is not valid JSON")?;
    let list = v
        .get("plugins")
        .and_then(Value::as_array)
        .ok_or("the catalog has no `plugins` list")?;
    let tier = if source.builtin {
        Tier::Verified
    } else {
        Tier::Unverified
    };
    let s = |p: &Value, k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    Ok(list
        .iter()
        .take(MAX_ENTRIES)
        .filter_map(|p| {
            let name = s(p, "name");
            if !valid_entry_name(&name) {
                return None;
            }
            let author = match p.get("author") {
                Some(Value::Object(o)) => o
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                Some(Value::String(a)) => a.clone(),
                _ => String::new(),
            };
            let homepage = s(p, "homepage");
            Some(Entry {
                marketplace: source.id.clone(),
                install: p
                    .get("source")
                    .map_or(Install::Unsupported("no source".into()), |x| {
                        claude_install(source, x)
                    }),
                description: clip(&s(p, "description"), 600),
                category: clip(&s(p, "category"), 40),
                version: clip(&s(p, "version"), 40),
                author: clip(&author, 80),
                homepage: if valid_https_url(&homepage) {
                    homepage
                } else {
                    String::new()
                },
                tier,
                requires_neo: String::new(),
                name,
            })
        })
        .collect())
}

/// Lit `plugin-catalog/*.yaml` d'un clone.
pub fn read_hermes_dir(source: &Source, dir: &Path) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten().take(MAX_ENTRIES * 2) {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("yaml") {
            continue;
        }
        let Ok(md) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if !md.is_file() || md.len() > YAML_MAX_BYTES {
            continue;
        }
        if let Some(entry) = std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| parse_hermes_entry(source, &t))
        {
            out.push(entry);
        }
        if out.len() >= MAX_ENTRIES {
            break;
        }
    }
    out
}

/// Ce que l'installation a fait.
#[derive(Debug, Clone)]
pub struct Installed {
    pub name: String,
    pub revision: String,
    pub pinned: bool,
    pub warnings: Vec<String>,
}

/// Les entrées d'une marketplace et l'heure de leur lecture.
type Cached = (Instant, Arc<Vec<Entry>>);

pub struct MarketplaceService {
    data_dir: PathBuf,
    install_enabled: bool,
    timeout_s: u64,
    clone_timeout: Duration,
    cache: Mutex<HashMap<String, Cached>>,
    transport: Mutex<Option<Arc<dyn HubTransport>>>,
    write: tokio::sync::Mutex<()>,
}

impl MarketplaceService {
    pub fn new(data_dir: &Path, s: &PluginsSettings) -> MarketplaceService {
        MarketplaceService {
            data_dir: data_dir.to_path_buf(),
            install_enabled: s.install.enabled,
            timeout_s: s.install.timeout_s,
            clone_timeout: Duration::from_secs(s.clone_timeout_seconds),
            cache: Mutex::new(HashMap::new()),
            transport: Mutex::new(None),
            write: tokio::sync::Mutex::new(()),
        }
    }

    pub fn install_enabled(&self) -> bool {
        self.install_enabled
    }

    /// Remplace le transport HTTPS (tests : serveur factice).
    #[doc(hidden)]
    pub fn set_transport(&self, t: Arc<dyn HubTransport>) {
        *self.transport.lock().unwrap_or_else(|p| p.into_inner()) = Some(t);
    }

    fn file(&self) -> PathBuf {
        super::plugins_root(&self.data_dir).join(FILE)
    }

    fn read_custom(&self) -> Result<Vec<Source>, MpError> {
        let p = self.file();
        if std::fs::symlink_metadata(&p).is_err() {
            return Ok(Vec::new());
        }
        let text = read_state_file(&p, FILE_MAX_BYTES);
        let list: Vec<Source> = serde_json::from_str(&text)
            .map_err(|_| MpError::Conflict("marketplaces.json is unreadable or corrupt".into()))?;
        Ok(list
            .into_iter()
            .filter(|s| validate_custom(s).is_ok())
            .take(MAX_CUSTOM)
            .collect())
    }

    fn write_custom(&self, list: &[Source]) -> Result<(), MpError> {
        let root = super::plugins_root(&self.data_dir);
        std::fs::create_dir_all(&root)
            .map_err(|_| MpError::Conflict("cannot prepare the plugins directory".into()))?;
        let text = serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".into());
        write_state_file(&self.file(), &text)
            .map_err(|_| MpError::Conflict("cannot write marketplaces.json".into()))
    }

    /// Les sources intégrées puis celles de l'utilisateur.
    pub fn sources(&self) -> Result<Vec<Source>, MpError> {
        let mut v = Source::builtins();
        v.extend(self.read_custom()?);
        Ok(v)
    }

    fn source(&self, id: &str) -> Result<Source, MpError> {
        self.sources()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| MpError::NotFound("no such marketplace".into()))
    }

    pub async fn add(&self, mut s: Source) -> Result<Source, MpError> {
        s.builtin = false;
        validate_custom(&s).map_err(MpError::Invalid)?;
        let _one = self.write.lock().await;
        let mut list = self.read_custom()?;
        if list.len() >= MAX_CUSTOM {
            return Err(MpError::Conflict(format!(
                "at most {MAX_CUSTOM} custom marketplaces"
            )));
        }
        if list.iter().any(|x| x.id == s.id) {
            return Err(MpError::Conflict(
                "a marketplace with this id exists".into(),
            ));
        }
        list.push(s.clone());
        self.write_custom(&list)?;
        Ok(s)
    }

    pub async fn remove(&self, id: &str) -> Result<(), MpError> {
        let _one = self.write.lock().await;
        let mut list = self.read_custom()?;
        let n = list.len();
        list.retain(|s| s.id != id);
        if list.len() == n {
            return Err(MpError::NotFound(
                "no such custom marketplace (the built-in ones stay)".into(),
            ));
        }
        self.write_custom(&list)?;
        self.cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        Ok(())
    }

    fn transport_for(&self, s: &Source) -> Arc<dyn HubTransport> {
        if let Some(t) = self
            .transport
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            return t;
        }
        let mut hosts: Vec<String> = HUB_FIXED_HOSTS.iter().map(|h| (*h).to_owned()).collect();
        hosts.extend(s.url_host());
        Arc::new(FetchTransport::new(hosts, self.timeout_s))
    }

    /// Les entrées d'une marketplace, triées par nom. `refresh` ignore le cache.
    pub async fn entries(&self, id: &str, refresh: bool) -> Result<Arc<Vec<Entry>>, MpError> {
        let source = self.source(id)?;
        if !refresh {
            let c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((at, v)) = c.get(id) {
                if at.elapsed() < CACHE_TTL {
                    return Ok(v.clone());
                }
            }
        }
        let mut list = match source.format {
            Format::Claude => {
                let text = self
                    .transport_for(&source)
                    .get(&source.json_url(), JSON_MAX_BYTES)
                    .await
                    .map_err(|_| MpError::Network("the catalog could not be downloaded".into()))?;
                parse_claude(&source, &text).map_err(MpError::Invalid)?
            }
            Format::Hermes => {
                let (s, root, timeout) =
                    (source.clone(), self.data_dir.clone(), self.clone_timeout);
                tokio::task::spawn_blocking(move || hermes_catalog(&s, &root, timeout, refresh))
                    .await
                    .map_err(|_| MpError::Network("the catalog refresh was aborted".into()))??
            }
        };
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        let v = Arc::new(list);
        self.cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_owned(), (Instant::now(), v.clone()));
        Ok(v)
    }

    /// Installe `name` de la marketplace `id`. Le plugin arrive DÉSACTIVÉ.
    pub async fn install(
        &self,
        id: &str,
        name: &str,
        confirm_unverified: bool,
        accept_caution: bool,
    ) -> Result<Installed, MpError> {
        if !self.install_enabled {
            return Err(MpError::Closed(
                "installing plugins is closed: set plugins.install.enabled: true in config.yaml and restart"
                    .into(),
            ));
        }
        let entries = self.entries(id, false).await?;
        let entry = entries
            .iter()
            .find(|e| e.name == name)
            .ok_or_else(|| MpError::NotFound("no such plugin in this marketplace".into()))?
            .clone();
        if entry.tier == Tier::Unverified && !confirm_unverified {
            return Err(MpError::Conflict(
                "this marketplace is not verified: confirm that you trust its source".into(),
            ));
        }
        let Install::Git {
            url, subdir, sha, ..
        } = entry.install.clone()
        else {
            let Install::Unsupported(why) = entry.install else {
                unreachable!()
            };
            return Err(MpError::Refused(format!(
                "this plugin cannot be installed here: {why}"
            )));
        };
        let identifier = match &subdir {
            Some(s) => format!("{url}#{s}"),
            None => url,
        };
        let _one = self.write.lock().await;
        let plugins_dir = super::plugins_root(&self.data_dir);
        let timeout = self.clone_timeout;
        let pinned = sha.is_some();
        tokio::task::spawn_blocking(move || -> Result<Installed, MpError> {
            let mut opts = neo_plugins::InstallOptions::new(identifier);
            opts.reference = sha;
            opts.clone_timeout = timeout;
            // L'humain a vu les constats d'un verdict `caution` et l'accepte ; `dangerous` ne s'accepte jamais.
            opts.accept_caution = Some(accept_caution);
            let env = neo_plugins::InstallEnv {
                plugins_dir: &plugins_dir,
                neo_version: neo_plugins::running_neo_version(),
                scanner: &crate::agent_tools::plugin_install::GuardScanner,
                scan_decision: None,
                removal: None,
            };
            let mut out = neo_plugins::install_plugin(&opts, &env).map_err(install_error)?;
            if let Some(note) = adapt_claude_plugin(&out.target, &out.name) {
                out.warnings.push(note);
            }
            Ok(Installed {
                name: out.name,
                revision: out.revision,
                pinned,
                warnings: out.warnings,
            })
        })
        .await
        .map_err(|_| MpError::Refused("the installation was aborted".into()))?
    }
}

fn mtime_age(p: &Path) -> Option<Duration> {
    std::fs::metadata(p)
        .ok()?
        .modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
}

/// Le catalogue Hermes Agent : clone partiel en cache, rafraîchi après une heure ; un échec de
/// rafraîchissement garde la copie précédente.
fn hermes_catalog(
    source: &Source,
    data_dir: &Path,
    timeout: Duration,
    refresh: bool,
) -> Result<Vec<Entry>, MpError> {
    let base = data_dir.join("cache").join("marketplaces");
    let cache = base.join(&source.id);
    let catalog = cache.join("plugin-catalog");
    let fresh = catalog.is_dir() && mtime_age(&catalog).is_some_and(|a| a < CLONE_TTL);
    if refresh || !fresh {
        let swap = base.join(format!("{}.new", source.id));
        let _ = std::fs::remove_dir_all(&swap);
        std::fs::create_dir_all(&base)
            .map_err(|_| MpError::Network("cannot prepare the catalog cache".into()))?;
        match neo_plugins::clone_plugin_repo(
            &swap,
            &source.git_url(),
            None,
            Some("plugin-catalog"),
            timeout,
        ) {
            Ok(_) if swap.join("plugin-catalog").is_dir() => {
                let _ = std::fs::remove_dir_all(&cache);
                std::fs::rename(&swap, &cache)
                    .map_err(|_| MpError::Network("cannot store the catalog".into()))?;
            }
            Ok(_) => {
                let _ = std::fs::remove_dir_all(&swap);
                if !catalog.is_dir() {
                    return Err(MpError::Invalid(
                        "the repository has no plugin-catalog folder".into(),
                    ));
                }
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(&swap);
                if !catalog.is_dir() {
                    return Err(MpError::Network(
                        "the catalog could not be downloaded".into(),
                    ));
                }
            }
        }
    }
    Ok(read_hermes_dir(source, &catalog))
}

/// Un plugin au format Claude Code n'a pas de `plugin.yaml` : sans lui il ne s'active pas. S'il apporte un dossier
/// `skills/`, on en écrit un qui le déclare (nom, version, description lus dans `.claude-plugin/plugin.json`).
/// Les hooks, commandes et agents de Claude Code ne sont pas repris : la note renvoyée le dit.
fn adapt_claude_plugin(dir: &Path, name: &str) -> Option<String> {
    if dir.join("plugin.yaml").exists() || dir.join("plugin.yml").exists() {
        return None;
    }
    if !neo_store::plugins_config::valid_plugin_name(name) || !dir.join("skills").is_dir() {
        return None;
    }
    let meta: serde_json::Value = std::fs::read(dir.join(".claude-plugin").join("plugin.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(serde_json::Value::Null);
    let text = |k: &str, max: usize| {
        meta.get(k)
            .and_then(|v| v.as_str())
            .map(|v| clip(&v.replace(['\n', '\r'], " "), max))
            .filter(|v| !v.is_empty())
    };
    // Les valeurs JSON sont aussi du YAML valide (chaînes entre guillemets).
    let q = |v: &str| serde_json::Value::String(v.to_owned()).to_string();
    let mut y = format!("manifest_version: 1\nname: {}\n", q(name));
    if let Some(v) = text("version", 32).filter(|v| {
        v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    }) {
        y.push_str(&format!("version: {}\n", q(&v)));
    }
    if let Some(d) = text("description", 300) {
        y.push_str(&format!("description: {}\n", q(&d)));
    }
    y.push_str("skills: skills\n");
    std::fs::write(dir.join("plugin.yaml"), y).ok()?;
    Some(
        "Plugin au format Claude Code : seuls ses skills sont repris (ses hooks, commandes et agents ne le sont pas)."
            .into(),
    )
}

/// Traduit l'échec d'une installation : un verdict `caution` devient une demande d'acceptation (avec les
/// constats), tout autre verdict un refus.
fn install_error(e: neo_plugins::InstallError) -> MpError {
    let mut m = e.message.clone();
    if let Some(scan) = &e.scan {
        if scan.verdict == neo_plugins::ScanVerdict::Caution {
            let findings = scan
                .findings
                .iter()
                .filter(|f| f.severity == "high" || f.severity == "critical")
                .take(20)
                .map(|f| CautionFinding {
                    severity: f.severity.clone(),
                    file: clip(&f.file, 200),
                    line: f.line,
                    description: clip(&f.description, 200),
                })
                .collect();
            return MpError::Caution(
                "the security scan flagged this plugin: read the findings, then accept or refuse"
                    .into(),
                findings,
            );
        }
        m = format!("Blocked: {m} (security scan: {})", scan.verdict.as_str());
    }
    let m = clip(&m, 600);
    match e.class {
        neo_plugins::FailureClass::CloneFailed => MpError::Network(m),
        _ => MpError::Refused(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builtin(id: &str) -> Source {
        Source::builtins().into_iter().find(|s| s.id == id).unwrap()
    }

    fn custom(id: &str, url: &str) -> Source {
        Source {
            id: id.into(),
            label: "Mine".into(),
            format: Format::Claude,
            repo: String::new(),
            git_ref: "main".into(),
            url: url.into(),
            builtin: false,
        }
    }

    #[test]
    fn hermes_entry_is_read() {
        let y = "name: spotify\nrepo: https://github.com/NousResearch/hermes-official-plugins\n\
                 sha: f814c83d070944b376f16b20379867d64cef3d4b\nsubdir: spotify\n\
                 description: 'Spotify'\nmaintainer: NousResearch\ntier: official\ncategory: tools\nversion: \"2.2.1\"\n";
        let e = parse_hermes_entry(&builtin("hermes"), y).unwrap();
        assert_eq!(
            (e.name.as_str(), e.tier, e.category.as_str()),
            ("spotify", Tier::Official, "tools")
        );
        assert_eq!(
            e.install,
            Install::Git {
                url: "https://github.com/NousResearch/hermes-official-plugins".into(),
                subdir: Some("spotify".into()),
                sha: Some("f814c83d070944b376f16b20379867d64cef3d4b".into()),
                git_ref: None,
            }
        );
        // Sans commit exact, ou avec un dépôt `ssh`, l'entrée n'est pas installable.
        let bad = y.replace("f814c83d070944b376f16b20379867d64cef3d4b", "main");
        assert!(matches!(
            parse_hermes_entry(&builtin("hermes"), &bad)
                .unwrap()
                .install,
            Install::Unsupported(_)
        ));
        let ssh = y.replace("https://github.com/", "git@github.com:");
        assert!(matches!(
            parse_hermes_entry(&builtin("hermes"), &ssh)
                .unwrap()
                .install,
            Install::Unsupported(_)
        ));
        // Un nom douteux est écarté.
        assert!(parse_hermes_entry(&builtin("hermes"), "name: ../x\nrepo: a/b\n").is_none());
    }

    #[test]
    fn claude_sources_are_mapped() {
        let json = r#"{"plugins":[
          {"name":"rel","description":"d","source":"./plugins/rel","category":"dev"},
          {"name":"sub","author":{"name":"Acme"},"source":{"source":"git-subdir","url":"https://github.com/a/b.git","path":"p/q","ref":"v1","sha":"0f487c9b1b98d8e62dfc80ee4d28b29f5471261f"}},
          {"name":"gh","source":{"source":"github","repo":"a/b"}},
          {"name":"cmd","source":{"source":"command","command":"x"}},
          {"name":"evil","source":{"source":"url","url":"git@evil.com:a/b"}},
          {"name":"../no","source":"./x"}]}"#;
        let v = parse_claude(&builtin("claude-code"), json).unwrap();
        assert_eq!(v.len(), 5);
        assert_eq!(
            v[0].install,
            Install::Git {
                url: "https://github.com/anthropics/claude-plugins-official.git".into(),
                subdir: Some("plugins/rel".into()),
                sha: None,
                git_ref: Some("main".into()),
            }
        );
        assert_eq!(v[0].tier, Tier::Verified);
        assert_eq!(v[1].author, "Acme");
        assert!(
            matches!(&v[1].install, Install::Git { subdir: Some(s), sha: Some(_), .. } if s == "p/q")
        );
        assert!(
            matches!(&v[2].install, Install::Git { url, .. } if url == "https://github.com/a/b.git")
        );
        assert!(matches!(v[3].install, Install::Unsupported(_)));
        assert!(matches!(v[4].install, Install::Unsupported(_)));
        // Une source personnalisée n'est jamais « vérifiée », et un chemin relatif lui est refusé.
        let c = parse_claude(&custom("mine", "https://example.com/m.json"), json).unwrap();
        assert!(c.iter().all(|e| e.tier == Tier::Unverified));
        assert!(matches!(c[0].install, Install::Unsupported(_)));
        assert!(parse_claude(&builtin("claude-code"), "{}").is_err());
    }

    #[test]
    fn custom_sources_are_checked() {
        assert!(validate_custom(&custom("mine", "https://example.com/m.json")).is_ok());
        for bad in [
            "http://example.com/m.json",
            "https://user:pw@example.com/m.json",
            "https://127.0.0.1/m.json",
            "https://localhost/m.json",
            "file:///etc/passwd",
            "https://example.com/a b",
        ] {
            assert!(validate_custom(&custom("mine", bad)).is_err(), "{bad}");
        }
        assert!(validate_custom(&custom("hermes", "https://example.com/m.json")).is_err());
        assert!(validate_custom(&custom("Bad Id", "https://example.com/m.json")).is_err());
        let mut both = custom("mine", "https://example.com/m.json");
        both.repo = "a/b".into();
        assert!(validate_custom(&both).is_err());
        let mut repo = custom("mine", "");
        repo.repo = "a/b".into();
        assert!(validate_custom(&repo).is_ok());
        let mut h = custom("mine", "https://example.com/m.json");
        h.format = Format::Hermes;
        assert!(validate_custom(&h).is_err());
    }

    struct Fake(String);
    #[async_trait::async_trait]
    impl HubTransport for Fake {
        async fn get(&self, _url: &str, _max: usize) -> Result<String, String> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn caution_scan_asks_for_acceptance_and_dangerous_is_refused() {
        use neo_plugins::{FailureClass, InstallError, ScanFinding, ScanOutcome, ScanVerdict};
        let scan = |verdict| ScanOutcome {
            verdict,
            findings: vec![ScanFinding {
                pattern_id: "env_dump".into(),
                severity: "high".into(),
                file: "skills/debug/SKILL.md".into(),
                line: 95,
                description: "prints the environment".into(),
            }],
        };
        let mk = |verdict| InstallError {
            class: FailureClass::ScanBlocked,
            message: "blocked".into(),
            scan: Some(scan(verdict)),
        };
        match install_error(mk(ScanVerdict::Caution)) {
            MpError::Caution(_, f) => {
                assert_eq!(f.len(), 1);
                assert_eq!(
                    (f[0].file.as_str(), f[0].line),
                    ("skills/debug/SKILL.md", 95)
                );
            }
            other => panic!("attendu Caution : {other:?}"),
        }
        assert!(matches!(
            install_error(mk(ScanVerdict::Dangerous)),
            MpError::Refused(_)
        ));
    }

    #[test]
    fn claude_plugin_gets_a_manifest_declaring_its_skills() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("skills/x")).unwrap();
        std::fs::create_dir_all(d.path().join(".claude-plugin")).unwrap();
        std::fs::write(
            d.path().join(".claude-plugin/plugin.json"),
            r#"{"name":"superpowers","version":"7.0.2","description":"Skills: \"debug\"\nsecond line"}"#,
        )
        .unwrap();
        assert!(adapt_claude_plugin(d.path(), "superpowers").is_some());
        let y = std::fs::read_to_string(d.path().join("plugin.yaml")).unwrap();
        let m = crate::plugins::manifest::parse(&y, "superpowers", false).unwrap();
        assert_eq!(m.version, "7.0.2");
        assert_eq!(m.skills_dir.as_deref(), Some("skills"));
        assert!(m.description.starts_with("Skills:"));
        // Un manifeste existant n'est jamais touché ; sans skills, rien à écrire.
        assert!(adapt_claude_plugin(d.path(), "superpowers").is_none());
        let e = tempfile::tempdir().unwrap();
        assert!(adapt_claude_plugin(e.path(), "rien").is_none());
        assert!(!e.path().join("plugin.yaml").exists());
    }

    #[tokio::test]
    async fn custom_marketplace_is_stored_listed_and_gated() {
        let dir = tempfile::tempdir().unwrap();
        let svc = MarketplaceService::new(dir.path(), &PluginsSettings::default());
        svc.set_transport(Arc::new(Fake(
            r#"{"plugins":[{"name":"b","source":{"source":"github","repo":"a/b"}},{"name":"a","source":{"source":"github","repo":"a/a"}}]}"#.into(),
        )));
        svc.add(custom("mine", "https://example.com/m.json"))
            .await
            .unwrap();
        assert!(matches!(
            svc.add(custom("mine", "https://example.com/m.json")).await,
            Err(MpError::Conflict(_))
        ));
        let ids: Vec<String> = svc.sources().unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["hermes", "claude-code", "mine"]);
        let e = svc.entries("mine", false).await.unwrap();
        assert_eq!(
            e.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        // Installation fermée par défaut.
        assert!(matches!(
            svc.install("mine", "a", true, false).await,
            Err(MpError::Closed(_))
        ));
        assert!(matches!(
            svc.remove("hermes").await,
            Err(MpError::NotFound(_))
        ));
        svc.remove("mine").await.unwrap();
        assert!(matches!(
            svc.entries("mine", false).await,
            Err(MpError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn unverified_install_needs_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = PluginsSettings::default();
        s.install.enabled = true;
        let svc = MarketplaceService::new(dir.path(), &s);
        svc.set_transport(Arc::new(Fake(
            r#"{"plugins":[{"name":"a","source":{"source":"github","repo":"a/a"}},{"name":"c","source":{"source":"command","command":"x"}}]}"#.into(),
        )));
        svc.add(custom("mine", "https://example.com/m.json"))
            .await
            .unwrap();
        assert!(matches!(
            svc.install("mine", "a", false, false).await,
            Err(MpError::Conflict(_))
        ));
        assert!(matches!(
            svc.install("mine", "c", true, false).await,
            Err(MpError::Refused(_))
        ));
        assert!(matches!(
            svc.install("mine", "zz", true, false).await,
            Err(MpError::NotFound(_))
        ));
    }
}
