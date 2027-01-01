//! Pool de serveurs MCP paresseux et borné.
//!
//! - Un serveur démarre au premier appel ou test, jamais à la création d'une session.
//! - Seuls les serveurs stdio comptent dans `max_live` : vivants, en ouverture, en retrait
//!   et en cours d'arrêt. Un processus compte jusqu'à la fin réelle de son `close()`, y
//!   compris quand l'ouverture est abandonnée (appelant annulé, `init_timeout`) : le
//!   transport arrivé trop tard est fermé avant que sa place soit rendue. Une fermeture
//!   est bornée par [`MCP_CLOSE_GRACE`] : au-delà, la place est rendue (fermeture forcée,
//!   journalisée et comptée ; la limite du démon reste la défense en profondeur).
//! - Au-delà de `max_live`, le moins récemment utilisé **sans appel en cours** est arrêté ;
//!   sinon la demande attend dans une file FIFO bornée à [`MCP_ACQUIRE_QUEUE`] (au-delà :
//!   `Busy` immédiat), au plus `acquire_timeout`, puis `Busy`.
//! - Une seule ouverture à la fois par serveur, menée par une tâche du pool (l'annulation
//!   de l'appelant ne l'interrompt pas) : les demandes concurrentes en partagent l'issue.
//! - Inactivité : une tâche par serveur vivant dort jusqu'à `last_use + idle_timeout`,
//!   réveillée à chaque usage (aucun tick) ; un appel en cours n'est jamais coupé.
//! - Un serveur stdio mort (y compris pendant `initialize`) est retiré et relancé à la
//!   demande suivante ; plus de [`MCP_RESTARTS`] morts en [`MCP_RESTART_WINDOW`] le
//!   marquent en échec jusqu'au prochain `reload` ou `test`.
//! - Aucune tâche sans propriétaire : les tâches d'inactivité sont tenues par leur
//!   serveur, ouvertures et fermetures par le pool (`JoinSet`) ; [`McpPool::shutdown`] les
//!   attend au plus [`MCP_SHUTDOWN_GRACE`].
//!
//! - Santé (voir `health.rs`) : échecs de suite comptés, état `ok`/`degraded`/`disabled`,
//!   relance précédée d'un délai qui double (borné), `ping` périodique facultatif des serveurs
//!   vivants ; un serveur dégradé ou désactivé n'offre plus ses outils aux nouvelles sessions.
//! - Dérive des schémas (voir `schema_guard.rs`) : un outil dont la description ou le
//!   schéma change après son approbation n'est plus offert tant qu'il n'est pas ré-approuvé.
//!
//! Toute erreur, description, schéma ou nom d'outil rendu est expurgé des secrets
//! résolus du serveur.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use async_trait::async_trait;
use neo_core::{FrozenTool, MCP_MAX_DEFERRED_BYTES};
use serde_json::{json, Map, Value};
use tokio::sync::{oneshot, watch, Notify};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::health::{short_error, DEGRADED_AFTER};
use super::{
    clip, mcp_tool_name, redact, ClientCaps, Drift, Health, HealthInfo, HealthSettings,
    McpCallResult, McpClient, McpError, McpObserver, McpServerDef, McpToolInfo, McpTransport,
    ServerCall, ToolPins, MCP_DEFAULT_SCHEMA_BYTES_PER_SESSION, MCP_MAX_SCHEMA_BYTES_PER_SESSION,
    MCP_MAX_SCHEMA_BYTES_PER_TOOL, MCP_MAX_TOOLS_PER_SERVER,
};

/// Morts tolérées dans la fenêtre [`MCP_RESTART_WINDOW`] (la suivante marque l'échec).
pub const MCP_RESTARTS: usize = 3;
/// Fenêtre de comptage des morts.
pub const MCP_RESTART_WINDOW: Duration = Duration::from_secs(600);
/// Demandes en attente d'une place stdio, au plus (au-delà : `Busy` immédiat).
pub const MCP_ACQUIRE_QUEUE: usize = 8;
/// Description d'outil figée, au plus (octets, avant le préfixe `[MCP <serveur>] `).
pub const MCP_FROZEN_DESCRIPTION_MAX: usize = 1024;
/// Une fermeture (ou l'arrivée d'un transport tardif), au plus : 5 s de SIGTERM côté
/// démon, puis `cgroup.kill`, plus une marge.
pub const MCP_CLOSE_GRACE: Duration = Duration::from_secs(15);
/// Arrêt du pool, au plus.
pub const MCP_SHUTDOWN_GRACE: Duration = Duration::from_secs(20);
const TOO_MANY_RESTARTS: &str = "restarted too often; run reload.mcp";
const TOO_MANY_FAILURES: &str = "disabled after repeated failures; run reload.mcp";
const CREDENTIALS_REJECTED: &str =
    "the server rejected the configured header credentials (HTTP 401); fix them, then run reload.mcp";
const RESTARTING: &str = "MCP server is restarting after failures; try again later";
const SHUT_DOWN: &str = "MCP is shutting down";
const RELOADED: &str = "MCP server configuration changed during startup; try again";

/// Réglages du pool (`mcp.*` de la configuration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolSettings {
    /// Serveurs stdio vivants, au plus.
    pub max_live: usize,
    pub idle_timeout: Duration,
    pub acquire_timeout: Duration,
    /// Lancement, `initialize` et `tools/list`, chacun.
    pub init_timeout: Duration,
    /// Délai d'un appel quand la définition n'en donne pas.
    pub call_timeout: Duration,
    /// Budget des définitions figées par session (borné par le noyau à
    /// [`MCP_MAX_SCHEMA_BYTES_PER_SESSION`]).
    pub max_schema_bytes_per_session: usize,
    /// Surveillance de la santé.
    pub health: HealthSettings,
    /// Garde des schémas d'outils : un outil changé doit être ré-approuvé.
    pub pin_tools: bool,
}

impl Default for PoolSettings {
    fn default() -> Self {
        PoolSettings {
            max_live: 2,
            idle_timeout: Duration::from_secs(300),
            acquire_timeout: Duration::from_secs(30),
            init_timeout: Duration::from_secs(30),
            call_timeout: Duration::from_secs(120),
            max_schema_bytes_per_session: MCP_DEFAULT_SCHEMA_BYTES_PER_SESSION,
            health: HealthSettings::default(),
            pin_tools: true,
        }
    }
}

/// Ouvre le transport d'un serveur (stdio : par le démon MCP ; HTTP : en direct).
/// Le pool ferme toujours (`close()`) un transport qu'il a reçu, même trop tard.
#[async_trait]
pub trait McpLauncher: Send + Sync {
    async fn open(&self, def: &McpServerDef) -> Result<Box<dyn McpTransport>, McpError>;
}

/// Cache des outils découverts, indexé par l'empreinte de la définition.
#[async_trait]
pub trait McpToolCache: Send + Sync {
    async fn get(&self, server: &str) -> Option<(String, Vec<McpToolInfo>)>;
    async fn put(&self, server: &str, hash: &str, tools: &[McpToolInfo]);
    /// Les outils approuvés du serveur. Sans implémentation : aucune garde.
    async fn get_pins(&self, _server: &str) -> Option<ToolPins> {
        None
    }
    async fn put_pins(&self, _server: &str, _pins: &ToolPins) {}
}

/// Activation effective d'un serveur (état de l'app, sinon `enabled` du fichier).
pub trait McpEnablement: Send + Sync {
    fn is_enabled(&self, server: &str) -> bool;
}

/// Un serveur vivant (ou en retrait, son dernier appel en cours).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveServer {
    pub name: String,
    pub stdio: bool,
    pub in_flight: usize,
    /// Zéro pendant un appel.
    pub idle_for: Duration,
}

/// Outils figés et ce qui a été écarté (collisions de noms, tailles, budget, cache périmé).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrozenReport {
    pub tools: Vec<FrozenTool>,
    pub diagnostics: Vec<String>,
    /// Les serveurs activés dont AUCUN outil n'est proposé, avec la raison (pour l'interface : sans elle,
    /// « 30 sur 30 offerts » s'affiche pendant que l'agent n'en voit aucun).
    pub left_out: Vec<(String, String)>,
    /// The servers whose tools do not fit the budget: in `tools`, marked `deferred`.
    pub deferred: Vec<String>,
}

