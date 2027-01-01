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
//! cron run) only when no other turn waits. Within a class, people take turns:
//! the slot goes to whoever has the fewest turns running, then to the oldest
//! of theirs; a person alone is served in order. A slot that is free is taken
//! at once by any class (none is held back).
//!
//! A [`TurnPermit`] releases its slot when dropped, so a slot is returned on
//! completion, error, cancellation, panic and task abort alike. A slot is
//! handed to a waiter as a permit sent through its channel: a waiter that is
//! gone (cancelled, its task aborted) drops the permit, which passes the slot
//! on to the next one.

use std::collections::{HashMap, VecDeque};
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
    /// The person the turn is for; `""`: the server's own work.
    who: String,
    tx: oneshot::Sender<TurnPermit>,
}

#[derive(Default)]
struct State {
    free: usize,
    /// Slots held, for each person.
    running: HashMap<String, usize>,
    next_id: u64,
    resumed: VecDeque<Waiter>,
    interactive: VecDeque<Waiter>,
    background: VecDeque<Waiter>,
}

impl State {
    fn begin(&mut self, who: &str) {
        *self.running.entry(who.to_owned()).or_default() += 1;
    }

    fn end(&mut self, who: &str) {
        if let Some(n) = self.running.get_mut(who) {
            *n -= 1;
            if *n == 0 {
                self.running.remove(who);
            }
        }
    }

    /// The waiter the next slot goes to, counted as running from now.
    fn next(&mut self) -> Option<Waiter> {
        let running = &self.running;
        let queue = [
            &mut self.resumed,
            &mut self.interactive,
            &mut self.background,
        ]
        .into_iter()
        .find(|q| !q.is_empty())?;
        // The first of those with the fewest: the one who has waited longest.
        let (at, _) = queue
            .iter()
            .enumerate()
            .min_by_key(|(_, w)| running.get(&w.who).copied().unwrap_or(0))?;
        let waiter = queue.remove(at)?;
        self.begin(&waiter.who);
        Some(waiter)
    }
}

struct Inner {
    state: Mutex<State>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Gives the slot `who` freed to the next waiter still there, else back to the pool.
    fn release(self: &Arc<Self>, who: &str) {
        let mut who = who.to_owned();
        loop {
            let waiter = {
                let mut s = self.lock();
                s.end(&who);
                match s.next() {
                    Some(w) => w,
                    None => {
                        s.free += 1;
                        return;
                    }
                }
            };
            who = waiter.who;
            // Sent outside the lock: a refused permit is disarmed (no
            // recursive release) and the slot goes to the next waiter.
            match waiter.tx.send(TurnPermit {
                inner: Some(self.clone()),
                who: who.clone(),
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
    who: String,
}

impl Drop for TurnPermit {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            inner.release(&self.who);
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
        self.acquire_for(priority, "", cancel).await
    }

    /// [`Self::acquire_with`], for a turn of the person `who`.
    pub async fn acquire_for(
        &self,
        priority: Priority,
        who: &str,
        cancel: &CancellationToken,
    ) -> Option<TurnPermit> {
        if cancel.is_cancelled() {
            return None;
        }
        let (rx, id) = {
            let mut s = self.inner.lock();
            if s.free > 0 {
                s.free -= 1;
                s.begin(who);
                return Some(TurnPermit {
                    inner: Some(self.inner.clone()),
                    who: who.to_owned(),
                });
            }
            let (tx, rx) = oneshot::channel();
            let id = s.next_id;
            s.next_id += 1;
            let w = Waiter {
                id,
                who: who.to_owned(),
                tx,
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Puts `who` in the queue and says in `served` when its slot came.
    async fn queue(
        lim: &TurnLimiter,
        priority: Priority,
        who: &'static str,
        served: &tokio::sync::mpsc::UnboundedSender<(&'static str, TurnPermit)>,
    ) {
        let (lim, served) = (lim.clone(), served.clone());
        tokio::spawn(async move {
            let go = CancellationToken::new();
            let permit = lim.acquire_for(priority, who, &go).await.unwrap();
            served.send((who, permit)).ok();
        });
        tokio::task::yield_now().await;
    }

    #[tokio::test]
    async fn one_who_sends_twenty_messages_does_not_make_the_other_wait_for_them() {
        let (lim, go) = (TurnLimiter::new(2), CancellationToken::new());
        let (tx, mut served) = tokio::sync::mpsc::unbounded_channel();
        let first = lim.acquire_for(Priority::Interactive, "a", &go).await;
        let second = lim.acquire_for(Priority::Interactive, "a", &go).await;
        for _ in 0..18 {
            queue(&lim, Priority::Interactive, "a", &tx).await;
        }
        queue(&lim, Priority::Interactive, "b", &tx).await;
        drop(first);
        let (who, _b) = served.recv().await.unwrap();
        assert_eq!(who, "b", "the next free slot");
        // Alone again, `a` gets every slot back.
        drop(second);
        assert_eq!(served.recv().await.unwrap().0, "a");
    }

    #[tokio::test]
    async fn the_class_still_comes_before_the_person() {
        let (lim, go) = (TurnLimiter::new(1), CancellationToken::new());
        let (tx, mut served) = tokio::sync::mpsc::unbounded_channel();
        let held = lim.acquire_for(Priority::Interactive, "a", &go).await;
        queue(&lim, Priority::Background, "b", &tx).await;
        queue(&lim, Priority::Interactive, "a", &tx).await;
        drop(held);
        assert_eq!(served.recv().await.unwrap().0, "a");
        assert_eq!(served.recv().await.unwrap().0, "b");
        assert_eq!(lim.available(), 1);
    }
}
