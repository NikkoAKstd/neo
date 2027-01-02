//! Gouvernance du serveur : rôle effectif d'un login (listes `auth.*` et, en mode `enterprise`, groupes de
//! l'IdP), logins désactivés, limite de requêtes par login, journal d'audit (base + fichier JSON Lines),
//! métriques Prometheus, et tâches de fond (copies de la base, rétention des conversations, purge du
//! journal).
//!
//! En mode `personal` (défaut), rien ici ne contraint l'usage : les rôles sont ceux de `auth.*`, aucune
//! limite de requêtes, aucune isolation des sessions ; l'audit et les métriques sont de simples outils.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use http::HeaderMap;
use neo_store::config::{Config, Role};
use neo_store::deployment_config::DeploymentMode;
use neo_store::{NewAudit, SessionId, Store};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::log::Logger;

/// Une visite de login n'est réécrite dans la base qu'une fois par minute au plus.
const SEEN_EVERY: Duration = Duration::from_secs(60);
/// Taille maximale de l'en-tête des groupes et nombre de groupes gardés.
const MAX_GROUPS_HEADER: usize = 8192;
const MAX_GROUPS: usize = 256;
/// Bornes des histogrammes de durée de tour (secondes).
const TURN_BUCKETS: [f64; 9] = [1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 900.0];

#[derive(Clone, Default)]
struct Cached {
    /// Groupes de l'en-tête du proxy, puis ceux de SCIM.
    groups: Vec<String>,
    disabled: bool,
    provisioned: bool,
    loaded: bool,
    /// The database did not answer: nothing is known of this login, and nobody gets in on a guess.
    unknown: bool,
    seen: Option<Instant>,
}

/// What an open connection was let in with. When it is no longer what the login has, the connection is closed:
/// the client comes back and is judged afresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    pub role: Role,
    /// Grows when conversations are taken away from the login (transfer, erasure).
    pub epoch: u64,
}

fn merge_scim(c: &mut Cached, scim: Option<(bool, Vec<String>)>) {
    if let Some((provisioned, groups)) = scim {
        c.provisioned = provisioned;
        for g in groups {
            if !c.groups.iter().any(|x| x.eq_ignore_ascii_case(&g)) {
                c.groups.push(g);
            }
        }
    }
}

/// Pourquoi une requête authentifiée est refusée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denied {
    Disabled,
    RateLimited,
    /// `enterprise.scim.require_provisioned` : ce login n'a pas été provisionné par l'IdP.
    NotProvisioned,
    /// The database could not say whether this login still has access.
    Unavailable,
}

/// Compteurs exposés par `GET /metrics`.
#[derive(Default)]
pub struct Metrics {
    pub http: [AtomicU64; 5],
    pub turns_ok: AtomicU64,
    pub turns_error: AtomicU64,
    pub turns_interrupted: AtomicU64,
    turn_buckets: [AtomicU64; TURN_BUCKETS.len()],
    /// Somme des durées de tour, en millisecondes.
    turn_ms_sum: AtomicU64,
    pub tokens_in: AtomicU64,
    pub tokens_out: AtomicU64,
    pub tool_calls: AtomicU64,
    pub tool_errors: AtomicU64,
    pub audit_events: AtomicU64,
    pub rate_limited: AtomicU64,
    pub access_denied: AtomicU64,
    pub db_backups: AtomicU64,
    pub db_backup_failures: AtomicU64,
    pub sessions_purged: AtomicU64,
    pub automations_skipped: AtomicU64,
    refused_queue_full: AtomicU64,
    refused_memory: AtomicU64,
    wait_buckets: [AtomicU64; TURN_BUCKETS.len()],
    wait_count: AtomicU64,
    wait_ms_sum: AtomicU64,
    /// When the last long waits ended, oldest first, for the Doctor.
    long_waits: std::sync::Mutex<std::collections::VecDeque<std::time::Instant>>,
}

/// A wait for a slot that long is one people notice.
pub const LONG_WAIT_S: f64 = 60.0;
/// The Doctor looks at the long waits of this last while, and warns from [`LONG_WAITS_SAID`] of them.
const LONG_WAIT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);
pub const LONG_WAITS_SAID: usize = 3;

impl Metrics {
    pub fn http_status(&self, status: u16) {
        let i = (status / 100).clamp(1, 5) as usize - 1;
        self.http[i].fetch_add(1, Ordering::Relaxed);
    }

    /// A turn got its slot after `seconds` of waiting (0 when one was free). No login.
    pub fn waited(&self, seconds: f64) {
        for (i, b) in TURN_BUCKETS.iter().enumerate() {
            if seconds <= *b {
                self.wait_buckets[i].fetch_add(1, Ordering::Relaxed);
            }
        }
        self.wait_count.fetch_add(1, Ordering::Relaxed);
        self.wait_ms_sum
            .fetch_add((seconds * 1000.0).max(0.0) as u64, Ordering::Relaxed);
        if seconds >= LONG_WAIT_S {
            let mut all = self.long_waits.lock().unwrap_or_else(|p| p.into_inner());
            if all.len() >= 1000 {
                all.pop_front();
            }
            all.push_back(std::time::Instant::now());
        }
    }

    /// How many turns waited [`LONG_WAIT_S`] or more for a slot in the last hour (the 1000 latest kept).
    pub fn recent_long_waits(&self) -> usize {
        let all = self.long_waits.lock().unwrap_or_else(|p| p.into_inner());
        all.iter()
            .filter(|at| at.elapsed() < LONG_WAIT_WINDOW)
            .count()
    }

    /// A new message was refused: the waiting room is full, or the server is short of memory.
    pub fn refused(&self, memory: bool) {
        if memory {
            &self.refused_memory
        } else {
            &self.refused_queue_full
        }
        .fetch_add(1, Ordering::Relaxed);
    }

    pub fn turn(
        &self,
        outcome: &str,
        seconds: f64,
        usage: Option<(u32, u32)>,
        tools: usize,
        tool_errors: usize,
    ) {
        match outcome {
            "ok" => &self.turns_ok,
            "error" => &self.turns_error,
            _ => &self.turns_interrupted,
        }
        .fetch_add(1, Ordering::Relaxed);
        for (i, b) in TURN_BUCKETS.iter().enumerate() {
            if seconds <= *b {
                self.turn_buckets[i].fetch_add(1, Ordering::Relaxed);
            }
        }
        self.turn_ms_sum
            .fetch_add((seconds * 1000.0).max(0.0) as u64, Ordering::Relaxed);
        if let Some((i, o)) = usage {
            self.tokens_in.fetch_add(u64::from(i), Ordering::Relaxed);
            self.tokens_out.fetch_add(u64::from(o), Ordering::Relaxed);
        }
        self.tool_calls.fetch_add(tools as u64, Ordering::Relaxed);
        self.tool_errors
            .fetch_add(tool_errors as u64, Ordering::Relaxed);
    }

