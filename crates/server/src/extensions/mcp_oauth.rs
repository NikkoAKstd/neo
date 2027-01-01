//! OAuth des serveurs MCP : code d'autorisation + PKCE (S256), découverte
//! (RFC 9728 ressource protégée, RFC 8414 serveur d'autorisation), enregistrement dynamique
//! du client (RFC 7591), jetons gardés dans un [`TokenStore`], rafraîchissement automatique,
//! révocation.
//!
//! Sécurité :
//! - serveurs `https` seulement ; chaque adresse touchée (serveur MCP, métadonnées, serveur
//!   d'autorisation, enregistrement, jeton, révocation) doit avoir un hôte déclaré par l'humain
//!   (`mcp.oauth.allowed_hosts`, plus l'hôte du serveur MCP lui-même) ; l'envoi réel passe par
//!   le client SSRF de `web_fetch` (`neo_tools::daemon::web::fetch::http_with`) : adresses
//!   publiques, une seule résolution épinglée, aucune redirection suivie, taille et délai bornés ;
//! - l'adresse de retour vient de `mcp.oauth.redirect_base` (réglage humain), jamais d'un en-tête
//!   de la requête ;
//! - `state` aléatoire (256 bits), à usage unique, durée de vie courte, lié à la session de l'app
//!   qui a lancé le flux (`owner`) ; le premier retour terminal gagne ;
//! - le jeton ne sort jamais : ni l'API, ni le journal, ni les erreurs, ni le modèle, ni le démon
//!   d'outils ; il n'est posé que dans l'en-tête `Authorization` de la requête HTTP vers le
//!   serveur MCP ([`McpAuth`]) ;
//! - l'émetteur (`iss`) du retour, quand il est présent, doit être celui des métadonnées ; le
//!   `resource` des métadonnées de ressource doit être le serveur MCP.
//!
//! # `TokenStore`
//! Interface à brancher sur le coffre de secrets (le responsable la branchera à la fusion) :
//! `get(serveur) -> Option<OAuthRecord>`, `put(serveur, &OAuthRecord)`, `delete(serveur)`.
//! [`FileTokenStore`] : un fichier `<data_dir>/mcp-tokens/<serveur>.json` en 0600, écrit par
//! fichier temporaire + renommage atomique (le chiffrement attend le coffre).

use crate::limits::Limit;
use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use neo_extensions::mcp::McpAuth;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;

/// Flux d'autorisation en attente, au plus.
pub const PENDING_FLOWS: Limit = Limit {
    what: "connector authorizations in progress",
    per_person: 4,
    server: 32,
};
/// Durée de vie d'un flux (et de son `state`).
pub const FLOW_TTL_SECS: i64 = 600;
const HTTP_TIMEOUT_S: u64 = 15;
const MAX_RESPONSE: usize = 64 * 1024;
const MAX_TOKEN_LEN: usize = 8192;
const MAX_LIFETIME_SECS: i64 = 86_400;
/// Marge avant l'expiration à partir de laquelle le jeton est rafraîchi.
const SKEW_SECS: i64 = 60;
const CLIENT_NAME: &str = "neo";

// ------------------------------------------------------------------ jetons

/// Ce qui est gardé pour un serveur : jetons, client enregistré, adresses du serveur
/// d'autorisation. `Debug` n'en montre aucune valeur.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthRecord {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Secondes Unix ; `None` : sans expiration annoncée.
    pub expires_at: Option<i64>,
    pub token_endpoint: String,
    pub revocation_endpoint: Option<String>,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    /// Le serveur MCP (identifiant de ressource, RFC 8707).
    pub resource: String,
}

impl fmt::Debug for OAuthRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthRecord")
            .field("issuer", &self.issuer)
            .field("has_refresh", &self.refresh_token.is_some())
            .finish_non_exhaustive()
    }
}

/// Garde des jetons par nom de serveur (voir l'en-tête du module).
pub trait TokenStore: Send + Sync {
    fn get(&self, server: &str) -> Option<OAuthRecord>;
    fn put(&self, server: &str, rec: &OAuthRecord) -> std::io::Result<()>;
    fn delete(&self, server: &str) -> std::io::Result<()>;
}

/// A record's name: a server's (`[a-z0-9_-]`, 32 at most), or one person's connection to it (`server@key`).
fn valid_record(name: &str) -> bool {
    let word = |w: &str| {
        !w.is_empty()
            && w.len() <= 32
            && w.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    };
    match name.split_once(neo_extensions::mcp::INSTANCE_MARK) {
        Some((server, person)) => word(server) && word(person),
        None => word(name),
    }
}

/// Fichiers 0600 atomiques dans un dossier (0700).
pub struct FileTokenStore {
    dir: PathBuf,
}

impl FileTokenStore {
    pub fn new(data_dir: &std::path::Path) -> Self {
        FileTokenStore {
            dir: data_dir.join("mcp-tokens"),
        }
    }

    fn path(&self, server: &str) -> Option<PathBuf> {
        // Un nom de serveur valide ne contient que [a-z0-9_-] ; rien d'autre n'est un chemin.
        valid_record(server).then(|| self.dir.join(format!("{server}.json")))
    }
}