type OpenOutcome = Option<Result<(), McpError>>;
type LeaseReply = oneshot::Sender<Result<Lease, McpError>>;

struct Live {
    gen: u64,
    client: Arc<McpClient>,
    stdio: bool,
    hash: String,
    timeout: Duration,
    in_flight: usize,
    last_use: Instant,
    /// Réveille la tâche d'inactivité à chaque usage.
    touched: Arc<Notify>,
    idle: Option<JoinHandle<()>>,
}

impl Live {
    fn stop_idle(&mut self) {
        if let Some(h) = self.idle.take() {
            h.abort();
        }
    }
}

enum Slot {
    Opening {
        gen: u64,
        stdio: bool,
        done: watch::Receiver<OpenOutcome>,
    },
    Live(Live),
}

#[derive(Default)]
struct State {
    defs: BTreeMap<String, McpServerDef>,
    slots: HashMap<String, Slot>,
    /// Retirés (désactivés, rechargés, morts) dont un appel est encore en cours.
    retiring: Vec<(String, Live)>,
    /// Places stdio tenues par une fermeture ou un transport tardif pas encore finis.
    closing_stdio: usize,
    deaths: HashMap<String, VecDeque<Instant>>,
    /// Désactivés jusqu'à intervention, avec le texte rendu aux demandes.
    failed: HashMap<String, &'static str>,
    health: HashMap<String, HealthRec>,
    /// Serveurs dont les outils doivent être relistés (redémarrage après échec).
    relist: HashSet<String>,
    supervisor: bool,
    /// Désactivés pendant leur ouverture : retirés dès qu'elle finit.
    stop_after_open: HashSet<String>,
    /// File FIFO des demandes en attente d'une place stdio.
    queue: VecDeque<u64>,
    next_id: u64,
    shut: bool,
}

/// Compteurs de santé d'un serveur.
#[derive(Default)]
struct HealthRec {
    failures: u32,
    restarts: u32,
    seen_ok: bool,
    last_error: Option<String>,
    /// Pas de relance avant cet instant (délai croissant).
    next_retry: Option<Instant>,
}

impl State {
    fn state_of(&self, name: &str) -> Health {
        if self.failed.contains_key(name) {
            return Health::Disabled;
        }
        match self.health.get(name) {
            Some(h) if h.failures >= DEGRADED_AFTER => Health::Degraded,
            Some(h) if h.seen_ok => Health::Ok,
            _ => Health::Unknown,
        }
    }

    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn occupancy(&self) -> usize {
        let slots = self
            .slots
            .values()
            .filter(|s| match s {
                Slot::Opening { stdio, .. } => *stdio,
                Slot::Live(l) => l.stdio,
            })
            .count();
        slots + self.retiring.iter().filter(|(_, l)| l.stdio).count() + self.closing_stdio
    }

    fn is_opening(&self, name: &str, gen: u64) -> bool {
        matches!(self.slots.get(name), Some(Slot::Opening { gen: g, .. }) if *g == gen)
    }

    fn record_death(&mut self, name: &str, now: Instant) {
        let d = self.deaths.entry(name.to_string()).or_default();
        d.push_back(now);
        while d
            .front()
            .is_some_and(|t| now.duration_since(*t) > MCP_RESTART_WINDOW)
        {
            d.pop_front();
        }
        if d.len() > MCP_RESTARTS {
            self.failed.insert(name.to_string(), TOO_MANY_RESTARTS);
        }
    }
}

enum Step {
    Lease(Lease),
    /// Cette demande a lancé l'ouverture : elle en reçoit le bail.
    Open(oneshot::Receiver<Result<Lease, McpError>>),
    WaitOpen(watch::Receiver<OpenOutcome>),
    Wait,
    /// Délai avant la relance après des échecs de suite.
    Backoff(Instant),
}

/// Le pool. Construit par [`McpPool::new`] (toujours dans un `Arc`).
pub struct McpPool {
    me: Weak<McpPool>,
    settings: PoolSettings,
    launcher: Arc<dyn McpLauncher>,
    cache: Arc<dyn McpToolCache>,
    enablement: Arc<dyn McpEnablement>,
    state: Mutex<State>,
    /// Une place, une ouverture, une activation ou la file ont changé.
    changed: Notify,
    /// Ouvertures et fermetures en cours (ordre de verrouillage : `state` puis `tasks`).
    tasks: Mutex<JoinSet<()>>,
    forced: Arc<AtomicUsize>,
    observer: Mutex<Option<Arc<dyn McpObserver>>>,
    /// Tombe à l'arrêt du pool (tâche de ping).
    stop: CancellationToken,
}

impl Drop for McpPool {
    fn drop(&mut self) {
        let st = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        for s in st.slots.values_mut() {
            if let Slot::Live(l) = s {
                l.stop_idle();
            }
        }
        for (_, l) in &mut st.retiring {
            l.stop_idle();
        }
        // `tasks` est abandonné avec le pool : ses tâches sont arrêtées. Les clients
        // lâchés ne ferment pas leur transport : appeler `shutdown` avant.
    }
}

/// Un appel (ou test) en cours sur un serveur vivant.
struct Lease {
    pool: Arc<McpPool>,
    name: String,
    gen: u64,
    client: Arc<McpClient>,
    timeout: Duration,
    hash: String,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.pool.release(&self.name, self.gen);
    }
}

/// Place dans la file d'attente ; rendue à l'abandon (annulation, délai, erreur).
struct Ticket<'a> {
    pool: &'a McpPool,
    id: Option<u64>,
}

impl Ticket<'_> {
    /// Quitte la file (verrou tenu) ; vrai si la file a changé.
    fn leave(&mut self, st: &mut State) -> bool {
        match self.id.take() {
            Some(id) => {
                st.queue.retain(|x| *x != id);
                true
            }
            None => false,
        }
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.pool.lock().queue.retain(|x| *x != id);
            self.pool.changed.notify_waiters();
        }
    }
}

/// Une place stdio tenue par une fermeture : rendue quand la garde tombe.
struct Closing {
    pool: Weak<McpPool>,
    stdio: bool,
}

impl Drop for Closing {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade() {
            if self.stdio {
                let mut st = pool.lock();
                st.closing_stdio = st.closing_stdio.saturating_sub(1);
            }
            pool.changed.notify_waiters();
        }
    }
}

/// Expurge les textes d'une erreur (les noms de serveur ne sont pas des secrets).
pub(crate) fn redact_error(e: McpError, secrets: &[String]) -> McpError {
    match e {
        McpError::Unavailable(s) => McpError::Unavailable(redact(&s, secrets)),
        McpError::Protocol(s) => McpError::Protocol(redact(&s, secrets)),
        McpError::Remote { code, message } => McpError::Remote {
            code,
            message: redact(&message, secrets),
        },
        other => other,
    }
}

/// Expurge toutes les chaînes d'une valeur JSON, clés comprises (un schéma reste un
/// schéma : seules les valeurs secrètes deviennent `***`).
pub(crate) fn redact_value(v: &Value, secrets: &[String]) -> Value {
    match v {
        Value::String(s) => Value::String(redact(s, secrets)),
        Value::Array(a) => Value::Array(a.iter().map(|x| redact_value(x, secrets)).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (redact(k, secrets), redact_value(x, secrets)))
                .collect::<Map<String, Value>>(),
        ),
        other => other.clone(),
    }
}

fn leaks(s: &str, secrets: &[String]) -> bool {
    redact(s, secrets) != s
}