    /// Le texte Prometheus (format d'exposition 0.0.4).
    pub fn render(
        &self,
        mode: DeploymentMode,
        ws_connections: usize,
        running_turns: usize,
        waiting_turns: usize,
        full_backup: Option<&crate::fullbackup::State>,
    ) -> String {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let mut s = String::with_capacity(4096);
        let mut metric = |name: &str, kind: &str, help: &str, lines: &[(String, u64)]| {
            s.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
            for (labels, v) in lines {
                s.push_str(&format!("{name}{labels} {v}\n"));
            }
        };
        metric(
            "neo_info",
            "gauge",
            "Server version and deployment mode.",
            &[(
                format!(
                    "{{version=\"{}\",mode=\"{}\"}}",
                    crate::VERSION,
                    mode.as_str()
                ),
                1,
            )],
        );
        let classes = ["1xx", "2xx", "3xx", "4xx", "5xx"];
        metric(
            "neo_http_requests_total",
            "counter",
            "HTTP requests by status class.",
            &classes
                .iter()
                .enumerate()
                .map(|(i, c)| (format!("{{status=\"{c}\"}}"), g(&self.http[i])))
                .collect::<Vec<_>>(),
        );
        metric(
            "neo_turns_total",
            "counter",
            "Agent turns by outcome.",
            &[
                ("{outcome=\"ok\"}".into(), g(&self.turns_ok)),
                ("{outcome=\"error\"}".into(), g(&self.turns_error)),
                (
                    "{outcome=\"interrupted\"}".into(),
                    g(&self.turns_interrupted),
                ),
            ],
        );
        let total = g(&self.turns_ok) + g(&self.turns_error) + g(&self.turns_interrupted);
        s.push_str("# HELP neo_turn_duration_seconds Duration of agent turns.\n# TYPE neo_turn_duration_seconds histogram\n");
        for (i, b) in TURN_BUCKETS.iter().enumerate() {
            s.push_str(&format!(
                "neo_turn_duration_seconds_bucket{{le=\"{b}\"}} {}\n",
                g(&self.turn_buckets[i])
            ));
        }
        s.push_str(&format!(
            "neo_turn_duration_seconds_bucket{{le=\"+Inf\"}} {total}\nneo_turn_duration_seconds_sum {:.3}\nneo_turn_duration_seconds_count {total}\n",
            g(&self.turn_ms_sum) as f64 / 1000.0
        ));
        s.push_str("# HELP neo_turn_wait_seconds Time a turn waited for an answer slot.\n# TYPE neo_turn_wait_seconds histogram\n");
        for (i, b) in TURN_BUCKETS.iter().enumerate() {
            s.push_str(&format!(
                "neo_turn_wait_seconds_bucket{{le=\"{b}\"}} {}\n",
                g(&self.wait_buckets[i])
            ));
        }
        let waited = g(&self.wait_count);
        s.push_str(&format!(
            "neo_turn_wait_seconds_bucket{{le=\"+Inf\"}} {waited}\nneo_turn_wait_seconds_sum {:.3}\nneo_turn_wait_seconds_count {waited}\n",
            g(&self.wait_ms_sum) as f64 / 1000.0
        ));
        let mut metric = |name: &str, kind: &str, help: &str, lines: &[(String, u64)]| {
            s.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
            for (labels, v) in lines {
                s.push_str(&format!("{name}{labels} {v}\n"));
            }
        };
        metric(
            "neo_tokens_total",
            "counter",
            "Model tokens of the main agent.",
            &[
                ("{direction=\"input\"}".into(), g(&self.tokens_in)),
                ("{direction=\"output\"}".into(), g(&self.tokens_out)),
            ],
        );
        let one = |v: u64| vec![(String::new(), v)];
        metric(
            "neo_tool_calls_total",
            "counter",
            "Tool calls.",
            &one(g(&self.tool_calls)),
        );
        metric(
            "neo_tool_errors_total",
            "counter",
            "Tool calls that failed.",
            &one(g(&self.tool_errors)),
        );
        metric(
            "neo_ws_connections",
            "gauge",
            "Open WebSocket connections.",
            &one(ws_connections as u64),
        );
        metric(
            "neo_running_turns",
            "gauge",
            "Turns running now.",
            &one(running_turns as u64),
        );
        metric(
            "neo_waiting_turns",
            "gauge",
            "Messages that wait for an answer slot now.",
            &one(waiting_turns as u64),
        );
        metric(
            "neo_turns_refused_total",
            "counter",
            "New messages refused because the server is full.",
            &[
                (
                    "{reason=\"queue_full\"}".into(),
                    g(&self.refused_queue_full),
                ),
                ("{reason=\"memory\"}".into(), g(&self.refused_memory)),
            ],
        );
        metric(
            "neo_audit_events_total",
            "counter",
            "Audit log entries written.",
            &one(g(&self.audit_events)),
        );
        metric(
            "neo_rate_limited_total",
            "counter",
            "Requests refused by the per-login rate limit.",
            &one(g(&self.rate_limited)),
        );
        metric(
            "neo_automations_skipped_total",
            "counter",
            "Automation rules set aside by the hourly limit.",
            &one(g(&self.automations_skipped)),
        );
        metric(
            "neo_access_denied_total",
            "counter",
            "Requests refused by a role, a disabled login or session isolation.",
            &one(g(&self.access_denied)),
        );
        metric(
            "neo_db_backups_total",
            "counter",
            "Database backups written.",
            &one(g(&self.db_backups)),
        );
        metric(
            "neo_db_backup_failures_total",
            "counter",
            "Database backups that failed.",
            &one(g(&self.db_backup_failures)),
        );
        if let Some(b) = full_backup {
            metric(
                "neo_full_backup_last_success_timestamp_seconds",
                "gauge",
                "When the last full backup reached its storage (0: never).",
                &one(b
                    .last_good
                    .as_ref()
                    .map_or(0, |g| (g.at_ms / 1000).max(0) as u64)),
            );
            metric(
                "neo_full_backup_failures_total",
                "counter",
                "Full backups that failed.",
                &one(b.failures),
            );
        }
        metric(
            "neo_db_errors_total",
            "counter",
            "Database operations that failed (disk full, damaged file, lost connection).",
            &one(neo_store::failures()),
        );
        metric(
            "neo_sessions_purged_total",
            "counter",
            "Sessions deleted by the retention policy.",
            &one(g(&self.sessions_purged)),
        );
        s
    }
}

pub struct Governance {
    store: Store,
    config: Arc<Config>,
    pub metrics: Metrics,
    users: Mutex<HashMap<String, Cached>>,
    /// Bumped, under the lock of `users`, each time a right changes: what was read before is not kept.
    revision: AtomicU64,
    others: Mutex<std::collections::HashSet<String>>,
    rate: Mutex<HashMap<String, (u64, u32)>>,
    /// See [`Access::epoch`].
    epochs: Mutex<HashMap<String, u64>>,
    /// Bumped whenever what a login may do changes: open connections and running turns look again.
    changes: tokio::sync::watch::Sender<u64>,
    file: Option<Mutex<std::fs::File>>,
    log: Logger,
    /// The administrators were told that the images take much room.
    images_warned: std::sync::atomic::AtomicBool,
}

/// `retention.images_warn_mb` when not set.
const IMAGES_WARN_MB: u32 = 5120;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Les groupes d'un en-tête `a,b,c` (ou `a b c`), sans vide, au plus [`MAX_GROUPS`].
pub fn parse_groups(raw: &str) -> Vec<String> {
    raw.split([',', ' '])
        .map(str::trim)
        .filter(|g| !g.is_empty() && g.len() <= 256 && !g.chars().any(char::is_control))
        .take(MAX_GROUPS)
        .map(str::to_owned)
        .collect()
}

impl Governance {
    pub fn new(store: Store, config: Arc<Config>) -> Arc<Governance> {
        let log = Logger::stderr();
        let file = config
            .audit
            .file
            .as_ref()
            .filter(|_| config.audit.active(config.deployment.mode))
            .and_then(|p| {
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let mut o = std::fs::OpenOptions::new();
                o.create(true).append(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    o.mode(0o600);
                }
                match o.open(p) {
                    Ok(f) => Some(Mutex::new(f)),
                    Err(e) => {
                        log.warn(&format!("audit: cannot open {}: {e}", p.display()));
                        None
                    }
                }
            });
        Arc::new(Governance {
            images_warned: Default::default(),
            store,
            config,
            metrics: Metrics::default(),
            users: Mutex::new(HashMap::new()),
            revision: AtomicU64::new(0),
            others: Default::default(),
            rate: Mutex::new(HashMap::new()),
            epochs: Mutex::new(HashMap::new()),
            changes: tokio::sync::watch::Sender::new(0),
            file,
            log,
        })
    }

