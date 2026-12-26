//! The screens the `computer` tool uses, seen from the server: the isolated desktop of a conversation (run by the tool
//! daemon, `neo_tools::daemon::desktop`), who has its mouse, and what they show with it
//! ([`demo`]); and the computers people lend ([`share`]).
//!
//! The agent and the person share one screen. When the person takes it ([`Computers::take`]), the agent's actions wait;
//! once it is given back, the agent is told to look again: it never acts on a screen it has not seen.

pub mod demo;
pub mod share;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use neo_store::config::Config;
use neo_tools::client::{ToolClient, ToolError};
use neo_tools::desktop;
use neo_tools::proxy::RootsView;
use neo_tools::web_search::{clip_bytes, strip_hidden_keep_lines};
use neo_tools::wire::Limits;
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Opening an office suite, and its first window.
const TIMEOUT_S: u64 = 60;
const MAX_OUTPUT: usize = 512 * 1024;
/// A person who took the screen and is not looking at it any more has left: the agent gets it back.
const AWAY_AFTER: Duration = Duration::from_secs(60);
/// How long an action of the agent waits for the person.
const HELD_MAX: Duration = Duration::from_secs(600);

struct Held {
    login: String,
    seen: Instant,
}

pub struct Computers {
    client: Option<Arc<ToolClient>>,
    config: Arc<Config>,
    roots: Arc<dyn RootsView>,
    /// The computers people lend to their conversations.
    pub shares: Arc<share::Shares>,
    /// What people are showing the agent.
    pub demos: demo::Demos,
    held: Mutex<HashMap<String, Held>>,
    changed: tokio::sync::Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Computers {
    pub fn new(
        client: Option<Arc<ToolClient>>,
        config: Arc<Config>,
        roots: Arc<dyn RootsView>,
    ) -> Computers {
        Computers {
            client: client.filter(|_| config.computer.desktop.enabled),
            config,
            roots,
            shares: Arc::default(),
            demos: Default::default(),
            held: Mutex::default(),
            changed: tokio::sync::Notify::new(),
        }
    }

    pub fn has_desktop(&self) -> bool {
        self.client.is_some()
    }

    pub fn data_dir(&self) -> std::path::PathBuf {
        self.config.data_dir.clone()
    }

    pub fn may_share(&self) -> bool {
        self.config.computer.share.enabled
    }

    /// Runs `args` on the isolated desktop of `session`.
    pub async fn desktop(
        &self,
        session: &str,
        call_id: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let client = self
            .client
            .as_ref()
            .ok_or("the isolated desktop is off (computer.desktop.enabled)")?;
        let Value::Object(mut m) = args else {
            return Err("invalid arguments".into());
        };
        m.extend(self.rules(session)?);
        let (tx, _rx) = mpsc::channel(1);
        let limits = Limits {
            timeout_s: TIMEOUT_S,
            max_output: MAX_OUTPUT,
        };
        let name = desktop::NAME;
        let r =
            client.exec_with_cancel(session, call_id, name, Value::Object(m), limits, tx, cancel);
        match r.await {
            Ok(o) => serde_json::from_str(&o.content)
                .map_err(|_| "the tool daemon gave an unreadable answer".to_owned()),
            Err(ToolError::Failed(m)) => Err(clip_bytes(&strip_hidden_keep_lines(&m), 600)),
            Err(ToolError::Cancelled) => Err("interrupted".into()),
            Err(e) => Err(clip_bytes(&e.to_string(), 300)),
        }
    }

    /// The arguments the server adds to every call.
    fn rules(&self, session: &str) -> Result<Map<String, Value>, String> {
        let mut m = crate::agent_tools::browser::rules(&self.config, &*self.roots, session)?;
        let d = &self.config.computer.desktop;
        m.insert("conversation".into(), json!(session));
        m.insert("size".into(), json!(d.size));
        m.insert("idle_s".into(), json!(d.idle_s));
        Ok(m)
    }

    /// Whether a desktop starts on the daemon's machine, and how many programs it has.
    pub async fn check(&self) -> Result<u64, String> {
        let v = self
            .desktop(
                "doctor",
                "desktop-check",
                json!({"op": "check"}),
                &CancellationToken::new(),
            )
            .await?;
        Ok(v["apps"].as_u64().unwrap_or(0))
    }

    /// Who has the mouse of `session`, if the person took it.
    pub fn holder(&self, session: &str) -> Option<String> {
        let mut held = lock(&self.held);
        if held
            .get(session)
            .is_some_and(|h| h.seen.elapsed() > AWAY_AFTER)
        {
            held.remove(session);
            self.changed.notify_waiters();
        }
        held.get(session).map(|h| h.login.clone())
    }

    /// The person at `login` looks at the screen: they are still there.
    pub fn seen(&self, session: &str, login: &str) {
        if let Some(h) = lock(&self.held)
            .get_mut(session)
            .filter(|h| h.login == login)
        {
            h.seen = Instant::now();
        }
    }

    pub fn take(&self, session: &str, login: &str) -> Result<(), String> {
        if let Some(other) = self.holder(session).filter(|h| h != login) {
            return Err(format!("{other} has the control of this screen"));
        }
        let h = Held {
            login: login.to_owned(),
            seen: Instant::now(),
        };
        lock(&self.held).insert(session.to_owned(), h);
        Ok(())
    }

    pub fn release(&self, session: &str) {
        lock(&self.held).remove(session);
        self.changed.notify_waiters();
    }

    /// Waits while the person has the screen. `true` when they had it: what the agent saw is not what is there.
    pub async fn wait_for_the_person(
        &self,
        session: &str,
        cancel: &CancellationToken,
    ) -> Result<bool, String> {
        let start = Instant::now();
        let mut waited = false;
        while self.holder(session).is_some() {
            waited = true;
            if start.elapsed() > HELD_MAX {
                return Err("the person has the control of the screen and keeps it: ask them, and do not retry before \
                     they answer"
                    .into());
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err("interrupted".into()),
                _ = self.changed.notified() => {}
                // Someone who left gives nothing back.
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
        Ok(waited)
    }
}