impl TokenStore for FileTokenStore {
    fn get(&self, server: &str) -> Option<OAuthRecord> {
        let bytes = std::fs::read(self.path(server)?).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn put(&self, server: &str, rec: &OAuthRecord) -> std::io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let path = self
            .path(server)
            .ok_or_else(|| std::io::Error::other("invalid server name"))?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let tmp = self.dir.join(format!(".{server}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&serde_json::to_vec(rec).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    }

    fn delete(&self, server: &str) -> std::io::Result<()> {
        let Some(p) = self.path(server) else {
            return Ok(());
        };
        match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// Garde dans le coffre chiffré : un secret `MCP_OAUTH_<SERVEUR>` par serveur,
/// contenant l'enregistrement en JSON. Repli sur les fichiers 0600 quand le coffre est
/// indisponible (pas de clé) : la lecture regarde d'abord le coffre, puis le fichier.
pub struct VaultTokenStore {
    vault: std::sync::Arc<neo_store::secrets::Vault>,
    fallback: FileTokenStore,
}

impl VaultTokenStore {
    pub fn new(
        vault: std::sync::Arc<neo_store::secrets::Vault>,
        data_dir: &std::path::Path,
    ) -> Self {
        VaultTokenStore {
            vault,
            fallback: FileTokenStore::new(data_dir),
        }
    }

    fn name(server: &str) -> Option<String> {
        valid_record(server).then(|| {
            format!(
                "MCP_OAUTH_{}",
                server
                    .to_ascii_uppercase()
                    .replace('-', "_")
                    .replace(neo_extensions::mcp::INSTANCE_MARK, "__")
            )
        })
    }
}

impl TokenStore for VaultTokenStore {
    fn get(&self, server: &str) -> Option<OAuthRecord> {
        if let Some(v) = Self::name(server).and_then(|n| self.vault.get(&n)) {
            return serde_json::from_str(&v).ok();
        }
        self.fallback.get(server)
    }

    fn put(&self, server: &str, rec: &OAuthRecord) -> std::io::Result<()> {
        let name =
            Self::name(server).ok_or_else(|| std::io::Error::other("invalid server name"))?;
        if self.vault.is_available() {
            let json = serde_json::to_string(rec).map_err(std::io::Error::other)?;
            self.vault
                .set(&name, &json)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            // Un ancien fichier en clair ne doit pas survivre à la migration.
            let _ = self.fallback.delete(server);
            return Ok(());
        }
        self.fallback.put(server, rec)
    }

    fn delete(&self, server: &str) -> std::io::Result<()> {
        if let Some(n) = Self::name(server) {
            if self.vault.is_available() {
                let _ = self.vault.remove(&n);
            }
        }
        self.fallback.delete(server)
    }
}

/// Garde en mémoire (tests, ou `mcp-tokens` illisible).
#[derive(Default)]
pub struct MemoryTokenStore(Mutex<HashMap<String, OAuthRecord>>);

impl TokenStore for MemoryTokenStore {
    fn get(&self, server: &str) -> Option<OAuthRecord> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(server)
            .cloned()
    }
    fn put(&self, server: &str, rec: &OAuthRecord) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(server.to_string(), rec.clone());
        Ok(())
    }
    fn delete(&self, server: &str) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(server);
        Ok(())
    }
}

// ------------------------------------------------------------------ HTTP

/// Réponse d'une requête OAuth.
#[derive(Debug, Clone)]
pub struct HttpOut {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Envoi des requêtes OAuth (injectable : les tests parlent à un faux serveur local).
#[async_trait]
pub trait OAuthHttp: Send + Sync {
    async fn send(
        &self,
        method: &str,
        url: &str,
        body: Option<(String, Vec<u8>)>,
        allowed_hosts: &[String],
    ) -> Result<HttpOut, String>;
}

/// Production : le client SSRF de `web_fetch` restreint aux hôtes déclarés, https seulement.
pub struct GuardedHttp;

#[async_trait]
impl OAuthHttp for GuardedHttp {
    async fn send(
        &self,
        method: &str,
        url: &str,
        body: Option<(String, Vec<u8>)>,
        allowed_hosts: &[String],
    ) -> Result<HttpOut, String> {
        use neo_tools::daemon::web::fetch::{http_with, Policy, SystemResolver};
        let policy = Policy::strict_for_hosts(allowed_hosts.to_vec());
        let accept = [("Accept".to_string(), "application/json".to_string())];
        let o = http_with(
            method,
            url,
            &accept,
            body,
            HTTP_TIMEOUT_S,
            MAX_RESPONSE,
            true,
            &policy,
            &SystemResolver,
        )
        .await?;
        Ok(HttpOut {
            status: o.status,
            body: o.body,
        })
    }
}

// ------------------------------------------------------------------ flux

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowStatus {
    AuthorizationRequired,
    /// Le retour est arrivé, l'échange du code est en cours.
    Exchanging,
    Approved,
    Error(String),
}

impl FlowStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            FlowStatus::AuthorizationRequired => "authorization_required",
            FlowStatus::Exchanging => "exchanging",
            FlowStatus::Approved => "approved",
            FlowStatus::Error(_) => "error",
        }
    }
}

struct Flow {
    id: String,
    server: String,
    owner: String,
    state: String,
    verifier: String,
    redirect_uri: String,
    issuer: String,
    iss_required: bool,
    token_endpoint: String,
    revocation_endpoint: Option<String>,
    client_id: String,
    client_secret: Option<String>,
    resource: String,
    /// Envoie `resource` à l'échange du code (réglage du client du serveur).
    send_resource: bool,
    /// Client pré-enregistré : son secret n'est pas gardé avec les jetons.
    static_client: bool,
    allowed: Vec<String>,
    created: i64,
    status: FlowStatus,
}