    pub fn mode(&self) -> DeploymentMode {
        self.config.deployment.mode
    }

    pub fn enterprise(&self) -> bool {
        self.mode().is_enterprise()
    }

    /// Chaque login ne voit-il que ses sessions ?
    pub fn isolation(&self) -> bool {
        self.enterprise() && self.config.enterprise.session_isolation
    }

    pub fn metrics_enabled(&self) -> bool {
        self.config.metrics.active(self.mode())
    }

    async fn cached(&self, login: &str) -> Cached {
        let key = login.to_ascii_lowercase();
        loop {
            if let Some(c) = lock(&self.users).get(&key).filter(|c| c.loaded) {
                return c.clone();
            }
            let before = self.revision.load(Ordering::Acquire);
            let (row, scim) = match (
                self.store.user_get(login).await,
                self.scim_state(login).await,
            ) {
                (Ok(row), Ok(scim)) => (row, scim),
                // Not kept: asked again at the next request.
                _ => {
                    return Cached {
                        unknown: true,
                        ..Cached::default()
                    }
                }
            };
            let mut users = lock(&self.users);
            // Rights changed while reading: kept, this would stand until the next change.
            if self.revision.load(Ordering::Acquire) != before {
                continue;
            }
            let c = users.entry(key).or_default();
            if let Some(r) = row {
                c.groups = r.groups;
                c.disabled = r.disabled;
            }
            merge_scim(c, scim);
            c.loaded = true;
            return c.clone();
        }
    }

    /// Le rôle effectif d'un login admis. `personal` : `auth.readers` / `auth.operators`, sinon
    /// administrateur. `enterprise` : le plus strict de `auth.*` (un login qui n'y est pas ne compte pas) et
    /// des groupes de l'IdP (`enterprise.group_roles`, sinon `enterprise.default_role`) ; `enterprise.admins`
    /// nomme les administrateurs déclarés par login.
    pub async fn role(&self, login: &str) -> Role {
        if login == crate::auth::LOCAL_LOGIN {
            return Role::Admin;
        }
        let auth = &self.config.auth;
        let listed = auth.role_of(login);
        if !self.enterprise() {
            return listed;
        }
        let e = &self.config.enterprise;
        let groups = self.cached(login).await.groups;
        let by_group = if self.declared_admin(login) {
            Role::Admin
        } else {
            e.role_from_groups(&groups)
        };
        listed.min(by_group)
    }

    /// Ce login a-t-il encore accès (ni désactivé, ni retiré par l'IdP) ? Sans compter de requête : pour ce que le
    /// serveur envoie de lui-même.
    pub async fn may_enter(&self, login: &str) -> bool {
        if login == crate::auth::LOCAL_LOGIN {
            return true;
        }
        let c = self.cached(login).await;
        !c.unknown
            && !c.disabled
            && (!self.scim_required() || c.provisioned || self.declared_admin(login))
    }

    /// Un login authentifié peut-il passer ? (désactivé, limite de requêtes). Note aussi sa visite.
    pub async fn admit(&self, login: &str) -> Result<(), Denied> {
        let c = self.cached(login).await;
        if c.unknown {
            return Err(Denied::Unavailable);
        }
        if c.disabled {
            self.metrics.access_denied.fetch_add(1, Ordering::Relaxed);
            return Err(Denied::Disabled);
        }
        if self.scim_required() && !c.provisioned && !self.declared_admin(login) {
            self.metrics.access_denied.fetch_add(1, Ordering::Relaxed);
            return Err(Denied::NotProvisioned);
        }
        if self.enterprise() {
            let max = self.config.enterprise.rate_limit_per_min;
            if max > 0 {
                let minute = crate::app::now_secs() as u64 / 60;
                let mut rate = lock(&self.rate);
                if rate.len() > 10_000 {
                    rate.retain(|_, (m, _)| *m == minute);
                }
                let e = rate
                    .entry(login.to_ascii_lowercase())
                    .or_insert((minute, 0));
                if e.0 != minute {
                    *e = (minute, 0);
                }
                e.1 += 1;
                if e.1 > max {
                    self.metrics.rate_limited.fetch_add(1, Ordering::Relaxed);
                    return Err(Denied::RateLimited);
                }
            }
        }
        let due = {
            let mut users = lock(&self.users);
            let c = users.entry(login.to_ascii_lowercase()).or_default();
            let due = c.seen.is_none_or(|t| t.elapsed() >= SEEN_EVERY);
            if due {
                c.seen = Some(Instant::now());
            }
            due
        };
        if due {
            let _ = self.store.user_seen(login, None).await;
        }
        Ok(())
    }

    /// Une ouverture de session (navigateur, CLI) : note le login et, en mode `enterprise` avec
    /// `enterprise.groups_header`, ses groupes (en-tête posé par le proxy, cru seulement en loopback : le
    /// même contrôle que l'identité, déjà fait par l'appelant).
    pub async fn note_login(&self, login: &str, headers: &HeaderMap, how: &str) {
        let groups = self
            .config
            .enterprise
            .groups_header
            .as_deref()
            .filter(|_| self.enterprise())
            .map(|h| {
                let raw: Vec<String> = headers
                    .get_all(h)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .filter(|v| v.len() <= MAX_GROUPS_HEADER)
                    .flat_map(parse_groups)
                    .collect();
                raw
            });
        let before = self.role(login).await;
        let revision = self.revision.load(Ordering::Acquire);
        if let (Ok(row), Ok(scim)) = (
            self.store.user_seen(login, groups).await,
            self.scim_state(login).await,
        ) {
            let mut users = lock(&self.users);
            if self.revision.load(Ordering::Acquire) == revision {
                let c = users.entry(login.to_ascii_lowercase()).or_default();
                c.groups = row.groups;
                c.disabled = row.disabled;
                merge_scim(c, scim);
                c.loaded = true;
                c.seen = Some(Instant::now());
            } else {
                users.remove(&login.to_ascii_lowercase());
            }
        }
        let role = self.role(login).await;
        if role != before {
            self.changed();
        }
        self.audit(
            login,
            "auth.login",
            how,
            "ok",
            json!({"role": role.as_str()}),
        );
    }

    /// Someone other than the owner wrote in the conversation `id` (or several people do): the owner's personal
    /// accounts are no longer used there, until the owner asks again.
    pub fn mark_shared_turn(&self, id: &str, shared: bool) {
        let mut set = lock(&self.others);
        match shared {
            true => set.insert(id.to_owned()),
            false => set.remove(id),
        };
    }

    /// [`Governance::mark_shared_turn`] for a write by `login`.
    pub async fn note_write(&self, login: &str, id: &str, asks: bool) {
        match self.store.session_owner(&SessionId(id.to_owned())).await {
            Ok(Some(owner)) if !owner.eq_ignore_ascii_case(login) => {
                self.mark_shared_turn(id, true);
            }
            Ok(Some(_)) if asks => self.mark_shared_turn(id, false),
            _ => {}
        }
    }

    /// The person whose accounts a call in the conversation `id` may use: its owner, while only they asked.
    pub async fn account_holder(&self, id: &str) -> Option<String> {
        if lock(&self.others).contains(id) {
            return None;
        }
        let owner = self
            .store
            .session_owner(&SessionId(id.to_owned()))
            .await
            .ok()??;
        self.may_enter(&owner).await.then_some(owner)
    }

