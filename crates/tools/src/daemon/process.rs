//! Processus d'arrière-plan : `shell_exec` avec `background`
//! (et `pty`) démarre une commande qui survit à l'appel ; l'outil `process` la pilote (list, poll,
//! log, wait, write, submit, close_stdin, resize, kill, forget).
//!
//! Chaque processus est confiné COMME `shell_exec` : son propre cgroup v2 (mémoire, pids, CPU),
//! nouvelle session, espace de travail ou racine hôte (`cwd`) comme répertoire, `RLIMIT`,
//! environnement `PATH`/`HOME`/`LANG` (+ `TERM` en PTY), réseau selon la politique (`net`).
//! Sans cgroup délégué, rien ne démarre (jamais de processus non confiné).
//!
//! Appartenance et durée de vie :
//! - un processus appartient à UNE session : toute action d'une autre session lit « no such
//!   process » (même texte qu'un identifiant inconnu : pas d'oracle) ;
//! - nombre borné par session et en tout, durée de vie maximale (puis tué), sortie en anneau de
//!   [`RING_MAX`] octets (jamais de croissance de mémoire) ;
//! - fin de session (`drop_workspace`), fermeture de la connexion du serveur, arrêt du démon, durée
//!   de vie atteinte : tout le cgroup est tué (`cgroup.kill`) et supprimé ; aucun orphelin ;
//! - un processus fini reste lisible (sortie finale, code) jusqu'à son oubli ou son élagage.
//!
//! Notifications : fin de processus (`notify_on_complete`) et motifs de sortie (`watch_patterns`)
//! sont mises en file PAR SESSION et livrées en tête du résultat du prochain `shell_exec` ou
//! `process` de la session.

// Le démarrage n'existe que sous Linux ; le reste (anneau, motifs) est testé partout.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use neo_core::netpolicy::NetSettings;

use super::cgroup::{CallCaps, CgroupLimits, Delegation};
use super::net::{self, NetPlan};
use super::server::{CallCtx, ExecCall};
use super::shell::incomplete_tail;
use super::workspace::WorkspaceRoot;
use super::Output;

/// Sortie gardée par processus (les derniers octets).
pub const RING_MAX: usize = 256 * 1024;
/// Plus grande réponse de `poll`/`log`, octets.
pub const POLL_MAX: usize = 32 * 1024;
/// Plus grande écriture sur l'entrée d'un processus.
pub const STDIN_MAX: usize = 4096;
/// Temps laissé à un processus pour finir sur SIGTERM avant SIGKILL.
pub const KILL_GRACE: Duration = Duration::from_secs(2);
/// Plafonds du démon, quoi que le serveur demande.
pub const CEIL_PER_SESSION: usize = 16;
pub const CEIL_TOTAL: usize = 64;
pub const CEIL_LIFETIME_S: u64 = 86_400;
/// Processus finis gardés lisibles, par session et en tout.
pub const FINISHED_PER_SESSION: usize = 8;
pub const FINISHED_TOTAL: usize = 64;
/// Un processus fini est oublié après ce temps.
pub const FINISHED_TTL: Duration = Duration::from_secs(3600);
/// Notifications en attente par session (les plus anciennes sautent).
pub const NOTES_PER_SESSION: usize = 32;
/// Longueur d'une notification (sortie incluse), caractères.
pub const NOTE_MAX: usize = 2000;
/// Motifs de sortie : nombre et longueur.
pub const WATCH_PATTERNS_MAX: usize = 8;
pub const WATCH_PATTERN_LEN_MAX: usize = 128;
/// Une notification de motif au plus par cette durée (les suivantes sont des « fautes »).
pub const WATCH_MIN_INTERVAL: Duration = Duration::from_secs(15);
/// Fenêtres fautives consécutives qui désactivent la veille d'un processus.
pub const WATCH_STRIKE_LIMIT: u32 = 3;
/// Notifications de motif livrées au plus, pendant la vie d'un processus.
pub const WATCH_LIFETIME_MAX_HITS: u32 = 8;
/// Ligne plus longue que ceci : jugée telle quelle (borne la mémoire du motif).
const LINE_MAX: usize = 4096;
/// Temps accordé à la lecture finale d'un tube après la mort du groupe.
const DRAIN_MAX: Duration = Duration::from_secs(2);
const NO_CGROUP: &str = "background processes are unavailable: the tool daemon has no usable \
                         delegated cgroup v2 to confine commands, so the command was not run";
/// Fenêtre par défaut d'un PTY.
pub const PTY_ROWS: u16 = 24;
pub const PTY_COLS: u16 = 80;
pub const PTY_SIZE_MAX: u16 = 500;

/// La politique que le SERVEUR impose à un appel (clé `proc`, ajoutée par le serveur seul : une
/// valeur du modèle est retirée avant l'envoi). Absente : les processus d'arrière-plan sont
/// refusés. Le démon applique le plus strict de ceci et de ses plafonds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProcPolicy {
    pub enabled: bool,
    pub max_session: usize,
    pub max_total: usize,
    pub lifetime_s: u64,
    pub pty: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Échappe un texte affiché sur une ligne (commande dans une liste).
