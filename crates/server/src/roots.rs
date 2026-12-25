//! Racines de l'hôte vues par le serveur : ce que `config.yaml` déclare (`tools.roots`)
//! recoupé avec ce que le démon d'outils sert réellement.
//!
//! Le démon fait foi : il lit SA liste (son unité ou `/etc/neo/tools-roots`), impose le mode
//! `ro` et refuse les fichiers sensibles. Le serveur ne PROPOSE (prompt système, `GET /api/fs/roots`,
//! `/api/fs/*`, `cwd` de session) que les racines déclarées des deux côtés, avec le mode le plus
//! restrictif des deux. Une liste vide dans `config.yaml` : aucun appel au démon, comportement
//! inchangé. Aucun chemin réel ne sort d'ici vers le modèle ni vers l'app : seulement `@nom`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use neo_core::roots::{self, RootMode, RootSpec, Virtual};
use neo_tools::client::ToolClient;
use neo_tools::daemon::workspace::RootInfo;
use neo_tools::proxy::RootsView;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;

/// How long the daemon's answer is trusted before it is asked again.
const FRESH_FOR: Duration = Duration::from_secs(30);
/// After a failed or empty answer: ask again sooner.
const RETRY_AFTER: Duration = Duration::from_secs(5);
/// Sessions whose `cwd` is remembered (the oldest entries are dropped past this).
const MAX_CWDS: usize = 4096;
const CALL_TIMEOUT_S: u64 = 5;

/// A root both sides agree on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    pub name: String,
    /// The more restrictive of `config.yaml` and the daemon.
    pub mode: RootMode,
    pub os_readonly: bool,
    /// The real path, from `config.yaml`: used to map a `cwd` given as a path, never shown.
    path: String,
}

struct Seen {
    at: Instant,
    ok: bool,
    infos: Vec<RootInfo>,
}