    /// [`may_use_code`] for the callers that hold the governance.
    /// [`may_orchestrate`] for the owner of the conversation `session`.
    pub async fn may_orchestrate_in(&self, session: &str) -> bool {
        let owner = self
            .store
            .session_owner(&neo_store::SessionId(session.to_owned()))
            .await;
        match owner {
            Ok(o) => may_orchestrate(&self.store, &self.config, o.as_deref()).await,
            Err(_) => false,
        }
    }

    pub async fn may_use_rooms(&self, login: &str) -> bool {
        may_use_rooms(&self.store, &self.config, login).await
    }

    pub async fn may_use_oracle(&self, login: &str) -> bool {
        may_use_oracle(&self.store, &self.config, login).await
    }

    pub async fn may_use_kanban(&self, login: &str) -> bool {
        may_use_kanban(&self.store, &self.config, login).await
    }

    /// Whether the session `id` is Oracle's conversation and `login` may not use Oracle.
    pub async fn oracle_closed(&self, login: &str, id: &str) -> bool {
        self.config.enterprise.oracle_access.is_some()
            && !self.may_use_oracle(login).await
            && self
                .store
                .session_source(&neo_store::SessionId(id.to_owned()))
                .await
                .is_ok_and(|s| s == "oracle")
    }

    pub async fn may_use_cron(&self, login: &str) -> bool {
        may_use_cron(&self.store, &self.config, login).await
    }

    pub async fn may_use_code(&self, login: &str) -> bool {
        may_use_code(&self.store, &self.config, login).await
    }

    /// [`may_use_agent`] for the callers that hold the governance.
    pub async fn may_use_agent(&self, login: &str, agent: &str) -> bool {
        may_use_agent(&self.store, &self.config, login, agent).await
    }

    /// The limit of answers at once that `login`'s groups give (`enterprise.group_turns`); `None`: none of them.
    pub async fn group_turns(&self, login: &str) -> Option<usize> {
        if !self.enterprise() || self.config.enterprise.group_turns.is_empty() {
            return None;
        }
        let groups = groups_of(&self.store, &self.config, login).await;
        highest_turns(&self.config.enterprise.group_turns, &groups)
    }

    /// The agent of `login`'s group (`enterprise.group_agents`), when they may use it.
    pub async fn group_agent(&self, login: &str) -> Option<String> {
        if !self.enterprise() || self.config.enterprise.group_agents.is_empty() {
            return None;
        }
        let groups = groups_of(&self.store, &self.config, login).await;
        for (group, agent) in &self.config.enterprise.group_agents {
            if groups.iter().any(|g| g.eq_ignore_ascii_case(group))
                && self.may_use_agent(login, agent).await
            {
                return Some(agent.clone());
            }
        }
        None
    }

    /// What each person and each group of the identity provider spent in the month that starts on `first`, the
    /// highest first. Someone in several groups counts in each.
    pub async fn month_spend(
        &self,
        first: chrono::NaiveDate,
    ) -> neo_store::Result<(Vec<Spender>, Vec<Spender>)> {
        let next = first + chrono::Months::new(1);
        let rows = self
            .store
            .user_ledger_between(&first.to_string(), &next.to_string())
            .await?;
        let mut people: std::collections::BTreeMap<String, f64> = Default::default();
        for (login, model, spent) in &rows {
            let usd = neo_store::ledger_usd(self.config.model_price(model), spent).unwrap_or(0.0);
            *people.entry(login.to_lowercase()).or_default() += usd;
        }
        let mut groups: std::collections::BTreeMap<String, f64> = Default::default();
        for (login, usd) in &people {
            for group in groups_of(&self.store, &self.config, login).await {
                *groups.entry(group).or_default() += usd;
            }
        }
        let ranked = |all: std::collections::BTreeMap<String, f64>| {
            let mut out: Vec<Spender> = all
                .into_iter()
                .filter(|(_, usd)| *usd > 0.0)
                .map(|(name, usd)| Spender { name, usd })
                .collect();
            out.sort_by(|a, b| b.usd.total_cmp(&a.usd));
            out
        };
        Ok((ranked(people), ranked(groups)))
    }

    /// The agents `login` may not use (`enterprise.agent_access`).
    pub async fn closed_agents(&self, login: &str) -> Vec<String> {
        let mut closed = Vec::new();
        for agent in self.config.enterprise.agent_access.keys() {
            if !self.may_use_agent(login, agent).await {
                closed.push(agent.clone());
            }
        }
        closed
    }

    /// Désactive ou réactive un login, et l'applique tout de suite.
    pub async fn set_disabled(&self, login: &str, disabled: bool) -> neo_store::Result<()> {
        self.store.user_set_disabled(login, disabled).await?;
        {
            let mut users = lock(&self.users);
            self.revision.fetch_add(1, Ordering::Release);
            users
                .entry(login.to_ascii_lowercase())
                .or_default()
                .disabled = disabled;
        }
        self.changed();
        Ok(())
    }

    /// Told each time what a login may do changes (see [`Governance::access`]).
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// What `login` has right now; `None` when it may not enter any more.
    pub async fn access(&self, login: &str) -> Option<Access> {
        if login == crate::auth::LOCAL_LOGIN {
            return Some(Access {
                role: Role::Admin,
                epoch: 0,
            });
        }
        if !self.may_enter(login).await {
            return None;
        }
        let epoch = lock(&self.epochs)
            .get(&login.to_ascii_lowercase())
            .copied()
            .unwrap_or(0);
        Some(Access {
            role: self.role(login).await,
            epoch,
        })
    }

    /// Conversations were taken away from `login`: what it has open must be asked for again.
    pub fn sessions_moved(&self, login: &str) {
        *lock(&self.epochs)
            .entry(login.to_ascii_lowercase())
            .or_default() += 1;
        self.changed();
    }

    /// SCIM est-il actif (mode `enterprise` et `enterprise.scim.enabled`) ?
    pub fn scim_enabled(&self) -> bool {
        self.enterprise() && self.config.enterprise.scim.enabled
    }

    fn scim_required(&self) -> bool {
        self.scim_enabled() && self.config.enterprise.scim.require_provisioned
    }

    fn declared_admin(&self, login: &str) -> bool {
        self.config
            .enterprise
            .admins
            .iter()
            .any(|a| neo_store::config::login_matches(a, login))
    }

    async fn scim_state(&self, login: &str) -> neo_store::Result<Option<(bool, Vec<String>)>> {
        if !self.scim_enabled() {
            return Ok(None);
        }
        self.store.scim_login_state(login).await.map(Some)
    }

    /// Oublie ce qu'on sait d'un login (après une purge, ou un changement SCIM) : relu à la prochaine requête.
    pub fn forget(&self, login: &str) {
        {
            let mut users = lock(&self.users);
            self.revision.fetch_add(1, Ordering::Release);
            users.remove(&login.to_ascii_lowercase());
        }
        self.changed();
    }

