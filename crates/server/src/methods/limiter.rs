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
//! at once by any class (none is held back), unless its person already has as
//! many turns running as `tools.max_turns_per_person` allows: their next ones
//! wait, and the others pass. The server's own work has no such limit.
//!
//! A [`TurnPermit`] releases its slot when dropped, so a slot is returned on
//! completion, error, cancellation, panic and task abort alike. A slot is
//! handed to a waiter as a permit sent through its channel: a waiter that is
//! gone (cancelled, its task aborted) drops the permit, which passes the slot
//! on to the next one.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{oneshot, watch, OwnedSemaphorePermit, Semaphore};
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
    /// Turns one person may have running at once; 0: no limit.
    per_person: usize,
    /// The limit of the people who have one of their own, instead of `per_person`.
    own: HashMap<String, usize>,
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

    /// Whether `who` already has as many turns running as one person may.
    fn capped(&self, who: &str) -> bool {
        let limit = self.own.get(who).copied().unwrap_or(self.per_person);
        limit > 0 && !who.is_empty() && self.running.get(who).copied().unwrap_or(0) >= limit
    }

    /// The waiter the next slot goes to, counted as running from now.
    fn next(&mut self) -> Option<Waiter> {
        let mut found = None;
        for (class, queue) in [&self.resumed, &self.interactive, &self.background]
            .into_iter()
            .enumerate()
        {
            let may: Vec<usize> = (0..queue.len())
                .filter(|&i| !self.capped(&queue[i].who))
                .collect();
            if let Some(at) = turn_of(may.iter().map(|&i| queue[i].who.as_str()), &self.running) {
                found = Some((class, may[at]));
                break;
            }
        }
        let (class, at) = found?;
        let queue = match class {
            0 => &mut self.resumed,
            1 => &mut self.interactive,
            _ => &mut self.background,
        };
        let waiter = queue.remove(at)?;
        self.begin(&waiter.who);
        Some(waiter)
    }

    /// How many turns are served before the waiter `id`, as things are now: an estimate, since who comes and which
    /// answer ends first change the order. `None`: it does not wait any more.
    fn ahead(&self, id: u64) -> Option<usize> {
        let mut running = self.running.clone();
        let mut before = 0;
        for queue in [&self.resumed, &self.interactive, &self.background] {
            let mut left: Vec<&Waiter> = queue.iter().collect();
            while let Some(at) = turn_of(left.iter().map(|w| w.who.as_str()), &running) {
                let w = left.remove(at);
                if w.id == id {
                    return Some(before);
                }
                *running.entry(w.who.clone()).or_default() += 1;
                before += 1;
            }
        }
        None
    }
}

/// Of the waiters of one class, in their order of arrival, the one whose turn it is: the first of those whose person
/// has the fewest turns running.
fn turn_of<'a>(
    waiting: impl Iterator<Item = &'a str>,
    running: &HashMap<String, usize>,
) -> Option<usize> {
    waiting
        .enumerate()
        .min_by_key(|(_, who)| running.get(*who).copied().unwrap_or(0))
        .map(|(at, _)| at)
}