/// Le flux d'un client propre à un serveur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientGrant {
    AuthorizationCode,
    ClientCredentials,
}

/// Le client OAuth déclaré par l'humain pour un serveur MCP (`mcp_servers.<nom>.oauth`), secret résolu.
#[derive(Clone)]
pub struct ClientSetting {
    pub grant: ClientGrant,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub scope: Option<String>,
    pub offline: bool,
    pub token_url: Option<String>,
    pub send_resource: bool,
}

impl fmt::Debug for ClientSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientSetting")
            .field("grant", &self.grant)
            .field("client_id", &self.client_id)
            .field("client_secret", &self.client_secret.as_ref().map(|_| "…"))
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

/// Ce que rend le lancement d'une autorisation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthOutcome {
    /// Ouvrir cette adresse dans le navigateur.
    Redirect(AuthStart),
    /// Flux sans navigateur (`client_credentials`) : le jeton est déjà obtenu.
    Done,
}

/// Ce que reçoit l'app pour ouvrir l'autorisation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthStart {
    pub flow_id: String,
    pub auth_url: String,
    pub expires_in: i64,
}

/// L'état d'un flux, pour l'app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowView {
    pub flow_id: String,
    pub server: String,
    pub status: FlowStatus,
}

/// Réglages humains.
#[derive(Debug, Clone, Default)]
pub struct OAuthConfig {
    pub redirect_base: Option<String>,
    pub allowed_hosts: Vec<String>,
}

const BLOCKED: &str = "OAuth host ";
const NOT_LISTED: &str = " is not in mcp.oauth.allowed_hosts";

/// L'hôte qu'une erreur dit absent de `mcp.oauth.allowed_hosts`.
pub fn blocked_host(error: &str) -> Option<&str> {
    error.strip_prefix(BLOCKED)?.strip_suffix(NOT_LISTED)
}

pub struct OAuthManager {
    cfg: std::sync::RwLock<OAuthConfig>,
    store: Arc<dyn TokenStore>,
    http: Arc<dyn OAuthHttp>,
    flows: Mutex<Vec<Flow>>,
    clients: std::sync::RwLock<HashMap<String, ClientSetting>>,
    refresh_lock: tokio::sync::Mutex<()>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    https_only: bool,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_b64(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|_| "no random source".to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// `https://hôte[:port]/chemin` sans requête ni fragment, sans barre finale (comparaison).
fn canonical(u: &Url) -> String {
    let mut s = format!("{}://{}", u.scheme(), u.host_str().unwrap_or(""));
    if let Some(p) = u.port() {
        s.push_str(&format!(":{p}"));
    }
    s.push_str(u.path().trim_end_matches('/'));
    s
}

fn form_body(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut b = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        b.append_pair(k, v);
    }
    b.finish().into_bytes()
}

fn json_of(o: &HttpOut) -> Result<Value, String> {
    if !(200..300).contains(&o.status) {
        return Err(format!("HTTP status {}", o.status));
    }
    serde_json::from_slice(&o.body).map_err(|_| "invalid JSON".to_string())
}

fn host_of(u: &Url) -> String {
    u.host_str().unwrap_or("").to_ascii_lowercase()
}

impl OAuthManager {
    pub fn new(cfg: OAuthConfig, store: Arc<dyn TokenStore>, http: Arc<dyn OAuthHttp>) -> Self {
        OAuthManager {
            cfg: std::sync::RwLock::new(cfg),
            store,
            http,
            flows: Mutex::new(Vec::new()),
            clients: std::sync::RwLock::new(HashMap::new()),
            refresh_lock: tokio::sync::Mutex::new(()),
            clock: Arc::new(unix_now),
            https_only: true,
        }
    }

    fn cfg(&self) -> std::sync::RwLockReadGuard<'_, OAuthConfig> {
        self.cfg.read().unwrap_or_else(|e| e.into_inner())
    }

    fn allowed_hosts(&self) -> Vec<String> {
        self.cfg().allowed_hosts.clone()
    }

    /// L'adresse publique déclarée par l'humain (`mcp.oauth.redirect_base`), sans barre finale.
    pub fn redirect_base(&self) -> Option<String> {
        self.cfg().redirect_base.clone()
    }

    /// Applique tout de suite une nouvelle adresse de retour (l'humain vient de l'écrire dans `config.yaml`).
    /// Les flux déjà ouverts gardent celle qu'ils ont envoyée au serveur d'autorisation.
    pub fn set_redirect_base(&self, base: Option<String>) {
        self.cfg
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .redirect_base = base;
    }

    /// Ajoute un hôte permis et rend la liste entière, à écrire dans `config.yaml`.
    pub fn allow_host(&self, host: &str) -> Vec<String> {
        let mut cfg = self.cfg.write().unwrap_or_else(|e| e.into_inner());
        if !cfg.allowed_hosts.iter().any(|h| h == host) {
            cfg.allowed_hosts.push(host.to_owned());
        }
        cfg.allowed_hosts.clone()
    }

    /// Remplace les clients déclarés par l'humain (rechargement de la configuration).
    pub fn set_clients(&self, clients: HashMap<String, ClientSetting>) {
        *self.clients.write().unwrap_or_else(|e| e.into_inner()) = clients;
    }

    pub fn is_client_credentials(&self, server: &str) -> bool {
        self.client_of(server)
            .is_some_and(|c| c.grant == ClientGrant::ClientCredentials)
    }