    /// `login` (de rôle `role`) peut-il ouvrir la session `id` ? Toujours en `personal` ; en `enterprise`
    /// avec isolation : l'administrateur, le propriétaire, ou une session sans propriétaire (créée par le
    /// serveur : tâche planifiée, Kanban, Oracle). Une session inconnue passe (le handler répond 404) ; une
    /// erreur de la base refuse : le cloisonnement ne s'ouvre jamais sur une panne.
    pub async fn can_access_session(&self, login: &str, role: Role, id: &str) -> bool {
        if !self.isolation() || role == Role::Admin {
            return true;
        }
        match self.store.session_owner(&SessionId(id.to_owned())).await {
            Ok(Some(owner)) => owner.eq_ignore_ascii_case(login),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// Whether `login` has a record here (signed in, or provisioned). `None`: the database did not answer.
    pub async fn known(&self, login: &str) -> Option<bool> {
        self.store.user_get(login).await.ok().map(|u| u.is_some())
    }

    /// Whether `login` may read the session `id`: [`Governance::can_access_session`], or a conversation the team
    /// may read (a task whose results are the team's).
    pub async fn can_read_session(&self, login: &str, role: Role, id: &str) -> bool {
        if !self.isolation() || role == Role::Admin {
            return true;
        }
        match self.store.session_access(&SessionId(id.to_owned())).await {
            Ok((Some(owner), team_read)) => team_read || owner.eq_ignore_ascii_case(login),
            Ok((None, _)) => true,
            Err(_) => false,
        }
    }

    /// [`Governance::can_read_session`] for a `read`, [`Governance::can_access_session`] for anything else.
    pub async fn can_use_session(&self, login: &str, role: Role, id: &str, read: bool) -> bool {
        match read {
            true => self.can_read_session(login, role, id).await,
            false => self.can_access_session(login, role, id).await,
        }
    }

    /// Les identifiants des sessions qu'un login ne doit pas voir dans une liste : `None` quand il voit
    /// tout.
    pub async fn hidden_owner_filter(&self, login: &str, role: Role) -> Option<String> {
        (self.isolation() && role != Role::Admin).then(|| login.to_owned())
    }

    /// An automation rule set aside by the hourly limit (`neo_automations_skipped_total`).
    pub(crate) fn count_skipped_automation(&self) {
        self.metrics
            .automations_skipped
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Écrit une entrée du journal d'audit (sans attendre : une tâche de fond, jamais bloquante).
    pub fn audit(&self, actor: &str, action: &str, target: &str, outcome: &str, detail: Value) {
        if !self.config.audit.active(self.mode()) {
            return;
        }
        self.metrics.audit_events.fetch_add(1, Ordering::Relaxed);
        let entry = NewAudit {
            actor: actor.to_owned(),
            action: action.to_owned(),
            target: target.to_owned(),
            outcome: outcome.to_owned(),
            detail,
        };
        let store = self.store.clone();
        let log = self.log.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let line_sink = self.file.is_some().then(|| self.file_line_sink());
        handle.spawn(async move {
            match store.audit_append(entry).await {
                Ok(e) => {
                    if let Some(sink) = line_sink {
                        sink(&e);
                    }
                }
                Err(err) => log.warn(&format!("audit: entry not written: {err}")),
            }
        });
    }

    fn file_line_sink(&self) -> impl FnOnce(&neo_store::AuditEntry) + Send + 'static {
        // Le fichier est partagé par une copie du descripteur : chaque ligne est écrite d'un seul `write`.
        let f = self.file.as_ref().and_then(|m| lock(m).try_clone().ok());
        move |e: &neo_store::AuditEntry| {
            if let (Some(mut f), Ok(mut line)) = (f, serde_json::to_string(e)) {
                line.push('\n');
                let _ = f.write_all(line.as_bytes());
            }
        }
    }

    /// Les tâches de fond : copies de la base, rétention des conversations, purge du journal. Un passage au
    /// démarrage puis toutes les heures.
    pub async fn run(
        self: Arc<Self>,
        db_path: PathBuf,
        running: impl Fn() -> Vec<String> + Send + Sync + 'static,
        shutdown: CancellationToken,
    ) {
        let mut last_backup: Option<Instant> = None;
        loop {
            self.tick(&db_path, &running, &mut last_backup).await;
            tokio::select! {
                _ = shutdown.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(3600)) => {}
            }
        }
    }

    async fn tick(
        &self,
        db_path: &std::path::Path,
        running: &(impl Fn() -> Vec<String> + Send + Sync),
        last_backup: &mut Option<Instant>,
    ) {
        let c = &self.config;
        // PostgreSQL is backed up by the database itself (pg_dump, the provider's snapshots).
        if c.db_backup.enabled
            && !self.store.is_postgres()
            && last_backup.is_none_or(|t| {
                t.elapsed() >= Duration::from_secs(u64::from(c.db_backup.interval_h) * 3600)
            })
        {
            match self.backup_now(db_path).await {
                Ok(p) => {
                    *last_backup = Some(Instant::now());
                    self.log.info(&format!("db_backup: wrote {}", p.display()));
                }
                Err(e) => {
                    self.metrics
                        .db_backup_failures
                        .fetch_add(1, Ordering::Relaxed);
                    self.log.warn(&format!("db_backup: failed: {e}"));
                }
            }
        }
        if c.retention.deletes() {
            match self
                .store
                .purge_sessions_before(expiry(&c.retention, 0), running())
                .await
            {
                Ok(ids) if !ids.is_empty() => {
                    self.metrics
                        .sessions_purged
                        .fetch_add(ids.len() as u64, Ordering::Relaxed);
                    self.audit(
                        "system",
                        "retention.purge",
                        "sessions",
                        "ok",
                        json!({"count": ids.len(), "days": c.retention.sessions_days, "pinned_days": c.retention.pinned_days, "scheduled_days": c.retention.scheduled_days}),
                    );
                }
                Ok(_) => {}
                Err(e) => self.log.warn(&format!("retention: purge failed: {e}")),
            }
        }
        self.sweep_images().await;
        if c.audit.retention_days > 0 {
            let cutoff =
                crate::app::now_secs() * 1000 - i64::from(c.audit.retention_days) * 86_400_000;
            let _ = self.store.audit_prune(cutoff).await;
        }
    }

    /// Removes the images nothing shows any more, and warns the administrators when what is left grows large.
    async fn sweep_images(&self) {
        let shown = match self.store.shown_images().await {
            Ok(s) => s,
            Err(e) => return self.log.warn(&format!("images: not swept: {e}")),
        };
        let dir = self.config.data_dir.clone();
        let keep = Duration::from_secs(crate::uploads::UNSHOWN_DAYS * 86_400);
        let Ok(swept) =
            tokio::task::spawn_blocking(move || crate::uploads::sweep(&dir, &shown, keep)).await
        else {
            return;
        };
        let max = u64::from(
            self.config
                .retention
                .images_warn_mb
                .unwrap_or(IMAGES_WARN_MB),
        );
        let used = swept.bytes_left / (1024 * 1024);
        let large = used >= max;
        if large && !self.images_warned.swap(true, Ordering::Relaxed) {
            let detail =
                json!({"name": "MB of images sent to the server", "used": used, "max": max});
            self.log.warn(&format!(
                "images: {used} MB kept, over retention.images_warn_mb ({max})"
            ));
            self.audit("system", "limit.near", "images", "ok", detail.clone());
            let _ = self
                .store
                .feed_add("limit.near", "", "Server images: large volume", &detail)
                .await;
        }
        if !large {
            self.images_warned.store(false, Ordering::Relaxed);
        }
    }

    /// Le dossier des copies de la base.
    pub fn backup_dir(&self) -> PathBuf {
        self.config
            .db_backup
            .dir
            .clone()
            .unwrap_or_else(|| self.config.data_dir.join("backups").join("db"))
    }

    /// Écrit une copie de la base maintenant, puis ne garde que les `keep` plus récentes.
    pub async fn backup_now(&self, db_path: &std::path::Path) -> Result<PathBuf, String> {
        let _ = db_path;
        let dir = self.backup_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
        let dest = dir.join(format!("neo-{stamp}.db"));
        self.store
            .snapshot_to(&dest)
            .await
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
        }
        self.metrics.db_backups.fetch_add(1, Ordering::Relaxed);
        let mut copies: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| {
                        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                            (n.starts_with("neo-") || n.starts_with("hermes-"))
                                && n.ends_with(".db")
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        copies.sort();
        let keep = self.config.db_backup.keep as usize;
        if copies.len() > keep {
            for old in &copies[..copies.len() - keep] {
                let _ = std::fs::remove_file(old);
            }
        }
        self.audit(
            "system",
            "db_backup.write",
            &dest.display().to_string(),
            "ok",
            json!({}),
        );
        Ok(dest)
    }

    /// Whether `login` is under a hold (`retention.hold`).
    pub fn held(&self, login: &str) -> bool {
        self.config.retention.held(login)
    }

    /// Whether erasing `login` would delete something held: themselves, or a conversation of theirs.
    pub async fn erasure_held(&self, login: &str) -> bool {
        if self.held(login) {
            return true;
        }
        for id in self.config.retention.held_conversations() {
            match self.store.session_owner(&SessionId(id.to_owned())).await {
                Ok(Some(owner)) if owner.eq_ignore_ascii_case(login) => return true,
                Ok(_) => {}
                Err(_) => return true,
            }
        }
        false
    }

    /// Whether the conversation `id` is under a hold, or belongs to someone who is. A storage error holds it.
    pub async fn held_session(&self, id: &str) -> bool {
        if self.config.retention.hold.is_empty() {
            return false;
        }
        if self.config.retention.held_conversations().any(|h| h == id) {
            return true;
        }
        match self.store.session_owner(&SessionId(id.to_owned())).await {
            Ok(owner) => owner.is_some_and(|o| self.held(&o)),
            Err(_) => true,
        }
    }

    /// How many conversations the retention rule deletes within `days` from now; `None` without a rule.
    /// The features kept for a list (`enterprise.*_access`), by setting: none in personal mode.
    pub fn feature_access(&self) -> Value {
        let lists = match self.enterprise() {
            true => self.config.enterprise.feature_lists(),
            false => Vec::new(),
        };
        Value::Object(
            lists
                .into_iter()
                .map(|(name, list)| (name.to_owned(), json!(list)))
                .collect(),
        )
    }

    /// The agents with a duration of their own, and how many logins are under a hold.
    pub fn retention_rules(&self) -> (std::collections::BTreeMap<String, u32>, usize) {
        let keep = &self.config.retention;
        (keep.agents.clone(), keep.hold.len())
    }

    /// How many conversations the durations deleted in the last `days`, as the audit log tells it (#187).
    pub async fn retention_deleted(&self, days: u32) -> u64 {
        let q = neo_store::AuditQuery {
            action: Some("retention.purge".into()),
            since_ms: Some(crate::app::now_secs() * 1000 - i64::from(days) * 86_400_000),
            // One pass an hour at most.
            limit: 1000,
            ..Default::default()
        };
        let entries = self.store.audit_list(q).await.unwrap_or_default();
        entries
            .iter()
            .filter_map(|e| e.detail["count"].as_u64())
            .sum()
    }

    /// How many conversations `keep` would delete at its first pass (#187): what a change of duration is judged on.
    pub async fn retention_would_delete(
        &self,
        keep: &neo_store::deployment_config::RetentionSettings,
    ) -> Result<i64, neo_store::StoreError> {
        if !keep.deletes() {
            return Ok(0);
        }
        self.store
            .count_sessions_before(expiry(keep, 0), None)
            .await
    }

    pub async fn retention_due(&self, days: u32, owner: Option<&str>) -> Option<i64> {
        let keep = &self.config.retention;
        if !keep.deletes() {
            return None;
        }
        self.store
            .count_sessions_before(expiry(keep, days), owner)
            .await
            .ok()
    }

    /// Ce que la WebUI doit savoir du mode (aucun secret).
    pub fn describe(&self) -> Value {
        let c = &self.config;
        let text = |t: &Option<String>| {
            t.as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        let company = self.enterprise().then(|| {
            json!({"message": text(&c.enterprise.company_message), "contact": text(&c.auth.contact)})
        });
        json!({
            "company": company,
            "mode": self.mode().as_str(),
            "session_isolation": self.isolation(),
            "audit": c.audit.active(self.mode()),
            "metrics": self.metrics_enabled(),
            "db_backup": c.db_backup.enabled,
            "retention_days": c.retention.sessions_days,
            "pinned_retention_days": c.retention.pinned_days,
            "scheduled_retention_days": c.retention.scheduled_days,
            "rate_limit_per_min": if self.enterprise() { c.enterprise.rate_limit_per_min } else { 0 },
            "groups_header": self.enterprise() && c.enterprise.groups_header.is_some(),
        })
    }

    /// Plafond du jour d'un login (mode `enterprise`) : `Some(raison)` quand il est atteint.
    pub async fn user_daily_exhausted(&self, login: &str) -> Option<String> {
        user_daily_exhausted(&self.store, &self.config, login).await
    }
}

/// Plafond du jour d'un login (mode `enterprise`, `enterprise.user_daily_*`) : `Some(raison)` quand il est
/// atteint.
/// Is the account that owns `session` closed (disabled, or withdrawn by the identity provider)? Asked before any
/// turn, sub-agent run or workflow step starts. A database that does not answer closes it: nothing is started
/// for someone whose access could not be checked. A session without an owner belongs to the server.
pub(crate) async fn owner_closed(store: &Store, config: &Config, session: &SessionId) -> bool {
    let owner = match store.session_owner(session).await {
        Ok(Some(owner)) if owner != crate::auth::LOCAL_LOGIN => owner,
        Ok(_) => return false,
        Err(_) => return true,
    };
    match store.user_get(&owner).await {
        Ok(Some(row)) if row.disabled => return true,
        Ok(_) => {}
        Err(_) => return true,
    }
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || !e.scim.enabled
        || !e.scim.require_provisioned
        || e.admins
            .iter()
            .any(|a| neo_store::config::login_matches(a, &owner))
    {
        return false;
    }
    !matches!(store.scim_login_state(&owner).await, Ok((true, _)))
}

pub async fn user_daily_exhausted(store: &Store, config: &Config, login: &str) -> Option<String> {
    for b in person_budget(store, config, login).await {
        if b.used_tokens >= b.max_tokens.max as u64 && b.max_tokens.max > 0.0 {
            let (adj, again, key) = (b.period.adjective(), b.period.again(), b.period.name());
            return Some(format!(
                "Your {adj} token budget is used up: {} tokens {}. Nothing was run; try again {again} (UTC), or ask an administrator to raise {}.",
                b.used_tokens,
                b.period.so_far(),
                setting(&b.max_tokens, &format!("user_{key}_tokens")),
            ));
        }
        if b.max_usd.max > 0.0 && b.used_usd >= b.max_usd.max {
            let (adj, again, key) = (b.period.adjective(), b.period.again(), b.period.name());
            return Some(format!(
                "Your {adj} spending budget is used up: ${:.2} {}. Nothing was run; try again {again} (UTC), or ask an administrator to raise {}.",
                b.used_usd,
                b.period.so_far(),
                setting(&b.max_usd, &format!("user_{key}_usd")),
            ));
        }
    }
    None
}

/// The setting to raise for a limit, as the message names it.
fn setting(limit: &neo_store::deployment_config::Limit, default: &str) -> String {
    match &limit.group {
        Some(g) => format!("`enterprise.group_limits.{g}`"),
        None => format!("`enterprise.{default}`"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Month,
}

impl Period {
    pub fn name(self) -> &'static str {
        match self {
            Period::Day => "daily",
            Period::Month => "monthly",
        }
    }
    fn adjective(self) -> &'static str {
        self.name()
    }
    fn again(self) -> &'static str {
        match self {
            Period::Day => "tomorrow",
            Period::Month => "next month",
        }
    }
    fn so_far(self) -> &'static str {
        match self {
            Period::Day => "today",
            Period::Month => "this month",
        }
    }
}

