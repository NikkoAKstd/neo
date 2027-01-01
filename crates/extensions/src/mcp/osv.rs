//! Contrôle OSV des paquets lancés par un lanceur : avant de lancer un
//! serveur MCP par `npx`, `uvx` ou `pipx`, le paquet est cherché dans la base OSV
//! (`https://api.osv.dev/v1/query`, hôte FIXE). Un avis de malware (`MAL-*`) BLOQUE le
//! lancement ; un avis de vulnérabilité est seulement signalé (version épinglée). Si OSV ne
//! répond pas : `deny` (défaut) refuse, `allow` laisse passer. Port de `tools/osv_check.py`
//! d'upstream (qui est « fail-open » : le défaut ici est plus prudent).
//!
//! Le verdict (propre ou bloqué) est gardé `ttl` secondes en mémoire et, si un fichier est
//! donné, sur disque (écriture atomique, 0600) ; une erreur réseau n'est JAMAIS gardée.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// L'adresse du contrôle : fixe (jamais lue d'une configuration ni d'un en-tête).
pub const OSV_ENDPOINT: &str = "https://api.osv.dev/v1/query";
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE: usize = 1024 * 1024;
const CACHE_TTL_SECS: i64 = 3600;
const CACHE_MAX_ENTRIES: usize = 256;
const DISK_VERSION: u32 = 1;

/// Que faire quand OSV ne répond pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnError {
    Allow,
    Deny,
}

/// L'écosystème d'après le nom du lanceur (les deux séparateurs de chemin, casse ignorée) ;
/// seuls les noms que chaque lanceur installe sont reconnus (« lookalikes » : non).
pub fn infer_ecosystem(command: &str) -> Option<&'static str> {
    let base = command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match base.as_str() {
        "npx" | "npx.cmd" => Some("npm"),
        "uvx" | "uvx.cmd" | "uvx.exe" | "pipx" | "pipx.exe" => Some("PyPI"),
        _ => None,
    }
}

/// `@scope/nom@version` ou `nom@version` (`latest` : sans version).
pub fn parse_npm_package(token: &str) -> (String, Option<String>) {
    if let Some(rest) = token.strip_prefix('@') {
        // `@scope/nom[@version]`
        if let Some((scope, tail)) = rest.split_once('/') {
            if !scope.is_empty() && !tail.is_empty() {
                return match tail.split_once('@') {
                    Some((name, v)) if !name.is_empty() && !v.is_empty() => {
                        (format!("@{scope}/{name}"), Some(v.to_string()))
                    }
                    Some((name, _)) if !name.is_empty() => (format!("@{scope}/{name}"), None),
                    _ => (format!("@{scope}/{tail}"), None),
                };
            }
        }
        return (token.to_string(), None);
    }
    match token.rsplit_once('@') {
        Some((name, v)) if !name.is_empty() => (
            name.to_string(),
            (v != "latest" && !v.is_empty()).then(|| v.to_string()),
        ),
        _ => (token.to_string(), None),
    }
}

/// `nom`, `nom[extras]`, `nom==version`.
pub fn parse_pypi_package(token: &str) -> (String, Option<String>) {
    let (head, version) = match token.split_once("==") {
        Some((h, v)) if !v.is_empty() => (h, Some(v.to_string())),
        _ => (token, None),
    };
    let name = match head.split_once('[') {
        Some((n, rest)) if rest.ends_with(']') => n,
        _ => head,
    };
    let ok = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        (name.to_string(), version)
    } else {
        (token.to_string(), None)
    }
}

/// Le paquet nommé par les arguments : les options sont sautées, sauf `--package NOM`,
/// `--package=NOM` et `-p NOM` (npx) qui désignent le paquet installé.
pub fn parse_package_from_args(
    args: &[String],
    ecosystem: &str,
) -> Option<(String, Option<String>)> {
    let mut token: Option<&str> = None;
    let mut take_next = false;
    for a in args {
        if take_next {
            token = Some(a);
            break;
        }
        if a == "--package" || a == "-p" {
            take_next = true;
            continue;
        }
        if let Some(v) = a.strip_prefix("--package=") {
            token = Some(v);
            break;
        }
        if a.starts_with('-') {
            continue;
        }
        token = Some(a);
        break;
    }
    let token = token.filter(|t| !t.is_empty())?;
    Some(match ecosystem {
        "npm" => parse_npm_package(token),
        "PyPI" => parse_pypi_package(token),
        _ => (token.to_string(), None),
    })
}

