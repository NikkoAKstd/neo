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
//! Three classes of waiters ([`Priority`]): a freed slot goes to the oldest
//! waiting RESUMED turn (someone just answered its card, see
//! [`super::seat::Seat`]), then to the oldest INTERACTIVE one (a prompt the
//! user typed, a sub-agent delivery), and to the oldest BACKGROUND one (a
//! cron run) only when no other turn waits. FIFO within a class. A slot that
//! is free is taken at once by any class (none is held back).
//!
//! A [`TurnPermit`] releases its slot when dropped, so a slot is returned on
//! completion, error, cancellation, panic and task abort alike. A slot is
//! handed to a waiter as a permit sent through its channel: a waiter that is
//! gone (cancelled, its task aborted) drops the permit, which passes the slot
//! on to the next one.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

/// Turns that may wait for a person without a slot, for each slot of the server. They still use memory.
pub const PARKED_PER_SLOT: usize = 8;

/// Class of a waiting turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// A turn that goes on after a person answered its card: served first.
    Resumed,
    /// A turn someone waits for: served next.
    Interactive,
    /// A scheduled run: served when no other turn waits.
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
    resumed: VecDeque<Waiter>,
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
                    .resumed
                    .pop_front()
                    .or_else(|| s.interactive.pop_front())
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
        s.resumed.retain(|w| w.id != id);
        s.interactive.retain(|w| w.id != id);
        s.background.retain(|w| w.id != id);
    }
}

#[derive(Clone)]
pub struct TurnLimiter {
    inner: Arc<Inner>,
    /// Places for the turns that wait for a person.
    parked: Arc<Semaphore>,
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
            parked: Arc::new(Semaphore::new(max.max(1) * PARKED_PER_SLOT)),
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

    /// A place for a turn that waits for a person without a slot; `None`: too many do already.
    pub(super) fn park(&self) -> Option<OwnedSemaphorePermit> {
        self.parked.clone().try_acquire_owned().ok()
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
                Priority::Resumed => s.resumed.push_back(w),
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
