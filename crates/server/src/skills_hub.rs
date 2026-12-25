//! Hub de skills : sources déclarées par la configuration, recherche, aperçu, scan, installation,
//! verrou, mises à jour, désinstallation (`tools/skills_hub.py`, `hermes_cli/skills_hub.py`).
//!
//! **Aucun accès réseau ici** : tout passe par [`HubTransport`] (le serveur fournit une
//! implémentation qui réutilise le client SSRF de `web_fetch`, restreint aux hôtes autorisés ;
//! les tests fournissent un hôte factice). Rien n'est jamais exécuté.
//!
//! Format d'une source : un **index** JSON `skills-index.json` listant les skills
//! (`{"skills":[{"name","path","description","category","tags","files":[…],"version","hash"}]}`),
//! et les fichiers de chaque skill à côté (`<path>/<file>`). L'API GitHub n'est pas utilisée
//! (hôte hors de la liste fixe) : un dépôt qui veut être une source publie son index.
//!
//! Sécurité : noms de fichiers assainis (`[A-Za-z0-9._+-]` par composante, aucun `..`, lien,
//! chemin absolu, fichier caché), tailles et nombre bornés, fichiers binaires refusés, scan
//! statique avant écriture (un `dangerous` n'est jamais installé), installation dans la catégorie
//! `hub/` sans jamais remplacer un skill existant, copie modifiée localement jamais écrasée par
//! une mise à jour.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_store::skills_config::{valid_rel_path, HubSource, SkillsHub};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use neo_extensions::skills::backup;
use neo_extensions::skills::fsutil::{
    mkdir_all, read_skill_dir, read_state_file, remove_skill_dir, valid_file_rel, write_skill_dir,
    write_state_file, Files,
};
use neo_extensions::skills::guard::{
    content_hash, install_policy, scan_skill, Policy, ScanReport, TrustLevel, Verdict,
    SCANNER_VERSION,
};
use neo_extensions::skills::manage::validate_skill_md;
use neo_extensions::skills::valid_name;

/// Catégorie (sous-dossier de `skills/`) des skills du hub.
pub const HUB_CATEGORY: &str = "hub";
pub const LOCK_DIR: &str = ".hub";
pub const LOCK_FILE: &str = "skills.lock";
const INDEX_TTL: Duration = Duration::from_secs(300);
const LOCK_MAX_BYTES: usize = 524_288;
pub const MAX_INSTALLED: usize = 200;

#[async_trait::async_trait]
pub trait HubTransport: Send + Sync {
    /// GET d'une adresse https. Le transport applique l'allow-list d'hôtes, la protection SSRF,
    /// la limite de redirections, le délai et `max_bytes` (dépassement : erreur).
    async fn get(&self, url: &str, max_bytes: usize) -> Result<String, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubError {
    Disabled(String),
    NotFound(String),
    Invalid(String),
    Conflict(String),
    /// Scan : l'installation est refusée.
    Blocked {
        report: ScanReport,
        policy: Policy,
    },
    Network(String),
}

impl HubError {
    pub fn message(&self) -> String {
        match self {
            HubError::Disabled(m)
            | HubError::NotFound(m)
            | HubError::Invalid(m)
            | HubError::Conflict(m)
            | HubError::Network(m) => m.clone(),
            HubError::Blocked { report, policy } => format!(
                "installation refused by the security scan ({}; policy: {})",
                report.summary,
                policy.as_str()
            ),
        }
    }
}

/// Une ligne d'un index.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct IndexEntry {
    pub name: String,
    pub path: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub files: Vec<String>,
    pub version: String,
    pub hash: String,
}

/// Un skill offert par une source (forme lue par l'app : `HubSkill`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubSkill {
    pub name: String,
    pub identifier: String,
    pub description: String,
    pub source: String,
    pub trust_level: &'static str,
    pub repo: String,
    pub tags: Vec<String>,
    pub category: String,
    pub version: String,
}