pub struct Roots {
    config: Vec<RootSpec>,
    seen: Mutex<Option<Seen>>,
    cwds: Mutex<HashMap<String, String>>,
    /// Network of the environments of the code sessions: narrows the policy of the session.
    code_nets: Mutex<HashMap<String, neo_core::netpolicy::NetSettings>>,
    /// Politiques des sessions, liées une fois au démarrage : sans elles, toute session a
    /// toutes les racines déclarées comme sans politique.
    policies: std::sync::OnceLock<std::sync::Arc<crate::policy::SessionPolicies>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Roots {
    pub fn new(config: Vec<RootSpec>) -> Roots {
        Roots {
            config,
            seen: Mutex::new(None),
            cwds: Mutex::new(HashMap::new()),
            code_nets: Mutex::default(),
            policies: std::sync::OnceLock::new(),
        }
    }

    /// Lie la table des politiques de sessions (une seule fois ; un second appel est ignoré).
    pub fn bind_policies(&self, policies: std::sync::Arc<crate::policy::SessionPolicies>) {
        let _ = self.policies.set(policies);
    }

    /// Ce que la session a le droit d'adresser parmi les racines : `None` = tout ce qui est offert.
    fn session_grants(&self, session: &str) -> Option<Vec<neo_core::profile_policy::RootGrant>> {
        self.policies.get()?.get(session)?.grants()
    }

    /// Nothing declared: nothing to ask the daemon, nothing offered.
    pub fn is_empty(&self) -> bool {
        self.config.is_empty()
    }

    /// Asks the daemon which roots it serves, unless the last answer is fresh. Without any
    /// declared root, does nothing at all.
    pub async fn refresh_if_stale(&self, client: &ToolClient) {
        if self.config.is_empty() {
            return;
        }
        let due = match &*lock(&self.seen) {
            Some(s) => {
                s.at.elapsed()
                    >= if s.ok && !s.infos.is_empty() {
                        FRESH_FOR
                    } else {
                        RETRY_AFTER
                    }
            }
            None => true,
        };
        if due {
            self.refresh(client).await;
        }
    }

    pub async fn refresh(&self, client: &ToolClient) {
        let (tx, _rx) = mpsc::channel(1);
        let answer = client
            .exec(
                "roots",
                &format!("roots-{}", next_id()),
                "roots_info",
                json!({}),
                Limits {
                    timeout_s: CALL_TIMEOUT_S,
                    max_output: 16 * 1024,
                },
                tx,
            )
            .await;
        let seen = match answer {
            Ok(o) => match parse_infos(&o.content) {
                Some(infos) => Seen {
                    at: Instant::now(),
                    ok: true,
                    infos,
                },
                None => Seen {
                    at: Instant::now(),
                    ok: false,
                    infos: Vec::new(),
                },
            },
            // An older daemon (unknown tool) or an unreachable one: nothing is offered.
            Err(_) => Seen {
                at: Instant::now(),
                ok: false,
                infos: Vec::new(),
            },
        };
        *lock(&self.seen) = Some(seen);
    }

    /// Test seam: the answer the daemon would give.
    #[doc(hidden)]
    pub fn set_daemon_roots(&self, infos: Vec<RootInfo>) {
        *lock(&self.seen) = Some(Seen {
            at: Instant::now() + Duration::from_secs(3600),
            ok: true,
            infos,
        });
    }

    /// The roots both sides declare, in the order of `config.yaml`, with the stricter mode.
    pub fn effective(&self) -> Vec<Effective> {
        let seen = lock(&self.seen);
        let Some(s) = seen.as_ref().filter(|s| s.ok) else {
            return Vec::new();
        };
        self.config
            .iter()
            .filter_map(|c| {
                s.infos
                    .iter()
                    .find(|i| i.name == c.name)
                    .map(|i| Effective {
                        name: c.name.clone(),
                        mode: c.mode.min(i.mode),
                        os_readonly: i.os_readonly,
                        path: c.path.clone(),
                    })
            })
            .collect()
    }

    /// The disagreements an administrator should fix, as fixed texts naming roots (never paths).
    pub fn disagreements(&self) -> Vec<String> {
        let seen = lock(&self.seen);
        let Some(s) = seen.as_ref().filter(|s| s.ok) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for c in &self.config {
            match s.infos.iter().find(|i| i.name == c.name) {
                None => out.push(format!(
                    "root `{}` is in config.yaml but the tool daemon does not serve it: not offered",
                    c.name
                )),
                Some(i) if i.mode != c.mode => out.push(format!(
                    "root `{}` is `{}` in config.yaml and `{}` in the daemon: offered as the stricter",
                    c.name,
                    c.mode.as_str(),
                    i.mode.as_str()
                )),
                Some(_) => {}
            }
        }
        out
    }

    fn specs(&self) -> Vec<RootSpec> {
        self.effective()
            .into_iter()
            .map(|e| RootSpec {
                name: e.name,
                path: e.path,
                mode: e.mode,
            })
            .collect()
    }

    /// Remembers the `cwd` of a session (from its record), `None` forgets it.
    pub fn set_cwd(&self, session: &str, cwd: Option<&str>) {
        let mut m = lock(&self.cwds);
        match cwd.map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => {
                if m.len() >= MAX_CWDS && !m.contains_key(session) {
                    if let Some(k) = m.keys().next().cloned() {
                        m.remove(&k);
                    }
                }
                m.insert(session.to_string(), c.to_string());
            }
            None => {
                m.remove(session);
            }
        }
    }

    /// Remembers the network of a code session's environment, `None` forgets it.
    pub fn set_code_net(&self, session: &str, net: Option<neo_core::netpolicy::NetSettings>) {
        let mut m = lock(&self.code_nets);
        match net {
            Some(n) => {
                m.insert(session.to_owned(), n);
            }
            None => {
                m.remove(session);
            }
        }
    }

    /// `@name[/rel]` when `cwd` designates an effective root (`@name...` or the real path of the
    /// root or below it), else `None`: the `cwd` stays a plain label.
    pub fn designate(&self, cwd: &str) -> Option<String> {
        roots::cwd_to_virtual(&self.specs(), cwd)
    }

