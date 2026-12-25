//! Process-wide limit on concurrently running turns.
//!
//! At most `max` turns (2 on the target VPS) run at once. A further
//! `prompt.submit` is answered at once; its turn task WAITS for a permit
//! while observing cancellation (interrupt, connection closed), and only its
//! first events (`session.info`, `message.start`) are delayed until a permit
//! frees up. The "one turn per session" rule lives in the registry
//! ([`super::registry::SessionRegistry::begin_turn`] answers `Busy`, mapped to
//! `codes::SESSION_BUSY`).
//!
//! Two classes of waiters ([`Priority`]): a freed slot goes to the oldest
//! waiting INTERACTIVE turn (a prompt the user typed, a sub-agent delivery),
//! and to the oldest BACKGROUND one (a cron run) only when no interactive
//! turn waits. FIFO within a class. A slot that is free is taken at once by
//! either class (no slot is held back for interactive turns).
//!
//! A [`TurnPermit`] releases its slot when dropped, so a slot is returned on
//! completion, error, cancellation, panic and task abort alike. A slot is
//! handed to a waiter as a permit sent through its channel: a waiter that is
//! gone (cancelled, its task aborted) drops the permit, which passes the slot
//! on to the next one.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Class of a waiting turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// A turn someone waits for: served first.
    Interactive,
    /// A scheduled run: served when no interactive turn waits.
    Background,
}

struct Waiter {
    id: u64,
    tx: oneshot::Sender<TurnPermit>,
}

#[derive(Default)]
struct State {
    free: usize,
    next_id: u64,
    interactive: VecDeque<Waiter>,
    background: VecDeque<Waiter>,
}

struct Inner {
    state: Mutex<State>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Gives a freed slot to the next waiter still there, else back to the pool.
    fn release(self: &Arc<Self>) {
        loop {
            let waiter = {
                let mut s = self.lock();
                match s
                    .interactive
                    .pop_front()
                    .or_else(|| s.background.pop_front())
                {
                    Some(w) => w,
                    None => {
                        s.free += 1;
                        return;
                    }
                }
            };
            // Sent outside the lock: a refused permit is disarmed (no
            // recursive release) and the slot goes to the next waiter.
            match waiter.tx.send(TurnPermit {
                inner: Some(self.clone()),
            }) {
                Ok(()) => return,
                Err(mut p) => p.inner = None,
            }
        }
    }

    fn forget(&self, id: u64) {
        let mut s = self.lock();
        s.interactive.retain(|w| w.id != id);
        s.background.retain(|w| w.id != id);
    }
}

#[derive(Clone)]
pub struct TurnLimiter {
    inner: Arc<Inner>,
}

/// One running-turn slot; released on drop.
#[must_use = "dropping the permit frees the slot"]
pub struct TurnPermit {
    inner: Option<Arc<Inner>>,
}

impl Drop for TurnPermit {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            inner.release();
        }
    }
}

/// Takes a waiter out of its queue when its future ends without a permit.
struct Queued<'a> {
    inner: &'a Inner,
    id: u64,
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        self.inner.forget(self.id);
    }
}

impl TurnLimiter {
    pub fn new(max: usize) -> TurnLimiter {
        TurnLimiter {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    free: max.max(1),
                    ..State::default()
                }),
            }),
        }
    }

    /// Free slots right now.
    pub fn available(&self) -> usize {
        self.inner.lock().free
    }

    /// Waits for a slot as an interactive turn; `None` when `cancel` fires first.
    pub async fn acquire(&self, cancel: &CancellationToken) -> Option<TurnPermit> {
        self.acquire_with(Priority::Interactive, cancel).await
    }

    /// Waits for a slot in the class `priority`; `None` when `cancel` fires
    /// first.
    pub async fn acquire_with(
        &self,
        priority: Priority,
        cancel: &CancellationToken,
    ) -> Option<TurnPermit> {
        if cancel.is_cancelled() {
            return None;
        }
        let (rx, id) = {
            let mut s = self.inner.lock();
            if s.free > 0 {
                s.free -= 1;
                return Some(TurnPermit {
                    inner: Some(self.inner.clone()),
                });
            }
            let (tx, rx) = oneshot::channel();
            let id = s.next_id;
            s.next_id += 1;
            let w = Waiter { id, tx };
            match priority {
                Priority::Interactive => s.interactive.push_back(w),
                Priority::Background => s.background.push_back(w),
            }
            (rx, id)
        };
        let _queued = Queued {
            inner: &self.inner,
            id,
        };
        tokio::select! {
            biased;
            // A permit already sent is dropped with `rx`: passed on.
            _ = cancel.cancelled() => None,
            p = rx => p.ok(),
        }
    }
}