/// What a person spent of one period, against their limits.
#[derive(Debug, Clone)]
pub struct PersonBudget {
    pub period: Period,
    pub used_tokens: u64,
    pub used_usd: f64,
    pub max_tokens: neo_store::deployment_config::Limit,
    pub max_usd: neo_store::deployment_config::Limit,
}

impl PersonBudget {
    /// The share of the tighter limit already spent, in percent.
    pub fn percent(&self) -> u32 {
        let share = |used: f64, max: f64| if max > 0.0 { used / max } else { 0.0 };
        (share(self.used_tokens as f64, self.max_tokens.max)
            .max(share(self.used_usd, self.max_usd.max))
            * 100.0) as u32
    }
}

/// A person or a group, and what they spent.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Spender {
    pub name: String,
    pub usd: f64,
}

/// The groups of `login`, from its sign-ins and from SCIM.
/// The highest of the limits of `groups`; 0 is no limit, so it is the highest of all.
fn highest_turns(
    limits: &std::collections::BTreeMap<String, usize>,
    groups: &[String],
) -> Option<usize> {
    limits
        .iter()
        .filter(|(group, _)| groups.iter().any(|g| g.eq_ignore_ascii_case(group)))
        .map(|(_, n)| *n)
        .max_by_key(|n| if *n == 0 { usize::MAX } else { *n })
}