    /// What the model is told: one sentence, names and modes, no path. `None`: nothing offered.
    pub fn prompt_sentence(&self) -> Option<String> {
        self.prompt_sentence_with(None)
    }

    /// Like [`Roots::prompt_sentence`] for a session whose policy is `policy`: only the roots
    /// that policy offers, with the stricter mode. `None`: the global list.
    pub fn prompt_sentence_with(
        &self,
        policy: Option<&neo_core::profile_policy::EffectivePolicy>,
    ) -> Option<String> {
        let mut eff = self.effective();
        if let Some(p) = policy.filter(|p| p.roots_restricted) {
            eff = eff
                .into_iter()
                .filter_map(|mut e| {
                    let g = p.roots.iter().find(|r| r.name == e.name)?;
                    e.mode = e.mode.min(g.mode);
                    Some(e)
                })
                .collect();
        }
        if eff.is_empty() {
            return None;
        }
        let list: Vec<String> = eff
            .iter()
            .map(|e| {
                format!(
                    "`@{}` ({})",
                    e.name,
                    if e.mode == RootMode::Ro {
                        "read-only"
                    } else {
                        "read and write"
                    }
                )
            })
            .collect();
        Some(format!(
            "Host folders are available as {}: address them with `@name/relative/path` in file \
             tools, or pass `@name[/subfolder]` as `cwd` to shell and script tools. Files holding \
             credentials (keys, .env, databases, tokens) are refused.",
            list.join(", ")
        ))
    }

    /// `Err` with a fixed text when a path or `cwd` of a tool call must not reach the daemon:
    /// a write to a root that is read-only for either side.
    pub fn check_target(&self, path: &str, write: bool) -> Result<(), String> {
        let Virtual::Root { name, .. } = roots::split_virtual(path.trim()) else {
            return Ok(());
        };
        if !write {
            return Ok(());
        }
        let eff = self.effective();
        match eff.iter().find(|e| e.name == name) {
            Some(e) if e.mode == RootMode::Ro => Err("this folder is read-only".to_string()),
            _ => Ok(()),
        }
    }
}

fn parse_infos(content: &str) -> Option<Vec<RootInfo>> {
    let v: Value = serde_json::from_str(content).ok()?;
    serde_json::from_value(v.get("roots")?.clone()).ok()
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

impl RootsView for Roots {
    fn has_roots(&self) -> bool {
        !self.effective().is_empty()
    }

    fn root_cwd(&self, session_id: &str) -> Option<String> {
        let cwd = lock(&self.cwds).get(session_id).cloned()?;
        let virt = self.designate(&cwd)?;
        // A folder of a root the session's profile does not have is a plain label.
        if let Some(grants) = self.session_grants(session_id) {
            if let Virtual::Root { name, .. } = roots::split_virtual(&virt) {
                if !grants.iter().any(|g| g.name == name) {
                    return None;
                }
            }
        }
        Some(virt)
    }

    fn designate_path(&self, absolute: &str) -> Option<String> {
        // Only a REAL path inside a declared root: `designate` also takes `@name` forms and
        // aliases, which the model already writes in that form.
        absolute
            .starts_with('/')
            .then(|| self.designate(absolute))
            .flatten()
    }

    fn net_for(&self, session_id: &str) -> Option<neo_core::netpolicy::NetSettings> {
        let own = self.policies.get()?.effective(session_id).network.clone();
        let env = lock(&self.code_nets).get(session_id).cloned();
        match env {
            Some(env) => Some(own.meet(&env)),
            None => Some(self.policies.get()?.get(session_id)?.network.clone()),
        }
    }

    fn grants_for(&self, session_id: &str) -> Option<Vec<neo_core::profile_policy::RootGrant>> {
        self.session_grants(session_id)
    }

    fn check_target(&self, path: &str, write: bool) -> Result<(), String> {
        Roots::check_target(self, path, write)
    }
}
