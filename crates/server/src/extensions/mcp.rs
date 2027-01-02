//! Le MCP du serveur : définitions lues dans `config.yaml` seulement,
//! secrets `${NOM}` résolus ici (`.env` puis environnement), pool paresseux branché
//! sur ses adaptateurs :
//!
//! - [`StdioLauncher`] : un serveur stdio est un processus du démon MCP (`mcp.socket`) ; sa
//!   fermeture attend la vraie fin du processus (la place reste comptée jusque-là) et un
//!   transport abandonné arrête le processus (`McpStdioHandle` envoie `McpStop` à sa chute) ;
//! - [`HttpLauncher`] : HTTP « streamable » dans le serveur, sans redirection ;
//! - [`StoreToolCache`] : `mcp_tool_cache` ; [`StoreEnablement`] : `extension_state`,
//!   tenu à jour par la route de bascule et relu à la création d'une session.
//!
//! Rien de ce module ne rend une valeur résolue : les lignes de liste montrent la valeur
//! **brute** du fichier masquée, les erreurs passent par `redact`, la fin de stderr d'un
//! processus n'est montrée (à l'app seulement, au test) qu'expurgée et coupée.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use neo_core::{DynamicTools, FrozenTool};
use neo_extensions::mcp::{
    config_hash, http_client, redact, Health, HealthInfo, HealthSettings, HttpTransport,
    McpDynamicTools, McpEnablement, McpError, McpGate, McpLauncher, McpObserver, McpPool,
    McpServerDef, McpToolCache, McpToolInfo, McpTransport, McpTransportKind, OnError, OsvChecker,
    OsvOutcome, PoolSettings, ToolGrant, ToolPins,
};
use neo_store::config::{
    read_secret, resolve_refs, validate_mcp_server, Config, McpServerEntry, PERSONAL_TOKEN_REF,
};
use neo_store::profiles::ProfileRegistry;
use neo_store::{effective_enabled, ExtKind, Store, StoreError};
use neo_tools::mcp_client::{ExitInfo, McpDaemonClient, McpPolicy, McpStdioHandle};
use neo_tools::wire::{McpFiles, McpIsolation, McpLimits};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

use super::mcp_oauth::{
    AuthOutcome, FileTokenStore, FlowView, GuardedHttp, OAuthConfig, OAuthManager,
};
use crate::log::Logger;

/// `pids.max` du sous-cgroup d'un serveur stdio.
const MCP_TASKS_MAX: u32 = 64;
/// Fin de stderr montrée dans l'erreur d'un test, au plus (caractères).
const STDERR_SHOWN: usize = 300;
/// Texte d'un test quand `mcp.enabled` est faux.
pub const MCP_DISABLED: &str = "MCP is disabled on this server (mcp.enabled)";

// ------------------------------------------------------------------ définitions

/// Ce qui entre dans l'empreinte : la façon de joindre le serveur, **non résolue** (une
/// rotation de secret ne périme pas le cache ; `enabled`, délais et filtres n'y sont pas).
fn canonical_entry(e: &McpServerEntry) -> Value {
    let mut v = json!({
        "url": e.url,
        "headers": e.headers,
        "command": e.command,
        "args": e.args,
        "env": e.env,
        "auth": e.auth,
    });
    // Les capacités sont négociées à `initialize` : les changer relance le serveur. Ajoutées
    // seulement quand elles sont vraies, pour ne pas changer l'empreinte des serveurs existants.
    if e.elicitation {
        v["elicitation"] = json!(true);
    }
    if e.sampling {
        v["sampling"] = json!(true);
    }
    if !e.network {
        v["network"] = json!(false);
    }
    if !e.files.is_default() {
        v["files"] = json!(e.files);
    }
    v
}

/// Résout les `${NOM}` d'une valeur ; les valeurs trouvées vont dans `secrets`.
fn resolve(home: &Path, v: &str, secrets: &RefCell<Vec<String>>) -> Result<String, String> {
    resolve_refs(v, |name| {
        // Filled in per person, never from the server's secrets (see `McpService::connection`).
        if format!("${{{name}}}") == PERSONAL_TOKEN_REF {
            return Some(PERSONAL_TOKEN_REF.to_owned());
        }
        let found = read_secret(home, name);
        if let Some(s) = &found {
            secrets.borrow_mut().push(s.clone());
        }
        found
    })
}

/// La définition prête pour le pool ; une entrée invalide ou un secret introuvable donnent une
/// définition en erreur (le serveur est alors indisponible avec ce texte).
pub fn server_def(
    home: &Path,
    name: &str,
    e: &McpServerEntry,
    allow_launchers: bool,
) -> McpServerDef {
    let secrets = RefCell::new(Vec::new());
    let mut error = validate_mcp_server(name, e, allow_launchers).err();
    let transport = match (&e.url, &e.command) {
        (Some(url), _) => {
            let mut headers = BTreeMap::new();
            for (k, v) in &e.headers {
                match resolve(home, v, &secrets) {
                    Ok(r) => {
                        headers.insert(k.clone(), r);
                    }
                    Err(m) => {
                        error.get_or_insert(m);
                    }
                }
            }
            McpTransportKind::Http {
                url: url.clone(),
                headers,
            }
        }
        (None, command) => {
            let mut env = BTreeMap::new();
            for (k, v) in &e.env {
                match resolve(home, v, &secrets) {
                    Ok(r) => {
                        env.insert(k.clone(), r);
                    }
                    Err(m) => {
                        error.get_or_insert(m);
                    }
                }
            }
            let mut args = Vec::new();
            for a in &e.args {
                match resolve(home, a, &secrets) {
                    Ok(r) => args.push(r),
                    Err(m) => {
                        error.get_or_insert(m);
                    }
                }
            }
            McpTransportKind::Stdio {
                command: command.clone().unwrap_or_default(),
                args,
                env,
            }
        }
    };
    let secrets = secrets.into_inner();
    McpServerDef {
        name: name.to_string(),
        transport,
        enabled_default: e.enabled,
        require_approval: e.require_approval,
        timeout: e.timeout_s.map(Duration::from_secs).unwrap_or_default(),
        include: e.tools.include.clone(),
        exclude: e.tools.exclude.clone(),
        ask: e.tools.ask.clone(),
        allow: e.tools.allow.clone(),
        network: e.network,
        files_read: e.files.read.clone(),
        files_write: e.files.write.clone(),
        config_hash: config_hash(&canonical_entry(e)),
        error: error.map(|m| redact(&m, &secrets)),
        secrets,
        oauth: e.auth.as_deref() == Some("oauth") && e.url.is_some(),
        personal: e.accounts.as_deref() == Some("personal") && e.url.is_some(),
        elicitation: e.elicitation,
        sampling: e.sampling,
    }
}

/// La définition d'un serveur de `all` : un serveur absent du `mcp_servers` de l'humain vient
/// d'un plugin et reçoit [`plugin_server_def`].
fn def_for(
    home: &Path,
    name: &str,
    e: &McpServerEntry,
    cfg: &Config,
    allow_launchers: bool,
) -> McpServerDef {
    // Un `npx -y <paquet>@x.y.z` du paquet listé dans `mcp.npm_packages` ne demande pas `allow_launchers`.
    let allow_launchers = allow_launchers || cfg.launcher_ok(e);
    let mut def = if cfg.mcp_servers.contains_key(name) {
        server_def(home, name, e, allow_launchers)
    } else {
        plugin_server_def(home, name, e, allow_launchers)
    };
    add_registries(home, cfg, &mut def);
    def
}

/// Enterprise package registries (`registries:`): the stdio servers (`npx`, `uvx`…) install from them. What the
/// server's own `env` sets wins; a credential variable that is missing makes the server unavailable (never a silent
/// fallback to the public registries).
fn add_registries(home: &Path, cfg: &Config, def: &mut McpServerDef) {
    if cfg.registries.is_empty() {
        return;
    }
    let McpTransportKind::Stdio { env, .. } = &mut def.transport else {
        return;
    };
    match cfg
        .registries
        .env(|k| neo_store::config::read_env_secret(home, k))
    {
        Ok((vars, secrets)) => {
            for (k, v) in vars {
                env.entry(k).or_insert(v);
            }
            def.secrets.extend(secrets);
        }
        Err(m) => {
            def.error.get_or_insert(m);
        }
    }
}

/// La définition d'un serveur MCP **fourni par un plugin** : l'approbation par appel
/// est forcée, et il ne peut ni utiliser OAuth, ni l'élicitation, ni le sampling, quoi que dise
/// son entrée : seul l'humain, dans son propre `mcp_servers`, les déclare.
pub fn plugin_server_def(
    home: &Path,
    name: &str,
    e: &McpServerEntry,
    allow_launchers: bool,
) -> McpServerDef {
    server_def(home, name, e, allow_launchers).restricted_to_plugin()
}