async fn groups_of(store: &Store, config: &Config, login: &str) -> Vec<String> {
    let mut groups = match store.user_get(login).await {
        Ok(Some(row)) => row.groups,
        _ => Vec::new(),
    };
    if config.enterprise.scim.enabled {
        if let Ok((_, more)) = store.scim_login_state(login).await {
            groups.extend(more);
        }
    }
    groups
}

/// Whether `login` may use `agent` now (`enterprise.agent_access`; `personal` mode: always).
pub async fn may_use_agent(store: &Store, config: &Config, login: &str, agent: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || login == crate::auth::LOCAL_LOGIN
        || !e.agent_access.contains_key(agent)
    {
        return true;
    }
    e.agent_open(agent, login, &groups_of(store, config, login).await)
}

/// Whether `login` may use Code mode (`enterprise.code_access`). The local account always may.
pub async fn may_use_code(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || login == crate::auth::LOCAL_LOGIN
        || e.code_access.is_none()
    {
        return true;
    }
    e.code_open(login, &groups_of(store, config, login).await)
}

/// Whether `login` may use the server's token on a forge (`enterprise.shared_token_access`). The local account
/// always may.
pub async fn may_use_shared_token(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || login == crate::auth::LOCAL_LOGIN
        || e.shared_token_access.is_none()
    {
        return true;
    }
    e.shared_token_open(login, &groups_of(store, config, login).await)
}

/// What `retention` reaches `within` days from now.
fn expiry(
    keep: &neo_store::deployment_config::RetentionSettings,
    within: u32,
) -> neo_store::Expiry {
    let now = crate::app::now_secs() * 1000;
    let before = |days: u32| now - i64::from(days.saturating_sub(within)) * 86_400_000;
    neo_store::Expiry {
        before_ms: (keep.sessions_days > 0).then(|| before(keep.sessions_days)),
        pinned_before_ms: (keep.pinned_days > 0).then(|| before(keep.pinned_days)),
        agents: keep
            .agents
            .iter()
            .map(|(a, d)| (a.clone(), before(*d)))
            .collect(),
        scheduled_before_ms: (keep.scheduled_days > 0).then(|| before(keep.scheduled_days)),
        held: keep.hold.clone(),
    }
}

/// What is said when a deletion is refused by a hold.
pub const HELD: &str =
    "This is under a hold (retention.hold): nothing is deleted. Ask an administrator.";

/// Whether `login` may make sharing links (`enterprise.share_access`). The local account always may.
pub async fn may_share(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || login == crate::auth::LOCAL_LOGIN
        || e.share_access.is_none()
    {
        return true;
    }
    e.share_open(login, &groups_of(store, config, login).await)
}

/// Whether `login` may create and use API keys (`enterprise.api_key_access`). The local account always may.
pub async fn may_hold_api_key(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || login == crate::auth::LOCAL_LOGIN
        || e.api_key_access.is_none()
    {
        return true;
    }
    e.api_key_open(login, &groups_of(store, config, login).await)
}

/// Whether the agent may control a computer for `login` (`enterprise.computer_access`). The local account always may;
/// with a list, a conversation that is nobody's may not.
pub async fn may_control_computer(store: &Store, config: &Config, login: Option<&str>) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise() || e.computer_access.is_none() {
        return true;
    }
    match login {
        Some(crate::auth::LOCAL_LOGIN) => true,
        Some(login) => e.computer_open(login, &groups_of(store, config, login).await),
        None => false,
    }
}

/// What an agent or a person reads when Matrix mode and workflows are not theirs.
pub const WORKFLOWS_CLOSED: &str = "You may not run Matrix mode or workflows (enterprise.workflow_access). Nothing was started. Ask an \
                                    administrator.";

/// Whether Matrix mode and workflows may run for `login` (`enterprise.workflow_access`). The local account always may;
/// with a list, a conversation that is nobody's may not.
pub async fn may_orchestrate(store: &Store, config: &Config, login: Option<&str>) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise() || e.workflow_access.is_none() {
        return true;
    }
    match login {
        Some(crate::auth::LOCAL_LOGIN) => true,
        Some(login) => e.workflow_open(login, &groups_of(store, config, login).await),
        None => false,
    }
}

/// What a person reads when Group Chat rooms are not theirs.
pub const ROOMS_CLOSED: &str =
    "You may not use Group Chat rooms (enterprise.room_access). Ask an administrator.";

/// Whether `login` may use Group Chat rooms (`enterprise.room_access`). The local account always may.
pub async fn may_use_rooms(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || e.room_access.is_none()
        || login == crate::auth::LOCAL_LOGIN
    {
        return true;
    }
    e.room_open(login, &groups_of(store, config, login).await)
}

/// What a person reads when Oracle is not theirs.
pub const ORACLE_CLOSED: &str =
    "You may not use Oracle (enterprise.oracle_access). Ask an administrator.";

/// Whether `login` may use Oracle (`enterprise.oracle_access`). The local account always may.
pub async fn may_use_oracle(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || e.oracle_access.is_none()
        || login == crate::auth::LOCAL_LOGIN
    {
        return true;
    }
    e.oracle_open(login, &groups_of(store, config, login).await)
}

/// What a person reads when the Kanban board is not theirs.
pub const KANBAN_CLOSED: &str =
    "You may not use the Kanban board (enterprise.kanban_access). Ask an administrator.";

/// Whether `login` may use the Kanban board (`enterprise.kanban_access`). The local account always may.
pub async fn may_use_kanban(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || e.kanban_access.is_none()
        || login == crate::auth::LOCAL_LOGIN
    {
        return true;
    }
    e.kanban_open(login, &groups_of(store, config, login).await)
}

/// What a person reads when scheduled tasks are not theirs.
pub const CRON_CLOSED: &str =
    "You may not use scheduled tasks (enterprise.cron_access). Ask an administrator.";

/// Whether `login` may use scheduled tasks (`enterprise.cron_access`). The local account always may.
pub async fn may_use_cron(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || e.cron_access.is_none()
        || login == crate::auth::LOCAL_LOGIN
    {
        return true;
    }
    e.cron_open(login, &groups_of(store, config, login).await)
}

/// Whether `login` may use neo from Slack and Teams (`enterprise.chat_access`). The local account always may.
pub async fn may_use_chat(store: &Store, config: &Config, login: &str) -> bool {
    let e = &config.enterprise;
    if !config.deployment.mode.is_enterprise()
        || login == crate::auth::LOCAL_LOGIN
        || e.chat_access.is_none()
    {
        return true;
    }
    e.chat_open(login, &groups_of(store, config, login).await)
}

