//! A planned restart, and the message of the administrator.
//!
//! While neo waits before restarting, the answers in progress go on, new messages are kept (on
//! disk) and no scheduled task starts. An answer that only waits for a person does not hold the
//! restart. What was kept is handled once, after the restart.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::methods::registry::SessionRegistry;

const FILE: &str = "maintenance.json";
/// Messages kept at most: beyond, they are refused as when the server is full.
const MAX_HELD: usize = 200;
const POLL: Duration = Duration::from_millis(500);

/// The message of the administrator, shown to everyone until `until_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub text: String,
    pub until_ms: i64,
    pub by: String,
}

/// A message accepted while neo was about to restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub session: String,
    pub text: String,
    pub hidden: bool,
    pub login: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    notice: Option<Notice>,
    held: Vec<Held>,
}

/// A restart that waits.
#[derive(Debug, Clone)]
pub struct Drain {
    pub since_ms: i64,
    pub deadline_ms: i64,
    cancelled: CancellationToken,
}

pub struct Maintenance {
    file: PathBuf,
    inner: Mutex<(Saved, Option<Drain>)>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Answers that hold a restart: running, and not waiting for a person.
pub fn busy(registry: &SessionRegistry) -> usize {
    registry
        .running_turns()
        .iter()
        .filter(|(_, t)| t.inflight.snapshot().cards.is_empty())
        .count()
}

impl Maintenance {
    pub fn new(data_dir: &std::path::Path) -> Arc<Maintenance> {
        let file = data_dir.join(FILE);
        let saved = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Arc::new(Maintenance {
            file,
            inner: Mutex::new((saved, None)),
        })
    }

    fn lock(&self) -> MutexGuard<'_, (Saved, Option<Drain>)> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Writes what must survive the restart.
    fn save(&self, saved: &Saved) -> std::io::Result<()> {
        let tmp = self.file.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut f = options.open(&tmp)?;
        std::io::Write::write_all(&mut f, &serde_json::to_vec(saved)?)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &self.file)
    }

    pub fn drain(&self) -> Option<Drain> {
        self.lock().1.clone()
    }

    pub fn draining(&self) -> bool {
        self.lock().1.is_some()
    }

    /// Starts waiting, or changes the end of the wait already started.
    pub fn start(&self, wait: Duration) -> Drain {
        let mut g = self.lock();
        let now = now_ms();
        let deadline = now.saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX));
        match &mut g.1 {
            Some(d) => {
                d.deadline_ms = deadline;
                d.clone()
            }
            None => {
                let d = Drain {
                    since_ms: now,
                    deadline_ms: deadline,
                    cancelled: CancellationToken::new(),
                };
                g.1 = Some(d.clone());
                d
            }
        }
    }

    /// The restart is called off. Returns the messages kept meanwhile, to handle now.
    pub fn cancel(&self) -> Vec<Held> {
        if let Some(d) = self.lock().1.take() {
            d.cancelled.cancel();
        }
        self.take_held()
    }

    /// Waits until nothing holds the restart or the wait is over: `false` if it was called off.
    pub async fn wait(&self, registry: &SessionRegistry) -> bool {
        let Some(first) = self.drain() else {
            return false;
        };
        loop {
            let Some(d) = self.drain() else {
                return false;
            };
            if first.cancelled.is_cancelled() {
                return false;
            }
            if busy(registry) == 0 || now_ms() >= d.deadline_ms {
                return true;
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Keeps a message for after the restart. `false`: not kept (not waiting, too many, disk).
    pub fn hold(&self, held: Held) -> bool {
        let mut g = self.lock();
        if g.1.is_none() || g.0.held.len() >= MAX_HELD {
            return false;
        }
        g.0.held.push(held);
        if self.save(&g.0).is_err() {
            g.0.held.pop();
            return false;
        }
        true
    }

    /// The kept messages, removed from the disk BEFORE they are handled: never twice.
    pub fn take_held(&self) -> Vec<Held> {
        let mut g = self.lock();
        if g.0.held.is_empty() {
            return Vec::new();
        }
        let held = std::mem::take(&mut g.0.held);
        if self.save(&g.0).is_err() {
            g.0.held = held;
            return Vec::new();
        }
        held
    }

    pub fn notice(&self) -> Option<Notice> {
        self.lock()
            .0
            .notice
            .clone()
            .filter(|n| n.until_ms > now_ms())
    }

    pub fn set_notice(&self, notice: Option<Notice>) -> std::io::Result<()> {
        let mut g = self.lock();
        g.0.notice = notice;
        self.save(&g.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(text: &str) -> Held {
        Held {
            session: "s".into(),
            text: text.into(),
            hidden: false,
            login: "ana".into(),
        }
    }

    #[test]
    fn kept_messages_survive_a_restart_and_are_handled_once() {
        let dir = tempfile::tempdir().unwrap();
        let m = Maintenance::new(dir.path());
        assert!(!m.hold(held("too early")));
        m.start(Duration::from_secs(60));
        assert!(m.hold(held("one")));
        let after = Maintenance::new(dir.path());
        assert!(!after.draining());
        assert_eq!(after.take_held(), vec![held("one")]);
        assert!(after.take_held().is_empty());
        assert!(Maintenance::new(dir.path()).take_held().is_empty());
    }

    #[tokio::test]
    async fn nothing_running_does_not_wait_and_a_cancel_gives_the_messages_back() {
        let dir = tempfile::tempdir().unwrap();
        let m = Maintenance::new(dir.path());
        let registry = SessionRegistry::new(4);
        m.start(Duration::from_secs(3600));
        assert!(m.wait(&registry).await);
        assert!(m.hold(held("one")));
        assert_eq!(m.cancel().len(), 1);
        assert!(!m.draining() && !m.wait(&registry).await);
    }

    #[test]
    fn a_message_ends_at_its_date() {
        let dir = tempfile::tempdir().unwrap();
        let m = Maintenance::new(dir.path());
        let notice = |until_ms| Notice {
            text: "provider down".into(),
            until_ms,
            by: "ana".into(),
        };
        m.set_notice(Some(notice(now_ms() + 60_000))).unwrap();
        assert!(Maintenance::new(dir.path()).notice().is_some());
        m.set_notice(Some(notice(now_ms() - 1))).unwrap();
        assert!(m.notice().is_none());
    }
}