    /// Le client déclaré de ce serveur a son secret (jamais la valeur).
    pub fn has_client_secret(&self, server: &str) -> bool {
        self.client_of(server)
            .is_some_and(|c| c.client_secret.is_some())
    }

    fn client_of(&self, server: &str) -> Option<ClientSetting> {
        self.clients
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(neo_extensions::mcp::base_name(server))
            .cloned()
    }

    /// Tests : horloge et `http` autorisé (faux serveur local).
    #[doc(hidden)]
    pub fn for_tests(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.clock = clock;
        self.https_only = false;
        self
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn flows(&self) -> std::sync::MutexGuard<'_, Vec<Flow>> {
        self.flows.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hôtes joignables pour ce serveur MCP : le sien + ceux que l'humain a déclarés.
    fn allowed_for(&self, mcp: &Url) -> Vec<String> {
        let mut v = vec![host_of(mcp)];
        v.extend(
            self.allowed_hosts()
                .into_iter()
                .map(|h| h.to_ascii_lowercase()),
        );
        v
    }

    /// Une adresse OAuth acceptable : https, sans identifiants, hôte déclaré.
    fn vet(&self, raw: &str, allowed: &[String]) -> Result<Url, String> {
        let u = Url::parse(raw).map_err(|_| "invalid OAuth URL".to_string())?;
        if self.https_only && u.scheme() != "https" {
            return Err("OAuth endpoints must use https".into());
        }
        if !self.https_only && !matches!(u.scheme(), "http" | "https") {
            return Err("OAuth endpoints must use https".into());
        }
        if !u.username().is_empty() || u.password().is_some() || u.fragment().is_some() {
            return Err("OAuth URL with credentials or fragment refused".into());
        }
        if !allowed.contains(&host_of(&u)) {
            return Err(format!("{BLOCKED}{}{NOT_LISTED}", host_of(&u)));
        }
        Ok(u)
    }

    async fn get_json(&self, url: &Url, allowed: &[String]) -> Result<Option<Value>, String> {
        let r = self.http.send("GET", url.as_str(), None, allowed).await?;
        if r.status == 404 {
            return Ok(None);
        }
        json_of(&r).map(Some)
    }

    /// Lance l'autorisation d'un serveur MCP `https` : découverte, enregistrement du client si
    /// besoin, PKCE, `state`. Rend l'adresse à ouvrir dans le navigateur de l'utilisateur.
    pub async fn begin(
        &self,
        server: &str,
        mcp_url: &str,
        owner: &str,
    ) -> Result<AuthStart, String> {
        let base = self
            .redirect_base()
            .ok_or("mcp.oauth.redirect_base is not set (a human declares it in config.yaml or in the MCP settings)")?;
        let redirect_uri = format!("{}/api/mcp/oauth/callback", base.trim_end_matches('/'));
        let mcp = Url::parse(mcp_url).map_err(|_| "invalid MCP server URL".to_string())?;
        if self.https_only && mcp.scheme() != "https" {
            return Err("OAuth needs an https MCP server".into());
        }
        self.expire_flows();
        {
            let flows = self.flows();
            let live: Vec<&Flow> = flows
                .iter()
                .filter(|f| f.status == FlowStatus::AuthorizationRequired)
                .collect();
            if live.iter().any(|f| f.server == server) {
                return Err("an authorization for this server is already in progress".into());
            }
            let mine = live.iter().filter(|f| f.owner == owner).count();
            PENDING_FLOWS
                .check(mine, live.len())
                .map_err(|f| f.message("finish or close one of them first"))?;
        }
        let allowed = self.allowed_for(&mcp);
        let resource = canonical(&mcp);

        let setting = self.client_of(server);
        if setting
            .as_ref()
            .is_some_and(|c| c.grant == ClientGrant::ClientCredentials)
        {
            return Err("this server uses client_credentials: no browser authorization".into());
        }
        let (as_url, meta) = self.discover(&mcp, &allowed, &resource).await?;
        let s = |k: &str| meta.get(k).and_then(Value::as_str);
        let issuer = s("issuer").ok_or("authorization server metadata without issuer")?;
        if issuer.trim_end_matches('/') != canonical(&as_url) {
            return Err("authorization server issuer mismatch".into());
        }
        let auth_ep = self.vet(
            s("authorization_endpoint").ok_or("no authorization_endpoint")?,
            &allowed,
        )?;
        let token_ep = match setting.as_ref().and_then(|c| c.token_url.as_deref()) {
            Some(t) => self.vet(t, &allowed)?,
            None => self.vet(s("token_endpoint").ok_or("no token_endpoint")?, &allowed)?,
        };
        let revoke_ep = match s("revocation_endpoint") {
            Some(r) => Some(self.vet(r, &allowed)?.to_string()),
            None => None,
        };
        if let Some(m) = meta
            .get("code_challenge_methods_supported")
            .and_then(Value::as_array)
        {
            if !m.iter().any(|x| x.as_str() == Some("S256")) {
                return Err("the authorization server does not support PKCE S256".into());
            }
        }
        let iss_required = meta
            .get("authorization_response_iss_parameter_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // 3. Client : celui déjà enregistré chez ce serveur d'autorisation, sinon enregistrement
        //    dynamique (RFC 7591).
        let static_client = setting.is_some();
        let (client_id, client_secret) = match &setting {
            // Client pré-enregistré par l'humain : ni enregistrement ni jeton d'un autre client.
            Some(c) => (c.client_id.clone(), c.client_secret.clone()),
            None => match self
                .store
                .get(server)
                .filter(|r| r.issuer == issuer && r.resource == resource)
            {
                Some(r) => (r.client_id, r.client_secret),
                None => {
                    let reg = s("registration_endpoint").ok_or(
                        "the authorization server offers no dynamic client registration (declare a client in mcp_servers.<name>.oauth)",
                    )?;
                    let reg = self.vet(reg, &allowed)?;
                    self.register(&reg, &allowed, &redirect_uri).await?
                }
            },
        };
        let send_resource = setting.as_ref().is_none_or(|c| c.send_resource);
        // 4. PKCE et état.
        let verifier = random_b64(32)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random_b64(32)?;
        let id = random_b64(16)?;
        let mut auth = auth_ep;
        auth.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        if send_resource {
            auth.query_pairs_mut().append_pair("resource", &resource);
        }
        if let Some(c) = &setting {
            if let Some(sc) = c.scope.as_deref().filter(|x| !x.is_empty()) {
                auth.query_pairs_mut().append_pair("scope", sc);
            }
            if c.offline {
                auth.query_pairs_mut()
                    .append_pair("access_type", "offline")
                    .append_pair("prompt", "consent");
            }
        }
        let flow = Flow {
            id: id.clone(),
            server: server.to_string(),
            owner: owner.to_string(),
            state,
            verifier,
            redirect_uri,
            issuer: issuer.to_string(),
            iss_required,
            token_endpoint: token_ep.to_string(),
            revocation_endpoint: revoke_ep,
            client_id,
            client_secret,
            resource,
            send_resource,
            static_client,
            allowed,
            created: self.now(),
            status: FlowStatus::AuthorizationRequired,
        };
        self.flows().push(flow);
        Ok(AuthStart {
            flow_id: id,
            auth_url: auth.to_string(),
            expires_in: FLOW_TTL_SECS,
        })
    }

    /// Serveur d'autorisation du serveur MCP : sa ressource protégée (RFC 9728), sinon lui-même,
    /// puis ses métadonnées (RFC 8414 / OpenID).
    async fn discover(
        &self,
        mcp: &Url,
        allowed: &[String],
        resource: &str,
    ) -> Result<(Url, Value), String> {
        let as_url = match self.protected_resource(mcp, allowed, resource).await? {
            Some(a) => a,
            None => {
                let mut o = mcp.clone();
                o.set_path("");
                o.set_query(None);
                o
            }
        };
        self.vet(as_url.as_str(), allowed)?;
        let meta = self.as_metadata(&as_url, allowed).await?;
        Ok((as_url, meta))
    }

    /// Flux `client_credentials` : aucun navigateur, le jeton est demandé tout de suite.
    pub async fn connect_client(&self, server: &str, mcp_url: &str) -> Result<(), String> {
        let c = self
            .client_of(server)
            .filter(|c| c.grant == ClientGrant::ClientCredentials)
            .ok_or("this server is not set up for client_credentials")?;
        let mcp = Url::parse(mcp_url).map_err(|_| "invalid MCP server URL".to_string())?;
        if self.https_only && mcp.scheme() != "https" {
            return Err("OAuth needs an https MCP server".into());
        }
        let allowed = self.allowed_for(&mcp);
        let resource = canonical(&mcp);
        let (issuer, token_ep, revoke_ep) = match c.token_url.as_deref() {
            Some(t) => (String::new(), self.vet(t, &allowed)?.to_string(), None),
            None => {
                let (as_url, meta) = self.discover(&mcp, &allowed, &resource).await?;
                let s = |k: &str| meta.get(k).and_then(Value::as_str);
                let issuer = s("issuer").ok_or("authorization server metadata without issuer")?;
                if issuer.trim_end_matches('/') != canonical(&as_url) {
                    return Err("authorization server issuer mismatch".into());
                }
                let t = self.vet(s("token_endpoint").ok_or("no token_endpoint")?, &allowed)?;
                let r = match s("revocation_endpoint") {
                    Some(r) => Some(self.vet(r, &allowed)?.to_string()),
                    None => None,
                };
                (issuer.to_string(), t.to_string(), r)
            }
        };
        let _one = self.refresh_lock.lock().await;
        let tok = self
            .client_credentials(&token_ep, &allowed, &c, &resource)
            .await
            .map_err(|_| "the token request failed".to_string())?;
        let rec = OAuthRecord {
            access_token: tok.access,
            refresh_token: None,
            expires_at: Some(self.now() + tok.lifetime),
            token_endpoint: token_ep,
            revocation_endpoint: revoke_ep,
            issuer,
            client_id: c.client_id.clone(),
            client_secret: None,
            resource,
        };
        self.store
            .put(server, &rec)
            .map_err(|_| "the token could not be stored".to_string())
    }

    async fn client_credentials(
        &self,
        token_ep: &str,
        allowed: &[String],
        c: &ClientSetting,
        resource: &str,
    ) -> Result<Tokens, TokenError> {
        let mut form = vec![
            ("grant_type", "client_credentials"),
            ("client_id", c.client_id.as_str()),
        ];
        if let Some(s) = c.client_secret.as_deref() {
            form.push(("client_secret", s));
        }
        if let Some(s) = c.scope.as_deref().filter(|x| !x.is_empty()) {
            form.push(("scope", s));
        }
        if c.send_resource {
            form.push(("resource", resource));
        }
        self.token_request(token_ep, allowed, &form).await
    }

    async fn protected_resource(
        &self,
        mcp: &Url,
        allowed: &[String],
        resource: &str,
    ) -> Result<Option<Url>, String> {
        let path = mcp.path().trim_end_matches('/');
        let mut origin = mcp.clone();
        origin.set_path("");
        origin.set_query(None);
        let mut cands = Vec::new();
        if !path.is_empty() {
            cands.push(format!(
                "{}/.well-known/oauth-protected-resource{path}",
                origin.as_str().trim_end_matches('/')
            ));
        }
        cands.push(format!(
            "{}/.well-known/oauth-protected-resource",
            origin.as_str().trim_end_matches('/')
        ));
        for c in cands {
            let u = Url::parse(&c).map_err(|_| "invalid URL".to_string())?;
            let Some(doc) = self.get_json(&u, allowed).await? else {
                continue;
            };
            // `resource` doit désigner CE serveur (sinon un autre service parle pour lui).
            if let Some(r) = doc.get("resource").and_then(Value::as_str) {
                let same = Url::parse(r)
                    .map(|r| canonical(&r) == resource)
                    .unwrap_or(false);
                if !same {
                    return Err("protected resource metadata names another resource".into());
                }
            }
            let first = doc
                .get("authorization_servers")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .ok_or("protected resource metadata without authorization_servers")?;
            return Ok(Some(
                Url::parse(first).map_err(|_| "invalid authorization server".to_string())?,
            ));
        }
        Ok(None)
    }

    async fn as_metadata(&self, as_url: &Url, allowed: &[String]) -> Result<Value, String> {
        let path = as_url.path().trim_end_matches('/');
        let origin = format!(
            "{}://{}{}",
            as_url.scheme(),
            as_url.host_str().unwrap_or(""),
            as_url.port().map(|p| format!(":{p}")).unwrap_or_default()
        );
        let cands = [
            format!("{origin}/.well-known/oauth-authorization-server{path}"),
            format!("{origin}/.well-known/openid-configuration{path}"),
            format!("{origin}{path}/.well-known/openid-configuration"),
        ];
        for c in cands {
            let u = Url::parse(&c).map_err(|_| "invalid URL".to_string())?;
            if let Some(doc) = self.get_json(&u, allowed).await? {
                return Ok(doc);
            }
        }
        Err("no authorization server metadata".into())
    }

    async fn register(
        &self,
        ep: &Url,
        allowed: &[String],
        redirect_uri: &str,
    ) -> Result<(String, Option<String>), String> {
        let body = json!({
            "client_name": CLIENT_NAME,
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        let r = self
            .http
            .send(
                "POST",
                ep.as_str(),
                Some(("application/json".into(), body.to_string().into_bytes())),
                allowed,
            )
            .await?;
        if !(r.status == 200 || r.status == 201) {
            return Err(format!("client registration refused (HTTP {})", r.status));
        }
        let v: Value = serde_json::from_slice(&r.body)
            .map_err(|_| "invalid registration response".to_string())?;
        let id = v
            .get("client_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or("registration response without client_id")?;
        // Une réponse qui ne garde pas notre adresse de retour est refusée.
        if let Some(uris) = v.get("redirect_uris").and_then(Value::as_array) {
            if !uris.iter().any(|u| u.as_str() == Some(redirect_uri)) {
                return Err("the registered redirect URI is not ours".into());
            }
        }
        let secret = v
            .get("client_secret")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .map(str::to_string);
        Ok((id.to_string(), secret))
    }

    fn expire_flows(&self) {
        let now = self.now();
        self.flows().retain(|f| now - f.created < FLOW_TTL_SECS * 2);
        for f in self.flows().iter_mut() {
            if f.status == FlowStatus::AuthorizationRequired && now - f.created >= FLOW_TTL_SECS {
                f.status = FlowStatus::Error("the authorization expired".into());
            }
        }
    }

    /// État d'un flux, pour son propriétaire seulement.
    pub fn flow(&self, id: &str, owner: &str) -> Option<FlowView> {
        self.expire_flows();
        self.flows()
            .iter()
            .find(|f| f.id == id && f.owner == owner)
            .map(|f| FlowView {
                flow_id: f.id.clone(),
                server: f.server.clone(),
                status: f.status.clone(),
            })
    }

    /// Annule un flux en attente (propriétaire seulement).
    pub fn cancel(&self, id: &str, owner: &str) -> bool {
        let mut flows = self.flows();
        let Some(f) = flows.iter_mut().find(|f| f.id == id && f.owner == owner) else {
            return false;
        };
        if f.status == FlowStatus::AuthorizationRequired {
            f.status = FlowStatus::Error("cancelled".into());
        }
        true
    }

    /// Le retour du navigateur. `state` à usage unique : le premier retour terminal gagne, un
    /// retour rejoué, périmé ou inconnu est refusé. Rend le texte neutre à afficher.
    pub async fn callback(
        &self,
        state: &str,
        code: Option<&str>,
        error: Option<&str>,
        iss: Option<&str>,
    ) -> Result<String, String> {
        self.expire_flows();
        // Retrait atomique de l'attente : un second retour avec le même état ne trouve rien.
        let taken = {
            let mut flows = self.flows();
            let idx = flows.iter().position(|f| {
                f.status == FlowStatus::AuthorizationRequired
                    && bool::from(f.state.as_bytes().ct_eq(state.as_bytes()))
            });
            idx.map(|i| {
                // La place reste, marquée en cours : un état rejoué pendant l'échange est refusé.
                flows[i].status = FlowStatus::Exchanging;
                (
                    flows[i].id.clone(),
                    flows[i].server.clone(),
                    flows[i].verifier.clone(),
                    flows[i].redirect_uri.clone(),
                    flows[i].issuer.clone(),
                    flows[i].iss_required,
                    flows[i].token_endpoint.clone(),
                    flows[i].revocation_endpoint.clone(),
                    flows[i].client_id.clone(),
                    flows[i].client_secret.clone(),
                    flows[i].resource.clone(),
                    flows[i].allowed.clone(),
                    flows[i].send_resource,
                    flows[i].static_client,
                )
            })
        };
        let Some((
            id,
            server,
            verifier,
            redirect_uri,
            issuer,
            iss_required,
            token_ep,
            revoke_ep,
            client_id,
            client_secret,
            resource,
            allowed,
            send_resource,
            static_client,
        )) = taken
        else {
            return Err("this authorization is unknown, expired or already used".into());
        };
        let fail = |why: &str| {
            self.set_status(&id, FlowStatus::Error(why.to_string()));
            Err::<String, String>(why.to_string())
        };
        if error.is_some() {
            return fail("authorization denied");
        }
        match iss {
            Some(i) if i.trim_end_matches('/') != issuer.trim_end_matches('/') => {
                return fail("the authorization came from another issuer")
            }
            None if iss_required => return fail("the issuer is missing from the authorization"),
            _ => {}
        }
        let Some(code) = code.filter(|c| !c.is_empty() && c.len() <= 2048) else {
            return fail("no authorization code");
        };
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &redirect_uri),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
        ];
        if send_resource {
            form.push(("resource", &resource));
        }
        if let Some(s) = &client_secret {
            form.push(("client_secret", s));
        }
        let tok = match self.token_request(&token_ep, &allowed, &form).await {
            Ok(t) => t,
            Err(_) => return fail("the token request failed"),
        };
        let rec = OAuthRecord {
            access_token: tok.access,
            refresh_token: tok.refresh,
            expires_at: Some(self.now() + tok.lifetime),
            token_endpoint: token_ep,
            revocation_endpoint: revoke_ep,
            issuer,
            client_id,
            // Le secret d'un client pré-enregistré reste dans la configuration de l'humain.
            client_secret: if static_client { None } else { client_secret },
            resource,
        };
        if self.store.put(&server, &rec).is_err() {
            return fail("the token could not be stored");
        }
        self.set_status(&id, FlowStatus::Approved);
        Ok(server)
    }

    fn set_status(&self, id: &str, st: FlowStatus) {
        if let Some(f) = self.flows().iter_mut().find(|f| f.id == id) {
            f.status = st;
        }
    }

    async fn token_request(
        &self,
        endpoint: &str,
        allowed: &[String],
        form: &[(&str, &str)],
    ) -> Result<Tokens, TokenError> {
        let body = form_body(form);
        let r = self
            .http
            .send(
                "POST",
                endpoint,
                Some(("application/x-www-form-urlencoded".into(), body)),
                allowed,
            )
            .await
            .map_err(|_| TokenError::Transient)?;
        if r.status == 400 || r.status == 401 {
            return Err(TokenError::Rejected);
        }
        // 200, mais aussi 201 (certains serveurs).
        if !(r.status == 200 || r.status == 201) {
            return Err(TokenError::Transient);
        }
        let v: Value = serde_json::from_slice(&r.body).map_err(|_| TokenError::Transient)?;
        let access = v
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && t.len() <= MAX_TOKEN_LEN && !t.contains(['\r', '\n']))
            .ok_or(TokenError::Transient)?;
        if v.get("token_type")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.eq_ignore_ascii_case("bearer"))
        {
            return Err(TokenError::Transient);
        }
        let lifetime = v
            .get("expires_in")
            .and_then(Value::as_i64)
            .unwrap_or(3600)
            .clamp(1, MAX_LIFETIME_SECS);
        let refresh = v
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && t.len() <= MAX_TOKEN_LEN)
            .map(str::to_string);
        Ok(Tokens {
            access: access.to_string(),
            refresh,
            lifetime,
        })
    }