/// What a person reads when Code mode is not theirs to use.
pub const CODE_CLOSED: &str =
    "You may not use Code mode. Nothing was run; the conversation stays readable. Ask an administrator.";

/// What a person reads when a turn is refused because its agent is not theirs to use any more.
pub const AGENT_CLOSED: &str =
    "You may not use this agent. Nothing was run; the conversation stays readable. Ask an administrator.";

/// The budgets of `login` (`enterprise` mode): the day's and the month's, those that have a limit. Empty when a
/// read fails or nothing limits them.
pub async fn person_budget(store: &Store, config: &Config, login: &str) -> Vec<PersonBudget> {
    if !config.deployment.mode.is_enterprise() {
        return Vec::new();
    }
    let groups = groups_of(store, config, login).await;
    let limits = config.enterprise.person_limits(login, &groups);
    let mut out = Vec::new();
    for (period, max_tokens, max_usd) in [
        (Period::Day, limits.daily_tokens, limits.daily_usd),
        (Period::Month, limits.monthly_tokens, limits.monthly_usd),
    ] {
        if max_tokens.max <= 0.0 && max_usd.max <= 0.0 {
            continue;
        }
        let month = period == Period::Month;
        let Ok(mut rows) = store.user_ledger_since(login, month).await else {
            continue;
        };
        // What the person's own keys paid is not spent from these budgets (#167).
        if let Ok(own) = store.own_key_ledger_since(login, month).await {
            for (model, spent) in &mut rows {
                if let Some((_, o)) = own.iter().find(|(m, _)| m == model) {
                    spent.input = spent.input.saturating_sub(o.input);
                    spent.output = spent.output.saturating_sub(o.output);
                    spent.cached = spent.cached.saturating_sub(o.cached);
                    spent.cost_nusd = spent.cost_nusd.saturating_sub(o.cost_nusd);
                }
            }
        }
        out.push(PersonBudget {
            period,
            used_tokens: rows.iter().map(|(_, s)| s.tokens()).sum(),
            used_usd: rows
                .iter()
                .filter_map(|(m, s)| neo_store::ledger_usd(config.model_price(m), s))
                .sum(),
            max_tokens,
            max_usd,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gov(yaml: &str) -> (Arc<Governance>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let mut cfg: Config = serde_saphyr::from_str(yaml).unwrap();
        cfg.data_dir = dir.path().to_path_buf();
        cfg.validate().unwrap();
        (Governance::new(store, Arc::new(cfg)), dir)
    }

    #[test]
    fn groups_are_split_on_commas_and_spaces() {
        assert_eq!(parse_groups(" a, b c,,"), vec!["a", "b", "c"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn rights_read_while_they_change_are_not_kept() {
        let (g, _d) = gov("deployment: {mode: enterprise}\n");
        for i in 0..300 {
            let login = format!("p{i}@example.com");
            let readers: Vec<_> = (0..4)
                .map(|_| {
                    let (g, login) = (g.clone(), login.clone());
                    tokio::spawn(async move { g.may_enter(&login).await })
                })
                .collect();
            tokio::task::yield_now().await;
            // As SCIM does: written to the database, then forgotten.
            g.store.user_set_disabled(&login, true).await.unwrap();
            g.forget(&login);
            for r in readers {
                r.await.unwrap();
            }
            assert!(!g.may_enter(&login).await, "{login}");
        }
    }

    #[tokio::test]
    async fn personal_mode_keeps_the_auth_lists() {
        let (g, _d) = gov("auth: {allowed_logins: [a, b], operators: [b]}\n");
        assert_eq!(g.role("a").await, Role::Admin);
        assert_eq!(g.role("b").await, Role::Operator);
        assert!(!g.isolation());
        assert!(g.admit("a").await.is_ok());
    }

    #[tokio::test]
    async fn enterprise_roles_come_from_groups_and_admins_are_declared() {
        let (g, _d) = gov(
            "deployment: {mode: enterprise}\nauth: {allowed_logins: ['*@ex.com']}\nenterprise:\n  groups_header: x-forwarded-groups\n  admins: [boss@ex.com]\n  group_roles: {admins: [it], readers: [audit]}\n  rate_limit_per_min: 2\n",
        );
        assert_eq!(g.role("boss@ex.com").await, Role::Admin);
        assert_eq!(g.role("eve@ex.com").await, Role::Operator);
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-groups", "staff,it".parse().unwrap());
        g.note_login("eve@ex.com", &h, "web").await;
        assert_eq!(g.role("eve@ex.com").await, Role::Admin);
        h.insert("x-forwarded-groups", "it,audit".parse().unwrap());
        g.note_login("eve@ex.com", &h, "web").await;
        assert_eq!(g.role("eve@ex.com").await, Role::Reader);
        assert!(g.isolation());

        assert!(g.admit("bob@ex.com").await.is_ok());
        assert!(g.admit("bob@ex.com").await.is_ok());
        assert_eq!(g.admit("bob@ex.com").await, Err(Denied::RateLimited));

        g.set_disabled("eve@ex.com", true).await.unwrap();
        assert_eq!(g.admit("eve@ex.com").await, Err(Denied::Disabled));
    }

    #[tokio::test]
    async fn backups_rotate() {
        if neo_store::testing_on_postgres() {
            return; // SQLite copies only.
        }
        let (g, d) = gov("db_backup: {enabled: true, keep: 2}\n");
        let db = d.path().join("t.db");
        for _ in 0..3 {
            g.backup_now(&db).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1100)).await;
        }
        let n = std::fs::read_dir(g.backup_dir()).unwrap().count();
        assert_eq!(n, 2);
    }

    #[test]
    fn the_most_generous_group_wins_and_zero_is_no_limit() {
        let limits = std::collections::BTreeMap::from([
            ("Support".to_owned(), 1),
            ("Dev".to_owned(), 4),
            ("Ops".to_owned(), 0),
        ]);
        let of = |g: &[&str]| {
            highest_turns(
                &limits,
                &g.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(of(&["support", "dev"]), Some(4));
        assert_eq!(of(&["dev", "ops"]), Some(0));
        assert_eq!(of(&["sales"]), None);
    }

    #[test]
    fn metrics_render_as_prometheus_text() {
        let m = Metrics::default();
        m.http_status(200);
        m.http_status(503);
        m.turn("ok", 3.0, Some((10, 5)), 2, 1);
        m.waited(7.0);
        assert_eq!(m.recent_long_waits(), 0);
        m.waited(LONG_WAIT_S);
        assert_eq!(m.recent_long_waits(), 1);
        m.refused(false);
        let t = m.render(DeploymentMode::Personal, 1, 0, 4, None);
        assert!(t.contains("neo_waiting_turns 4"));
        assert!(t.contains("neo_turns_refused_total{reason=\"queue_full\"} 1"));
        assert!(t.contains("neo_turn_wait_seconds_bucket{le=\"10\"} 1"));
        assert!(t.contains("neo_turn_wait_seconds_bucket{le=\"5\"} 0"));
        assert!(t.contains("neo_http_requests_total{status=\"2xx\"} 1"));
        assert!(t.contains("neo_http_requests_total{status=\"5xx\"} 1"));
        assert!(t.contains("neo_turn_duration_seconds_bucket{le=\"5\"} 1"));
        assert!(t.contains("neo_turn_duration_seconds_bucket{le=\"2.5\"} 0"));
        assert!(t.contains("neo_tokens_total{direction=\"input\"} 10"));
        assert!(t.contains("neo_ws_connections 1"));
    }
}