fn one_line(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if out.len() >= max {
            out.push('…');
            break;
        }
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:04x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

// ------------------------------------------------------------------------------------------
// Anneau de sortie
// ------------------------------------------------------------------------------------------

/// Sortie d'un processus : les [`RING_MAX`] derniers octets, adressés par un décalage absolu
/// (nombre d'octets écrits depuis le début), jamais plus.
#[derive(Debug, Default)]
pub struct Ring {
    buf: VecDeque<u8>,
    /// Décalage absolu du premier octet gardé.
    base: u64,
    cap: usize,
}

impl Ring {
    pub fn new(cap: usize) -> Ring {
        Ring {
            buf: VecDeque::new(),
            base: 0,
            cap,
        }
    }

    pub fn push(&mut self, b: &[u8]) {
        if b.len() >= self.cap {
            self.base += (self.buf.len() + b.len() - self.cap) as u64;
            self.buf.clear();
            self.buf.extend(&b[b.len() - self.cap..]);
            return;
        }
        let over = (self.buf.len() + b.len()).saturating_sub(self.cap);
        self.buf.drain(..over);
        self.base += over as u64;
        self.buf.extend(b);
    }

    /// Décalage absolu de la fin (octets écrits en tout).
    pub fn end(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    /// Décalage absolu du premier octet encore gardé.
    pub fn start(&self) -> u64 {
        self.base
    }

    /// Jusqu'à `max` octets à partir de `from` (ramené au début gardé s'il est plus ancien).
    /// Rend (octets, décalage réel de départ).
    pub fn slice(&self, from: u64, max: usize) -> (Vec<u8>, u64) {
        let from = from.max(self.base).min(self.end());
        let skip = (from - self.base) as usize;
        let v: Vec<u8> = self.buf.iter().skip(skip).take(max).copied().collect();
        (v, from)
    }
}

// ------------------------------------------------------------------------------------------
// Motifs de sortie
// ------------------------------------------------------------------------------------------

/// Les motifs d'un processus et leur limiteur de débit (`watch_patterns`, comme upstream :
/// sous-chaîne dans une ligne ; une notification au plus par [`WATCH_MIN_INTERVAL`], une fenêtre
/// fautive est une « faute », [`WATCH_STRIKE_LIMIT`] fautes de suite ou [`WATCH_LIFETIME_MAX_HITS`]
/// notifications désactivent la veille).
#[derive(Debug)]
pub struct Watch {
    patterns: Vec<String>,
    partial: Vec<u8>,
    cooldown_until: Option<Instant>,
    struck: bool,
    strikes: u32,
    hits: u32,
    suppressed: u32,
    disabled: bool,
    interval: Duration,
}

/// Ce que la veille décide pour une ligne.
#[derive(Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// Notifier : le motif, la ligne, et le nombre de correspondances écartées depuis la dernière.
    Match {
        pattern: String,
        line: String,
        suppressed: u32,
    },
    /// La veille s'arrête (trop de fautes ou plafond de vie).
    Disabled(&'static str),
}

impl Watch {
    pub fn new(patterns: Vec<String>, interval: Duration) -> Watch {
        Watch {
            patterns,
            partial: Vec::new(),
            cooldown_until: None,
            struck: false,
            strikes: 0,
            hits: 0,
            suppressed: 0,
            disabled: false,
            interval,
        }
    }

    pub fn active(&self) -> bool {
        !self.patterns.is_empty() && !self.disabled
    }

    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }

    /// Nourrit la veille avec des octets de sortie ; rend les événements à notifier.
    pub fn feed(&mut self, bytes: &[u8], now: Instant) -> Vec<WatchEvent> {
        let mut events = Vec::new();
        if !self.active() {
            return events;
        }
        for &b in bytes {
            if b == b'\n' || self.partial.len() >= LINE_MAX {
                let line = String::from_utf8_lossy(&self.partial).into_owned();
                self.partial.clear();
                if b != b'\n' {
                    self.partial.push(b);
                }
                if let Some(ev) = self.judge(&line, now) {
                    events.push(ev);
                }
                if self.disabled {
                    self.partial.clear();
                    break;
                }
            } else {
                self.partial.push(b);
            }
        }
        events
    }

    /// La dernière ligne sans fin de ligne, quand le processus finit.
    pub fn flush(&mut self, now: Instant) -> Vec<WatchEvent> {
        if self.partial.is_empty() || !self.active() {
            return Vec::new();
        }
        let line = String::from_utf8_lossy(&self.partial).into_owned();
        self.partial.clear();
        self.judge(&line, now).into_iter().collect()
    }

    fn judge(&mut self, line: &str, now: Instant) -> Option<WatchEvent> {
        let pattern = self
            .patterns
            .iter()
            .find(|p| line.contains(p.as_str()))?
            .clone();
        if let Some(until) = self.cooldown_until {
            if now < until {
                self.suppressed += 1;
                if !self.struck {
                    self.struck = true;
                    self.strikes += 1;
                    if self.strikes >= WATCH_STRIKE_LIMIT {
                        self.disabled = true;
                        return Some(WatchEvent::Disabled(
                            "too many matches in a row (rate limit): watching stopped",
                        ));
                    }
                }
                return None;
            }
        }
        // Hors délai de grâce : la série de fautes est interrompue seulement si la fenêtre
        // précédente n'a rien écarté.
        if !self.struck {
            self.strikes = 0;
        }
        self.struck = false;
        self.cooldown_until = Some(now + self.interval);
        self.hits += 1;
        let suppressed = std::mem::take(&mut self.suppressed);
        if self.hits >= WATCH_LIFETIME_MAX_HITS {
            self.disabled = true;
        }
        Some(WatchEvent::Match {
            pattern,
            line: one_line(line.trim_end(), 500),
            suppressed,
        })
    }
}

// ------------------------------------------------------------------------------------------
// Un processus
// ------------------------------------------------------------------------------------------

/// Comment un processus s'est terminé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Code(i32),
    Signal(i32),
    /// Tué sur demande (`kill`, fin de session, arrêt).
    Killed,
    /// Durée de vie maximale atteinte.
    Lifetime,
    /// Le démarrage a échoué après l'enregistrement.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Running,
    Finished(Ended),
}

struct State {
    ring: Ring,
    status: Status,
    /// Décalage lu par le dernier `poll`/`wait`.
    cursor: u64,
    watch: Watch,
    finished_at: Option<Instant>,
    /// Said when the memory limit killed it.
    oom: Option<String>,
}

#[cfg(target_os = "linux")]
mod io {
    use std::io;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::sync::Arc;

    use tokio::io::unix::AsyncFd;

    /// Côté maître d'un PTY, lu et écrit sans bloquer.
    pub struct Master(pub AsyncFd<OwnedFd>);

    impl Master {
        pub async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                let mut g = self.0.readable().await?;
                match g.try_io(|fd| {
                    // SAFETY: `buf` est valide pour `buf.len()` octets, le descripteur est ouvert.
                    let n =
                        unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                    if n < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(n as usize)
                    }
                }) {
                    Ok(r) => return r,
                    Err(_would_block) => continue,
                }
            }
        }

        pub async fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
            while !data.is_empty() {
                let mut g = self.0.writable().await?;
                match g.try_io(|fd| {
                    // SAFETY: `data` est valide pour `data.len()` octets.
                    let n =
                        unsafe { libc::write(fd.as_raw_fd(), data.as_ptr().cast(), data.len()) };
                    if n < 0 {
                        Err(io::Error::last_os_error())
                    } else {
                        Ok(n as usize)
                    }
                }) {
                    Ok(Ok(n)) => data = &data[n..],
                    Ok(Err(e)) => return Err(e),
                    Err(_would_block) => continue,
                }
            }
            Ok(())
        }

        pub fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
            let ws = libc::winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            // SAFETY: ioctl sur un descripteur ouvert avec une structure locale.
            let r = unsafe { libc::ioctl(self.0.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
            if r != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    /// Ouvre un PTY : (maître non bloquant, esclave).
    pub fn open_pty(rows: u16, cols: u16) -> io::Result<(Arc<Master>, OwnedFd)> {
        use std::os::fd::FromRawFd;
        // SAFETY: appels libc sur des descripteurs et un tampon locaux ; chaque descripteur est
        // pris par un `OwnedFd` dès sa création.
        unsafe {
            let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
            if m < 0 {
                return Err(io::Error::last_os_error());
            }
            let master = OwnedFd::from_raw_fd(m);
            if libc::grantpt(m) != 0 || libc::unlockpt(m) != 0 {
                return Err(io::Error::last_os_error());
            }
            let mut name = [0 as libc::c_char; 128];
            if libc::ptsname_r(m, name.as_mut_ptr(), name.len()) != 0 {
                return Err(io::Error::last_os_error());
            }
            let s = libc::open(
                name.as_ptr(),
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
            );
            if s < 0 {
                return Err(io::Error::last_os_error());
            }
            let slave = OwnedFd::from_raw_fd(s);
            let fl = libc::fcntl(m, libc::F_GETFL);
            if fl < 0 || libc::fcntl(m, libc::F_SETFL, fl | libc::O_NONBLOCK) < 0 {
                return Err(io::Error::last_os_error());
            }
            #[allow(deprecated)] // `OwnedFd` : l'avertissement vise les `RawFd`.
            let master = Arc::new(Master(AsyncFd::new(master)?));
            master.resize(rows, cols)?;
            Ok((master, slave))
        }
    }
}

/// Entrée d'un processus.
#[cfg(target_os = "linux")]
enum Stdin {
    Pipe(tokio::process::ChildStdin),
    Pty(Arc<io::Master>),
}

#[cfg(target_os = "linux")]
impl Stdin {
    async fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        use tokio::io::AsyncWriteExt;
        match self {
            Stdin::Pipe(p) => {
                p.write_all(data).await?;
                p.flush().await
            }
            Stdin::Pty(m) => m.write_all(data).await,
        }
    }
}

struct Proc {
    id: String,
    session: String,
    connection: u64,
    command: String,
    pty: bool,
    started: Instant,
    notify_on_complete: bool,
    state: Mutex<State>,
    /// Compteur incrémenté à chaque changement (sortie, fin) : réveille `wait`.
    changed: watch::Sender<u64>,
    /// Demande d'arrêt du superviseur.
    kill: CancellationToken,
    pid: AtomicU64,
    #[cfg(target_os = "linux")]
    stdin: tokio::sync::Mutex<Option<Stdin>>,
    #[cfg(target_os = "linux")]
    master: Mutex<Option<Arc<io::Master>>>,
}