/// `loaded_rev` de `reload.mcp` : 12 hexadécimaux de l'empreinte de l'ensemble.
fn revision(defs: &[McpServerDef]) -> String {
    let mut h = Sha256::new();
    for d in defs {
        h.update(d.name.as_bytes());
        h.update(b"=");
        h.update(d.config_hash.as_bytes());
        h.update(if d.error.is_some() { b"!" } else { b";" });
    }
    h.finalize()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Une URL sans `userinfo`, ni requête, ni fragment (ils peuvent porter un secret).
pub fn shown_url(url: &str) -> String {
    let cut = url.find(['?', '#']).unwrap_or(url.len());
    let url = &url[..cut];
    let Some(i) = url.find("://") else {
        return url.to_string();
    };
    let (scheme, rest) = url.split_at(i + 3);
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    format!("{scheme}{host}{path}")
}

/// En dessous, une valeur d'`env` est entièrement masquée (8
/// caractères visibles sur 12 laissent deviner un secret littéral court).
const MASK_MIN_CHARS: usize = 24;

/// Valeur brute d'`env` masquée comme upstream (`abcd...wxyz`) à partir de
/// [`MASK_MIN_CHARS`] caractères, `***` sinon. Une référence `${NOM}` n'est jamais résolue ici.
pub fn masked(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() < MASK_MIN_CHARS {
        return "***".into();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}...{tail}")
}

// ------------------------------------------------------------------ adaptateurs

/// Ce qu'un processus stdio a laissé en mourant : sa fin de stderr, déjà expurgée et coupée.
type ExitNotes = Arc<Mutex<HashMap<String, String>>>;

/// Ce qui sépare les serveurs stdio les uns des autres sur cette machine, tel que le démon l'a dit au dernier
/// lancement. `None` : aucun lancement encore.
type IsolationSeen = Arc<Mutex<Option<McpIsolation>>>;

/// Ouvre un serveur stdio par le démon MCP.
pub struct StdioLauncher {
    daemon: Option<Arc<McpDaemonClient>>,
    limits: McpLimits,
    /// `mcp.require_isolation`.
    require_isolation: bool,
    /// Rempli à chaque lancement.
    isolation: IsolationSeen,
    exits: ExitNotes,
    log: SharedLog,
}

/// Le journal du service, remplaçable (tests) et partagé avec les transports.
type SharedLog = Arc<RwLock<Logger>>;

#[async_trait]
impl McpLauncher for StdioLauncher {
    async fn open(&self, def: &McpServerDef) -> Result<Box<dyn McpTransport>, McpError> {
        match &def.transport {
            McpTransportKind::Stdio { command, args, env } => {
                let daemon = self.daemon.as_ref().ok_or_else(|| {
                    McpError::Unavailable("the MCP daemon is not configured (mcp.socket)".into())
                })?;
                lock(&self.exits).remove(&def.name);
                let handle = daemon
                    .start(
                        &daemon_name(&def.name),
                        command,
                        args,
                        env,
                        self.limits,
                        &McpPolicy {
                            network: def.network,
                            files: McpFiles {
                                read: def.files_read.clone(),
                                write: def.files_write.clone(),
                            },
                            require_isolation: self.require_isolation,
                        },
                    )
                    .await
                    .map_err(|code| start_error(&code))?;
                let level = handle.isolation();
                if lock(&self.isolation).replace(level) != Some(level) {
                    self.note_isolation(level);
                }
                Ok(Box::new(StdioTransport {
                    name: def.name.clone(),
                    handle,
                    secrets: def.secrets.clone(),
                    exits: self.exits.clone(),
                    log: self.log.clone(),
                    closing: AtomicBool::new(false),
                }))
            }
            McpTransportKind::Http { .. } => {
                Err(McpError::Unavailable("not a stdio server".into()))
            }
        }
    }
}

impl StdioLauncher {
    fn note_isolation(&self, level: McpIsolation) {
        let log = self.log.read().unwrap_or_else(|p| p.into_inner());
        match level {
            McpIsolation::Full => log.info("mcp: stdio servers are isolated from each other"),
            McpIsolation::Partial => log.warn(
                "mcp: stdio servers cannot read each other's files and secrets, but can signal \
                 each other (needs Linux 6.12)",
            ),
            McpIsolation::Shared => log.warn(
                "mcp: stdio servers are NOT isolated from each other: one can read the files and \
                 secrets of the others (the MCP daemon found no Landlock, or is older than this server)",
            ),
        }
    }
}

/// The name under which the MCP daemon knows a process: its rule is `^[a-z0-9][a-z0-9_-]{0,31}$`
/// (cgroup directory). A global server keeps its name; the name of a profile's server
/// (`<profile>.<server>`) is turned into one the daemon accepts, unique thanks to a hash of the
/// full name.
fn daemon_name(pool_name: &str) -> String {
    if neo_store::config::valid_mcp_name(pool_name) {
        return pool_name.to_string();
    }
    let clean: String = pool_name
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(22)
        .collect();
    let digest = Sha256::digest(pool_name.as_bytes());
    let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{clean}-{hex}")
}

fn start_error(code: &str) -> McpError {
    match code {
        "mcp_limit" => McpError::Busy,
        "unavailable" | "not_ready" | "disconnected" | "queue_full" => {
            McpError::Unavailable("the MCP daemon is unreachable".into())
        }
        "timeout" => McpError::Timeout("start"),
        "mcp_network_refused" => McpError::Unavailable(
            "network: false cannot be applied here, so the server was not started (see \
             docs/administration/mcp-servers.md, network)"
                .into(),
        ),
        "mcp_isolation_refused" => McpError::Unavailable(
            "this machine cannot isolate the server as asked (mcp.require_isolation or files), so it \
             was not started (see docs/administration/mcp-servers.md, isolation)"
                .into(),
        ),
        "mcp_files_refused" => McpError::Unavailable(
            "files: a folder does not exist or can never be granted, so the server was not started \
             (the log of neo-mcp names it)"
                .into(),
        ),
        // Codes du démon (`mcp_not_absolute`, `mcp_not_executable`, `mcp_launcher`, …) : des
        // identifiants fixes, sans donnée de la requête.
        other => {
            let safe: String = other
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(64)
                .collect();
            McpError::Unavailable(format!("cannot start the server ({safe})"))
        }
    }
}

/// The lists that narrow the MCP tools of one agent (see [`McpService::tool_limits`]). `None` list:
/// no limit from that layer.
struct ToolLimits {
    global: Option<Vec<String>>,
    own: Option<Vec<String>>,
    deny_all: bool,
}

impl ToolLimits {
    fn none() -> ToolLimits {
        ToolLimits {
            global: None,
            own: None,
            deny_all: true,
        }
    }

    fn allows(&self, server: &str, tool: &str) -> bool {
        use neo_store::config::mcp_pattern_allows;
        !self.deny_all
            && self
                .global
                .as_ref()
                .is_none_or(|l| mcp_pattern_allows(l, server, tool))
            && self
                .own
                .as_ref()
                .is_none_or(|l| mcp_pattern_allows(l, server, tool))
    }
}

/// Les noms des secrets qu'une valeur du fichier référence (`${NOM}`), jamais leur valeur.
fn secret_names(raw: &str) -> Vec<String> {
    let names = RefCell::new(Vec::new());
    let _ = resolve_refs(raw, |n| {
        names.borrow_mut().push(n.to_owned());
        Some(String::new())
    });
    names.into_inner()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Le tuyau d'un processus du démon MCP.
struct StdioTransport {
    /// The pool name of the server (the daemon knows it under [`daemon_name`]).
    name: String,
    handle: McpStdioHandle,
    secrets: Vec<String>,
    exits: ExitNotes,
    log: SharedLog,
    /// `close` demandé : la fin du processus est attendue, ni notée ni journalisée.
    closing: AtomicBool,
}

impl StdioTransport {
    fn note_exit(&self, info: &ExitInfo) {
        let tail = redact(&info.stderr_tail, &self.secrets);
        let tail: String = tail
            .chars()
            .rev()
            .take(STDERR_SHOWN)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let mut note = match (info.code, info.signal) {
            (Some(c), _) => format!("the server exited with code {c}"),
            (None, Some(s)) => format!("the server was killed by signal {s}"),
            _ => "the server exited".to_string(),
        };
        // Journal : texte fixe et nom du fichier de l'hôte seulement, jamais la fin de stderr.
        let head = note.trim_start_matches("the server ").to_string();
        self.log
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .warn(&format!("mcp: server '{}' {head}", self.name));
        if !tail.trim().is_empty() {
            note.push_str(": ");
            note.push_str(tail.trim());
        }
        lock(&self.exits).insert(self.name.clone(), note);
    }
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn send(&self, msg: Value) -> Result<(), McpError> {
        self.handle.send(msg).map_err(|e| match e.as_str() {
            "message_too_large" => McpError::TooLarge,
            _ => McpError::Closed,
        })
    }

    async fn recv(&self) -> Result<Value, McpError> {
        match self.handle.recv().await {
            Some(v) => Ok(v),
            None => {
                if let Some(info) = self.handle.exited() {
                    if !info.lost && !self.closing.load(Ordering::SeqCst) {
                        self.note_exit(&info);
                    }
                }
                Err(McpError::Closed)
            }
        }
    }

    /// Attend la fin réelle du processus (borné par le client du démon).
    async fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = self.handle.stop().await;
    }

    fn is_stdio(&self) -> bool {
        true
    }
}

/// Ouvre un serveur HTTP « streamable » (aucune redirection suivie).
#[derive(Default)]
pub struct HttpLauncher {
    /// Jetons OAuth des serveurs `auth: oauth` (posés dans l'en-tête `Authorization`).
    oauth: Option<Arc<OAuthManager>>,
}

#[async_trait]
impl McpLauncher for HttpLauncher {
    async fn open(&self, def: &McpServerDef) -> Result<Box<dyn McpTransport>, McpError> {
        match &def.transport {
            McpTransportKind::Http { url, headers } => {
                let auth = match (&self.oauth, def.oauth) {
                    (Some(m), true) => Some(m.auth_for(&def.name)),
                    // `auth: oauth` sans gestionnaire : aucune requête sans jeton.
                    (None, true) => {
                        return Err(McpError::Unavailable("OAuth is not available".into()))
                    }
                    _ => None,
                };
                let t = HttpTransport::new_with_auth(
                    url,
                    headers
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    http_client()?,
                    auth,
                )?;
                Ok(Box::new(t))
            }
            McpTransportKind::Stdio { .. } => {
                Err(McpError::Unavailable("not an HTTP server".into()))
            }
        }
    }
}

/// Aiguille vers le lanceur du transport.
struct Launchers {
    stdio: StdioLauncher,
    http: HttpLauncher,
    /// Contrôle OSV des paquets lancés par un lanceur ; vide : aucun contrôle.
    osv: OsvSlot,
    log: SharedLog,
}

type OsvSlot = Arc<RwLock<Option<Arc<OsvChecker>>>>;

#[async_trait]
impl McpLauncher for Launchers {
    async fn open(&self, def: &McpServerDef) -> Result<Box<dyn McpTransport>, McpError> {
        if let McpTransportKind::Stdio { command, args, .. } = &def.transport {
            let osv = self.osv.read().unwrap_or_else(|p| p.into_inner()).clone();
            if let Some(osv) = osv {
                match osv.check(command, args).await {
                    Ok(OsvOutcome::Warn(ids)) => {
                        self.log.read().unwrap_or_else(|p| p.into_inner()).warn(&format!(
                            "mcp: server '{}': its package has {} known vulnerability advisor(ies) ({})",
                            def.name,
                            ids.len(),
                            ids.join(", ")
                        ));
                    }
                    Ok(OsvOutcome::Clear) => {}
                    Err(why) => {
                        self.log
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .warn(&format!(
                                "mcp: server '{}' not started: OSV check refused it",
                                def.name
                            ));
                        return Err(McpError::Unavailable(why));
                    }
                }
            }
        }
        if def.is_stdio() {
            self.stdio.open(def).await
        } else {
            self.http.open(def).await
        }
    }
}

/// `mcp_tool_cache`. Une erreur de stockage vaut « pas de cache ».
pub struct StoreToolCache {
    store: Store,
}

#[async_trait]
impl McpToolCache for StoreToolCache {
    async fn get(&self, server: &str) -> Option<(String, Vec<McpToolInfo>)> {
        let server = neo_extensions::mcp::base_name(server);
        let (hash, json) = self.store.mcp_cache_get(server).await.ok()??;
        let tools = serde_json::from_str(&json).ok()?;
        Some((hash, tools))
    }

    async fn put(&self, server: &str, hash: &str, tools: &[McpToolInfo]) {
        let server = neo_extensions::mcp::base_name(server);
        if let Ok(json) = serde_json::to_string(tools) {
            let _ = self.store.mcp_cache_put(server, hash, &json).await;
        }
    }

    /// Les outils approuvés : une ligne de la même table sous la clé `pins:<serveur>`
    /// (un nom de serveur ne contient pas `:`, aucune collision).
    async fn get_pins(&self, server: &str) -> Option<ToolPins> {
        let server = neo_extensions::mcp::base_name(server);
        let (_, json) = self
            .store
            .mcp_cache_get(&format!("pins:{server}"))
            .await
            .ok()??;
        serde_json::from_str(&json).ok()
    }

    async fn put_pins(&self, server: &str, pins: &ToolPins) {
        let server = neo_extensions::mcp::base_name(server);
        if let Ok(json) = serde_json::to_string(pins) {
            let _ = self
                .store
                .mcp_cache_put(&format!("pins:{server}"), &pins.hash, &json)
                .await;
        }
    }
}

/// Journal des changements de santé : une ligne sans contenu (nom, états, compteur).
struct HealthLog {
    log: SharedLog,
}

impl McpObserver for HealthLog {
    fn health_changed(&self, server: &str, from: Health, to: Health, failures: u32) {
        let l = self.log.read().unwrap_or_else(|p| p.into_inner());
        let line = format!(
            "mcp: server '{server}' health {} -> {} ({failures} consecutive failure(s))",
            from.as_str(),
            to.as_str()
        );
        if to == Health::Ok || to == Health::Unknown {
            l.info(&line);
        } else {
            l.warn(&line);
        }
    }
}

/// Activation effective : l'état de la table (`extension_state`), sinon `enabled` du fichier.
/// Tant que la table n'a pas été chargée, tout serveur est **désactivé** (refus par défaut :
/// une désactivation enregistrée avant un redémarrage n'est jamais ignorée). Chargée une fois,
/// puis tenue à jour par [`McpService::set_enabled`], seul écrivain (jamais relue d'un bloc).
#[derive(Default)]
pub struct StoreEnablement {
    defaults: RwLock<BTreeMap<String, bool>>,
    overrides: RwLock<BTreeMap<String, bool>>,
    loaded: AtomicBool,
}

impl StoreEnablement {
    /// Defaults of the global servers; the defaults of the servers of profiles (`<profile>.<server>`)
    /// are kept (see [`StoreEnablement::set_group_defaults`]).
    fn set_defaults(&self, defs: &[McpServerDef]) {
        let mut d = self.defaults.write().unwrap_or_else(|p| p.into_inner());
        d.retain(|k, _| is_profile_key(k));
        d.extend(defs.iter().map(|x| (x.name.clone(), x.enabled_default)));
    }

    /// Replaces the defaults of the servers whose name starts with `prefix` (one profile's).
    fn set_group_defaults(&self, prefix: &str, defs: &[McpServerDef]) {
        let mut d = self.defaults.write().unwrap_or_else(|p| p.into_inner());
        d.retain(|k, _| !k.starts_with(prefix));
        d.extend(defs.iter().map(|x| (x.name.clone(), x.enabled_default)));
    }

    fn load(&self, map: BTreeMap<String, bool>) {
        *self.overrides.write().unwrap_or_else(|p| p.into_inner()) = map;
        self.loaded.store(true, Ordering::SeqCst);
    }

    fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }

    fn set(&self, name: &str, enabled: bool) {
        self.overrides
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name.to_string(), enabled);
    }
}