/// Liste d'outils expurgée : descriptions et schémas, outils dont le nom contient un
/// secret écartés. C'est la seule forme qui entre dans `mcp_tool_cache` (`neo.db`) et
/// qui sort d'un test : un secret renvoyé par le serveur n'est jamais écrit en clair, et
/// une valeur d'avant une rotation ne revient pas dans les sessions suivantes.
fn redact_tools(tools: Vec<McpToolInfo>, secrets: &[String]) -> Vec<McpToolInfo> {
    tools
        .into_iter()
        .filter(|t| !leaks(&t.name, secrets))
        .map(|t| McpToolInfo {
            description: redact(&t.description, secrets),
            input_schema: redact_value(&t.input_schema, secrets),
            name: t.name,
        })
        .collect()
}

/// `close()` borné ; vrai s'il a fini à temps.
async fn close_bounded(name: &str, transport_close: impl std::future::Future<Output = ()>) -> bool {
    if tokio::time::timeout(MCP_CLOSE_GRACE, transport_close)
        .await
        .is_ok()
    {
        return true;
    }
    eprintln!(
        "neo-extensions: MCP server '{name}' did not stop within {}s; its slot is released (forced close)",
        MCP_CLOSE_GRACE.as_secs()
    );
    false
}

impl McpPool {
    pub fn new(
        settings: PoolSettings,
        defs: Vec<McpServerDef>,
        launcher: Arc<dyn McpLauncher>,
        cache: Arc<dyn McpToolCache>,
        enablement: Arc<dyn McpEnablement>,
    ) -> Arc<McpPool> {
        let state = State {
            defs: defs.into_iter().map(|d| (d.name.clone(), d)).collect(),
            ..State::default()
        };
        Arc::new_cyclic(|me| McpPool {
            me: me.clone(),
            settings,
            launcher,
            cache,
            enablement,
            state: Mutex::new(state),
            changed: Notify::new(),
            tasks: Mutex::new(JoinSet::new()),
            forced: Arc::new(AtomicUsize::new(0)),
            observer: Mutex::new(None),
            stop: CancellationToken::new(),
        })
    }

    /// Branche l'observateur des changements de santé (journal sans contenu).
    pub fn set_observer(&self, o: Arc<dyn McpObserver>) {
        *self.observer.lock().unwrap_or_else(|e| e.into_inner()) = Some(o);
    }

    /// La santé d'un serveur (instantané).
    pub fn health(&self, server: &str) -> HealthInfo {
        let st = self.lock();
        let rec = st.health.get(server);
        HealthInfo {
            state: st.state_of(server),
            consecutive_failures: rec.map_or(0, |h| h.failures),
            restarts: rec.map_or(0, |h| h.restarts),
            last_error: rec.and_then(|h| h.last_error.clone()),
        }
    }

    /// Un échec : le serveur ne répond pas ou n'existe plus (verrou tenu). Compte, retient
    /// le dernier message (court, expurgé), fixe le délai avant la relance, désactive après
    /// `max_consecutive_failures`, marque les outils à relister.
    fn note_failure(&self, st: &mut State, name: &str, why: &str, now: Instant) {
        let before = st.state_of(name);
        let secrets = st
            .defs
            .get(name)
            .map(|d| d.secrets.clone())
            .unwrap_or_default();
        let rec = st.health.entry(name.to_string()).or_default();
        rec.failures = rec.failures.saturating_add(1);
        rec.last_error = Some(short_error(why, &secrets));
        let wait = self.settings.health.backoff(rec.failures);
        rec.next_retry = (!wait.is_zero()).then(|| now + wait);
        let failures = rec.failures;
        if failures
            >= self
                .settings
                .health
                .max_consecutive_failures
                .max(DEGRADED_AFTER)
        {
            st.failed
                .entry(name.to_string())
                .or_insert(TOO_MANY_FAILURES);
        }
        st.relist.insert(name.to_string());
        self.emit(name, before, st.state_of(name), failures);
    }

    /// Un vrai succès (appel, ping, test) : le compteur repart de zéro.
    fn note_success(&self, st: &mut State, name: &str) {
        let before = st.state_of(name);
        let rec = st.health.entry(name.to_string()).or_default();
        rec.failures = 0;
        rec.seen_ok = true;
        rec.last_error = None;
        rec.next_retry = None;
        self.emit(name, before, st.state_of(name), 0);
    }