/// Issue du contrôle d'un lancement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsvOutcome {
    /// Rien à contrôler (pas un lanceur) ou rien de connu.
    Clear,
    /// Lancement permis ; avis de vulnérabilité à signaler (identifiants, au plus 5).
    Warn(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    expiry: i64,
    /// `None` : propre ; `Some(message)` : bloqué.
    blocked: Option<String>,
    vulns: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Disk {
    version: u32,
    entries: HashMap<String, Entry>,
}

pub struct OsvChecker {
    endpoint: String,
    client: reqwest::Client,
    on_error: OnError,
    cache: Mutex<HashMap<String, Entry>>,
    disk: Option<PathBuf>,
    disk_loaded: Mutex<bool>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ttl: i64,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl OsvChecker {
    /// Contrôle de production : hôte fixe, https, aucune redirection suivie.
    pub fn new(on_error: OnError, disk: Option<PathBuf>) -> OsvChecker {
        Self::build(OSV_ENDPOINT.to_string(), on_error, disk)
    }

    /// Tests : un serveur local factice à la place d'`api.osv.dev` (jamais de réseau réel).
    #[doc(hidden)]
    pub fn for_tests(endpoint: &str, on_error: OnError, disk: Option<PathBuf>) -> OsvChecker {
        Self::build(endpoint.to_string(), on_error, disk)
    }

    #[doc(hidden)]
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> OsvChecker {
        self.clock = clock;
        self
    }

    fn build(endpoint: String, on_error: OnError, disk: Option<PathBuf>) -> OsvChecker {
        let client = neo_core::outbound::client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(TIMEOUT)
            .timeout(TIMEOUT)
            .user_agent("neo-osv-check/1.0")
            .build()
            .expect("static client");
        OsvChecker {
            endpoint,
            client,
            on_error,
            cache: Mutex::new(HashMap::new()),
            disk,
            disk_loaded: Mutex::new(false),
            clock: Arc::new(unix_now),
            ttl: CACHE_TTL_SECS,
        }
    }

    fn load_disk(&self) {
        let mut loaded = self.disk_loaded.lock().unwrap_or_else(|e| e.into_inner());
        if *loaded {
            return;
        }
        let Some(path) = &self.disk else {
            *loaded = true;
            return;
        };
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                *loaded = true;
                return;
            }
            // Erreur passagère : on réessaiera au prochain appel.
            Err(_) => return,
        };
        *loaded = true;
        let Ok(d) = serde_json::from_slice::<Disk>(&bytes) else {
            return;
        };
        if d.version != DISK_VERSION {
            return;
        }
        let now = (self.clock)();
        let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        for (k, v) in d.entries {
            if v.expiry > now {
                c.entry(k).or_insert(v);
            }
        }
    }

    fn save_disk(&self, c: &HashMap<String, Entry>) {
        use std::os::unix::fs::OpenOptionsExt;
        let Some(path) = &self.disk else { return };
        let Some(dir) = path.parent() else { return };
        let _ = std::fs::create_dir_all(dir);
        let tmp = path.with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        let body = serde_json::to_vec(&Disk {
            version: DISK_VERSION,
            entries: c.clone(),
        });
        let Ok(body) = body else { return };
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| f.write_all(&body).and_then(|_| f.sync_all()))
            .and_then(|_| std::fs::rename(&tmp, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn cache_get(&self, key: &str) -> Option<Entry> {
        self.load_disk();
        let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        match c.get(key) {
            Some(e) if e.expiry > (self.clock)() => Some(e.clone()),
            Some(_) => {
                c.remove(key);
                None
            }
            None => None,
        }
    }

    fn cache_put(&self, key: String, e: Entry) {
        self.load_disk();
        let mut c = self.cache.lock().unwrap_or_else(|x| x.into_inner());
        if c.len() >= CACHE_MAX_ENTRIES {
            let now = (self.clock)();
            c.retain(|_, v| v.expiry > now);
            if c.len() >= CACHE_MAX_ENTRIES {
                c.clear();
            }
        }
        c.insert(key, e);
        self.save_disk(&c);
    }

    /// Contrôle un lancement. `Err(message)` : lancement refusé (malware connu, ou OSV muet
    /// avec `deny`). Le message ne contient ni URL ni réponse brute.
    pub async fn check(&self, command: &str, args: &[String]) -> Result<OsvOutcome, String> {
        let Some(eco) = infer_ecosystem(command) else {
            return Ok(OsvOutcome::Clear);
        };
        let Some((package, version)) = parse_package_from_args(args, eco) else {
            return Ok(OsvOutcome::Clear);
        };
        let key = format!("{eco}|{package}|{}", version.clone().unwrap_or_default());
        let entry = match self.cache_get(&key) {
            Some(e) => e,
            None => match self.query(&package, eco, version.as_deref()).await {
                Ok(e) => {
                    self.cache_put(key, e.clone());
                    e
                }
                // Jamais gardé : une panne ne doit pas masquer un avis publié ensuite.
                Err(_) => {
                    return match self.on_error {
                        OnError::Allow => Ok(OsvOutcome::Clear),
                        OnError::Deny => Err(format!(
                            "BLOCKED: the OSV check of package '{package}' ({eco}) could not be \
                             completed (mcp.osv_on_error: deny)"
                        )),
                    }
                }
            },
        };
        if let Some(m) = entry.blocked {
            return Err(m);
        }
        Ok(if entry.vulns.is_empty() || version.is_none() {
            OsvOutcome::Clear
        } else {
            OsvOutcome::Warn(entry.vulns)
        })
    }

    async fn query(&self, package: &str, eco: &str, version: Option<&str>) -> Result<Entry, ()> {
        let mut payload = json!({"package": {"name": package, "ecosystem": eco}});
        if let Some(v) = version {
            payload["version"] = json!(v);
        }
        let mut resp = self
            .client
            .post(&self.endpoint)
            .header("content-type", "application/json")
            .body(payload.to_string())
            .send()
            .await
            .map_err(|_| ())?;
        if !resp.status().is_success() {
            return Err(());
        }
        if resp
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE as u64)
        {
            return Err(());
        }
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| ())? {
            if body.len() + chunk.len() > MAX_RESPONSE {
                return Err(());
            }
            body.extend_from_slice(&chunk);
        }
        let v: Value = serde_json::from_slice(&body).map_err(|_| ())?;
        let vulns = v
            .get("vulns")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let id_of = |x: &Value| x.get("id").and_then(Value::as_str).map(str::to_string);
        let mal: Vec<&Value> = vulns
            .iter()
            .filter(|x| id_of(x).is_some_and(|i| i.starts_with("MAL-")))
            .collect();
        let blocked = (!mal.is_empty()).then(|| {
            let ids: Vec<String> = mal.iter().filter_map(|x| id_of(x)).take(3).collect();
            let summaries: Vec<String> = mal
                .iter()
                .take(3)
                .map(|x| {
                    let s = x.get("summary").and_then(Value::as_str).unwrap_or("");
                    let s: String = s
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .take(100)
                        .collect();
                    s
                })
                .collect();
            format!(
                "BLOCKED: Package '{package}' ({eco}) has known malware advisories: {}. Details: {}",
                ids.join(", "),
                summaries.join("; ")
            )
        });
        let other: Vec<String> = vulns
            .iter()
            .filter_map(id_of)
            .filter(|i| !i.starts_with("MAL-"))
            .take(5)
            .collect();
        Ok(Entry {
            expiry: (self.clock)() + self.ttl,
            blocked,
            vulns: other,
        })
    }
}