struct Inner {
    state: Mutex<State>,
    /// Said each time the queue moves, so that a waiting turn can tell its new place.
    moved: watch::Sender<()>,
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
                self.moved.send_replace(());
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
        drop(s);
        self.moved.send_replace(());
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
        Self::with_per_person(max, 0)
    }

    /// [`Self::new`], where one person has at most `per_person` turns running (0: no limit).
    pub fn with_per_person(max: usize, per_person: usize) -> TurnLimiter {
        TurnLimiter {
            parked: Arc::new(Semaphore::new(max.max(1) * PARKED_PER_SLOT)),
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    free: max.max(1),
                    per_person,
                    ..State::default()
                }),
                moved: watch::Sender::new(()),
            }),
        }
    }

    /// The limit of `who` from now on (their group's), or the common one again with `None`.
    pub fn set_limit(&self, who: &str, limit: Option<usize>) {
        let mut s = self.inner.lock();
        match limit {
            Some(n) => {
                s.own.insert(who.to_owned(), n);
            }
            None => {
                s.own.remove(who);
            }
        }
    }

    /// Whether the turns of `who` wait because of their own limit.
    pub fn at_own_limit(&self, who: &str) -> bool {
        self.inner.lock().capped(who)
    }

    /// Turns that wait for a slot right now.
    pub fn waiting(&self) -> usize {
        let s = self.inner.lock();
        s.resumed.len() + s.interactive.len() + s.background.len()
    }

    /// Turns of `who` that wait for a slot right now.
    pub fn waiting_of(&self, who: &str) -> usize {
        let s = self.inner.lock();
        [&s.resumed, &s.interactive, &s.background]
            .iter()
            .flat_map(|q| q.iter())
            .filter(|w| w.who == who)
            .count()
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
        self.acquire_told(priority, who, cancel, |_| {}).await
    }

    /// [`Self::acquire_for`], saying with `tell` how many turns are served first: once when the turn has to wait,
    /// then each time that number changes.
    pub async fn acquire_told(
        &self,
        priority: Priority,
        who: &str,
        cancel: &CancellationToken,
        mut tell: impl FnMut(usize) + Send,
    ) -> Option<TurnPermit> {
        if cancel.is_cancelled() {
            return None;
        }
        let (rx, id) = {
            let mut s = self.inner.lock();
            if s.free > 0 && !s.capped(who) {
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
        let mut moved = self.inner.moved.subscribe();
        // Those behind move back when this one takes a place before theirs.
        self.inner.moved.send_replace(());
        tokio::pin!(rx);
        let mut told = None;
        loop {
            let ahead = self.inner.lock().ahead(id);
            if let Some(n) = ahead.filter(|_| ahead != told) {
                told = ahead;
                tell(n);
            }
            tokio::select! {
                biased;
                // A permit already sent is dropped with `rx`: passed on.
                _ = cancel.cancelled() => return None,
                p = &mut rx => return p.ok(),
                _ = moved.changed() => {}
            }
        }
    }
}

#[cfg(test)]
mod own_limit_tests {
    use super::*;

    #[tokio::test]
    async fn one_person_at_their_limit_waits_while_the_others_pass() {
        let (limiter, go) = (TurnLimiter::with_per_person(2, 1), CancellationToken::new());
        let first = limiter.acquire_for(Priority::Interactive, "ann", &go).await;
        let second = limiter.acquire_for(Priority::Interactive, "ann", &go);
        tokio::pin!(second);
        // Polled once: it takes its place in the queue.
        let polled = tokio::time::timeout(std::time::Duration::ZERO, &mut second).await;
        assert!(polled.is_err() && limiter.waiting() == 1);
        assert_eq!(
            (limiter.waiting_of("ann"), limiter.waiting_of("bob")),
            (1, 0)
        );
        assert!(limiter.at_own_limit("ann"));
        // A slot stays free: someone else takes it without waiting.
        let bob = limiter.acquire_for(Priority::Interactive, "bob", &go).await;
        assert_eq!(limiter.waiting(), 1);
        // Bob ending does not help Ann; her own answer ending does.
        drop(bob);
        assert_eq!((limiter.waiting(), limiter.available()), (1, 1));
        drop(first);
        assert!(second.await.is_some());
        // The server's own work is not limited.
        let a = limiter.acquire_for(Priority::Background, "", &go).await;
        assert!(a.is_some() && !limiter.at_own_limit(""));
    }

    #[tokio::test]
    async fn a_person_can_have_a_limit_of_their_own() {
        let (limiter, go) = (TurnLimiter::with_per_person(4, 1), CancellationToken::new());
        limiter.set_limit("ann", Some(2));
        let first = limiter.acquire_for(Priority::Interactive, "ann", &go).await;
        let second = limiter.acquire_for(Priority::Interactive, "ann", &go).await;
        assert!(first.is_some() && second.is_some() && limiter.at_own_limit("ann"));
        limiter.set_limit("ann", None);
        assert!(limiter.at_own_limit("ann"));
        limiter.set_limit("ann", Some(0));
        assert!(!limiter.at_own_limit("ann"));
    }
}