    fn emit(&self, name: &str, from: Health, to: Health, failures: u32) {
        if from == to {
            return;
        }
        if let Some(o) = self
            .observer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            o.health_changed(name, from, to, failures);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// La définition courante d'un serveur.
    pub fn def(&self, server: &str) -> Option<McpServerDef> {
        self.lock().defs.get(server).cloned()
    }

    /// The connection of one person to `base` (`base@key`): its definition, made from the server's and made again
    /// when that one changed. `None`: no such server.
    pub fn instance(&self, base: &str, key: &str, own: Option<(&str, &str)>) -> Option<String> {
        let name = format!("{base}{}{key}", super::INSTANCE_MARK);
        let mut st = self.lock();
        let mut def = st.defs.get(base)?.clone();
        def.name.clone_from(&name);
        if let Some((placeholder, token)) = own {
            if let super::defs::McpTransportKind::Http { headers, .. } = &mut def.transport {
                for v in headers.values_mut() {
                    *v = v.replace(placeholder, token);
                }
            }
            def.secrets.push(token.to_owned());
        }
        if st
            .defs
            .get(&name)
            .is_none_or(|d| d.config_hash != def.config_hash || d.secrets != def.secrets)
        {
            st.defs.insert(name.clone(), def);
        }
        Some(name)
    }

    /// Fermetures abandonnées après [`MCP_CLOSE_GRACE`] depuis la création du pool.
    pub fn forced_closes(&self) -> usize {
        self.forced.load(Ordering::SeqCst)
    }

    fn secrets(&self, server: &str) -> Vec<String> {
        self.lock()
            .defs
            .get(server)
            .map(|d| d.secrets.clone())
            .unwrap_or_default()
    }

    /// `tools/call` sur le serveur (démarré si besoin). Erreurs expurgées ; le résultat
    /// est brut (l'outil le rend et l'expurge).
    pub async fn call(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<McpCallResult, McpError> {
        self.call_with(server, tool, args, cancel, None).await
    }

    /// [`McpPool::call`] avec le gestionnaire des requêtes que le serveur peut envoyer pendant
    /// l'appel (élicitation, sampling) : transmis seulement si la définition les a déclarés.
    pub async fn call_with(
        &self,
        server: &str,
        tool: &str,
        args: Value,
        cancel: &CancellationToken,
        host: Option<ServerCall>,
    ) -> Result<McpCallResult, McpError> {
        let secrets = self.secrets(server);
        let r = async {
            let lease = self.acquire(server, false, cancel).await?;
            let wants = self
                .lock()
                .defs
                .get(server)
                .is_some_and(|d| d.elicitation || d.sampling);
            let r = lease
                .client
                .call_tool_with(tool, args, lease.timeout, cancel, host.filter(|_| wants))
                .await;
            self.note_call(server, &lease, &r).await;
            // `notifications/tools/list_changed` ou redémarrage : le cache est rafraîchi
            // (au mieux) et la dérive des outils est relevée.
            let relist = self.lock().relist.remove(server);
            if r.is_ok() && (lease.client.tools_changed() || relist) {
                if let Ok(tools) = lease.client.list_tools(self.settings.init_timeout).await {
                    let tools = redact_tools(tools, &secrets);
                    self.cache.put(server, &lease.hash, &tools).await;
                    self.review_listing(server, &lease.hash, &tools).await;
                }
            }
            r
        }
        .await;
        r.map_err(|e| redact_error(e, &secrets))
    }

    /// Note l'issue d'un appel dans la santé : un succès remet le compteur à zéro ; un délai
    /// compte comme un échec sauf si le serveur répond à un `ping` (il est lent, pas mort) ;
    /// `Unavailable` compte ; `Closed` est compté par la mort détectée (`reap_dead`).
    async fn note_call(&self, server: &str, lease: &Lease, r: &Result<McpCallResult, McpError>) {
        let now = Instant::now();
        match r {
            Ok(_) => {
                let mut st = self.lock();
                self.note_success(&mut st, server);
            }
            Err(McpError::Timeout(_)) => {
                let alive = matches!(
                    lease.client.ping(self.settings.health.ping_timeout).await,
                    Ok(()) | Err(McpError::Remote { .. })
                );
                let mut st = self.lock();
                if alive {
                    // Le serveur répond : l'outil est lent, le serveur ne l'est pas.
                    self.note_success(&mut st, server);
                } else {
                    self.note_failure(&mut st, server, "the server did not answer in time", now);
                }
            }
            Err(e @ McpError::Unavailable(_)) => {
                let mut st = self.lock();
                self.note_failure(&mut st, server, &e.to_string(), now);
            }
            // `Closed` : la mort est comptée à la fin de l'appel (`reap_dead`), une seule fois.
            Err(McpError::Closed) => {}
            // Des en-têtes d'identifiants configurés (pas d'OAuth) refusés par un 401 : réessayer ne
            // sert à rien tant que l'humain ne les change pas. Le serveur est « parqué »
            // (désactivé) jusqu'à `reload.mcp`. Un 403 ne parque pas : ce peut être l'autorisation
            // d'un seul outil.
            Err(McpError::Remote { code: 401, .. }) => {
                let mut st = self.lock();
                let static_headers = st.defs.get(server).is_some_and(|d| {
                    !d.oauth
                        && matches!(&d.transport,
                            super::defs::McpTransportKind::Http { headers, .. } if !headers.is_empty())
                });
                if static_headers {
                    let before = st.state_of(server);
                    st.failed
                        .entry(server.to_string())
                        .or_insert(CREDENTIALS_REJECTED);
                    st.relist.insert(server.to_string());
                    let failures = st.health.get(server).map_or(0, |h| h.failures);
                    self.emit(server, before, st.state_of(server), failures);
                }
            }
            // Le serveur a répondu (erreur JSON-RPC, protocole, trop gros) ou l'appelant a
            // annulé : ce n'est pas un échec du serveur.
            Err(_) => {}
        }
    }

    /// Démarre le serveur si besoin (même désactivé, et même marqué en échec, ce qui lève
    /// l'échec), `tools/list` en direct, met le cache à jour et laisse le serveur vivant.
    /// Rendu expurgé : descriptions et schémas, outils dont le nom contient un secret
    /// écartés ; erreurs expurgées.
    pub async fn test(&self, server: &str) -> Result<Vec<McpToolInfo>, McpError> {
        let secrets = self.secrets(server);
        let never = CancellationToken::new();
        let r = async {
            let lease = self.acquire(server, true, &never).await?;
            let tools = lease.client.list_tools(self.settings.init_timeout).await;
            let tools = match tools {
                Ok(t) => t,
                Err(e) => {
                    if matches!(e, McpError::Timeout(_) | McpError::Unavailable(_)) {
                        let mut st = self.lock();
                        self.note_failure(&mut st, server, &e.to_string(), Instant::now());
                    }
                    return Err(e);
                }
            };
            let tools = redact_tools(tools, &secrets);
            self.cache.put(server, &lease.hash, &tools).await;
            self.review_listing(server, &lease.hash, &tools).await;
            {
                let mut st = self.lock();
                st.relist.remove(server);
                self.note_success(&mut st, server);
            }
            Ok(tools)
        }
        .await;
        r.map_err(|e| redact_error(e, &secrets))
    }

    /// Arrête le serveur dès qu'il n'a plus d'appel en cours ; une ouverture en cours est
    /// arrêtée dès qu'elle finit ; les demandes en file sont réveillées (et refusées par
    /// l'activation, à mettre à jour avant).
    pub fn disable(&self, server: &str) {
        {
            let mut st = self.lock();
            match st.slots.get(server) {
                Some(Slot::Live(_)) => {
                    if let Some(Slot::Live(l)) = st.slots.remove(server) {
                        self.retire(&mut st, server, l);
                    }
                }
                Some(Slot::Opening { .. }) => {
                    st.stop_after_open.insert(server.to_string());
                }
                None => {}
            }
        }
        self.changed.notify_waiters();
    }

    /// Nouvelles définitions : les serveurs vivants dont l'empreinte a changé, qui ont
    /// disparu ou sont devenus invalides sont arrêtés (à la fin de leur appel s'ils sont
    /// occupés) ; une ouverture en cours d'une ancienne définition est arrêtée à sa fin ;
    /// les échecs sont vidés.
    pub fn reload(&self, defs: Vec<McpServerDef>) {
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            st.defs = defs.into_iter().map(|d| (d.name.clone(), d)).collect();
            st.failed.clear();
            st.deaths.clear();
            st.health.clear();
            st.relist.clear();
            let stale: Vec<String> = st
                .slots
                .iter()
                .filter_map(|(n, s)| match s {
                    Slot::Live(l) => {
                        let keep = st
                            .defs
                            .get(n)
                            .is_some_and(|d| d.error.is_none() && d.config_hash == l.hash);
                        (!keep).then(|| n.clone())
                    }
                    // Vérifiée à la fin de l'ouverture.
                    Slot::Opening { .. } => None,
                })
                .collect();
            for n in stale {
                if let Some(Slot::Live(l)) = st.slots.remove(&n) {
                    self.retire(st, &n, l);
                }
            }
        }
        self.changed.notify_waiters();
    }

    /// Replaces the definitions whose name starts with `prefix` (the servers of one profile, named
    /// `<profile>.<server>`) by `defs`, leaving every other definition alone. Live servers of the
    /// group whose definition changed or disappeared are stopped (an in-flight call finishes);
    /// failures and health of the group are cleared.
    pub fn replace_group(&self, prefix: &str, defs: Vec<McpServerDef>) {
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            st.defs.retain(|n, _| !n.starts_with(prefix));
            for d in defs {
                st.defs.insert(d.name.clone(), d);
            }
            st.failed.retain(|n, _| !n.starts_with(prefix));
            st.deaths.retain(|n, _| !n.starts_with(prefix));
            st.health.retain(|n, _| !n.starts_with(prefix));
            st.relist.retain(|n| !n.starts_with(prefix));
            let stale: Vec<String> = st
                .slots
                .iter()
                .filter_map(|(n, s)| match s {
                    Slot::Live(l) if n.starts_with(prefix) => {
                        let keep = st
                            .defs
                            .get(n)
                            .is_some_and(|d| d.error.is_none() && d.config_hash == l.hash);
                        (!keep).then(|| n.clone())
                    }
                    _ => None,
                })
                .collect();
            for n in stale {
                if let Some(Slot::Live(l)) = st.slots.remove(&n) {
                    self.retire(st, &n, l);
                }
            }
        }
        self.changed.notify_waiters();
    }