impl Proc {
    fn bump(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn running(&self) -> bool {
        lock(&self.state).status == Status::Running
    }
}

struct Inner {
    procs: Mutex<HashMap<String, Arc<Proc>>>,
    notes: Mutex<HashMap<String, VecDeque<String>>>,
    workspaces: PathBuf,
    cgroups: Option<Delegation>,
    caps: CallCaps,
    watch_interval: Duration,
    /// Banc d'essai seulement : pas de cgroup, groupe de processus tué à la place.
    unconfined: bool,
    seq: AtomicU64,
}

/// Le registre des processus d'arrière-plan du démon.
pub struct ProcessRegistry {
    inner: Arc<Inner>,
}

impl Drop for ProcessRegistry {
    fn drop(&mut self) {
        // Le démon s'arrête : rien ne doit rester. Les superviseurs tuent leur cgroup.
        for p in lock(&self.inner.procs).values() {
            p.kill.cancel();
        }
    }
}

/// Ce qu'il faut pour démarrer un processus.
pub struct Launch {
    pub command: String,
    /// Dossier de départ, déjà résolu et autorisé (`cwd`, racines de l'hôte).
    pub start: std::os::fd::OwnedFd,
    pub net: NetPlan,
    pub limits: CgroupLimits,
    pub pty: bool,
    pub watch_patterns: Vec<String>,
    pub notify_on_complete: bool,
    /// The environment of the profile's project (see `envs`): variables to add.
    pub env: Vec<(String, String)>,
    /// Also notify every this many seconds (60 to 3600; 0: never) with the output since the
    /// last notice.
    pub heartbeat_s: u64,
    /// Which client asks (see `ExecCall::connection`).
    pub connection: u64,
}

/// Bounds of `heartbeat` (seconds), like upstream's minimum of 60.
pub const HEARTBEAT_MIN_S: u64 = 60;
pub const HEARTBEAT_MAX_S: u64 = 3600;

fn random_id() -> String {
    use std::io::Read;
    let mut b = [0u8; 4];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok();
    if !ok {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        b = t.to_le_bytes();
    }
    format!("p{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3])
}

impl ProcessRegistry {
    pub fn new(
        _root: Arc<WorkspaceRoot>,
        workspaces: PathBuf,
        cgroups: Option<Delegation>,
    ) -> ProcessRegistry {
        let workspaces = std::fs::canonicalize(&workspaces).unwrap_or(workspaces);
        ProcessRegistry {
            inner: Arc::new(Inner {
                procs: Mutex::new(HashMap::new()),
                notes: Mutex::new(HashMap::new()),
                workspaces,
                cgroups,
                caps: CallCaps::default(),
                watch_interval: WATCH_MIN_INTERVAL,
                unconfined: false,
                seq: AtomicU64::new(0),
            }),
        }
    }

    fn inner_mut(&mut self) -> &mut Inner {
        Arc::get_mut(&mut self.inner).expect("the registry is configured before it is shared")
    }

    /// With the limits of the processes (default: the least a call gets).
    pub fn with_caps(mut self, caps: CallCaps) -> ProcessRegistry {
        self.inner_mut().caps = caps;
        self
    }

    /// Banc d'essai SEULEMENT (jamais appelé par le démon) : démarre sans cgroup, le groupe de
    /// processus étant tué à la place. Les tests d'isolation réels sont `#[ignore]`.
    #[doc(hidden)]
    pub fn unconfined_for_tests(mut self) -> ProcessRegistry {
        self.inner_mut().unconfined = true;
        self
    }

    /// Banc d'essai : délai entre deux notifications de motif.
    #[doc(hidden)]
    pub fn with_watch_interval(mut self, d: Duration) -> ProcessRegistry {
        self.inner_mut().watch_interval = d;
        self
    }

    /// Des processus d'arrière-plan tournent-ils (n'importe quelle session) ? `cli_run` est refusé
    /// alors : un secret ne doit pas être dans l'environnement d'un processus que d'autres,
    /// du même uid, peuvent lire.
    pub fn any_running(&self) -> bool {
        lock(&self.inner.procs).values().any(|p| p.running())
    }

    pub fn running_in(&self, session: &str) -> usize {
        lock(&self.inner.procs)
            .values()
            .filter(|p| p.session == session && p.running())
            .count()
    }

    /// Notifications en attente de cette session (vidées).
    pub fn drain_notes(&self, session: &str) -> Vec<String> {
        lock(&self.inner.notes)
            .get_mut(session)
            .map(|q| q.drain(..).collect())
            .unwrap_or_default()
    }

    /// Drops the pending completion notice of an ENDED process (a `poll` with `acknowledge`
    /// reported it); a running process keeps its notices.
    pub fn acknowledge(&self, session: &str, id: &str) {
        let Ok(p) = self.find(session, id) else {
            return;
        };
        if p.running() {
            return;
        }
        let head = format!("[background process {} (", p.id);
        if let Some(q) = lock(&self.inner.notes).get_mut(session) {
            q.retain(|n| !(n.starts_with(&head) && n.contains(") finished: ")));
        }
    }

    fn note(inner: &Inner, session: &str, text: String) {
        let mut g = lock(&inner.notes);
        let q = g.entry(session.to_string()).or_default();
        if q.len() >= NOTES_PER_SESSION {
            q.pop_front();
        }
        q.push_back(text);
    }

    fn find(&self, session: &str, id: &str) -> Result<Arc<Proc>, String> {
        let g = lock(&self.inner.procs);
        let id = id.trim();
        let hit = g
            .get(id)
            .filter(|p| p.session == session)
            .cloned()
            .or_else(|| {
                // Préfixe unique parmi les processus DE LA SESSION (jamais ceux des autres).
                if id.len() < 3 {
                    return None;
                }
                let mut it = g
                    .values()
                    .filter(|p| p.session == session && p.id.starts_with(id));
                let first = it.next()?;
                it.next().is_none().then(|| first.clone())
            });
        hit.ok_or_else(|| "no such process".to_string())
    }

    /// Oublie les processus finis de trop ou trop vieux.
    fn prune(&self) {
        let mut g = lock(&self.inner.procs);
        let now = Instant::now();
        let mut finished: Vec<(String, String, Instant)> = g
            .values()
            .filter_map(|p| {
                let s = lock(&p.state);
                s.finished_at.map(|t| (p.id.clone(), p.session.clone(), t))
            })
            .collect();
        finished.sort_by_key(|(_, _, t)| std::cmp::Reverse(*t));
        let mut per_session: HashMap<String, usize> = HashMap::new();
        let mut kept = 0;
        for (id, session, t) in finished {
            let n = per_session.entry(session).or_default();
            *n += 1;
            kept += 1;
            if *n > FINISHED_PER_SESSION
                || kept > FINISHED_TOTAL
                || now.duration_since(t) > FINISHED_TTL
            {
                g.remove(&id);
            }
        }
    }

    /// Démarre un processus d'arrière-plan pour `session`. `Err` : refus, rien n'a tourné.
    pub async fn start(
        &self,
        session: &str,
        launch: Launch,
        policy: &ProcPolicy,
    ) -> Result<String, String> {
        if !policy.enabled {
            return Err("background processes are disabled (tools.process.enabled)".to_string());
        }
        if launch.pty && !policy.pty {
            return Err("pty is disabled (tools.process.pty)".to_string());
        }
        if launch.command.trim().is_empty() {
            return Err("invalid arguments: `command` must not be empty".to_string());
        }
        if launch.command.contains('\0') {
            return Err("invalid arguments: `command` contains a NUL byte".to_string());
        }
        if launch.watch_patterns.len() > WATCH_PATTERNS_MAX
            || launch
                .watch_patterns
                .iter()
                .any(|p| p.is_empty() || p.len() > WATCH_PATTERN_LEN_MAX || p.contains('\0'))
        {
            return Err(format!(
                "invalid arguments: `watch_patterns` takes at most {WATCH_PATTERNS_MAX} non-empty \
                 patterns of at most {WATCH_PATTERN_LEN_MAX} bytes"
            ));
        }
        if launch.heartbeat_s != 0
            && !(HEARTBEAT_MIN_S..=HEARTBEAT_MAX_S).contains(&launch.heartbeat_s)
        {
            return Err(format!(
                "invalid arguments: `heartbeat` is a whole number of seconds from \
                 {HEARTBEAT_MIN_S} to {HEARTBEAT_MAX_S}"
            ));
        }
        if self.inner.cgroups.is_none() && !self.inner.unconfined {
            return Err(NO_CGROUP.to_string());
        }
        self.prune();
        let max_session = policy.max_session.clamp(1, CEIL_PER_SESSION);
        let max_total = policy.max_total.clamp(1, CEIL_TOTAL);
        let lifetime = Duration::from_secs(policy.lifetime_s.clamp(1, CEIL_LIFETIME_S));
        let (changed, _) = watch::channel(0u64);
        let command = launch.command.clone();
        let pty = launch.pty;
        let id = {
            let mut g = lock(&self.inner.procs);
            let running: Vec<_> = g.values().filter(|p| p.running()).collect();
            if running.len() >= max_total {
                return Err(format!(
                    "too many background processes in all ({max_total}); kill or wait for some"
                ));
            }
            if running.iter().filter(|p| p.session == session).count() >= max_session {
                return Err(format!(
                    "too many background processes in this session ({max_session}); kill or wait \
                     for some"
                ));
            }
            let mut id = random_id();
            while g.contains_key(&id) {
                id = random_id();
            }
            self.inner.seq.fetch_add(1, Ordering::Relaxed);
            let p = Arc::new(Proc {
                id: id.clone(),
                session: session.to_string(),
                connection: launch.connection,
                command: command.chars().take(8192).collect(),
                pty,
                started: Instant::now(),
                notify_on_complete: launch.notify_on_complete,
                state: Mutex::new(State {
                    ring: Ring::new(RING_MAX),
                    status: Status::Running,
                    cursor: 0,
                    watch: Watch::new(launch.watch_patterns.clone(), self.inner.watch_interval),
                    finished_at: None,
                    oom: None,
                }),
                changed,
                kill: CancellationToken::new(),
                pid: AtomicU64::new(0),
                #[cfg(target_os = "linux")]
                stdin: tokio::sync::Mutex::new(None),
                #[cfg(target_os = "linux")]
                master: Mutex::new(None),
            });
            g.insert(id.clone(), p);
            id
        };
        let proc = lock(&self.inner.procs).get(&id).cloned();
        let Some(proc) = proc else {
            return Err("internal error".to_string());
        };
        let heartbeat = Duration::from_secs(launch.heartbeat_s);
        match self.spawn(&proc, launch, lifetime).await {
            Ok(()) => {
                if !heartbeat.is_zero() {
                    let (inner, p) = (self.inner.clone(), proc.clone());
                    tokio::spawn(async move {
                        let mut from = 0u64;
                        loop {
                            tokio::select! {
                                _ = tokio::time::sleep(heartbeat) => {}
                                _ = p.kill.cancelled() => break,
                            }
                            if !p.running() {
                                break;
                            }
                            let (bytes, end) = {
                                let s = lock(&p.state);
                                let end = s.ring.end();
                                let start = from.max(end.saturating_sub(NOTE_MAX as u64));
                                (s.ring.slice(start, NOTE_MAX).0, end)
                            };
                            from = end;
                            let tail = String::from_utf8_lossy(&bytes).into_owned();
                            let text =
                                format!(
                                "[background process {} ({}) is still running ({}s). Output since \
                                 the last notice:\n{}]",
                                p.id,
                                one_line(&p.command, 80),
                                p.started.elapsed().as_secs(),
                                if tail.trim().is_empty() { "(none)" } else { tail.as_str() }
                            );
                            ProcessRegistry::note(&inner, &p.session, text);
                        }
                    });
                }
                Ok(id)
            }
            Err(e) => {
                lock(&self.inner.procs).remove(&id);
                Err(e)
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    async fn spawn(&self, _p: &Arc<Proc>, _l: Launch, _life: Duration) -> Result<(), String> {
        Err("background processes only run on Linux".to_string())
    }

    #[cfg(target_os = "linux")]
    async fn spawn(&self, p: &Arc<Proc>, launch: Launch, lifetime: Duration) -> Result<(), String> {
        linux::spawn(&self.inner, p, launch, lifetime).await
    }

    // ---- actions --------------------------------------------------------------------------

    pub fn list(&self, session: &str) -> String {
        self.prune();
        let g = lock(&self.inner.procs);
        let mut v: Vec<&Arc<Proc>> = g.values().filter(|p| p.session == session).collect();
        v.sort_by_key(|p| p.started);
        if v.is_empty() {
            return "no background processes".to_string();
        }
        v.iter()
            .map(|p| {
                let s = lock(&p.state);
                format!(
                    "{} {}{} {}s output {} bytes{} cmd: {}",
                    p.id,
                    status_word(&s.status),
                    if p.pty { " pty" } else { "" },
                    p.started.elapsed().as_secs(),
                    s.ring.end(),
                    if s.watch.active() { " watching" } else { "" },
                    one_line(&p.command, 120)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Sortie depuis le curseur mémorisé (ou `cursor`), avancé ensuite.
    pub fn poll(
        &self,
        session: &str,
        id: &str,
        cursor: Option<u64>,
        max: usize,
    ) -> Result<String, String> {
        let p = self.find(session, id)?;
        let mut s = lock(&p.state);
        let from = cursor.unwrap_or(s.cursor);
        let out = render(&p, &s, from, max.clamp(1, POLL_MAX));
        s.cursor = out.next;
        Ok(out.text)
    }

    /// Sortie bornée sans avancer le curseur : les derniers octets, ou depuis `offset`.
    pub fn log(
        &self,
        session: &str,
        id: &str,
        offset: Option<u64>,
        limit: usize,
    ) -> Result<String, String> {
        let p = self.find(session, id)?;
        let s = lock(&p.state);
        let limit = limit.clamp(1, POLL_MAX);
        let from = offset.unwrap_or_else(|| s.ring.end().saturating_sub(limit as u64));
        Ok(render(&p, &s, from, limit).text)
    }

    /// Attend la fin du processus (au plus `timeout`, ou jusqu'à l'annulation), puis rend la
    /// sortie nouvelle comme `poll`.
    pub async fn wait(
        &self,
        session: &str,
        id: &str,
        timeout: Duration,
        cancel: &CancellationToken,
        max: usize,
    ) -> Result<String, String> {
        let p = self.find(session, id)?;
        let mut rx = p.changed.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        let timed_out = loop {
            if !p.running() {
                break false;
            }
            tokio::select! {
                _ = cancel.cancelled() => break true,
                _ = tokio::time::sleep_until(deadline) => break true,
                r = rx.changed() => {
                    if r.is_err() { break false; }
                }
            }
        };
        let mut s = lock(&p.state);
        let from = s.cursor;
        let out = render(&p, &s, from, max.clamp(1, POLL_MAX));
        s.cursor = out.next;
        let mut text = out.text;
        if timed_out && s.status == Status::Running {
            text.push_str("\n[wait ended: still running]");
        }
        Ok(text)
    }

    /// Écrit sur l'entrée du processus. `newline` : ajoute une fin de ligne.
    pub async fn write(
        &self,
        session: &str,
        id: &str,
        data: &str,
        newline: bool,
    ) -> Result<String, String> {
        let p = self.find(session, id)?;
        if data.len() > STDIN_MAX {
            return Err(format!(
                "invalid arguments: `data` is too long ({} bytes, at most {STDIN_MAX})",
                data.len()
            ));
        }
        if !p.running() {
            return Err("the process has finished: its input is closed".to_string());
        }
        #[cfg(target_os = "linux")]
        {
            let mut bytes = data.as_bytes().to_vec();
            if newline {
                bytes.push(b'\n');
            }
            let mut g = p.stdin.lock().await;
            let Some(stdin) = g.as_mut() else {
                return Err("the input of this process is closed".to_string());
            };
            let r = tokio::time::timeout(Duration::from_secs(2), stdin.write(&bytes)).await;
            match r {
                Ok(Ok(())) => Ok(format!("wrote {} bytes to {}", bytes.len(), p.id)),
                Ok(Err(e)) => Err(format!("cannot write to the process: {}", e.kind())),
                Err(_) => {
                    Err("the process does not read its input (the write timed out)".to_string())
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (data, newline);
            Err("background processes only run on Linux".to_string())
        }
    }

    /// Ferme l'entrée (fin de fichier) : un processus qui attend `EOF` peut finir.
    pub async fn close_stdin(&self, session: &str, id: &str) -> Result<String, String> {
        let p = self.find(session, id)?;
        #[cfg(target_os = "linux")]
        {
            let mut g = p.stdin.lock().await;
            match g.take() {
                Some(Stdin::Pipe(_)) => Ok(format!("closed the input of {}", p.id)),
                Some(Stdin::Pty(m)) => {
                    // Fin de fichier d'un terminal : Ctrl-D.
                    let _ = m.write_all(&[4]).await;
                    *g = Some(Stdin::Pty(m));
                    Ok(format!("sent end-of-file to the terminal of {}", p.id))
                }
                None => Err("the input of this process is already closed".to_string()),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = p;
            Err("background processes only run on Linux".to_string())
        }
    }

    pub fn resize(&self, session: &str, id: &str, rows: u16, cols: u16) -> Result<String, String> {
        let p = self.find(session, id)?;
        if !p.pty {
            return Err("this process has no terminal (it was not started with pty)".to_string());
        }
        if !(1..=PTY_SIZE_MAX).contains(&rows) || !(1..=PTY_SIZE_MAX).contains(&cols) {
            return Err(format!(
                "invalid arguments: rows and cols must be between 1 and {PTY_SIZE_MAX}"
            ));
        }
        #[cfg(target_os = "linux")]
        {
            let m = lock(&p.master).clone();
            let Some(m) = m else {
                return Err("the terminal is closed".to_string());
            };
            m.resize(rows, cols)
                .map_err(|e| format!("cannot resize: {}", e.kind()))?;
            Ok(format!("resized to {rows}x{cols}"))
        }
        #[cfg(not(target_os = "linux"))]
        Err("background processes only run on Linux".to_string())
    }

    /// Tue un processus de la session (SIGTERM au groupe, puis tout le cgroup après
    /// [`KILL_GRACE`]) et attend (borné) qu'il soit fini.
    pub async fn kill(&self, session: &str, id: &str) -> Result<String, String> {
        let p = self.find(session, id)?;
        if !p.running() {
            return Ok(format!("{} had already finished", p.id));
        }
        p.kill.cancel();
        let mut rx = p.changed.subscribe();
        let _ = tokio::time::timeout(KILL_GRACE + Duration::from_secs(5), async {
            while p.running() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        Ok(if p.running() {
            format!("{}: kill requested (still stopping)", p.id)
        } else {
            format!("{} killed", p.id)
        })
    }

    /// Oublie un processus fini (libère sa sortie).
    pub fn forget(&self, session: &str, id: &str) -> Result<String, String> {
        let p = self.find(session, id)?;
        if p.running() {
            return Err("the process is still running: kill it first".to_string());
        }
        lock(&self.inner.procs).remove(&p.id);
        Ok(format!("forgot {}", p.id))
    }

    /// Fin d'une session : tue ses processus, attend (borné), oublie leurs sorties et notes.
    pub async fn kill_session(&self, session: &str) {
        let mine: Vec<Arc<Proc>> = lock(&self.inner.procs)
            .values()
            .filter(|p| p.session == session)
            .cloned()
            .collect();
        for p in &mine {
            p.kill.cancel();
        }
        Self::wait_gone(&mine).await;
        lock(&self.inner.procs).retain(|_, p| p.session != session);
        lock(&self.inner.notes).remove(session);
    }

    /// End of a connection: kills what it started, and nothing of the others.
    pub async fn kill_connection(&self, connection: u64) {
        let mine: Vec<Arc<Proc>> = lock(&self.inner.procs)
            .values()
            .filter(|p| p.connection == connection)
            .cloned()
            .collect();
        for p in &mine {
            p.kill.cancel();
        }
        Self::wait_gone(&mine).await;
        let mut procs = lock(&self.inner.procs);
        procs.retain(|_, p| p.connection != connection);
        let mut notes = lock(&self.inner.notes);
        for p in &mine {
            if !procs.values().any(|o| o.session == p.session) {
                notes.remove(&p.session);
            }
        }
    }

    /// Arrêt : tue tout.
    pub async fn kill_all(&self) {
        let all: Vec<Arc<Proc>> = lock(&self.inner.procs).values().cloned().collect();
        for p in &all {
            p.kill.cancel();
        }
        Self::wait_gone(&all).await;
        lock(&self.inner.procs).clear();
        lock(&self.inner.notes).clear();
    }

    async fn wait_gone(ps: &[Arc<Proc>]) {
        let _ = tokio::time::timeout(KILL_GRACE + Duration::from_secs(6), async {
            for p in ps {
                let mut rx = p.changed.subscribe();
                while p.running() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            }
        })
        .await;
    }
}

fn status_word(s: &Status) -> String {
    match s {
        Status::Running => "running".to_string(),
        Status::Finished(Ended::Code(c)) => format!("exited({c})"),
        Status::Finished(Ended::Signal(n)) => format!("signaled({n})"),
        Status::Finished(Ended::Killed) => "killed".to_string(),
        Status::Finished(Ended::Lifetime) => "expired".to_string(),
        Status::Finished(Ended::Failed(_)) => "failed".to_string(),
    }
}

struct Rendered {
    text: String,
    next: u64,
}

/// En-tête d'état + sortie de `from` (bornée), coupée sur une frontière UTF-8.
fn render(p: &Proc, s: &State, from: u64, max: usize) -> Rendered {
    let (bytes, start) = s.ring.slice(from, max);
    let more = start + (bytes.len() as u64) < s.ring.end();
    // Ne coupe pas un caractère à la fin d'une page (sauf si le processus est fini).
    let keep = if more || s.status == Status::Running {
        bytes.len() - incomplete_tail(&bytes)
    } else {
        bytes.len()
    };
    let text = String::from_utf8_lossy(&bytes[..keep]).into_owned();
    let next = start + keep as u64;
    let mut out = String::new();
    if from < s.ring.start() {
        out.push_str(&format!(
            "[{} bytes of older output were dropped (the buffer keeps the last {RING_MAX})]\n",
            s.ring.start() - from
        ));
    }
    out.push_str(&text);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!(
        "[{} {}, {}s, output bytes {}..{} of {}; next cursor {}{}]",
        p.id,
        status_word(&s.status),
        p.started.elapsed().as_secs(),
        start,
        next,
        s.ring.end(),
        next,
        if more {
            "; more output waiting, poll again"
        } else {
            ""
        }
    ));
    if let Status::Finished(e) = &s.status {
        out.push('\n');
        out.push_str(&match e {
            Ended::Code(c) => format!("[exit code {c}]"),
            Ended::Signal(n) => format!("[killed by signal {n}]"),
            Ended::Killed => "[killed on request]".to_string(),
            Ended::Lifetime => "[killed: maximum lifetime reached]".to_string(),
            Ended::Failed(m) => format!("[failed: {}]", one_line(m, 200)),
        });
    }
    if let Some(why) = &s.oom {
        out.push('\n');
        out.push_str(why);
    }
    Rendered { text: out, next }
}

// ------------------------------------------------------------------------------------------
// Démarrage et supervision (Linux)
// ------------------------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::{AsRawFd, OwnedFd, RawFd};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use tokio::io::AsyncReadExt;

    use super::super::cgroup::{Cgroup, CgroupLimits};
    use super::super::netns;
    use super::super::shell::linux::{child_setup, Guard, CALLS};
    use super::super::shell::{SHELL_LANG, SHELL_PATH};
    use super::{
        io, lock, Ended, Inner, Launch, Proc, ProcessRegistry, Status, Stdin, DRAIN_MAX,
        KILL_GRACE, NOTE_MAX, PTY_COLS, PTY_ROWS,
    };

    /// Comment on arrête tout ce que le processus a lancé.
    enum Reaper {
        Cgroup(Guard, Arc<Cgroup>),
        Group(i32),
    }

    impl Reaper {
        /// Tue tout (SIGKILL) ; vrai si c'est confirmé.
        async fn stop(&mut self) -> bool {
            match self {
                Reaper::Cgroup(g, _) => {
                    let s = g.stop().await;
                    s.confirmed
                }
                Reaper::Group(pgid) => {
                    // SAFETY: signal à un groupe de processus que nous avons créé.
                    unsafe { libc::kill(-*pgid, libc::SIGKILL) };
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    true
                }
            }
        }

        fn oom(&self) -> bool {
            match self {
                Reaper::Cgroup(_, cg) => cg.oom_kills() > 0,
                Reaper::Group(_) => false,
            }
        }

        async fn remove(self) {
            if let Reaper::Cgroup(g, _) = self {
                g.remove().await;
            }
        }
    }

    /// Entre `fork` et `exec`, sans cgroup (banc d'essai) : mêmes réglages que `child_setup`
    /// hors cgroup et réseau.
    fn child_setup_unconfined(workspace: RawFd) -> std::io::Result<()> {
        use rustix::process::{setrlimit, Resource, Rlimit};
        // SAFETY: le descripteur est ouvert dans le parent jusqu'au retour de `spawn`.
        let ws = unsafe { std::os::fd::BorrowedFd::borrow_raw(workspace) };
        rustix::process::setsid()?;
        rustix::process::fchdir(ws)?;
        setrlimit(
            Resource::Core,
            Rlimit {
                current: Some(0),
                maximum: Some(0),
            },
        )?;
        // SAFETY: close_range prend des entiers.
        let r = unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
        if r != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) async fn spawn(
        inner: &Arc<Inner>,
        p: &Arc<Proc>,
        launch: Launch,
        lifetime: Duration,
    ) -> Result<(), String> {
        let (mut reaper, procs_file) = match (&inner.cgroups, inner.unconfined) {
            (Some(cgroups), _) => {
                let name = format!(
                    "{}-bg{}",
                    std::process::id(),
                    CALLS.fetch_add(1, Ordering::Relaxed)
                );
                let cg = Arc::new(
                    cgroups
                        .create(&name, &launch.limits)
                        .map_err(|e| format!("cannot create the cgroup of the process: {e}"))?,
                );
                let guard = Guard {
                    cg: Some(cg.clone()),
                    pgid: None,
                    fault: false,
                };
                let f = std::fs::OpenOptions::new()
                    .write(true)
                    .open(cg.procs_file())
                    .map_err(|e| format!("cannot open the cgroup of the process: {e}"))?;
                (Reaper::Cgroup(guard, cg), Some(f))
            }
            (None, true) => (Reaper::Group(0), None),
            (None, false) => return Err(super::NO_CGROUP.to_string()),
        };

        let isolation = netns::Isolation::new(&launch.net)?;
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.arg("-c").arg(&launch.command);
        cmd.env_clear()
            .env("PATH", SHELL_PATH)
            .env("HOME", inner.workspaces.join(&p.session))
            .env("LANG", SHELL_LANG)
            // Marque le bac à sable : `neo plugins install` y refuse d'écrire.
            .env(neo_core::SANDBOX_ENV, "1");
        for (k, v) in &launch.env {
            cmd.env(k, v);
        }
        for (k, v) in isolation.env() {
            cmd.env(k, v);
        }
        cmd.kill_on_drop(true);

        // Sortie : un tube partagé par stdout et stderr, ou un PTY.
        let mut pipe_rd = None;
        let mut master = None;
        if launch.pty {
            let (m, slave) = io::open_pty(PTY_ROWS, PTY_COLS)
                .map_err(|e| format!("cannot open a terminal: {e}"))?;
            cmd.env("TERM", "xterm");
            cmd.env("COLUMNS", PTY_COLS.to_string())
                .env("LINES", PTY_ROWS.to_string());
            let s2 = slave
                .try_clone()
                .map_err(|e| format!("cannot open a terminal: {e}"))?;
            let s3 = slave
                .try_clone()
                .map_err(|e| format!("cannot open a terminal: {e}"))?;
            cmd.stdin(Stdio::from(slave))
                .stdout(Stdio::from(s2))
                .stderr(Stdio::from(s3));
            master = Some(m);
        } else {
            let (rd, wr) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
                .map_err(|e| format!("cannot create a pipe: {e}"))?;
            let wr2: OwnedFd = wr
                .try_clone()
                .map_err(|e| format!("cannot create a pipe: {e}"))?;
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::from(wr))
                .stderr(Stdio::from(wr2));
            pipe_rd = Some(rd);
        }

        let procs_fd = procs_file.as_ref().map(AsRawFd::as_raw_fd);
        let ws_fd = launch.start.as_raw_fd();
        let child_net = isolation.child();
        let pty = launch.pty;
        // SAFETY: seulement des appels système sûrs entre fork et exec, sans allocation.
        unsafe {
            cmd.pre_exec(move || {
                match procs_fd {
                    Some(procs) => child_setup(procs, ws_fd, None, child_net)?,
                    None => child_setup_unconfined(ws_fd)?,
                }
                if pty {
                    // Le terminal devient le terminal de contrôle de la nouvelle session.
                    if libc::ioctl(0, libc::TIOCSCTTY as _, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let spawned = cmd.spawn();
        drop(cmd);
        drop(procs_file);
        drop(launch.start);
        let mut child = spawned.map_err(|e| isolation.spawn_error("/bin/sh", &e))?;
        let pid = child.id().and_then(|p| i32::try_from(p).ok()).unwrap_or(0);
        p.pid.store(pid as u64, Ordering::Relaxed);
        match &mut reaper {
            Reaper::Cgroup(g, _) => g.pgid = Some(pid),
            Reaper::Group(pgid) => *pgid = pid,
        }
        // Le proxy filtrant (`allowlist`) vit autant que le processus.
        let proxy = match isolation.started() {
            Ok(p) => p,
            Err(e) => {
                reaper.stop().await;
                reaper.remove().await;
                return Err(e);
            }
        };

        // Entrée.
        {
            let mut g = p.stdin.lock().await;
            *g = if let Some(m) = &master {
                *lock(&p.master) = Some(m.clone());
                Some(Stdin::Pty(m.clone()))
            } else {
                child.stdin.take().map(Stdin::Pipe)
            };
        }
        let reader = match (pipe_rd, master) {
            (Some(rd), _) => match tokio::net::unix::pipe::Receiver::from_owned_fd(rd) {
                Ok(r) => Reader::Pipe(r),
                Err(e) => {
                    reaper.stop().await;
                    reaper.remove().await;
                    return Err(format!("cannot read the output: {e}"));
                }
            },
            (None, Some(m)) => Reader::Pty(m),
            (None, None) => return Err("internal error".to_string()),
        };
        let inner = inner.clone();
        let p = p.clone();
        let limits = launch.limits;
        tokio::spawn(async move {
            supervise(inner, p, child, reader, reaper, proxy, lifetime, limits).await;
        });
        Ok(())
    }

    enum Reader {
        Pipe(tokio::net::unix::pipe::Receiver),
        Pty(Arc<io::Master>),
    }

    impl Reader {
        async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self {
                Reader::Pipe(r) => r.read(buf).await,
                Reader::Pty(m) => m.read(buf).await,
            }
        }
    }

    fn push_output(inner: &Inner, p: &Proc, bytes: &[u8]) {
        let events = {
            let mut s = lock(&p.state);
            s.ring.push(bytes);
            s.watch.feed(bytes, Instant::now())
        };
        for e in events {
            notify_watch(inner, p, e);
        }
        p.bump();
    }

    fn notify_watch(inner: &Inner, p: &Proc, e: super::WatchEvent) {
        let text = match e {
            super::WatchEvent::Match {
                pattern,
                line,
                suppressed,
            } => format!(
                "[background process {} matched watch pattern \"{}\": {}{}]",
                p.id,
                super::one_line(&pattern, 100),
                line,
                if suppressed > 0 {
                    format!(" ({suppressed} more matches were held back)")
                } else {
                    String::new()
                }
            ),
            super::WatchEvent::Disabled(why) => {
                format!("[background process {}: {why}]", p.id)
            }
        };
        ProcessRegistry::note(inner, &p.session, text);
    }

    #[allow(clippy::too_many_arguments)]
    async fn supervise(
        inner: Arc<Inner>,
        p: Arc<Proc>,
        mut child: tokio::process::Child,
        mut reader: Reader,
        mut reaper: Reaper,
        _proxy: Option<super::super::netproxy::ProxyHandle>,
        lifetime: Duration,
        limits: CgroupLimits,
    ) {
        let deadline = tokio::time::sleep(lifetime);
        tokio::pin!(deadline);
        let mut buf = vec![0u8; 16 * 1024];
        let mut eof = false;
        let mut status = None;
        let mut why: Option<Ended> = None;
        while status.is_none() && why.is_none() {
            tokio::select! {
                biased;
                _ = p.kill.cancelled() => why = Some(Ended::Killed),
                _ = &mut deadline => why = Some(Ended::Lifetime),
                r = reader.read(&mut buf), if !eof => match r {
                    Ok(0) | Err(_) => eof = true,
                    Ok(n) => push_output(&inner, &p, &buf[..n]),
                },
                s = child.wait() => status = Some(s),
            }
        }
        if why.is_some() {
            // D'abord poliment (SIGTERM au groupe), puis tout est tué.
            let pid = p.pid.load(Ordering::Relaxed) as i32;
            if pid > 0 {
                // SAFETY: signal au groupe créé par `setsid` de l'enfant.
                unsafe { libc::kill(-pid, libc::SIGTERM) };
            }
            let grace = tokio::time::timeout(KILL_GRACE, async {
                loop {
                    tokio::select! {
                        s = child.wait() => break s,
                        r = reader.read(&mut buf), if !eof => match r {
                            Ok(0) | Err(_) => eof = true,
                            Ok(n) => push_output(&inner, &p, &buf[..n]),
                        },
                    }
                }
            })
            .await;
            if let Ok(s) = grace {
                status = Some(s);
            }
        }
        // Le processus principal a fini ou doit finir : rien de ce qu'il a lancé ne lui survit.
        let confirmed = reaper.stop().await;
        let oom = reaper.oom();
        if !eof {
            let drain = async {
                loop {
                    match reader.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => push_output(&inner, &p, &buf[..n]),
                    }
                }
            };
            let _ = tokio::time::timeout(DRAIN_MAX, drain).await;
        }
        let status = match status {
            Some(s) => s.ok(),
            None => match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                Ok(s) => s.ok(),
                Err(_) => {
                    let _ = child.start_kill();
                    None
                }
            },
        };
        reaper.remove().await;
        *lock(&p.master) = None;
        *p.stdin.lock().await = None;

        let ended = match (why, status) {
            (Some(e), _) => e,
            (None, Some(s)) => match (s.code(), s.signal()) {
                (Some(c), _) => Ended::Code(c),
                (None, Some(sig)) => Ended::Signal(sig),
                (None, None) => Ended::Signal(0),
            },
            (None, None) => Ended::Failed("the exit status is unknown".to_string()),
        };
        let ended = if confirmed {
            ended
        } else {
            Ended::Failed("some processes could not be stopped".to_string())
        };
        let (events, tail) = {
            let mut s = lock(&p.state);
            let events = s.watch.flush(Instant::now());
            s.status = Status::Finished(ended.clone());
            s.finished_at = Some(Instant::now());
            s.oom = oom.then(|| inner.caps.over_memory(&limits, "process"));
            let (bytes, _) = s
                .ring
                .slice(s.ring.end().saturating_sub(NOTE_MAX as u64), NOTE_MAX);
            (events, String::from_utf8_lossy(&bytes).into_owned())
        };
        for e in events {
            notify_watch(&inner, &p, e);
        }
        if p.notify_on_complete {
            let word = super::status_word(&Status::Finished(ended));
            let text = format!(
                "[background process {} ({}) finished: {}. Last output:\n{}]",
                p.id,
                super::one_line(&p.command, 80),
                word,
                tail.chars().take(NOTE_MAX).collect::<String>()
            );
            ProcessRegistry::note(&inner, &p.session, text);
        }
        p.bump();
    }
}

// ------------------------------------------------------------------------------------------
// L'outil `process` et `shell_exec` en arrière-plan, côté démon
// ------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessCall {
    action: String,
    id: Option<String>,
    cursor: Option<u64>,
    offset: Option<u64>,
    limit: Option<usize>,
    data: Option<String>,
    timeout_s: Option<u64>,
    rows: Option<u16>,
    cols: Option<u16>,
    /// `poll`: when the process has ended, its pending completion notice is dropped (the poll
    /// reported it already).
    #[serde(default)]
    acknowledge: bool,
    proc: Option<ProcPolicy>,
}

/// `shell_exec` en arrière-plan : les arguments après que le démon a retiré ce qui est propre à
/// ce mode.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundCall {
    pub command: String,
    pub cwd: Option<String>,
    pub net: Option<NetSettings>,
    pub hroots: Option<Vec<neo_core::profile_policy::RootGrant>>,
    #[serde(default)]
    pub pty: bool,
    #[serde(default)]
    pub watch_patterns: Vec<String>,
    #[serde(default)]
    pub notify_on_complete: bool,
    #[serde(default)]
    pub heartbeat_s: u64,
    pub proc: Option<ProcPolicy>,
    /// What the server allows (`tools.limits`); absent: the daemon's own choice.
    pub caps: Option<neo_core::call_limits::CallLimits>,
}

/// Le coureur des outils de processus : un registre et la politique réseau du démon.
pub struct ProcessRunner {
    pub registry: Arc<ProcessRegistry>,
    root: Arc<WorkspaceRoot>,
    net_ceiling: NetSettings,
}

fn refused(content: impl Into<String>) -> Output {
    Output {
        ok: false,
        content: content.into(),
        truncated: false,
    }
}

fn ok(content: String) -> Output {
    Output {
        ok: true,
        content,
        truncated: false,
    }
}

impl ProcessRunner {
    pub fn new(registry: Arc<ProcessRegistry>, root: Arc<WorkspaceRoot>) -> ProcessRunner {
        ProcessRunner {
            registry,
            root,
            net_ceiling: NetSettings::default(),
        }
    }

    pub fn with_network_ceiling(mut self, c: NetSettings) -> ProcessRunner {
        self.net_ceiling = c;
        self
    }

    /// Un `shell_exec` qui demande `background` ou `pty`.
    pub async fn start(&self, call: ExecCall) -> Result<Output, String> {
        let env_vars: Vec<(String, String)> = call
            .env_secrets
            .iter()
            .filter(|(k, _)| super::envs::is_env_var(k))
            .chain(&call.env_vars)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let parsed: BackgroundCall = match serde_json::from_value(call.args) {
            Ok(a) => a,
            Err(e) => return Ok(refused(format!("invalid arguments: {e}"))),
        };
        let Some(policy) = parsed.proc.clone() else {
            return Ok(refused(
                "background processes are disabled (tools.process.enabled)",
            ));
        };
        if let Err(e) = self
            .root
            .check_cwd_grants(parsed.cwd.as_deref(), parsed.hroots.as_deref())
        {
            return Ok(refused(format!("cannot use that folder: {e}")));
        }
        let start = match self.root.cwd_dir(&call.session_id, parsed.cwd.as_deref()) {
            Ok(fd) => fd,
            Err(e) => return Ok(refused(format!("cannot use that folder: {e}"))),
        };
        let plan = net::plan(&net::effective(&self.net_ceiling, parsed.net.as_ref()));
        let launch = Launch {
            command: parsed.command,
            start,
            net: plan,
            limits: self.registry.inner.caps.limits(parsed.caps.as_ref()),
            pty: parsed.pty,
            watch_patterns: parsed.watch_patterns,
            notify_on_complete: parsed.notify_on_complete || parsed.heartbeat_s > 0,
            heartbeat_s: parsed.heartbeat_s,
            env: env_vars,
            connection: call.connection,
        };
        Ok(
            match self.registry.start(&call.session_id, launch, &policy).await {
                Ok(id) => ok(format!(
                    "started background process {id}{}. Use the `process` tool with this id: poll \
                 (new output), wait, log, write, kill.",
                    if parsed.pty { " with a terminal" } else { "" }
                )),
                Err(m) => refused(m),
            },
        )
    }

    /// L'outil `process`.
    pub async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        if call.tool != "process" {
            return Err("unknown_tool".to_string());
        }
        let a: ProcessCall = match serde_json::from_value(call.args) {
            Ok(a) => a,
            Err(e) => return Ok(refused(format!("invalid arguments: {e}"))),
        };
        // Sans politique du serveur, l'outil est inactif (le serveur ne l'offre pas non plus).
        if !a.proc.as_ref().is_some_and(|p| p.enabled) {
            return Ok(refused(
                "background processes are disabled (tools.process.enabled)",
            ));
        }
        let s = call.session_id.as_str();
        let need_id = || {
            a.id.as_deref()
                .filter(|i| !i.trim().is_empty())
                .ok_or_else(|| "invalid arguments: `id` is required".to_string())
        };
        let result: Result<String, String> = async {
            match a.action.as_str() {
                "list" => Ok(self.registry.list(s)),
                "poll" => {
                    let r =
                        self.registry
                            .poll(s, need_id()?, a.cursor, a.limit.unwrap_or(POLL_MAX));
                    if a.acknowledge && r.is_ok() {
                        self.registry.acknowledge(s, need_id()?);
                    }
                    r
                }
                "log" => self
                    .registry
                    .log(s, need_id()?, a.offset, a.limit.unwrap_or(POLL_MAX)),
                "wait" => {
                    let t = a.timeout_s.unwrap_or(30).clamp(1, 300);
                    let t = Duration::from_secs(t).min(Duration::from_secs(call.limits.timeout_s));
                    self.registry
                        .wait(s, need_id()?, t, &ctx.cancel, a.limit.unwrap_or(POLL_MAX))
                        .await
                }
                "write" | "submit" => {
                    let data = a
                        .data
                        .as_deref()
                        .ok_or("invalid arguments: `data` is required")?;
                    self.registry
                        .write(s, need_id()?, data, a.action == "submit")
                        .await
                }
                "close_stdin" => self.registry.close_stdin(s, need_id()?).await,
                "resize" => self.registry.resize(
                    s,
                    need_id()?,
                    a.rows.ok_or("invalid arguments: `rows` is required")?,
                    a.cols.ok_or("invalid arguments: `cols` is required")?,
                ),
                "kill" => self.registry.kill(s, need_id()?).await,
                "forget" => self.registry.forget(s, need_id()?),
                other => Err(format!(
                    "invalid arguments: unknown action `{}` (list, poll, log, wait, write, \
                     submit, close_stdin, resize, kill, forget)",
                    one_line(other, 40)
                )),
            }
        }
        .await;
        Ok(match result {
            Ok(t) => ok(t),
            Err(m) => refused(m),
        })
    }
}

/// Place les notifications en attente en tête d'un résultat (jamais à la fin : le pied
/// `[exit code N]` de `shell_exec` doit rester la dernière ligne).
pub fn with_notes(notes: Vec<String>, mut out: Output) -> Output {
    if notes.is_empty() {
        return out;
    }
    let mut head = String::from("[background notifications]\n");
    for n in notes {
        head.push_str(&n);
        head.push('\n');
    }
    head.push('\n');
    out.content = format!("{head}{}", out.content);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_last_bytes_and_counts_the_dropped() {
        let mut r = Ring::new(10);
        r.push(b"0123456");
        r.push(b"789abcd");
        assert_eq!(r.end(), 14);
        assert_eq!(r.start(), 4);
        let (b, from) = r.slice(0, 100);
        assert_eq!((b.as_slice(), from), (&b"456789abcd"[..], 4));
        let (b, from) = r.slice(8, 3);
        assert_eq!((b.as_slice(), from), (&b"89a"[..], 8));
        // Une grosse écriture ne garde que sa fin.
        r.push(&[b'x'; 100]);
        assert_eq!(r.end(), 114);
        assert_eq!(r.slice(0, 100).0.len(), 10);
    }

    #[test]
    fn watch_matches_a_line_and_flags_the_rate_limit() {
        let mut w = Watch::new(vec!["READY".into()], Duration::from_secs(15));
        let t0 = Instant::now();
        assert!(w.feed(b"booting\nsta", t0).is_empty());
        let ev = w.feed(b"rting READY now\n", t0);
        assert_eq!(
            ev,
            vec![WatchEvent::Match {
                pattern: "READY".into(),
                line: "starting READY now".into(),
                suppressed: 0
            }]
        );
        // Dans la fenêtre : écarté, une faute.
        assert!(w.feed(b"READY again\nREADY again\n", t0).is_empty());
        // Après la fenêtre : livré avec le compte des écartés.
        let later = t0 + Duration::from_secs(16);
        let ev = w.feed(b"READY third\n", later);
        assert!(
            matches!(&ev[0], WatchEvent::Match { suppressed: 2, .. }),
            "{ev:?}"
        );
    }

    #[test]
    fn watch_stops_after_three_strike_windows_and_after_eight_hits() {
        let mut w = Watch::new(vec!["x".into()], Duration::from_secs(10));
        let mut t = Instant::now();
        let mut disabled = false;
        for _ in 0..6 {
            for e in w.feed(b"x\nx\n", t) {
                if matches!(e, WatchEvent::Disabled(_)) {
                    disabled = true;
                }
            }
            t += Duration::from_secs(11);
        }
        assert!(disabled && !w.active());

        let mut w = Watch::new(vec!["x".into()], Duration::from_millis(1));
        let mut t = Instant::now();
        let mut n = 0;
        for _ in 0..20 {
            n += w
                .feed(b"x\n", t)
                .iter()
                .filter(|e| matches!(e, WatchEvent::Match { .. }))
                .count();
            t += Duration::from_secs(1);
        }
        assert_eq!(n, WATCH_LIFETIME_MAX_HITS as usize);
        assert!(!w.active());
    }

    #[test]
    fn watch_judges_a_huge_line_without_growing() {
        let mut w = Watch::new(vec!["needle".into()], Duration::from_secs(1));
        let big = vec![b'a'; 1_000_000];
        assert!(w.feed(&big, Instant::now()).is_empty());
        assert!(w.partial.len() <= LINE_MAX);
    }

    #[test]
    fn notes_come_first_so_the_exit_footer_stays_last() {
        let out = with_notes(
            vec!["[n1]".into()],
            Output {
                ok: true,
                content: "hi\n[exit code 0]".into(),
                truncated: false,
            },
        );
        assert!(out.content.starts_with("[background notifications]\n[n1]"));
        assert!(out.content.ends_with("[exit code 0]"));
    }
}
