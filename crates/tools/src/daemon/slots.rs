//! What `browser` and `desktop` have in common: one long-lived program per conversation, started with the network
//! rules of its conversation, closed on request, when idle, with its workspace and with the server's connection.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_core::site_policy::SitePolicy;

use super::cgroup::Delegation;
use super::net;
use super::netproxy::{Dialer, Proxy, Resolver, SystemDialer, SystemResolver};

/// One unused for this long gives its place to another conversation.
const YIELD_AFTER: Duration = Duration::from_secs(120);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whose it is, and the rules the server sent with the call.
pub(in crate::daemon) struct Asked<'a> {
    pub workspace: &'a str,
    pub connection: u64,
    pub net: Option<&'a NetSettings>,
    pub sites: Option<&'a super::web::SiteArg>,
}

pub(in crate::daemon) struct Slot<T> {
    workspace: String,
    connection: u64,
    net: NetSettings,
    sites: SitePolicy,
    pub proxy: Arc<Proxy>,
    used: Mutex<Instant>,
    pub live: tokio::sync::Mutex<Option<T>>,
}

impl<T> Slot<T> {
    pub fn touch(&self) {
        *lock(&self.used) = Instant::now();
    }
}

type Open<T> = Arc<Mutex<HashMap<String, Arc<Slot<T>>>>>;

pub(in crate::daemon) struct Slots<T> {
    /// `browser`: for the messages.
    what: &'static str,
    max: usize,
    pub cgroups: Option<Delegation>,
    unconfined: bool,
    /// Where the private folders are created.
    pub folders: PathBuf,
    ceiling: NetSettings,
    resolver: Arc<dyn Resolver>,
    dialer: Arc<dyn Dialer>,
    open: Open<T>,
}

impl<T: Send + 'static> Slots<T> {
    pub fn new(what: &'static str, max: usize, cgroups: Option<Delegation>) -> Slots<T> {
        Slots {
            what,
            max,
            cgroups,
            unconfined: false,
            folders: std::env::temp_dir(),
            ceiling: NetSettings::default(),
            resolver: Arc::new(SystemResolver),
            dialer: Arc::new(SystemDialer),
            open: Open::default(),
        }
    }

    pub fn set_ceiling(&mut self, ceiling: NetSettings) {
        self.ceiling = ceiling;
    }

    /// Test seam only: no cgroup, and the names and connections of the proxy are the test's.
    pub fn unconfine(
        &mut self,
        folders: PathBuf,
        resolver: Arc<dyn Resolver>,
        dialer: Arc<dyn Dialer>,
    ) {
        self.unconfined = true;
        self.folders = folders;
        self.resolver = resolver;
        self.dialer = dialer;
    }

    pub fn any_open(&self) -> bool {
        !lock(&self.open).is_empty()
    }

    pub fn close_workspace(&self, workspace: &str) {
        lock(&self.open).retain(|_, s| s.workspace != workspace);
    }

    pub fn close_connection(&self, connection: u64) {
        lock(&self.open).retain(|_, s| s.connection != connection);
    }

    /// Whether there was one.
    pub fn close(&self, key: &str) -> bool {
        lock(&self.open).remove(key).is_some()
    }

    /// Forgets `slot`, whose program is gone.
    pub fn forget(&self, key: &str, slot: &Arc<Slot<T>>) {
        let mut open = lock(&self.open);
        if open.get(key).is_some_and(|s| Arc::ptr_eq(s, slot)) {
            open.remove(key);
        }
    }

    /// A place with the rules a call comes with, or why there cannot be one.
    pub fn make(&self, a: &Asked<'_>) -> Result<Arc<Slot<T>>, String> {
        let what = self.what;
        let net = net::effective(&self.ceiling, a.net);
        if net.mode == NetMode::Deny {
            return Err(format!(
                "refused: the network policy (tools.network: deny) allows no {what}"
            ));
        }
        // An unusable policy refuses the call, it never lifts the rule.
        let sites = match a.sites {
            Some(s) => SitePolicy::new(&s.deny, &s.allow)
                .map_err(|_| "refused: the site policy is invalid".to_string())?,
            None => SitePolicy::default(),
        };
        if self.cgroups.is_none() && !self.unconfined {
            return Err(format!(
                "the {what} is unavailable: the tool daemon cannot confine it (no delegated cgroup)"
            ));
        }
        let rules = (net.mode == NetMode::Allowlist).then(|| net.rules());
        Ok(Arc::new(Slot {
            workspace: a.workspace.to_string(),
            connection: a.connection,
            net,
            sites: sites.clone(),
            proxy: Arc::new(Proxy::browser(
                rules,
                sites,
                self.resolver.clone(),
                self.dialer.clone(),
            )),
            used: Mutex::new(Instant::now()),
            live: tokio::sync::Mutex::new(None),
        }))
    }

    /// The one of this conversation if its rules are still those of the call; it is closed otherwise.
    pub fn current(&self, key: &str, a: &Asked<'_>) -> Result<Option<Arc<Slot<T>>>, String> {
        let new = self.make(a)?;
        let mut open = lock(&self.open);
        match open.get(key) {
            Some(s) if s.net == new.net && s.sites == new.sites && s.connection == a.connection => {
                Ok(Some(s.clone()))
            }
            Some(_) => {
                open.remove(key);
                Ok(None)
            }
            None => Ok(None),
        }
    }

    /// A place for a new one, closed once unused for `idle`.
    pub fn add(&self, key: &str, a: &Asked<'_>, idle: Duration) -> Result<Arc<Slot<T>>, String> {
        let new = self.make(a)?;
        let mut open = lock(&self.open);
        if open.len() >= self.max {
            let oldest = open
                .iter()
                .filter(|(_, s)| s.live.try_lock().is_ok())
                .map(|(k, s)| (lock(&s.used).elapsed(), k.clone()))
                .max();
            match oldest {
                Some((unused, k)) if unused >= YIELD_AFTER => {
                    open.remove(&k);
                }
                _ => {
                    return Err(format!(
                        "{} {}s are already open for other conversations: retry in a few minutes",
                        self.max, self.what
                    ))
                }
            }
        }
        open.insert(key.to_string(), new.clone());
        tokio::spawn(close_when_idle(
            Arc::downgrade(&self.open),
            key.to_string(),
            Arc::downgrade(&new),
            idle,
        ));
        Ok(new)
    }
}

async fn close_when_idle<T: Send + 'static>(
    open: Weak<Mutex<HashMap<String, Arc<Slot<T>>>>>,
    key: String,
    slot: Weak<Slot<T>>,
    idle: Duration,
) {
    loop {
        let wait = match slot.upgrade() {
            Some(s) => idle.saturating_sub(lock(&s.used).elapsed()),
            None => return,
        };
        tokio::time::sleep(wait.max(Duration::from_secs(1))).await;
        let (Some(open), Some(s)) = (open.upgrade(), slot.upgrade()) else {
            return;
        };
        if lock(&s.used).elapsed() >= idle && s.live.try_lock().is_ok() {
            let mut open = lock(&open);
            if open.get(&key).is_some_and(|x| Arc::ptr_eq(x, &s)) {
                open.remove(&key);
            }
            return;
        }
    }
}