    /// Serveurs vivants (et en retrait), triés par nom.
    pub fn live(&self) -> Vec<LiveServer> {
        let now = Instant::now();
        let st = self.lock();
        let view = |name: &str, l: &Live| LiveServer {
            name: name.to_string(),
            stdio: l.stdio,
            in_flight: l.in_flight,
            idle_for: if l.in_flight > 0 {
                Duration::ZERO
            } else {
                now.saturating_duration_since(l.last_use)
            },
        };
        let mut out: Vec<LiveServer> = st
            .slots
            .iter()
            .filter_map(|(n, s)| match s {
                Slot::Live(l) => Some(view(n, l)),
                Slot::Opening { .. } => None,
            })
            .chain(st.retiring.iter().map(|(n, l)| view(n, l)))
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Les outils à figer dans une nouvelle session ; les écarts sont journalisés.
    pub async fn frozen_tools(&self) -> Vec<FrozenTool> {
        self.frozen_tools_where(|_| true).await
    }

    /// Like [`McpPool::frozen_tools`], limited to the servers `keep` accepts (a session sees the
    /// global servers, or the servers of its profile: see `McpPool::replace_group`).
    pub async fn frozen_tools_where(&self, keep: impl Fn(&str) -> bool) -> Vec<FrozenTool> {
        self.frozen_tools_filtered(keep, |_, _| true).await
    }

    /// [`McpPool::frozen_tools_where`] plus a per-tool filter `keep_tool(server, tool)` (the pool
    /// name of the server and the tool's own name): a tool it refuses is never frozen.
    pub async fn frozen_tools_filtered(
        &self,
        keep: impl Fn(&str) -> bool,
        keep_tool: impl Fn(&str, &str) -> bool,
    ) -> Vec<FrozenTool> {
        let report = self.frozen_report_filtered(keep, keep_tool).await;
        for d in &report.diagnostics {
            eprintln!("neo-extensions: {d}");
        }
        report.tools
    }

    /// Serveurs activés, sans erreur, dont le cache est à l'empreinte courante, dans
    /// l'ordre des noms ; filtres `include`/`exclude` ; [`MCP_MAX_TOOLS_PER_SERVER`] outils ;
    /// un outil dont le nom contient un secret, une définition figée de plus de
    /// [`MCP_MAX_SCHEMA_BYTES_PER_TOOL`] octets ou dont le nom en recouvre un autre est
    /// écarté ; schémas et descriptions expurgés avant la mesure ; un serveur entier qui ne
    /// tient plus dans le budget de la session est chargé à la demande (les suivants peuvent
    /// tenir).
    pub async fn frozen_report(&self) -> FrozenReport {
        self.frozen_report_where(|_| true).await
    }

    /// [`McpPool::frozen_report`] limited to the servers `keep` accepts.
    pub async fn frozen_report_where(&self, keep: impl Fn(&str) -> bool) -> FrozenReport {
        self.frozen_report_filtered(keep, |_, _| true).await
    }

    /// The tools of a server as last listed (the cache a test fills), whatever the filters:
    /// what a person picks from. Empty when the server was never tested.
    pub async fn cached_tools(&self, server: &str) -> Vec<McpToolInfo> {
        self.cache
            .get(server)
            .await
            .map(|(_, tools)| tools)
            .unwrap_or_default()
    }

    /// [`McpPool::frozen_report_where`] plus a per-tool filter `keep_tool(server, tool)`.
    pub async fn frozen_report_filtered(
        &self,
        keep: impl Fn(&str) -> bool,
        keep_tool: impl Fn(&str, &str) -> bool,
    ) -> FrozenReport {
        let defs: Vec<McpServerDef> = self
            .lock()
            .defs
            .values()
            .filter(|d| keep(&d.name))
            .cloned()
            .collect();
        let budget = self
            .settings
            .max_schema_bytes_per_session
            .min(MCP_MAX_SCHEMA_BYTES_PER_SESSION);
        let mut report = FrozenReport::default();
        let mut used: HashMap<String, String> = HashMap::new();
        let mut total = 0usize;
        let mut on_demand = 0usize;
        for def in defs {
            if def.error.is_some() || !self.enablement.is_enabled(&def.name) {
                continue;
            }
            let Some((hash, tools)) = self.cache.get(&def.name).await else {
                continue;
            };
            if hash != def.config_hash {
                report.diagnostics.push(format!(
                    "MCP server '{}': cached tools are stale; test the server to refresh them",
                    def.name
                ));
                report.left_out.push((def.name.clone(), "stale".into()));
                continue;
            }
            let state = self.health(&def.name).state;
            if !state.offers_tools() {
                report.diagnostics.push(format!(
                    "MCP server '{}' left out: it is {} (test or reload it once it is back)",
                    def.name,
                    state.as_str()
                ));
                report
                    .left_out
                    .push((def.name.clone(), format!("health:{}", state.as_str())));
                continue;
            }
            let drifting: HashSet<String> = self
                .drift_of(&def.name, &hash, &tools)
                .await
                .into_iter()
                .map(|d| d.tool)
                .collect();
            if !drifting.is_empty() {
                report.diagnostics.push(format!(
                    "MCP server '{}': {} tool(s) changed since they were approved and are left \
                     out until approved again",
                    def.name,
                    drifting.len()
                ));
            }
            let mut mine: Vec<FrozenTool> = Vec::new();
            let mut names: HashMap<String, String> = HashMap::new();
            let mut size = 0usize;
            let kept = tools
                .iter()
                .filter(|t| def.include.is_empty() || def.include.contains(&t.name))
                .filter(|t| !def.exclude.contains(&t.name))
                .filter(|t| !drifting.contains(&t.name))
                .filter(|t| keep_tool(&def.name, &t.name))
                .take(MCP_MAX_TOOLS_PER_SERVER);
            for t in kept {
                if leaks(&t.name, &def.secrets) {
                    report.diagnostics.push(format!(
                        "MCP server '{}': a tool whose name contains a secret was left out",
                        def.name
                    ));
                    continue;
                }
                let name = mcp_tool_name(&def.name, &t.name);
                let origin = format!("{}/{}", def.name, t.name);
                if let Some(prev) = used.get(&name).or_else(|| names.get(&name)) {
                    report.diagnostics.push(format!(
                        "MCP tool '{origin}' left out: its name {name} is already taken by '{prev}'"
                    ));
                    continue;
                }
                let definition = json!({"type": "function", "function": {
                    "name": name,
                    "description": frozen_description(&def.name, &t.description, &def.secrets),
                    "parameters": redact_value(&normalize_schema(&t.input_schema), &def.secrets),
                }});
                let n = definition.to_string().len();
                if n > MCP_MAX_SCHEMA_BYTES_PER_TOOL {
                    report.diagnostics.push(format!(
                        "MCP tool '{origin}' left out: its definition is {n} bytes \
                         (limit {MCP_MAX_SCHEMA_BYTES_PER_TOOL})"
                    ));
                    continue;
                }
                size += n;
                names.insert(name, origin);
                mine.push(FrozenTool {
                    definition,
                    provider_key: format!("mcp:{}:{}", def.name, t.name),
                    deferred: false,
                });
            }
            if total + size <= budget {
                total += size;
            } else if on_demand + size <= MCP_MAX_DEFERRED_BYTES {
                on_demand += size;
                mine.iter_mut().for_each(|t| t.deferred = true);
                report.deferred.push(def.name.clone());
            } else {
                report.diagnostics.push(format!(
                    "MCP server '{}' left out: its tool definitions ({size} bytes) exceed \
                     the session budget ({} of {budget} bytes left)",
                    def.name,
                    budget - total
                ));
                report.left_out.push((
                    def.name.clone(),
                    format!("budget:{size}:{}", budget - total),
                ));
                continue;
            }
            used.extend(names);
            report.tools.extend(mine);
        }
        report
    }

    /// Arrête tout : serveurs vivants et en retrait fermés (chacun borné par
    /// [`MCP_CLOSE_GRACE`]), tâches d'inactivité arrêtées, ouvertures et fermetures en
    /// cours attendues ; le tout borné par [`MCP_SHUTDOWN_GRACE`], puis les tâches
    /// restantes sont arrêtées. Toute demande ultérieure échoue.
    pub async fn shutdown(&self) {
        self.stop.cancel();
        let clients: Vec<(String, Arc<McpClient>)> = {
            let mut st = self.lock();
            st.shut = true;
            st.queue.clear();
            let mut out = Vec::new();
            for (n, s) in st.slots.drain() {
                if let Slot::Live(mut l) = s {
                    l.stop_idle();
                    out.push((n, l.client));
                }
            }
            for (n, mut l) in st.retiring.drain(..) {
                l.stop_idle();
                out.push((n, l.client));
            }
            out
        };
        self.changed.notify_waiters();
        let mut set = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|e| e.into_inner()));
        for (n, c) in clients {
            let forced = self.forced.clone();
            set.spawn(async move {
                if !close_bounded(&n, c.close()).await {
                    forced.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
        let _ = tokio::time::timeout(MCP_SHUTDOWN_GRACE, async {
            while set.join_next().await.is_some() {}
        })
        .await;
        set.abort_all();
    }

    // ---------- acquisition ----------

    async fn acquire(
        &self,
        name: &str,
        test: bool,
        cancel: &CancellationToken,
    ) -> Result<Lease, McpError> {
        let deadline = Instant::now() + self.settings.acquire_timeout;
        let mut ticket = Ticket {
            pool: self,
            id: None,
        };
        loop {
            // Inscrit avant de relâcher le verrou : aucun réveil perdu.
            let mut notified = pin!(self.changed.notified());
            notified.as_mut().enable();
            {
                let st = self.lock();
                if !st.shut && !st.defs.contains_key(name) {
                    return Err(McpError::Unknown(name.to_string()));
                }
            }
            // À chaque tour : une demande en file est refusée dès la désactivation.
            if !test && !self.enablement.is_enabled(name) {
                return Err(McpError::Disabled(name.to_string()));
            }
            let (step, left_queue) = {
                let mut st = self.lock();
                self.step(&mut st, name, test, &mut ticket, deadline)?
            };
            if left_queue {
                self.changed.notify_waiters();
            }
            match step {
                Step::Lease(l) => return Ok(l),
                Step::Open(rx) => {
                    tokio::select! {
                        r = rx => match r {
                            Ok(Ok(lease)) => {
                                if !test && !self.enablement.is_enabled(name) {
                                    return Err(McpError::Disabled(name.to_string()));
                                }
                                return Ok(lease);
                            }
                            Ok(Err(e)) => return Err(e),
                            // Ouverture arrêtée (arrêt du pool) : on réessaie.
                            Err(_) => {}
                        },
                        _ = cancel.cancelled() => return Err(McpError::Cancelled),
                    }
                }
                Step::WaitOpen(mut rx) => {
                    tokio::select! {
                        r = rx.wait_for(Option::is_some) => {
                            if let Ok(Some(Err(e))) = r.as_deref() {
                                return Err(e.clone());
                            }
                        }
                        _ = cancel.cancelled() => return Err(McpError::Cancelled),
                    }
                }
                Step::Backoff(until) => {
                    tokio::select! {
                        _ = tokio::time::sleep_until(until) => {}
                        _ = notified => {}
                        _ = cancel.cancelled() => return Err(McpError::Cancelled),
                    }
                }
                Step::Wait => {
                    tokio::select! {
                        _ = notified => {}
                        _ = tokio::time::sleep_until(deadline) => return Err(McpError::Busy),
                        _ = cancel.cancelled() => return Err(McpError::Cancelled),
                    }
                }
            }
        }
    }

    /// Un pas d'acquisition, verrou tenu. Rend aussi si la demande a quitté la file.
    fn step(
        &self,
        st: &mut State,
        name: &str,
        test: bool,
        ticket: &mut Ticket<'_>,
        deadline: Instant,
    ) -> Result<(Step, bool), McpError> {
        if st.shut {
            return Err(McpError::Unavailable(SHUT_DOWN.into()));
        }
        let def = st
            .defs
            .get(name)
            .cloned()
            .ok_or_else(|| McpError::Unknown(name.to_string()))?;
        if let Some(e) = &def.error {
            return Err(McpError::Unavailable(e.clone()));
        }
        let now = Instant::now();
        self.reap_dead(st, now);
        if test {
            // Le test est une intervention : l'échec, les morts et le délai sont levés.
            let before = st.state_of(name);
            st.failed.remove(name);
            st.deaths.remove(name);
            st.health.remove(name);
            self.emit(name, before, st.state_of(name), 0);
        } else if let Some(why) = st.failed.get(name) {
            return Err(McpError::Unavailable((*why).into()));
        }
        match st.slots.get_mut(name) {
            Some(Slot::Live(l)) => {
                l.in_flight += 1;
                l.last_use = now;
                l.touched.notify_one();
                let lease = Lease {
                    pool: self
                        .me
                        .upgrade()
                        .ok_or_else(|| McpError::Unavailable(SHUT_DOWN.into()))?,
                    name: name.to_string(),
                    gen: l.gen,
                    client: l.client.clone(),
                    timeout: l.timeout,
                    hash: l.hash.clone(),
                };
                let left = ticket.leave(st);
                return Ok((Step::Lease(lease), left));
            }
            Some(Slot::Opening { done, .. }) => {
                // L'ouverture tient déjà une place : la tête de file est rendue.
                let done = done.clone();
                let left = ticket.leave(st);
                return Ok((Step::WaitOpen(done), left));
            }
            None => {}
        }
        // Relance après échecs de suite : on attend la fin du délai (ou on refuse tout de
        // suite si l'attente dépasse celle que l'appelant accepte).
        if let Some(until) = st
            .health
            .get(name)
            .and_then(|h| h.next_retry)
            .filter(|u| *u > now)
        {
            if until > deadline {
                return Err(McpError::Unavailable(RESTARTING.into()));
            }
            let left = ticket.leave(st);
            return Ok((Step::Backoff(until), left));
        }
        let stdio = def.is_stdio();
        if stdio {
            let my_turn = match ticket.id {
                Some(id) => st.queue.front() == Some(&id),
                None => st.queue.is_empty(),
            };
            if !(my_turn && self.make_room(st)) {
                if ticket.id.is_none() {
                    if st.queue.len() >= MCP_ACQUIRE_QUEUE {
                        return Err(McpError::Busy);
                    }
                    let id = st.next_id();
                    st.queue.push_back(id);
                    ticket.id = Some(id);
                }
                return Ok((Step::Wait, false));
            }
        }
        let Some(pool) = self.me.upgrade() else {
            return Err(McpError::Unavailable(SHUT_DOWN.into()));
        };
        let left = ticket.leave(st);
        if let Some(h) = st.health.get_mut(name).filter(|h| h.failures > 0) {
            h.restarts = h.restarts.saturating_add(1);
        }
        let gen = st.next_id();
        let (tx, rx) = watch::channel(None);
        let (lease_tx, lease_rx) = oneshot::channel();
        st.slots.insert(
            name.to_string(),
            Slot::Opening {
                gen,
                stdio,
                done: rx,
            },
        );
        let name = name.to_string();
        self.spawn_task(async move { pool.run_open(name, def, gen, tx, lease_tx).await });
        Ok((Step::Open(lease_rx), left))
    }

    /// Vrai s'il reste une place stdio. Sinon, si aucune fermeture n'est déjà en cours,
    /// arrête le moins récemment utilisé sans appel en cours (sa place se libère à la fin
    /// de sa fermeture) ; rend faux.
    fn make_room(&self, st: &mut State) -> bool {
        if st.occupancy() < self.settings.max_live {
            return true;
        }
        if st.closing_stdio > 0 {
            // Une place se libère déjà : rien à arrêter de plus.
            return false;
        }
        let victim = st
            .slots
            .iter()
            .filter_map(|(n, s)| match s {
                Slot::Live(l) if l.stdio && l.in_flight == 0 => Some((n.clone(), l.last_use)),
                _ => None,
            })
            .min_by_key(|(_, t)| *t)
            .map(|(n, _)| n);
        if let Some(n) = victim {
            if let Some(Slot::Live(mut l)) = st.slots.remove(&n) {
                l.stop_idle();
                self.close_later(st, &n, l.client, l.stdio);
            }
        }
        false
    }

    /// L'ouverture d'un serveur, tâche du pool : lancement (borné par `init_timeout` ; un
    /// transport arrivé trop tard est fermé, sa place tenue jusque-là), `initialize`, puis
    /// insertion ou fermeture si la définition a changé, le pool s'est arrêté ou le
    /// serveur a été désactivé entre-temps.
    async fn run_open(
        self: Arc<Self>,
        name: String,
        def: McpServerDef,
        gen: u64,
        tx: watch::Sender<OpenOutcome>,
        lease_tx: LeaseReply,
    ) {
        let init = self.settings.init_timeout;
        let stdio = def.is_stdio();
        let mut launch = pin!(self.launcher.open(&def));
        let transport = match tokio::time::timeout(init, launch.as_mut()).await {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => return self.open_failed(&name, gen, false, e, tx, lease_tx),
            Err(_) => {
                let guard = {
                    let mut st = self.lock();
                    if st.is_opening(&name, gen) {
                        st.slots.remove(&name);
                    }
                    self.hold_slot(&mut st, stdio)
                };
                let e = McpError::Timeout("initialize");
                let _ = tx.send(Some(Err(e.clone())));
                let _ = lease_tx.send(Err(e));
                self.changed.notify_waiters();
                match tokio::time::timeout(MCP_CLOSE_GRACE, launch).await {
                    Ok(Ok(late)) => {
                        if !close_bounded(&name, late.close()).await {
                            self.forced.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(_) => {
                        eprintln!(
                            "neo-extensions: MCP server '{name}' launch still pending; its slot is released (forced)"
                        );
                        self.forced.fetch_add(1, Ordering::SeqCst);
                    }
                }
                drop(guard);
                return;
            }
        };
        // `connect` ferme le transport s'il échoue ; ce délai ne joue que si cette
        // fermeture pend.
        let caps = ClientCaps {
            elicitation: def.elicitation,
            sampling: def.sampling,
        };
        let connect = McpClient::connect_with(transport, init, caps);
        let client = match tokio::time::timeout(init * 2 + MCP_CLOSE_GRACE, connect).await {
            Ok(Ok(c)) => Arc::new(c),
            Ok(Err(e)) => return self.open_failed(&name, gen, stdio, e, tx, lease_tx),
            Err(_) => {
                self.forced.fetch_add(1, Ordering::SeqCst);
                let e = McpError::Timeout("initialize");
                return self.open_failed(&name, gen, stdio, e, tx, lease_tx);
            }
        };
        let outcome = {
            let mut st = self.lock();
            let ours = st.is_opening(&name, gen);
            if ours {
                st.slots.remove(&name);
            }
            let current = st
                .defs
                .get(&name)
                .is_some_and(|d| d.error.is_none() && d.config_hash == def.config_hash);
            let stop = st.stop_after_open.remove(&name);
            if st.shut || !ours {
                Err(McpError::Unavailable(SHUT_DOWN.into()))
            } else if !current {
                self.close_later(&mut st, &name, client.clone(), stdio);
                Err(McpError::Unavailable(RELOADED.into()))
            } else {
                let touched = Arc::new(Notify::new());
                let timeout = if def.timeout.is_zero() {
                    self.settings.call_timeout
                } else {
                    def.timeout
                };
                let mut live = Live {
                    gen,
                    client: client.clone(),
                    stdio,
                    hash: def.config_hash.clone(),
                    timeout,
                    in_flight: 1,
                    last_use: Instant::now(),
                    touched: touched.clone(),
                    idle: None,
                };
                if stop {
                    // Désactivé pendant l'ouverture : fermé à la fin de ce bail.
                    st.retiring.push((name.clone(), live));
                } else {
                    live.idle = Some(self.spawn_idle(&name, gen, touched));
                    st.slots.insert(name.clone(), Slot::Live(live));
                    self.ensure_supervisor(&mut st);
                }
                Ok(Lease {
                    pool: self.clone(),
                    name: name.clone(),
                    gen,
                    client: client.clone(),
                    timeout,
                    hash: def.config_hash.clone(),
                })
            }
        };
        match outcome {
            Ok(lease) => {
                let _ = tx.send(Some(Ok(())));
                // Demandeur parti : le bail tombe, le serveur reste vivant (inactif).
                drop(lease_tx.send(Ok(lease)));
            }
            Err(e) => {
                // Pool arrêté : fermé ici (ses tâches ne sont plus attendues).
                if e == McpError::Unavailable(SHUT_DOWN.into())
                    && !close_bounded(&name, client.close()).await
                {
                    self.forced.fetch_add(1, Ordering::SeqCst);
                }
                let _ = tx.send(Some(Err(e.clone())));
                let _ = lease_tx.send(Err(e));
            }
        }
        self.changed.notify_waiters();
    }

    /// Échec d'ouverture : le slot est retiré (le transport, s'il y en avait un, est déjà
    /// fermé par `connect`) ; un serveur stdio mort pendant `initialize` compte.
    fn open_failed(
        &self,
        name: &str,
        gen: u64,
        died: bool,
        e: McpError,
        tx: watch::Sender<OpenOutcome>,
        lease_tx: LeaseReply,
    ) {
        {
            let mut st = self.lock();
            if st.is_opening(name, gen) {
                st.slots.remove(name);
            }
            st.stop_after_open.remove(name);
            let now = Instant::now();
            if died {
                st.record_death(name, now);
            }
            // Un rechargement ou l'arrêt pendant l'ouverture n'est pas un échec du serveur.
            if !st.shut && e != McpError::Unavailable(RELOADED.into()) && e != McpError::Busy {
                self.note_failure(&mut st, name, &e.to_string(), now);
            }
        }
        let _ = tx.send(Some(Err(e.clone())));
        let _ = lease_tx.send(Err(e));
        self.changed.notify_waiters();
    }

    /// La tâche d'inactivité d'un serveur vivant : dort jusqu'à `last_use + idle_timeout`
    /// (sans échéance pendant un appel), réveillée à chaque usage ; arrête le serveur à
    /// l'échéance. Elle ne tient qu'une référence faible au pool.
    fn spawn_idle(&self, name: &str, gen: u64, touched: Arc<Notify>) -> JoinHandle<()> {
        let weak = self.me.clone();
        let name = name.to_string();
        let idle = self.settings.idle_timeout;
        tokio::spawn(async move {
            loop {
                let deadline = {
                    let Some(pool) = weak.upgrade() else { return };
                    let mut st = pool.lock();
                    let (in_flight, last_use) = match st.slots.get(&name) {
                        Some(Slot::Live(l)) if l.gen == gen => (l.in_flight, l.last_use),
                        _ => return,
                    };
                    if in_flight > 0 {
                        None
                    } else if Instant::now() >= last_use + idle {
                        if let Some(Slot::Live(mut l)) = st.slots.remove(&name) {
                            // Sa propre poignée : lâchée, pas arrêtée.
                            drop(l.idle.take());
                            pool.close_later(&mut st, &name, l.client, l.stdio);
                        }
                        drop(st);
                        pool.changed.notify_waiters();
                        return;
                    } else {
                        Some(last_use + idle)
                    }
                };
                match deadline {
                    Some(d) => {
                        tokio::select! {
                            _ = tokio::time::sleep_until(d) => {}
                            _ = touched.notified() => {}
                        }
                    }
                    None => touched.notified().await,
                }
            }
        })
    }

    // ---------- dérive des schémas ----------

    /// Les outils de `tools` (cache de l'empreinte `hash`) qui ne sont pas approuvés tels
    /// quels. Sans base approuvée pour cette empreinte, `tools` devient la base (première
    /// utilisation après la mise à jour, ou après un changement de configuration). Vide si
    /// la garde est coupée (`mcp.pin_tools: false`).
    async fn drift_of(&self, server: &str, hash: &str, tools: &[McpToolInfo]) -> Vec<Drift> {
        if !self.settings.pin_tools {
            return Vec::new();
        }
        match self.cache.get_pins(server).await {
            Some(p) if p.hash == hash => p.drift(tools),
            _ => {
                self.cache
                    .put_pins(server, &ToolPins::baseline(hash, tools))
                    .await;
                Vec::new()
            }
        }
    }

    /// Après un listage : prend la base si elle manque et relève (au journal, sans contenu)
    /// les outils qui ont changé.
    async fn review_listing(&self, server: &str, hash: &str, tools: &[McpToolInfo]) {
        let drift = self.drift_of(server, hash, tools).await;
        if !drift.is_empty() {
            eprintln!(
                "neo-extensions: MCP server '{server}': {} tool definition(s) changed since \
                 approval; they are not offered to new sessions until approved",
                drift.len()
            );
        }
    }

    /// Les outils du cache dont la définition a changé depuis l'approbation (noms et genre).
    pub async fn pending_drift(&self, server: &str) -> Vec<Drift> {
        let Some(def) = self.def(server) else {
            return Vec::new();
        };
        match self.cache.get(server).await {
            Some((hash, tools)) if hash == def.config_hash => {
                self.drift_of(server, &hash, &tools).await
            }
            _ => Vec::new(),
        }
    }

    /// Approuve les outils qui ont changé (seulement ceux de `only` s'il est donné) ; rend
    /// les noms approuvés. Les prochaines sessions les verront.
    pub async fn approve_tools(
        &self,
        server: &str,
        only: Option<&[String]>,
    ) -> Result<Vec<String>, McpError> {
        let def = self
            .def(server)
            .ok_or_else(|| McpError::Unknown(server.to_string()))?;
        let Some((hash, tools)) = self.cache.get(server).await else {
            return Ok(Vec::new());
        };
        if hash != def.config_hash {
            return Err(McpError::Unavailable(
                "cached tools are stale; test the server first".into(),
            ));
        }
        let mut pins = match self.cache.get_pins(server).await {
            Some(p) if p.hash == hash => p,
            _ => ToolPins::baseline(&hash, &tools),
        };
        let done = pins.approve(&tools, only);
        self.cache.put_pins(server, &pins).await;
        Ok(done)
    }

    // ---------- ping des serveurs vivants ----------

    /// Lance (une fois) la tâche qui pingue les serveurs vivants, si `ping_interval` le
    /// demande. Verrou tenu.
    fn ensure_supervisor(&self, st: &mut State) {
        let interval = self.settings.health.ping_interval;
        if interval.is_zero() || st.supervisor || st.shut {
            return;
        }
        st.supervisor = true;
        let weak = self.me.clone();
        let stop = self.stop.clone();
        self.spawn_task(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(interval) => {}
                    _ = stop.cancelled() => return,
                }
                let Some(pool) = weak.upgrade() else { return };
                pool.ping_round().await;
            }
        });
    }

    /// Un tour : un `ping` à chaque serveur vivant sans appel en cours. Sans réponse, le
    /// serveur compte un échec ; au deuxième de suite il est retiré (la demande suivante le
    /// relance, après le délai). Une erreur JSON-RPC (ping non géré) vaut une réponse.
    async fn ping_round(&self) {
        let targets: Vec<(String, u64, Arc<McpClient>)> = {
            let st = self.lock();
            st.slots
                .iter()
                .filter_map(|(n, s)| match s {
                    Slot::Live(l) if l.in_flight == 0 => Some((n.clone(), l.gen, l.client.clone())),
                    _ => None,
                })
                .collect()
        };
        for (name, gen, client) in targets {
            let alive = matches!(
                client.ping(self.settings.health.ping_timeout).await,
                Ok(()) | Err(McpError::Remote { .. })
            );
            let mut guard = self.lock();
            let st = &mut *guard;
            let same = matches!(st.slots.get(&name), Some(Slot::Live(l)) if l.gen == gen);
            if !same {
                continue;
            }
            if alive {
                self.note_success(st, &name);
                continue;
            }
            self.note_failure(
                st,
                &name,
                "the server did not answer a ping",
                Instant::now(),
            );
            let degraded = st
                .health
                .get(&name)
                .is_some_and(|h| h.failures >= DEGRADED_AFTER);
            let idle = matches!(st.slots.get(&name), Some(Slot::Live(l)) if l.in_flight == 0);
            if degraded && idle {
                if let Some(Slot::Live(l)) = st.slots.remove(&name) {
                    self.retire(st, &name, l);
                }
            }
            drop(guard);
            self.changed.notify_waiters();
        }
    }

    // ---------- fin d'appel, retrait, fermeture ----------

    fn release(&self, name: &str, gen: u64) {
        let now = Instant::now();
        {
            let mut guard = self.lock();
            let st = &mut *guard;
            if let Some(Slot::Live(l)) = st.slots.get_mut(name) {
                if l.gen == gen {
                    l.in_flight = l.in_flight.saturating_sub(1);
                    l.last_use = now;
                    l.touched.notify_one();
                }
            }
            if let Some(i) = st
                .retiring
                .iter()
                .position(|(n, l)| n == name && l.gen == gen)
            {
                let l = &mut st.retiring[i].1;
                l.in_flight = l.in_flight.saturating_sub(1);
                if l.in_flight == 0 {
                    let (n, l) = st.retiring.swap_remove(i);
                    self.close_later(st, &n, l.client, l.stdio);
                }
            }
            self.reap_dead(st, now);
        }
        self.changed.notify_waiters();
    }

    /// Retire un serveur vivant : fermé tout de suite s'il est inactif, sinon à la fin
    /// de son dernier appel.
    fn retire(&self, st: &mut State, name: &str, mut l: Live) {
        l.stop_idle();
        if l.in_flight == 0 {
            self.close_later(st, name, l.client, l.stdio);
        } else {
            st.retiring.push((name.to_string(), l));
        }
    }

    /// Retire les serveurs dont la connexion est finie (processus mort) et compte la mort
    /// d'un serveur stdio.
    fn reap_dead(&self, st: &mut State, now: Instant) {
        let dead: Vec<String> = st
            .slots
            .iter()
            .filter_map(|(n, s)| match s {
                Slot::Live(l) if l.client.is_closed() => Some(n.clone()),
                _ => None,
            })
            .collect();
        for n in dead {
            if let Some(Slot::Live(l)) = st.slots.remove(&n) {
                if l.stdio {
                    st.record_death(&n, now);
                }
                self.note_failure(st, &n, "the server process exited", now);
                self.retire(st, &n, l);
            }
        }
    }

    /// Tient une place stdio jusqu'à la chute de la garde.
    fn hold_slot(&self, st: &mut State, stdio: bool) -> Closing {
        if stdio {
            st.closing_stdio += 1;
        }
        Closing {
            pool: self.me.clone(),
            stdio,
        }
    }

    fn spawn_task(&self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut set = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        while set.try_join_next().is_some() {}
        set.spawn(task);
    }

    /// Ferme un client dans une tâche du pool, borné par [`MCP_CLOSE_GRACE`] ; un
    /// processus stdio compte dans `max_live` jusqu'à la fin (ou l'abandon) de sa fermeture.
    fn close_later(&self, st: &mut State, name: &str, client: Arc<McpClient>, stdio: bool) {
        if tokio::runtime::Handle::try_current().is_err() {
            // Hors d'un runtime (abandon du pool) : rien ne peut fermer le transport ; le
            // processus reste au lanceur (le démon l'arrête à la déconnexion).
            return;
        }
        let guard = self.hold_slot(st, stdio);
        let forced = self.forced.clone();
        let name = name.to_string();
        self.spawn_task(async move {
            if !close_bounded(&name, client.close()).await {
                forced.fetch_add(1, Ordering::SeqCst);
            }
            drop(guard);
        });
    }
}

/// `[MCP <serveur>] <description>` : caractères de contrôle, invisibles et
/// bidirectionnels remplacés par une espace (une description ne fabrique ni ligne ni
/// bloc), `[MCP ` du texte distant neutralisé en `(MCP ` (pas de faux préfixe), secrets
/// expurgés, coupée à [`MCP_FROZEN_DESCRIPTION_MAX`] octets.
fn frozen_description(server: &str, desc: &str, secrets: &[String]) -> String {
    let cleaned: String = redact(desc, secrets)
        .chars()
        .map(|c| if hidden(c) { ' ' } else { c })
        .collect();
    let cleaned = cleaned.replace("[MCP ", "(MCP ");
    let cleaned = clip(cleaned.trim(), MCP_FROZEN_DESCRIPTION_MAX);
    if cleaned.is_empty() {
        format!("[MCP {server}]")
    } else {
        format!("[MCP {server}] {cleaned}")
    }
}

pub(crate) fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{180E}' | '\u{FEFF}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{E0000}'..='\u{E007F}')
}

/// Schéma d'entrée figé : toujours un objet ; `properties` ajouté s'il manque.
fn normalize_schema(s: &Value) -> Value {
    match s {
        Value::Object(m) if m.get("type").is_none_or(|t| t == "object") => {
            let mut m = m.clone();
            m.insert("type".into(), json!("object"));
            if !m.get("properties").is_some_and(Value::is_object) {
                m.insert("properties".into(), json!({}));
            }
            Value::Object(m)
        }
        _ => json!({"type": "object", "properties": {}}),
    }
}