impl HubSkill {
    pub fn json(&self) -> Value {
        json!({
            "name": self.name, "identifier": self.identifier, "description": self.description,
            "source": self.source, "trust_level": self.trust_level,
            "repo": if self.repo.is_empty() { Value::Null } else { json!(self.repo) },
            "tags": self.tags, "category": self.category, "version": self.version,
        })
    }
}

fn clip(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

/// Composante d'URL sûre : aucun caractère qui changerait le sens d'une adresse.
fn url_component_ok(c: &str) -> bool {
    !c.is_empty()
        && c != "."
        && c != ".."
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
}

fn url_path_ok(p: &str) -> bool {
    valid_rel_path(p) && p.split('/').all(url_component_ok)
}

fn file_ok(p: &str) -> bool {
    valid_file_rel(p) && p.split('/').all(url_component_ok)
}

const BINARY_EXT: [&str; 14] = [
    "exe", "dll", "so", "dylib", "bin", "dat", "com", "msi", "dmg", "app", "deb", "rpm", "zip",
    "gz",
];

fn ext_of(p: &str) -> String {
    p.rsplit('.').next().unwrap_or("").to_ascii_lowercase()
}

/// L'identifiant `source/nom` d'un skill.
pub fn identifier(source: &str, name: &str) -> String {
    format!("{source}/{name}")
}

pub fn split_identifier(id: &str) -> Option<(&str, &str)> {
    let (s, n) = id.split_once('/')?;
    (neo_store::skills_config::valid_source_id(s) && valid_name(n)).then_some((s, n))
}

/// Entrée du verrou.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub name: String,
    pub source: String,
    pub version: String,
    pub hash: String,
    pub installed_at: u64,
    pub updated_at: u64,
    pub install_path: String,
    pub trust_level: String,
    pub scanner: String,
    pub verdict: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub installed: BTreeMap<String, LockEntry>,
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Lock {
    pub fn path(root: &Path) -> std::path::PathBuf {
        root.join(LOCK_DIR).join(LOCK_FILE)
    }

    /// Lit le verrou ; absent : vide. **Illisible : erreur** (on n'installe rien par-dessus un
    /// verrou qu'on ne comprend pas).
    pub fn read(root: &Path) -> Result<Lock, String> {
        let p = Lock::path(root);
        if !p.exists() {
            return Ok(Lock::default());
        }
        let text = read_state_file(&p, LOCK_MAX_BYTES);
        if text.is_empty() {
            return Err("the lock file is unreadable".into());
        }
        let mut l: Lock =
            serde_json::from_str(&text).map_err(|_| "the lock file is corrupt".to_string())?;
        l.installed
            .retain(|id, e| split_identifier(id).is_some() && valid_name(&e.name));
        Ok(l)
    }

    pub fn write(&self, root: &Path) -> Result<(), String> {
        let dir = root.join(LOCK_DIR);
        mkdir_all(root, &dir).map_err(|e| format!("cannot prepare the lock directory: {e}"))?;
        let mut l = self.clone();
        l.version = 1;
        let text = serde_json::to_string_pretty(&l).map_err(|e| e.to_string())?;
        write_state_file(&Lock::path(root), &text)
            .map_err(|e| format!("cannot write the lock: {e}"))
    }

    pub fn by_name(&self, name: &str) -> Option<(&String, &LockEntry)> {
        self.installed.iter().find(|(_, e)| e.name == name)
    }
}

/// Un skill téléchargé, en mémoire, pas encore écrit.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub identifier: String,
    pub source: HubSource,
    pub entry: IndexEntry,
    pub files: Files,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanView {
    pub report: ScanReport,
    pub policy: Policy,
    pub trust: TrustLevel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub name: String,
    pub identifier: String,
    pub rel: String,
    pub version: String,
    pub hash: String,
    pub verdict: Verdict,
    pub updated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRow {
    pub name: String,
    pub identifier: String,
    pub source: String,
}

pub struct SearchOutcome {
    pub results: Vec<HubSkill>,
    pub timed_out: Vec<String>,
}

type IndexCache = Mutex<HashMap<String, (Instant, Vec<IndexEntry>)>>;

/// Ce qu'un index décrit : des skills (`skills-index.json`) ou des plugins (`plugins-index.json`).
/// Le même client, les mêmes protections (hôtes, tailles, noms, empreinte) servent les
/// deux ; seuls changent la clé de la liste, le dossier par défaut et le fichier obligatoire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexKind {
    Skills,
    Plugins,
}

impl IndexKind {
    fn list_key(self) -> &'static str {
        match self {
            IndexKind::Skills => "skills",
            IndexKind::Plugins => "plugins",
        }
    }
    fn default_index(self) -> &'static str {
        match self {
            IndexKind::Skills => "skills-index.json",
            IndexKind::Plugins => "plugins-index.json",
        }
    }
    /// Le fichier qu'une entrée doit lister (aperçu : ce fichier seul).
    pub fn main_file(self) -> &'static str {
        match self {
            IndexKind::Skills => "SKILL.md",
            IndexKind::Plugins => "plugin.yaml",
        }
    }
    fn default_path(self, name: &str) -> String {
        match self {
            IndexKind::Skills => format!("skills/{name}"),
            IndexKind::Plugins => format!("plugins/{name}"),
        }
    }
}