impl McpEnablement for StoreEnablement {
    fn is_enabled(&self, server: &str) -> bool {
        let server = neo_extensions::mcp::base_name(server);
        if !self.is_loaded() {
            return false;
        }
        let Some(default) = self
            .defaults
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(server)
            .copied()
        else {
            return false;
        };
        let o = self
            .overrides
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(server)
            .copied();
        effective_enabled(default, o)
    }
}

// ------------------------------------------------------------------ service

/// Une ligne de `GET /api/mcp/servers` / `mcp.servers.list`, rendue par la surface.
#[derive(Debug, Clone)]
pub struct ServerRow {
    pub name: String,
    pub http: bool,
    /// Déjà sans `userinfo` ni requête.
    pub url: Option<String>,
    pub command: Option<String>,
    /// Arguments du fichier (non résolus).
    pub args: Vec<String>,
    /// Noms et valeurs brutes masquées.
    pub env: Vec<(String, String)>,
    pub auth_header: bool,
    pub enabled: bool,
    pub include: Option<Vec<String>>,
    pub error: Option<String>,
    /// `ok`, `degraded`, `disabled` ou `unknown`.
    pub health: Health,
    /// Court, expurgé, sans URL ni contenu d'appel.
    pub last_error: Option<String>,
    pub restarts: u32,
    pub consecutive_failures: u32,
    /// Le serveur est vivant dans le pool à l'instant.
    pub connected: bool,
    /// `auth: oauth` sans jeton valide.
    pub needs_auth: bool,
    pub oauth: bool,
    /// OAuth in `enterprise` mode: `personal` (each person their own) or `shared` (one for everyone).
    pub accounts: Option<&'static str>,
    /// `connected`, `idle`, `degraded`, `failed`, `needs_auth`, `error` ou `disabled`.
    pub status: &'static str,
    /// Outils changés depuis leur approbation, en attente d'une nouvelle approbation.
    pub pending_changes: Vec<String>,
    /// Combien d'outils les NOUVELLES conversations reçoivent de ce serveur (serveurs globaux).
    pub offered: usize,
    /// Pourquoi un serveur activé ne leur en donne aucun : `untested`, `stale`, `health:<état>` ou
    /// `budget:<octets du serveur>:<octets restants>`.
    pub left_out: Option<String>,
    /// Ce qui est accordé au serveur et à ses outils, et ce qui en décide.
    pub grants: Value,
    /// Ses outils dépassent le budget : les conversations les chargent à la demande.
    pub on_demand: bool,
}

/// Issue d'un test.
pub enum TestOutcome {
    Ok(Vec<McpToolInfo>),
    Failed(String),
    Unknown,
}

struct Loaded {
    entries: BTreeMap<String, McpServerEntry>,
    defs: Vec<McpServerDef>,
    /// Ceux du `mcp_servers` de l'humain ; les autres viennent d'un plugin.
    mine: std::collections::BTreeSet<String>,
}

/// A server of a PROFILE is named `<profile>.<server>` in the pool: the name of a global server has
/// no dot (`^[a-z0-9][a-z0-9_-]{0,31}$`), so the two never collide and every mechanism keyed by the
/// name (tool cache, pins, health, OAuth, enablement) works unchanged.
fn is_profile_key(name: &str) -> bool {
    name.contains('.')
}

fn profile_prefix(profile: &str) -> String {
    format!("{profile}.")
}

/// What a profile's `config.yaml` declares under `mcp_servers` (the profile has its own servers:
/// they REPLACE the global ones, even when the list is empty or unreadable).
struct ProfileMcp {
    /// By plain server name.
    entries: BTreeMap<String, McpServerEntry>,
    /// Pool definitions, named `<profile>.<server>`.
    defs: Vec<McpServerDef>,
    /// Unreadable section: no server at all (never the global ones).
    unreadable: bool,
}