    /// Un jeton valide est gardé (ou rafraîchissable) pour ce serveur.
    pub fn signed_in(&self, server: &str) -> bool {
        self.store.get(server).is_some_and(|r| {
            r.refresh_token.is_some() || r.expires_at.is_none_or(|e| e - SKEW_SECS > self.now())
        })
    }

    /// `Bearer <jeton>` à jour ; rafraîchi si proche de l'expiration (un seul rafraîchissement à
    /// la fois : un jeton à usage unique n'est présenté qu'une fois). `None` : pas connecté.
    pub async fn bearer(&self, server: &str, force_refresh: bool) -> Option<String> {
        let rec = self.store.get(server)?;
        let fresh = |r: &OAuthRecord| r.expires_at.is_none_or(|e| e - SKEW_SECS > self.now());
        if !force_refresh && fresh(&rec) {
            return Some(format!("Bearer {}", rec.access_token));
        }
        let _one = self.refresh_lock.lock().await;
        // Un autre appel a pu rafraîchir pendant l'attente.
        let rec = self.store.get(server)?;
        if !force_refresh && fresh(&rec) {
            return Some(format!("Bearer {}", rec.access_token));
        }
        let old_access = rec.access_token.clone();
        let setting = self.client_of(server);
        if let Some(c) = setting
            .as_ref()
            .filter(|c| c.grant == ClientGrant::ClientCredentials)
        {
            // Pas de jeton de rafraîchissement : on redemande avec les identifiants du client.
            let mut allowed = vec![];
            if let Ok(u) = Url::parse(&rec.token_endpoint) {
                allowed.push(host_of(&u));
            }
            allowed.extend(
                self.allowed_hosts()
                    .into_iter()
                    .map(|h| h.to_ascii_lowercase()),
            );
            if self.vet(&rec.token_endpoint, &allowed).is_err() {
                return None;
            }
            return match self
                .client_credentials(&rec.token_endpoint, &allowed, c, &rec.resource)
                .await
            {
                Ok(t) => {
                    let new = OAuthRecord {
                        access_token: t.access,
                        refresh_token: None,
                        expires_at: Some(self.now() + t.lifetime),
                        ..rec
                    };
                    if new.access_token == old_access && force_refresh {
                        return None;
                    }
                    let bearer = format!("Bearer {}", new.access_token);
                    self.store.put(server, &new).ok()?;
                    Some(bearer)
                }
                Err(TokenError::Rejected) => {
                    let _ = self.store.delete(server);
                    None
                }
                Err(TokenError::Transient) => None,
            };
        }
        let Some(refresh) = rec.refresh_token.clone() else {
            // Rien pour renouveler : le jeton expiré n'est plus offert.
            return (!force_refresh && fresh(&rec)).then(|| format!("Bearer {}", rec.access_token));
        };
        let mut allowed = vec![];
        if let Ok(u) = Url::parse(&rec.token_endpoint) {
            allowed.push(host_of(&u));
        }
        allowed.extend(
            self.allowed_hosts()
                .into_iter()
                .map(|h| h.to_ascii_lowercase()),
        );
        // Un client déclaré par l'humain prime sur celui gardé avec les jetons.
        let (cid, csecret) = match &setting {
            Some(c) => (c.client_id.clone(), c.client_secret.clone()),
            None => (rec.client_id.clone(), rec.client_secret.clone()),
        };
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
            ("client_id", cid.as_str()),
        ];
        if setting.as_ref().is_none_or(|c| c.send_resource) {
            form.push(("resource", rec.resource.as_str()));
        }
        if let Some(s) = &csecret {
            form.push(("client_secret", s));
        }
        if self.vet(&rec.token_endpoint, &allowed).is_err() {
            return None;
        }
        match self
            .token_request(&rec.token_endpoint, &allowed, &form)
            .await
        {
            Ok(t) => {
                let new = OAuthRecord {
                    access_token: t.access,
                    // Rotation : le nouveau jeton de rafraîchissement remplace l'ancien ; absent,
                    // l'ancien reste valable.
                    refresh_token: t.refresh.or(Some(refresh)),
                    expires_at: Some(self.now() + t.lifetime),
                    ..rec
                };
                if new.access_token == old_access && force_refresh {
                    return None;
                }
                let bearer = format!("Bearer {}", new.access_token);
                self.store.put(server, &new).ok()?;
                Some(bearer)
            }
            Err(TokenError::Rejected) => {
                // Le serveur refuse ce jeton de rafraîchissement : il faut s'autoriser de nouveau.
                let _ = self.store.delete(server);
                None
            }
            Err(TokenError::Transient) => None,
        }
    }

    /// Déconnexion : révocation au mieux (RFC 7009), puis les jetons sont effacés.
    pub async fn revoke(&self, server: &str) {
        let Some(rec) = self.store.get(server) else {
            return;
        };
        let _ = self.store.delete(server);
        let Some(ep) = &rec.revocation_endpoint else {
            return;
        };
        let mut allowed = vec![];
        if let Ok(u) = Url::parse(ep) {
            allowed.push(host_of(&u));
        }
        allowed.extend(
            self.allowed_hosts()
                .into_iter()
                .map(|h| h.to_ascii_lowercase()),
        );
        if self.vet(ep, &allowed).is_err() {
            return;
        }
        let token = rec.refresh_token.as_deref().unwrap_or(&rec.access_token);
        let body = form_body(&[("token", token), ("client_id", &rec.client_id)]);
        let _ = tokio::time::timeout(
            Duration::from_secs(HTTP_TIMEOUT_S),
            self.http.send(
                "POST",
                ep,
                Some(("application/x-www-form-urlencoded".into(), body)),
                &allowed,
            ),
        )
        .await;
    }

    /// Les noms de serveurs qui ont des jetons mais ne sont plus dans `keep` sont révoqués.
    pub async fn revoke_missing(&self, known: &[String], keep: &[String]) {
        for n in known {
            if !keep.contains(n) {
                self.revoke(n).await;
            }
        }
    }

    /// L'en-tête `Authorization` d'un serveur, pour le transport HTTP.
    pub fn auth_for(self: &Arc<Self>, server: &str) -> Arc<dyn McpAuth> {
        Arc::new(ServerAuth {
            mgr: self.clone(),
            server: server.to_string(),
        })
    }
}

enum TokenError {
    Rejected,
    Transient,
}

struct Tokens {
    access: String,
    refresh: Option<String>,
    lifetime: i64,
}

struct ServerAuth {
    mgr: Arc<OAuthManager>,
    server: String,
}

#[async_trait]
impl McpAuth for ServerAuth {
    async fn authorization(&self) -> Option<String> {
        self.mgr.bearer(&self.server, false).await
    }

    async fn unauthorized(&self) -> bool {
        self.mgr.bearer(&self.server, true).await.is_some()
    }
}