pub struct HubClient {
    settings: SkillsHub,
    transport: Arc<dyn HubTransport>,
    cache: IndexCache,
    kind: IndexKind,
}

impl HubClient {
    pub fn new(settings: SkillsHub, transport: Arc<dyn HubTransport>) -> HubClient {
        HubClient::with_kind(settings, transport, IndexKind::Skills)
    }

    /// Un client de hub pour des plugins.
    pub fn with_kind(
        settings: SkillsHub,
        transport: Arc<dyn HubTransport>,
        kind: IndexKind,
    ) -> HubClient {
        HubClient {
            settings,
            transport,
            cache: Mutex::new(HashMap::new()),
            kind,
        }
    }

    pub fn kind(&self) -> IndexKind {
        self.kind
    }

    pub fn settings(&self) -> &SkillsHub {
        &self.settings
    }

    fn source(&self, id: &str) -> Result<&HubSource, HubError> {
        self.settings
            .sources
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| HubError::NotFound(format!("unknown hub source `{}`", clip(id, 32))))
    }

    fn trust(s: &HubSource) -> TrustLevel {
        if s.trusted {
            TrustLevel::Trusted
        } else {
            TrustLevel::Community
        }
    }

    fn repo_label(s: &HubSource) -> String {
        if s.repo.is_empty() {
            s.url_host().unwrap_or_default()
        } else {
            s.repo.clone()
        }
    }

    fn index_url(&self, s: &HubSource) -> String {
        if s.repo.is_empty() {
            s.url.clone()
        } else {
            // L'index par défaut d'une source (celui de la config) devient celui du genre servi.
            let index = if s.index == IndexKind::Skills.default_index() {
                self.kind.default_index()
            } else {
                s.index.as_str()
            };
            format!(
                "https://raw.githubusercontent.com/{}/{}/{}",
                s.repo, s.git_ref, index
            )
        }
    }

    /// Adresse d'un fichier d'un skill (`path` et `file` déjà validés).
    fn file_url(s: &HubSource, path: &str, file: &str) -> String {
        if s.repo.is_empty() {
            let base = s.url.rsplit_once('/').map_or(s.url.as_str(), |(b, _)| b);
            format!("{base}/{path}/{file}")
        } else {
            format!(
                "https://raw.githubusercontent.com/{}/{}/{path}/{file}",
                s.repo, s.git_ref
            )
        }
    }

    fn host_allowed(&self, url: &str) -> bool {
        let Some(rest) = url.strip_prefix("https://") else {
            return false;
        };
        let host = rest
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        self.settings.allowed_hosts().contains(&host)
    }

    async fn get(&self, url: &str, max: usize) -> Result<String, HubError> {
        if !self.host_allowed(url) {
            return Err(HubError::Network("host not allowed".into()));
        }
        self.transport
            .get(url, max)
            .await
            .map_err(HubError::Network)
    }

    /// L'index d'une source (cache de cinq minutes), entrées invalides écartées.
    pub async fn index(&self, id: &str) -> Result<Vec<IndexEntry>, HubError> {
        let s = self.source(id)?.clone();
        if let Some((at, v)) = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(id) {
            if at.elapsed() < INDEX_TTL {
                return Ok(v.clone());
            }
        }
        let text = self
            .get(&self.index_url(&s), self.settings.max_index_bytes)
            .await?;
        let doc: Value = serde_json::from_str(&text)
            .map_err(|_| HubError::Invalid(format!("the index of `{id}` is not valid JSON")))?;
        let key = self.kind.list_key();
        let rows = doc
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(|| HubError::Invalid(format!("the index of `{id}` has no `{key}` list")))?;
        let mut out: Vec<IndexEntry> = Vec::new();
        for row in rows.iter().take(1000) {
            let Ok(mut e) = serde_json::from_value::<IndexEntry>(row.clone()) else {
                continue;
            };
            if !valid_name(&e.name) {
                continue;
            }
            if e.path.is_empty() {
                e.path = self.kind.default_path(&e.name);
            }
            if !url_path_ok(&e.path) || out.iter().any(|o| o.name == e.name) {
                continue;
            }
            if e.files.is_empty() {
                e.files = vec![self.kind.main_file().into()];
            }
            e.description = clip(&e.description, 300);
            e.category = clip(&e.category, 48);
            e.version = clip(&e.version, 48);
            e.tags = e.tags.iter().take(10).map(|t| clip(t, 32)).collect();
            out.push(e);
        }
        self.cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_owned(), (Instant::now(), out.clone()));
        Ok(out)
    }

    fn to_skill(s: &HubSource, e: &IndexEntry) -> HubSkill {
        HubSkill {
            name: e.name.clone(),
            identifier: identifier(&s.id, &e.name),
            description: e.description.clone(),
            source: s.id.clone(),
            trust_level: if s.trusted { "trusted" } else { "community" },
            repo: Self::repo_label(s),
            tags: e.tags.clone(),
            category: e.category.clone(),
            version: e.version.clone(),
        }
    }

    /// Recherche dans toutes les sources (ou une), en parallèle, chacune bornée par le délai.
    pub async fn search(
        &self,
        query: &str,
        source: Option<&str>,
        limit: usize,
    ) -> Result<SearchOutcome, HubError> {
        let ids: Vec<String> = match source {
            Some(id) => vec![self.source(id)?.id.clone()],
            None => self.settings.sources.iter().map(|s| s.id.clone()).collect(),
        };
        let q = query.trim().to_lowercase();
        let timeout = Duration::from_secs(self.settings.timeout_s);
        let mut results: Vec<(u8, HubSkill)> = Vec::new();
        let mut timed_out: Vec<String> = Vec::new();
        let fetches = ids.iter().map(|id| async move {
            (
                id.clone(),
                tokio::time::timeout(timeout, self.index(id)).await,
            )
        });
        for (id, r) in futures::future::join_all(fetches).await {
            match r {
                Ok(Ok(entries)) => {
                    let s = self.source(&id)?;
                    for e in &entries {
                        let rank = if q.is_empty() {
                            2
                        } else if e.name.to_lowercase() == q {
                            0
                        } else if e.name.to_lowercase().contains(&q) {
                            1
                        } else if e.description.to_lowercase().contains(&q)
                            || e.tags.iter().any(|t| t.to_lowercase().contains(&q))
                            || e.category.to_lowercase().contains(&q)
                        {
                            3
                        } else {
                            continue;
                        };
                        results.push((rank, Self::to_skill(s, e)));
                    }
                }
                Ok(Err(_)) | Err(_) => timed_out.push(id),
            }
        }
        results.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
        results.truncate(limit.clamp(1, 50));
        Ok(SearchOutcome {
            results: results.into_iter().map(|(_, s)| s).collect(),
            timed_out,
        })
    }

    pub async fn entry(&self, identifier: &str) -> Result<(HubSource, IndexEntry), HubError> {
        let (sid, name) = split_identifier(identifier).ok_or_else(|| {
            HubError::Invalid("invalid identifier (expected `source/name`)".into())
        })?;
        let s = self.source(sid)?.clone();
        let e = self
            .index(sid)
            .await?
            .into_iter()
            .find(|e| e.name == name)
            .ok_or_else(|| {
                HubError::NotFound(format!("no skill `{}` in `{sid}`", clip(name, 64)))
            })?;
        Ok((s, e))
    }

    /// `SKILL.md` (ou `plugin.yaml`) seul, sans rien installer (aperçu).
    pub async fn preview(&self, identifier: &str) -> Result<String, HubError> {
        let (s, e) = self.entry(identifier).await?;
        self.get(
            &Self::file_url(&s, &e.path, self.kind.main_file()),
            self.settings.max_file_bytes,
        )
        .await
    }

    /// Télécharge le skill : liste de fichiers validée, tailles et nombre bornés, aucun binaire.
    pub async fn fetch(&self, identifier: &str) -> Result<Fetched, HubError> {
        let (s, e) = self.entry(identifier).await?;
        let main = self.kind.main_file();
        if !e.files.iter().any(|f| f == main) {
            return Err(HubError::Invalid(format!("the entry has no {main}")));
        }
        if e.files.len() > self.settings.max_files {
            return Err(HubError::Invalid(format!(
                "the skill has more than {} files",
                self.settings.max_files
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        for f in &e.files {
            if !file_ok(f) || BINARY_EXT.contains(&ext_of(f).as_str()) || !seen.insert(f.as_str()) {
                return Err(HubError::Invalid(format!(
                    "refused file name or type in the skill: {}",
                    clip(f, 80)
                )));
            }
        }
        let mut files: Files = Vec::new();
        let mut total = 0usize;
        for f in &e.files {
            let body = self
                .get(
                    &Self::file_url(&s, &e.path, f),
                    self.settings.max_file_bytes,
                )
                .await?;
            total += body.len();
            if total > self.settings.max_total_bytes {
                return Err(HubError::Invalid(format!(
                    "the skill is larger than {} bytes",
                    self.settings.max_total_bytes
                )));
            }
            files.push((f.clone(), body.into_bytes()));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        if !e.hash.is_empty() && !e.hash.eq_ignore_ascii_case(&content_hash(&files)) {
            return Err(HubError::Invalid(
                "the content does not match the hash declared by the index".into(),
            ));
        }
        Ok(Fetched {
            identifier: identifier.to_owned(),
            source: s,
            entry: e,
            files,
        })
    }

    pub fn scan(f: &Fetched) -> ScanView {
        let report = scan_skill(&f.entry.name, &f.files);
        let trust = Self::trust(&f.source);
        ScanView {
            policy: install_policy(trust, report.verdict),
            report,
            trust,
        }
    }

    /// Les mises à jour disponibles : version (ou empreinte) de l'index différente du verrou.
    pub async fn updates(&self, root: &Path) -> Result<Vec<UpdateRow>, HubError> {
        let lock = Lock::read(root).map_err(HubError::Invalid)?;
        let mut rows = Vec::new();
        let mut cache: HashMap<String, Vec<IndexEntry>> = HashMap::new();
        for (id, le) in &lock.installed {
            let Some((sid, name)) = split_identifier(id) else {
                continue;
            };
            if !cache.contains_key(sid) {
                match self.index(sid).await {
                    Ok(v) => {
                        cache.insert(sid.to_owned(), v);
                    }
                    Err(_) => continue,
                }
            }
            let Some(e) = cache[sid].iter().find(|e| e.name == name) else {
                continue;
            };
            let newer = (!e.version.is_empty() && e.version != le.version)
                || (!e.hash.is_empty() && !e.hash.eq_ignore_ascii_case(&le.hash));
            if newer {
                rows.push(UpdateRow {
                    name: le.name.clone(),
                    identifier: id.clone(),
                    source: sid.to_owned(),
                });
            }
        }
        Ok(rows)
    }
}

/// Installe (ou met à jour) un skill téléchargé dans `root` et inscrit le verrou. Ne touche ni à
/// l'activation (le serveur l'écrit « désactivé » avant d'appeler) ni au réseau.
///
/// `existing_names` : noms du catalogue (activés ou non). Un nom pris par un autre skill est un
/// conflit ; un nom pris par la même entrée de verrou est une mise à jour (copie locale intacte
/// requise).
pub fn install(
    root: &Path,
    f: &Fetched,
    existing_names: &[String],
    update: bool,
) -> Result<InstallOutcome, HubError> {
    let name = f.entry.name.clone();
    let md = f
        .files
        .iter()
        .find(|(p, _)| p == "SKILL.md")
        .and_then(|(_, b)| std::str::from_utf8(b).ok())
        .ok_or_else(|| HubError::Invalid("SKILL.md is not valid UTF-8".into()))?;
    validate_skill_md(md, &name).map_err(HubError::Invalid)?;
    let view = HubClient::scan(f);
    if view.policy != Policy::Allow {
        return Err(HubError::Blocked {
            report: view.report,
            policy: view.policy,
        });
    }
    let rel = format!("{HUB_CATEGORY}/{name}");
    let mut lock = Lock::read(root).map_err(HubError::Invalid)?;
    let hash = content_hash(&f.files);
    let existing = lock.installed.get(&f.identifier).cloned();
    if update {
        let le = existing.ok_or_else(|| {
            HubError::NotFound("this skill was not installed from the hub".into())
        })?;
        let current = read_skill_dir(&root.join(&le.install_path)).map_err(HubError::Invalid)?;
        if content_hash(&current) != le.hash {
            return Err(HubError::Conflict(
                "the installed copy was modified locally: it is not overwritten (uninstall it first)".into(),
            ));
        }
        backup::create(root, &le.install_path, &name).map_err(HubError::Invalid)?;
        write_skill_dir(root, &le.install_path, &f.files, true).map_err(HubError::Invalid)?;
        let mut e = le;
        e.version = f.entry.version.clone();
        e.hash = hash.clone();
        e.updated_at = now_s();
        e.scanner = SCANNER_VERSION.into();
        e.verdict = view.report.verdict.as_str().into();
        let rel = e.install_path.clone();
        lock.installed.insert(f.identifier.clone(), e);
        lock.write(root).map_err(HubError::Invalid)?;
        return Ok(InstallOutcome {
            name,
            identifier: f.identifier.clone(),
            rel,
            version: f.entry.version.clone(),
            hash,
            verdict: view.report.verdict,
            updated: true,
        });
    }
    if existing.is_some() {
        return Err(HubError::Conflict("already installed".into()));
    }
    if existing_names.contains(&name) || root.join(&rel).exists() {
        return Err(HubError::Conflict(format!(
            "a skill named `{name}` already exists: it is never replaced by an install"
        )));
    }
    if lock.installed.len() >= MAX_INSTALLED {
        return Err(HubError::Conflict(format!(
            "at most {MAX_INSTALLED} hub skills"
        )));
    }
    write_skill_dir(root, &rel, &f.files, false).map_err(HubError::Invalid)?;
    lock.installed.insert(
        f.identifier.clone(),
        LockEntry {
            name: name.clone(),
            source: f.source.id.clone(),
            version: f.entry.version.clone(),
            hash: hash.clone(),
            installed_at: now_s(),
            updated_at: now_s(),
            install_path: rel.clone(),
            trust_level: view.trust.as_str().into(),
            scanner: SCANNER_VERSION.into(),
            verdict: view.report.verdict.as_str().into(),
        },
    );
    if let Err(e) = lock.write(root) {
        // Le verrou est la provenance : sans lui, on ne laisse pas un skill orphelin.
        let _ = remove_skill_dir(root, &rel);
        return Err(HubError::Invalid(e));
    }
    Ok(InstallOutcome {
        name,
        identifier: f.identifier.clone(),
        rel,
        version: f.entry.version.clone(),
        hash,
        verdict: view.report.verdict,
        updated: false,
    })
}

/// Désinstalle un skill du hub (sauvegarde, suppression du dossier, retrait du verrou).
pub fn uninstall(root: &Path, name: &str) -> Result<String, HubError> {
    let mut lock = Lock::read(root).map_err(HubError::Invalid)?;
    let (id, le) = lock
        .by_name(name)
        .map(|(i, e)| (i.clone(), e.clone()))
        .ok_or_else(|| {
            HubError::NotFound(format!(
                "`{}` was not installed from the hub",
                clip(name, 64)
            ))
        })?;
    if let Ok(_files) = read_skill_dir(&root.join(&le.install_path)) {
        let _ = backup::create(root, &le.install_path, name);
    }
    remove_skill_dir(root, &le.install_path).map_err(HubError::Invalid)?;
    lock.installed.remove(&id);
    lock.write(root).map_err(HubError::Invalid)?;
    Ok(id)
}

/// Le transport de production : le client de `web_fetch` (SSRF, redirections suivies à la main,
/// pas de proxy, ports 80 et 443), restreint à la liste d'hôtes **à chaque saut**. Réutilise
/// `neo_tools::daemon::web::fetch` : aucun code réseau dupliqué.
pub struct FetchTransport {
    policy: neo_tools::daemon::web::fetch::Policy,
    resolver: Arc<dyn neo_tools::daemon::web::fetch::Resolver>,
    timeout_s: u64,
}

impl FetchTransport {
    pub fn new(hosts: Vec<String>, timeout_s: u64) -> FetchTransport {
        FetchTransport {
            policy: neo_tools::daemon::web::fetch::Policy::strict_for_hosts(hosts),
            resolver: Arc::new(neo_tools::daemon::web::fetch::SystemResolver),
            timeout_s,
        }
    }

    /// Politique et résolveur donnés (tests avec un serveur local ; jamais en production).
    #[doc(hidden)]
    pub fn with(
        policy: neo_tools::daemon::web::fetch::Policy,
        resolver: Arc<dyn neo_tools::daemon::web::fetch::Resolver>,
        timeout_s: u64,
    ) -> FetchTransport {
        FetchTransport {
            policy,
            resolver,
            timeout_s,
        }
    }
}

#[async_trait::async_trait]
impl HubTransport for FetchTransport {
    async fn get(&self, url: &str, max_bytes: usize) -> Result<String, String> {
        let limits = neo_tools::wire::Limits {
            timeout_s: self.timeout_s,
            max_output: max_bytes,
        };
        let out = neo_tools::daemon::web::fetch::fetch_with(
            url,
            &limits,
            &self.policy,
            self.resolver.as_ref(),
        )
        .await
        .map_err(|e| clip(&e, 160))?;
        if out.truncated {
            return Err(format!("the answer is larger than {max_bytes} bytes"));
        }
        Ok(out.content)
    }
}

/// Retire du verrou l'entrée du skill `name` (il a été supprimé par un autre chemin que
/// `uninstall`). Sans effet si le verrou est absent ou illisible.
pub fn forget_lock_entry(root: &Path, name: &str) {
    if let Ok(mut l) = Lock::read(root) {
        let ids: Vec<String> = l
            .installed
            .iter()
            .filter(|(_, e)| e.name == name)
            .map(|(i, _)| i.clone())
            .collect();
        if !ids.is_empty() {
            for i in ids {
                l.installed.remove(&i);
            }
            let _ = l.write(root);
        }
    }
}