pub struct McpService {
    home: PathBuf,
    /// Data directory (root of `profiles/`).
    data_dir: PathBuf,
    store: Store,
    allow_launchers: bool,
    /// The MCP daemon, which the network check asks.
    daemon: Option<Arc<McpDaemonClient>>,
    /// `None` : `mcp.enabled` est faux (rien ne démarre jamais).
    pool: Option<Arc<McpPool>>,
    enablement: Arc<StoreEnablement>,
    loaded: RwLock<Loaded>,
    /// Servers declared by profiles (`mcp_servers` of their own `config.yaml`), by profile name.
    /// A profile absent here has no declaration: it gets the global servers.
    profile_mcp: RwLock<BTreeMap<String, ProfileMcp>>,
    exits: ExitNotes,
    isolation: IsolationSeen,
    reload_lock: tokio::sync::Mutex<()>,
    /// Sérialise le chargement de l'état d'activation et les bascules.
    toggle_lock: tokio::sync::Mutex<()>,
    log: SharedLog,
    /// OAuth des serveurs `auth: oauth` ; `None` sans `mcp.enabled`.
    oauth: Option<Arc<OAuthManager>>,
    /// Élicitation et sampling : le serveur hôte de la session.
    host: RwLock<Option<Arc<dyn neo_extensions::mcp::McpHost>>>,
    /// The file service, where what a connector sends back is kept (see `mcp_files`).
    files: RwLock<Option<Arc<neo_tools::client::ToolClient>>>,
    osv: OsvSlot,
    /// Pour dire les limites, tenues ailleurs.
    call_timeout: Duration,
    memory_max_mb: u64,
    governance: std::sync::OnceLock<Arc<crate::governance::Governance>>,
}

/// Why a call is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withheld {
    ServerOff,
    ServerGone,
    ToolOff,
    /// Not granted to this agent: `mcp.agent_tools`, `tools.mcp_tools` or the servers of its profile.
    NotThisAgent,
}

impl Withheld {
    pub fn as_str(self) -> &'static str {
        match self {
            Withheld::ServerOff => "server_off",
            Withheld::ServerGone => "server_gone",
            Withheld::ToolOff => "tool_off",
            Withheld::NotThisAgent => "not_this_agent",
        }
    }
}

#[async_trait]
impl McpGate for McpService {
    async fn keep(
        &self,
        server: &str,
        session_id: &str,
        secrets: &[String],
        result: neo_extensions::mcp::McpCallResult,
    ) -> neo_extensions::mcp::McpCallResult {
        let files = self.files.read().unwrap_or_else(|p| p.into_inner()).clone();
        super::mcp_files::keep(files, server, session_id, secrets, result).await
    }

    async fn account(&self, server: &str, session_id: &str) -> Option<String> {
        // Only where several people share the server does it matter whose name the connector sees.
        let g = self.governance.get().filter(|g| g.enterprise())?;
        let personal = self.pool.as_ref()?.def(server)?.personal;
        if !personal {
            return Some("with the server's shared access".to_owned());
        }
        let login = g.account_holder(session_id).await?;
        Some(format!("with the account of {login}"))
    }

    async fn route(&self, server: &str, tool: &str, session_id: &str) -> Result<String, String> {
        let Some(pool) = self.pool.as_ref() else {
            return Ok(server.to_owned());
        };
        let personal = pool.def(server).is_some_and(|d| d.personal);
        // Personal mode: one person, so the server's own connection is theirs.
        let Some(g) = self.governance.get().filter(|g| personal && g.enterprise()) else {
            return Ok(server.to_owned());
        };
        let Some(login) = g.account_holder(session_id).await else {
            return Err(format!(
                "MCP server '{server}' works with each person's own account, and this conversation has no single \
                 person behind this request (room, shared thread, someone else's conversation, or work without an \
                 owner): do not call it here"
            ));
        };
        let connection = self
            .connection(server, &login)
            .ok_or_else(|| McpError::Unknown(server.to_owned()).to_string())?;
        let signed_in = match self.takes_token(server) {
            true => self.saved_token(server, &login).is_some(),
            false => self.oauth_signed_in(&connection),
        };
        if !signed_in {
            return Err(format!(
                "the user has not connected their own account for '{server}' (or the authorization expired): ask \
                 them to connect it in Settings > My connections, then try again"
            ));
        }
        g.audit(
            &login,
            "mcp.account.use",
            &format!("{server}/{tool}"),
            "ok",
            json!({"session": session_id}),
        );
        Ok(connection)
    }

    async fn refusal(&self, server: &str, tool: &str, session_id: &str) -> Option<String> {
        let id = neo_store::SessionId(session_id.to_owned());
        // A conversation that cannot be read has no agent, so no grant.
        let Ok(session) = self.store.get_session(&id).await else {
            return Some(format!(
                "the grants of this conversation cannot be read: '{tool}' of MCP server '{server}' was not called"
            ));
        };
        let why = self.withheld(&session.profile, server, tool).await?;
        if let Some(g) = self.governance.get() {
            let owner = self.store.session_owner(&id).await.ok().flatten();
            g.audit(
                owner.as_deref().unwrap_or("server"),
                "mcp.tool.call",
                &format!("{server}/{tool}"),
                "denied",
                json!({"reason": why.as_str(), "agent": session.profile, "session": session_id}),
            );
        }
        Some(match why {
            Withheld::ServerOff => McpError::Disabled(server.to_owned()).to_string(),
            Withheld::ServerGone => McpError::Unknown(server.to_owned()).to_string(),
            Withheld::ToolOff => neo_extensions::mcp::not_granted(server, tool),
            Withheld::NotThisAgent => format!(
                "the tool '{tool}' of MCP server '{server}' is not granted to this agent: \
                 do not call it again in this conversation"
            ),
        })
    }
}

/// Pourquoi une autorisation OAuth est refusée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    Unknown,
    /// Pas un serveur `auth: oauth` de l'humain (stdio, en-tête, plugin) : 400.
    NotOauth(&'static str),
    /// Échec de la découverte ou du réglage : texte court, sans secret.
    Failed(String),
}

impl McpService {
    /// `daemon` : le client du démon MCP (stdio), quand il est configuré.
    pub fn new(
        store: Store,
        config: &Config,
        home: &Path,
        daemon: Option<Arc<McpDaemonClient>>,
    ) -> Arc<McpService> {
        let m = &config.mcp;
        // `mcp_servers` plus ceux des plugins ACTIFS : validés pareil, `require_approval`.
        let all_servers = crate::plugins::effective_mcp_servers(config);
        let defs: Vec<McpServerDef> = all_servers
            .iter()
            .map(|(n, e)| def_for(home, n, e, config, m.allow_launchers))
            .collect();
        let enablement = Arc::new(StoreEnablement::default());
        enablement.set_defaults(&defs);
        let exits: ExitNotes = Arc::default();
        let isolation: IsolationSeen = Arc::default();
        let log: SharedLog = Arc::new(RwLock::new(Logger::stderr()));
        let oauth = m.enabled.then(|| {
            Arc::new(OAuthManager::new(
                OAuthConfig {
                    redirect_base: m.oauth.redirect_base.clone(),
                    allowed_hosts: m.oauth.allowed_hosts.clone(),
                },
                match neo_store::secrets::vault_for(home) {
                    Some(v) => {
                        Arc::new(super::mcp_oauth::VaultTokenStore::new(v, &config.data_dir))
                            as Arc<dyn super::mcp_oauth::TokenStore>
                    }
                    None => Arc::new(FileTokenStore::new(&config.data_dir)),
                },
                Arc::new(GuardedHttp),
            ))
        });
        let osv: OsvSlot = Arc::new(RwLock::new(m.osv_check.then(|| {
            Arc::new(OsvChecker::new(
                match m.osv_on_error {
                    neo_store::config::OsvOnError::Allow => OnError::Allow,
                    neo_store::config::OsvOnError::Deny => OnError::Deny,
                },
                Some(config.data_dir.join("cache").join("osv_check.json")),
            ))
        })));
        let asked = daemon.clone();
        let pool = m.enabled.then(|| {
            McpPool::new(
                PoolSettings {
                    max_live: m.max_live,
                    idle_timeout: Duration::from_secs(m.idle_timeout_s),
                    acquire_timeout: Duration::from_secs(m.acquire_timeout_s),
                    init_timeout: Duration::from_secs(m.init_timeout_s),
                    call_timeout: Duration::from_secs(m.call_timeout_s),
                    max_schema_bytes_per_session: m.max_schema_bytes_per_session,
                    health: HealthSettings {
                        ping_interval: Duration::from_secs(m.ping_interval_s),
                        ping_timeout: Duration::from_secs(m.ping_timeout_s),
                        max_consecutive_failures: m.max_consecutive_failures,
                        restart_backoff_base: Duration::from_secs(m.restart_backoff_s),
                        restart_backoff_max: Duration::from_secs(m.restart_backoff_max_s),
                    },
                    pin_tools: m.pin_tools,
                },
                defs.clone(),
                Arc::new(Launchers {
                    stdio: StdioLauncher {
                        daemon,
                        limits: McpLimits {
                            memory_max_bytes: m.memory_max_mb * 1024 * 1024,
                            tasks_max: MCP_TASKS_MAX,
                        },
                        require_isolation: m.require_isolation,
                        isolation: isolation.clone(),
                        exits: exits.clone(),
                        log: log.clone(),
                    },
                    http: HttpLauncher {
                        oauth: oauth.clone(),
                    },
                    osv: osv.clone(),
                    log: log.clone(),
                }),
                Arc::new(StoreToolCache {
                    store: store.clone(),
                }),
                enablement.clone(),
            )
        });
        if let Some(p) = &pool {
            p.set_observer(Arc::new(HealthLog { log: log.clone() }));
        }
        let svc = Arc::new(McpService {
            home: home.to_path_buf(),
            data_dir: config.data_dir.clone(),
            store,
            allow_launchers: m.allow_launchers,
            daemon: asked,
            pool,
            enablement,
            loaded: RwLock::new(Loaded {
                entries: all_servers,
                defs,
                mine: config.mcp_servers.keys().cloned().collect(),
            }),
            profile_mcp: RwLock::new(BTreeMap::new()),
            exits,
            isolation,
            reload_lock: tokio::sync::Mutex::new(()),
            toggle_lock: tokio::sync::Mutex::new(()),
            log,
            oauth,
            host: RwLock::new(None),
            files: RwLock::new(None),
            osv,
            call_timeout: Duration::from_secs(m.call_timeout_s),
            memory_max_mb: m.memory_max_mb,
            governance: std::sync::OnceLock::new(),
        });
        // The servers the profiles declare (their own `mcp_servers`), known before any session.
        svc.sync_all_profiles();
        svc.sync_clients();
        svc
    }

    /// The client of the MCP daemon, when there is one.
    pub fn daemon(&self) -> Option<&Arc<McpDaemonClient>> {
        self.daemon.as_ref()
    }

    /// Remplace le journal (tests) ; les transports stdio le partagent.
    pub fn set_logger(&self, log: Logger) {
        *self.log.write().unwrap_or_else(|p| p.into_inner()) = log;
    }

    fn log(&self) -> Logger {
        self.log.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Les outils `mcp__…` du noyau (avec `mcp.enabled` seulement).
    pub fn dynamic_tools(self: &Arc<Self>) -> Option<Arc<dyn DynamicTools>> {
        let host = self.host.read().unwrap_or_else(|p| p.into_inner()).clone();
        self.pool.as_ref().map(|p| {
            let mut t = McpDynamicTools::new(p.clone()).with_gate(self.clone());
            if let Some(h) = host {
                t = t.with_host(h);
            }
            Arc::new(t) as Arc<dyn DynamicTools>
        })
    }

    /// Tests : un contrôle OSV qui parle à un faux serveur local.
    #[doc(hidden)]
    pub fn set_osv_for_tests(&self, c: Arc<OsvChecker>) {
        *self.osv.write().unwrap_or_else(|p| p.into_inner()) = Some(c);
    }

    /// Where files sent back by a connector are written.
    pub fn set_files(&self, files: Option<Arc<neo_tools::client::ToolClient>>) {
        *self.files.write().unwrap_or_else(|p| p.into_inner()) = files;
    }

    /// Branche l'hôte des requêtes de serveur (à appeler avant [`McpService::dynamic_tools`]).
    pub fn set_host(&self, host: Arc<dyn neo_extensions::mcp::McpHost>) {
        *self.host.write().unwrap_or_else(|p| p.into_inner()) = Some(host);
    }

    /// Charge l'état d'activation de la table (une seule fois ; à appeler avant de servir).
    /// Une erreur de stockage laisse tout désactivé et sera retentée au prochain usage.
    pub async fn load_state(&self) {
        let _one = self.toggle_lock.lock().await;
        self.load_locked().await;
    }

    async fn load_locked(&self) {
        if self.enablement.is_loaded() {
            return;
        }
        match self.store.extension_overrides(ExtKind::Mcp).await {
            Ok(map) => self.enablement.load(map),
            Err(_) => self
                .log()
                .warn("mcp: activation state unreadable, every MCP server is disabled until it is"),
        }
    }

    pub fn knows(&self, name: &str) -> bool {
        self.loaded
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .entries
            .contains_key(name)
            || self
                .profile_mcp
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .any(|p| p.defs.iter().any(|d| d.name == name))
    }

    /// What a profile declares under `mcp_servers` now, with its definitions named
    /// `<profile>.<server>`. `None`: nothing declared (the profile gets the global servers).
    fn read_profile_mcp(&self, profile: &str) -> Option<ProfileMcp> {
        let registry = ProfileRegistry::new(self.data_dir.clone());
        match registry.mcp_servers(profile) {
            Ok(None) => None,
            Ok(Some(entries)) => {
                let defs = entries
                    .iter()
                    .map(|(n, e)| {
                        // Validated under its plain name, then given its pool name.
                        let mut d = server_def(&self.home, n, e, self.allow_launchers);
                        d.name = format!("{profile}.{n}");
                        d
                    })
                    .collect();
                Some(ProfileMcp {
                    entries,
                    defs,
                    unreadable: false,
                })
            }
            Err(m) => {
                self.log().warn(&format!(
                    "mcp: the servers of profile {profile:?} are unusable ({m}); none is offered to it"
                ));
                Some(ProfileMcp {
                    entries: BTreeMap::new(),
                    defs: Vec::new(),
                    unreadable: true,
                })
            }
        }
    }

    /// Re-reads the `mcp_servers` of a named profile and, when they changed, updates the pool.
    /// Unchanged servers keep their health and their live process.
    pub fn sync_profile(&self, profile: &str) {
        if profile == neo_store::profile::DEFAULT_PROFILE {
            return;
        }
        let fresh = self.read_profile_mcp(profile);
        let changed = {
            let cur = self.profile_mcp.read().unwrap_or_else(|p| p.into_inner());
            match (cur.get(profile), &fresh) {
                (None, None) => false,
                (Some(a), Some(b)) => a.entries != b.entries || a.unreadable != b.unreadable,
                _ => true,
            }
        };
        if !changed {
            return;
        }
        let prefix = profile_prefix(profile);
        let defs = fresh.as_ref().map(|f| f.defs.clone()).unwrap_or_default();
        self.enablement.set_group_defaults(&prefix, &defs);
        if let Some(pool) = &self.pool {
            pool.replace_group(&prefix, defs);
        }
        let mut w = self.profile_mcp.write().unwrap_or_else(|p| p.into_inner());
        match fresh {
            Some(f) => {
                w.insert(profile.to_string(), f);
            }
            None => {
                w.remove(profile);
            }
        }
    }

    fn sync_all_profiles(&self) {
        let registry = ProfileRegistry::new(self.data_dir.clone());
        for p in registry.list().iter().filter(|p| !p.is_default) {
            self.sync_profile(&p.name);
        }
    }

    /// Les serveurs du fichier, triés par nom, activation relue à l'instant.
    pub async fn rows(&self) -> Vec<ServerRow> {
        self.load_state().await;
        let pairs: Vec<(McpServerDef, McpServerEntry)> = {
            let loaded = self.loaded.read().unwrap_or_else(|p| p.into_inner());
            let mut pairs: Vec<(McpServerDef, McpServerEntry)> = loaded
                .defs
                .iter()
                .filter_map(|d| Some((d.clone(), loaded.entries.get(&d.name)?.clone())))
                .collect();
            // The servers of profiles, named `<profile>.<server>`.
            let profiles = self.profile_mcp.read().unwrap_or_else(|p| p.into_inner());
            for (profile, pm) in profiles.iter() {
                let prefix = profile_prefix(profile);
                for d in &pm.defs {
                    if let Some(e) = d.name.strip_prefix(&prefix).and_then(|n| pm.entries.get(n)) {
                        pairs.push((d.clone(), e.clone()));
                    }
                }
            }
            pairs
        };
        let live: Vec<String> = self
            .pool
            .as_ref()
            .map(|p| p.live().into_iter().map(|l| l.name).collect())
            .unwrap_or_default();
        // Ce que les nouvelles conversations reçoivent vraiment : le gel écarte des serveurs entiers (cache périmé,
        // serveur en panne, budget de la session) et l'interface doit le dire.
        let report = match &self.pool {
            Some(p) => Some(p.frozen_report_where(|n| !is_profile_key(n)).await),
            None => None,
        };
        let agents = self.agent_lists().await;
        let mut rows = Vec::new();
        for (d, e) in pairs {
            let listed = match &self.pool {
                Some(p) => p.cached_tools(&d.name).await,
                None => Vec::new(),
            };
            let grants = self.grants(&d, &e, &listed, &agents);
            let enabled = self.enablement.is_enabled(&d.name);
            let global = !is_profile_key(&d.name);
            let offered = match &report {
                Some(r) if global => {
                    let key = format!("mcp:{}:", d.name);
                    r.tools
                        .iter()
                        .filter(|t| t.provider_key.starts_with(&key))
                        .count()
                }
                _ => 0,
            };
            let left_out = match (&report, &self.pool) {
                (Some(r), Some(p)) if global && enabled && d.error.is_none() && offered == 0 => {
                    match r.left_out.iter().find(|(n, _)| *n == d.name) {
                        Some((_, why)) => Some(why.clone()),
                        None if p.cached_tools(&d.name).await.is_empty() => {
                            Some("untested".to_owned())
                        }
                        None => None,
                    }
                }
                _ => None,
            };
            let (health, pending) = match &self.pool {
                Some(p) => (
                    p.health(&d.name),
                    p.pending_drift(&d.name)
                        .await
                        .into_iter()
                        .map(|x| x.tool)
                        .collect(),
                ),
                None => (HealthInfo::default(), Vec::new()),
            };
            let oauth = d.oauth;
            // Personal accounts: each person signs in on their own page, the server itself has nothing to authorize.
            let personal = d.personal && self.governance.get().is_some_and(|g| g.enterprise());
            let needs_auth = oauth && !personal && !self.oauth_signed_in(&d.name);
            let connected = live.contains(&d.name);
            let status = if !enabled {
                "disabled"
            } else if d.error.is_some() {
                "error"
            } else if needs_auth {
                "needs_auth"
            } else if health.state == Health::Disabled {
                "failed"
            } else if health.state == Health::Degraded {
                "degraded"
            } else if connected {
                "connected"
            } else {
                "idle"
            };
            rows.push(ServerRow {
                name: d.name.clone(),
                http: e.url.is_some(),
                url: e.url.as_deref().map(shown_url),
                command: if e.url.is_some() {
                    None
                } else {
                    e.command.clone()
                },
                args: if e.url.is_some() {
                    Vec::new()
                } else {
                    e.args.clone()
                },
                env: e.env.iter().map(|(k, v)| (k.clone(), masked(v))).collect(),
                auth_header: e
                    .headers
                    .keys()
                    .any(|k| k.eq_ignore_ascii_case("authorization")),
                enabled,
                include: (!e.tools.include.is_empty()).then(|| e.tools.include.clone()),
                error: d.error.clone(),
                health: health.state,
                last_error: health.last_error,
                restarts: health.restarts,
                consecutive_failures: health.consecutive_failures,
                connected,
                needs_auth,
                oauth,
                accounts: self
                    .governance
                    .get()
                    .filter(|g| oauth && g.enterprise())
                    .map(|_| if personal { "personal" } else { "shared" }),
                status,
                pending_changes: pending,
                offered,
                left_out,
                grants,
                on_demand: global
                    && report
                        .as_ref()
                        .is_some_and(|r| r.deferred.contains(&d.name)),
            });
        }
        rows
    }

    /// `mcp.agent_tools` : les agents que l'administrateur a limités, et à quoi. `None` : illisible, donc rien d'accordé.
    async fn agent_lists(&self) -> Option<BTreeMap<String, Vec<String>>> {
        let home = self.home.clone();
        tokio::task::spawn_blocking(move || Config::load(&home).ok().map(|c| c.mcp.agent_tools))
            .await
            .ok()
            .flatten()
    }

    /// Les droits effectifs d'un serveur, chacun avec ce qui en décide. Des noms seulement : aucune valeur de secret.
    fn grants(
        &self,
        d: &McpServerDef,
        e: &McpServerEntry,
        listed: &[McpToolInfo],
        agents: &Option<BTreeMap<String, Vec<String>>>,
    ) -> Value {
        let source = match d.name.split_once('.') {
            Some((profile, _)) => format!("profile:{profile}"),
            None if self.is_mine(&d.name) => "config".to_owned(),
            None => "plugin".to_owned(),
        };
        let stdio = d.is_stdio();
        let mut credentials: Vec<String> = e
            .env
            .values()
            .chain(e.headers.values())
            .chain(&e.args)
            .flat_map(|v| secret_names(v))
            .collect();
        credentials.extend(e.oauth.iter().filter_map(|o| o.client_secret_env.clone()));
        credentials.sort();
        credentials.dedup();
        let timeout = if d.timeout.is_zero() {
            self.call_timeout
        } else {
            d.timeout
        };
        let mut limits = json!({
            "timeout_s": timeout.as_secs(),
            "output_bytes": neo_extensions::mcp::MCP_OUTPUT_MAX_BYTES,
        });
        if stdio {
            limits["memory_mb"] = json!(self.memory_max_mb);
            limits["processes"] = json!(MCP_TASKS_MAX);
        }
        let limited: Vec<Value> = agents
            .iter()
            .flatten()
            .map(|(agent, l)| {
                let tools: Vec<&str> = l
                    .iter()
                    .filter_map(|p| p.split_once('/'))
                    .filter(|(s, _)| *s == d.name)
                    .map(|(_, t)| t)
                    .collect();
                json!({"agent": agent, "tools": tools})
            })
            .collect();
        json!({
            "source": source,
            // Un programme local agit depuis la machine ; un serveur distant reçoit ce qu'on lui envoie.
            "runs": if stdio { "local" } else { "remote" },
            "network": !stdio || d.network,
            "files": if stdio { "own_folder" } else { "none" },
            "files_read": d.files_read,
            "files_write": d.files_write,
            // `full`, `partial`, `shared` ; nul : serveur distant, ou aucun lancement encore.
            "isolation": lock(&self.isolation).filter(|_| stdio).map(McpIsolation::as_str),
            "approval": if d.require_approval { "ask" } else { "allow" },
            "credentials": credentials,
            "oauth": d.oauth,
            "elicitation": d.elicitation,
            "sampling": d.sampling,
            "limits": limits,
            "tools": listed.iter().map(|t| {
                let (g, from) = d.grant(&t.name);
                json!({"name": t.name, "grant": g.as_str(), "from": from})
            }).collect::<Vec<_>>(),
            "limited_agents": limited,
        })
    }

    /// Un serveur du `mcp_servers` de l'humain (sinon : d'un plugin).
    fn is_mine(&self, name: &str) -> bool {
        self.loaded
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .mine
            .contains(name)
    }

    /// OAuth : un jeton valide (ou rafraîchissable) est gardé pour ce serveur.
    fn oauth_signed_in(&self, name: &str) -> bool {
        self.oauth.as_ref().is_some_and(|o| o.signed_in(name))
    }

    /// Pousse au gestionnaire OAuth les clients déclarés (`mcp_servers.<nom>.oauth`), secrets résolus
    /// depuis `.env` / le coffre : jamais écrits dans la configuration ni rendus par l'API.
    fn sync_clients(&self) {
        let Some(o) = &self.oauth else { return };
        let loaded = self.loaded.read().unwrap_or_else(|p| p.into_inner());
        let mut map = std::collections::HashMap::new();
        for (name, e) in &loaded.entries {
            let (Some(c), Some(_)) = (&e.oauth, &e.url) else {
                continue;
            };
            if e.auth.as_deref() != Some("oauth") {
                continue;
            }
            map.insert(
                name.clone(),
                super::mcp_oauth::ClientSetting {
                    grant: if c.grant == "client_credentials" {
                        super::mcp_oauth::ClientGrant::ClientCredentials
                    } else {
                        super::mcp_oauth::ClientGrant::AuthorizationCode
                    },
                    client_id: c.client_id.clone(),
                    client_secret: c
                        .client_secret_env
                        .as_deref()
                        .and_then(|n| read_secret(&self.home, n)),
                    scope: c.scope.clone(),
                    offline: c.offline,
                    token_url: c.token_url.clone(),
                    send_resource: c.send_resource,
                },
            );
        }
        o.set_clients(map);
    }

    /// The name of `login`'s own connection to a server with personal accounts.
    fn connection(&self, server: &str, login: &str) -> Option<String> {
        let pool = self.pool.as_ref()?;
        let token = self.saved_token(server, login);
        pool.instance(
            server,
            &super::person_key(login),
            token.as_deref().map(|t| (PERSONAL_TOKEN_REF, t)),
        )
    }

    /// Whether `server` works with a token each person saves (`${PERSONAL_TOKEN}`), not with a sign-in.
    pub fn takes_token(&self, server: &str) -> bool {
        let loaded = self.loaded.read().unwrap_or_else(|p| p.into_inner());
        loaded
            .defs
            .iter()
            .any(|d| d.name == server && d.personal && !d.oauth)
    }

    /// The vault entry of `login`'s token for `server`.
    fn token_name(server: &str, login: &str) -> String {
        format!(
            "NEO_CONNECTOR_{}_{}",
            super::person_key(server),
            super::person_key(login)
        )
    }

    fn saved_token(&self, server: &str, login: &str) -> Option<String> {
        neo_store::secrets::vault_for(&self.home)?.get(&Self::token_name(server, login))
    }

    /// Keeps `login`'s own token for `server` in the vault.
    pub fn save_token(&self, server: &str, login: &str, token: &str) -> Result<(), AuthError> {
        if !self.takes_token(server) {
            return Err(AuthError::Unknown);
        }
        let token = token.trim();
        if token.is_empty() || token.len() > 4096 || token.chars().any(char::is_control) {
            return Err(AuthError::Failed(
                "a token is one line of at most 4096 characters".into(),
            ));
        }
        neo_store::secrets::vault_for(&self.home)
            .filter(|v| v.is_available())
            .ok_or_else(|| {
                AuthError::Failed(
                    "personal tokens need neo's vault (vault.key_file or NEO_VAULT_KEY)".into(),
                )
            })?
            .set(&Self::token_name(server, login), token)
            .map_err(|e| AuthError::Failed(e.to_string()))
    }

    /// Opens `login`'s connection with the token just saved and asks for the tools (#168): what went wrong, without
    /// the token, or `None` when the connector answered.
    pub async fn try_token(&self, server: &str, login: &str) -> Option<String> {
        let name = self.connection(server, login)?;
        let pool = self.pool.as_ref()?;
        // A connection opened with the token from before is not the one to try.
        pool.disable(&name);
        match tokio::time::timeout(std::time::Duration::from_secs(15), pool.test(&name)).await {
            Ok(Ok(_)) => None,
            Ok(Err(e)) => {
                let secrets = self
                    .saved_token(server, login)
                    .into_iter()
                    .collect::<Vec<_>>();
                Some(redact(&e.to_string(), &secrets))
            }
            Err(_) => Some("the connector did not answer in time".to_owned()),
        }
    }

    /// The servers with personal accounts, and whether `login` is connected to each.
    pub fn connections(&self, login: &str) -> Vec<(String, bool)> {
        let loaded = self.loaded.read().unwrap_or_else(|p| p.into_inner());
        let personal: Vec<String> = loaded
            .defs
            .iter()
            .filter(|d| d.personal && d.error.is_none())
            .map(|d| d.name.clone())
            .collect();
        drop(loaded);
        personal
            .into_iter()
            .map(|n| {
                let key = format!(
                    "{n}{}{}",
                    neo_extensions::mcp::INSTANCE_MARK,
                    super::person_key(login)
                );
                let on = match self.takes_token(&n) {
                    true => self.saved_token(&n, login).is_some(),
                    false => self.oauth_signed_in(&key),
                };
                (n, on)
            })
            .collect()
    }

    /// `login` signs in to their own account on `name`.
    pub async fn connect(
        &self,
        name: &str,
        login: &str,
        owner: &str,
    ) -> Result<AuthOutcome, AuthError> {
        let url = {
            let loaded = self.loaded.read().unwrap_or_else(|p| p.into_inner());
            if !loaded.defs.iter().any(|d| d.name == name && d.personal) {
                return Err(AuthError::Unknown);
            }
            loaded.entries.get(name).and_then(|e| e.url.clone())
        };
        let (Some(url), Some(o)) = (url, &self.oauth) else {
            return Err(AuthError::Failed(MCP_DISABLED.into()));
        };
        if !neo_store::secrets::vault_for(&self.home).is_some_and(|v| v.is_available()) {
            return Err(AuthError::Failed(
                "personal accounts need neo's vault (vault.key_file or NEO_VAULT_KEY)".into(),
            ));
        }
        let connection = self.connection(name, login).ok_or(AuthError::Unknown)?;
        self.sync_clients();
        o.begin(&connection, &url, owner)
            .await
            .map(AuthOutcome::Redirect)
            .map_err(AuthError::Failed)
    }

    /// Revokes and deletes `login`'s own tokens for one server.
    pub async fn disconnect(&self, name: &str, login: &str) {
        let key = format!(
            "{name}{}{}",
            neo_extensions::mcp::INSTANCE_MARK,
            super::person_key(login)
        );
        if let Some(o) = &self.oauth {
            o.revoke(&key).await;
        }
        if let Some(v) = neo_store::secrets::vault_for(&self.home) {
            let _ = v.remove(&Self::token_name(name, login));
        }
        if let Some(p) = &self.pool {
            p.disable(&key);
        }
    }

    /// A login is erased: every account it connected is revoked.
    pub async fn forget_accounts(&self, login: &str) {
        let names: Vec<String> = self.connections(login).into_iter().map(|c| c.0).collect();
        for n in names {
            self.disconnect(&n, login).await;
        }
    }

    pub fn oauth(&self) -> Option<&Arc<OAuthManager>> {
        self.oauth.as_ref()
    }

    /// `POST /api/mcp/servers/{name}/auth` : lance l'autorisation ; rend l'adresse à ouvrir.
    pub async fn start_auth(&self, name: &str, owner: &str) -> Result<AuthOutcome, AuthError> {
        let url = {
            let loaded = self.loaded.read().unwrap_or_else(|p| p.into_inner());
            let Some(d) = loaded.defs.iter().find(|d| d.name == name) else {
                return Err(AuthError::Unknown);
            };
            if !d.oauth {
                return Err(AuthError::NotOauth(
                    "this server does not use OAuth (auth: oauth on an https url, set by a human)",
                ));
            }
            match loaded.entries.get(name).and_then(|e| e.url.clone()) {
                Some(u) => u,
                None => return Err(AuthError::NotOauth("stdio servers do not use OAuth")),
            }
        };
        let Some(o) = &self.oauth else {
            return Err(AuthError::Failed(MCP_DISABLED.into()));
        };
        self.sync_clients();
        let r = if o.is_client_credentials(name) {
            o.connect_client(name, &url)
                .await
                .map(|_| AuthOutcome::Done)
        } else {
            o.begin(name, &url, owner).await.map(AuthOutcome::Redirect)
        };
        r.map_err(|e| {
            self.log()
                .warn(&format!("mcp: oauth start for '{name}' failed"));
            AuthError::Failed(e)
        })
    }

    pub fn auth_flow(&self, id: &str, owner: &str) -> Option<FlowView> {
        self.oauth.as_ref()?.flow(id, owner)
    }

    pub fn cancel_auth(&self, id: &str, owner: &str) -> bool {
        self.oauth.as_ref().is_some_and(|o| o.cancel(id, owner))
    }

    /// Le retour du navigateur (route sans identification : le `state` est le secret).
    pub async fn auth_callback(
        &self,
        state: &str,
        code: Option<&str>,
        error: Option<&str>,
        iss: Option<&str>,
    ) -> Result<String, String> {
        let Some(o) = &self.oauth else {
            return Err("OAuth is not available".into());
        };
        let r = o.callback(state, code, error, iss).await;
        match &r {
            Ok(server) => {
                self.log().info(&format!(
                    "mcp: server '{}' signed in with OAuth",
                    neo_extensions::mcp::base_name(server)
                ));
                // The first person to connect teaches the server's list of tools.
                if let Some(p) = self
                    .pool
                    .as_ref()
                    .filter(|_| server.contains(neo_extensions::mcp::INSTANCE_MARK))
                {
                    if let Some((base, key)) = server.split_once(neo_extensions::mcp::INSTANCE_MARK)
                    {
                        p.instance(base, key, None);
                    }
                    let _ = p.test(server).await;
                }
            }
            Err(_) => self.log().warn("mcp: an OAuth authorization failed"),
        }
        r
    }

    /// Déconnexion : jetons révoqués (au mieux) et effacés, serveur arrêté.
    pub async fn sign_out(&self, name: &str) -> bool {
        if !self.knows(name) {
            return false;
        }
        if let Some(o) = &self.oauth {
            o.revoke(name).await;
        }
        if let Some(p) = &self.pool {
            p.disable(name);
        }
        true
    }

    /// Approuve de nouveau les outils changés d'un serveur ; `None` : tous ceux en
    /// attente. `Ok(None)` : serveur inconnu.
    pub async fn approve_tools(
        &self,
        name: &str,
        only: Option<&[String]>,
    ) -> Result<Option<Vec<String>>, String> {
        if !self.knows(name) {
            return Ok(None);
        }
        let Some(pool) = &self.pool else {
            return Err(MCP_DISABLED.into());
        };
        match pool.approve_tools(name, only).await {
            Ok(done) => {
                self.log().info(&format!(
                    "mcp: server '{name}': {} changed tool(s) approved again",
                    done.len()
                ));
                Ok(Some(done))
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// `tools/list` en direct (démarre le serveur si besoin et le laisse vivant). Erreurs
    /// expurgées ; la fin de stderr d'un processus mort y est ajoutée, expurgée aussi.
    pub async fn test(&self, name: &str) -> TestOutcome {
        if !self.knows(name) {
            return TestOutcome::Unknown;
        }
        let Some(pool) = &self.pool else {
            return TestOutcome::Failed(MCP_DISABLED.into());
        };
        // Une note laissée par une mort antérieure (pendant un appel) ne concerne pas ce test.
        lock(&self.exits).remove(name);
        match pool.test(name).await {
            Ok(tools) => TestOutcome::Ok(tools),
            Err(e) => {
                let secrets = pool.def(name).map(|d| d.secrets).unwrap_or_default();
                let mut msg = redact(&e.to_string(), &secrets);
                if let Some(note) = lock(&self.exits).remove(name) {
                    msg.push_str(" (");
                    msg.push_str(&note);
                    msg.push(')');
                }
                TestOutcome::Failed(redact(&msg, &secrets))
            }
        }
    }

    /// Enregistre l'activation d'un serveur **connu** (rend `false` sinon, sans effet). L'état
    /// est mis à jour AVANT `pool.disable` : les appels suivants échouent en `Disabled`.
    pub async fn set_enabled(&self, name: &str, enabled: bool) -> Result<bool, StoreError> {
        if !self.knows(name) {
            return Ok(false);
        }
        let _one = self.toggle_lock.lock().await;
        self.load_locked().await;
        self.store
            .set_extension_enabled(ExtKind::Mcp, name, enabled)
            .await?;
        self.enablement.set(name, enabled);
        if !enabled {
            if let Some(pool) = &self.pool {
                pool.disable(name);
            }
        }
        Ok(true)
    }

    /// Les outils figés dans une session créée maintenant (aucun serveur n'est ouvert).
    ///
    /// `profile`: a profile that declares `mcp_servers` of its own gets THOSE (they replace the
    /// global ones, even none); any other profile gets the global servers.
    pub async fn frozen_tools(&self, profile: &str) -> Vec<FrozenTool> {
        let Some(pool) = &self.pool else {
            return Vec::new();
        };
        self.load_state().await;
        self.sync_profile(profile);
        let own = self
            .profile_mcp
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(profile);
        let limits = self.tool_limits(profile).await;
        let prefix = profile_prefix(profile);
        // The pool names a profile's own server `<profile>.<server>`; the lists name it plainly.
        let plain = |pool_name: &str| -> String {
            pool_name
                .strip_prefix(&prefix)
                .unwrap_or(pool_name)
                .to_string()
        };
        let keep_tool = |server: &str, tool: &str| limits.allows(&plain(server), tool);
        if own {
            pool.frozen_tools_filtered(|n| n.starts_with(&prefix), keep_tool)
                .await
        } else {
            pool.frozen_tools_filtered(|n| !is_profile_key(n), keep_tool)
                .await
        }
    }

    /// The MCP tool lists that narrow what `profile` is offered: the administrator's list for it
    /// (`mcp.agent_tools`) and its own (`tools.mcp_tools`, only ever a further restriction). A list
    /// that cannot be read offers nothing (never a guessed, wider one).
    async fn tool_limits(&self, profile: &str) -> ToolLimits {
        let home = self.home.clone();
        let data_dir = self.data_dir.clone();
        let name = profile.to_string();
        tokio::task::spawn_blocking(move || {
            let global = match Config::load(&home) {
                Ok(c) => c.mcp.agent_tools.get(&name).cloned(),
                Err(_) => return ToolLimits::none(),
            };
            let own = match ProfileRegistry::new(data_dir).policy_doc(&name) {
                Ok(doc) => doc.and_then(|d| d.tools).and_then(|t| t.mcp_tools),
                Err(_) => return ToolLimits::none(),
            };
            ToolLimits {
                global,
                own,
                deny_all: false,
            }
        })
        .await
        .unwrap_or_else(|_| ToolLimits::none())
    }

    /// Why the agent `profile` may not use this tool now. The rule is the one of a new conversation
    /// ([`McpService::frozen_tools`]): an open one keeps its list of tools, not the right to call them.
    pub async fn withheld(&self, profile: &str, server: &str, tool: &str) -> Option<Withheld> {
        self.load_state().await;
        self.sync_profile(profile);
        if !self.enablement.is_enabled(server) {
            return Some(Withheld::ServerOff);
        }
        let Some(def) = self.pool.as_ref().and_then(|p| p.def(server)) else {
            return Some(Withheld::ServerGone);
        };
        let prefix = profile_prefix(profile);
        let own = self
            .profile_mcp
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(profile);
        // An agent with servers of its own has only those; nobody has those of another agent.
        if own != server.starts_with(&prefix) || (!own && is_profile_key(server)) {
            return Some(Withheld::NotThisAgent);
        }
        if def.grant(tool).0 == ToolGrant::Off {
            return Some(Withheld::ToolOff);
        }
        let plain = server.strip_prefix(&prefix).unwrap_or(server);
        if !self.tool_limits(profile).await.allows(plain, tool) {
            return Some(Withheld::NotThisAgent);
        }
        None
    }

    /// Where refused calls are recorded.
    pub fn set_governance(&self, g: Arc<crate::governance::Governance>) {
        let _ = self.governance.set(g);
    }

    /// The tools of a global server as last listed (what a test stores), for the pickers.
    pub async fn cached_tools(&self, server: &str) -> Vec<neo_extensions::mcp::McpToolInfo> {
        match &self.pool {
            Some(p) => p.cached_tools(server).await,
            None => Vec::new(),
        }
    }

    /// Relit `mcp_servers` de `config.yaml`, remplace les définitions, vide les échecs et
    /// arrête les serveurs vivants (un occupé à la fin de son appel). Les sessions
    /// ouvertes gardent leurs
    /// outils figés. Rend `loaded_rev`.
    pub async fn reload(&self) -> Result<String, String> {
        let _one = self.reload_lock.lock().await;
        let home = self.home.clone();
        let cfg = tokio::task::spawn_blocking(move || Config::load(&home))
            .await
            .map_err(|_| "reload aborted".to_string())?
            .map_err(|_| "config.yaml cannot be read; MCP servers unchanged".to_string())?;
        let servers = crate::plugins::effective_mcp_servers(&cfg);
        let defs: Vec<McpServerDef> = servers
            .iter()
            .map(|(n, e)| def_for(&self.home, n, e, &cfg, self.allow_launchers))
            .collect();
        let rev = revision(&defs);
        self.enablement.set_defaults(&defs);
        // The servers of the profiles are read again with the global ones (a rotated secret
        // reaches them too); the revision stays that of the global definitions.
        let registry = ProfileRegistry::new(self.data_dir.clone());
        let mut fresh_profiles: BTreeMap<String, ProfileMcp> = BTreeMap::new();
        for p in registry.list().iter().filter(|p| !p.is_default) {
            if let Some(f) = self.read_profile_mcp(&p.name) {
                self.enablement
                    .set_group_defaults(&profile_prefix(&p.name), &f.defs);
                fresh_profiles.insert(p.name.clone(), f);
            }
        }
        // Global definitions then those of the profiles: what the pool holds.
        let mut all: Vec<McpServerDef> = defs.clone();
        all.extend(fresh_profiles.values().flat_map(|f| f.defs.iter().cloned()));
        if let Some(pool) = &self.pool {
            // Un serveur vivant garde les secrets de son lancement (rotation dans `.env`) : ils
            // restent expurgés de ses sorties jusqu'à son arrêt (gardés jusqu'au rechargement
            // suivant).
            let live: Vec<String> = pool.live().into_iter().map(|l| l.name).collect();
            let mut old = self
                .loaded
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .defs
                .clone();
            old.extend(
                self.profile_mcp
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .values()
                    .flat_map(|p| p.defs.iter().cloned()),
            );
            for d in &mut all {
                if !live.contains(&d.name) {
                    continue;
                }
                if let Some(o) = old.iter().find(|o| o.name == d.name) {
                    for s in &o.secrets {
                        if !d.secrets.contains(s) {
                            d.secrets.push(s.clone());
                        }
                    }
                }
            }
            pool.reload(all.clone());
            // Tous les vivants s'arrêtent (un occupé à la fin de son appel) : la demande
            // suivante relance la définition relue.
            for name in live {
                pool.disable(&name);
            }
        }
        lock(&self.exits).clear();
        if let Some(o) = &self.oauth {
            let mut old: Vec<String> = self
                .loaded
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .defs
                .iter()
                .map(|d| d.name.clone())
                .collect();
            old.extend(
                self.profile_mcp
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .values()
                    .flat_map(|p| p.defs.iter().map(|d| d.name.clone())),
            );
            let keep: Vec<String> = all.iter().map(|d| d.name.clone()).collect();
            o.revoke_missing(&old, &keep).await;
        }
        let count = all.len();
        *self.profile_mcp.write().unwrap_or_else(|p| p.into_inner()) = fresh_profiles;
        *self.loaded.write().unwrap_or_else(|p| p.into_inner()) = Loaded {
            entries: servers,
            defs,
            mine: cfg.mcp_servers.keys().cloned().collect(),
        };
        self.sync_clients();
        self.log()
            .info(&format!("mcp: reloaded {count} server(s) (rev {rev})"));
        Ok(rev)
    }

    /// `(serveurs vivants, appels en cours)`.
    pub fn stats(&self) -> (usize, usize) {
        match &self.pool {
            Some(p) => {
                let live = p.live();
                (live.len(), live.iter().map(|l| l.in_flight).sum())
            }
            None => (0, 0),
        }
    }

    /// Arrête les serveurs vivants (fermetures attendues, bornées).
    pub async fn shutdown(&self) {
        if let Some(p) = &self.pool {
            p.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_lose_userinfo_query_and_fragment() {
        assert_eq!(
            shown_url("https://u:p@host:8443/mcp?key=s#f"),
            "https://host:8443/mcp"
        );
        assert_eq!(shown_url("https://host"), "https://host");
        assert_eq!(shown_url("https://a@b@host/x"), "https://host/x");
    }

    #[test]
    fn env_values_are_masked_only_when_long() {
        // `abcd...wxyz` à partir de 24 caractères seulement.
        assert_eq!(masked("fake-secret-value"), "***");
        assert_eq!(masked("abcdefghijklmnopqrstuvw"), "***");
        assert_eq!(masked("abcdefghijklmnopqrstuvwx"), "abcd...uvwx");
        assert_eq!(masked("${API_KEY}"), "***");
        assert_eq!(masked(""), "***");
    }

    #[test]
    fn secrets_are_resolved_and_recorded_never_in_the_hash() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".env"), "TOK=abcdef123456\n").unwrap();
        let e = McpServerEntry {
            url: Some("https://h/mcp".into()),
            headers: BTreeMap::from([("Authorization".into(), "Bearer ${TOK}".into())]),
            ..McpServerEntry::default()
        };
        let def = server_def(d.path(), "gh", &e, false);
        assert!(def.error.is_none());
        assert_eq!(def.secrets, ["abcdef123456"]);
        match &def.transport {
            McpTransportKind::Http { headers, .. } => {
                assert_eq!(headers["Authorization"], "Bearer abcdef123456")
            }
            _ => panic!(),
        }
        std::fs::write(d.path().join(".env"), "TOK=rotated-value-9\n").unwrap();
        let again = server_def(d.path(), "gh", &e, false);
        assert_eq!(
            again.config_hash, def.config_hash,
            "rotation keeps the cache"
        );
        let mut off = e.clone();
        off.enabled = false;
        assert_eq!(
            server_def(d.path(), "gh", &off, false).config_hash,
            def.config_hash
        );
    }

    #[test]
    fn a_missing_secret_makes_the_server_unavailable() {
        let d = tempfile::tempdir().unwrap();
        let e = McpServerEntry {
            command: Some("/bin/true".into()),
            env: BTreeMap::from([("K".into(), "${NOPE_NOT_SET_XYZ}".into())]),
            ..McpServerEntry::default()
        };
        let def = server_def(d.path(), "s", &e, false);
        assert_eq!(
            def.error.as_deref(),
            Some("environment variable NOPE_NOT_SET_XYZ is not set")
        );
    }

    #[test]
    fn the_revision_is_twelve_hex() {
        let r = revision(&[]);
        assert_eq!(r.len(), 12);
        assert!(r.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
