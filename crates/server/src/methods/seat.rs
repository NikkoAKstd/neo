//! The place of a turn among those that run ([`TurnLimiter`]), given back while the turn waits for a person.
//!
//! A card (an approval, a question) may wait for minutes, and the turn does nothing meanwhile: [`Seat::park`] gives its slot
//! back, [`Seat::resume`] takes one again before anything goes on. A turn that waits still uses memory, so only so many may
//! do it ([`TurnLimiter::park`]): beyond, a turn keeps its slot while it waits.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::limiter::{Priority, TurnLimiter, TurnPermit};

#[derive(Default)]
struct State {
    /// The person the turn is for.
    who: String,
    permit: Option<TurnPermit>,
    /// Set while the slot is given back: one of the places for the turns that wait for a person.
    away: Option<OwnedSemaphorePermit>,
    /// Time spent waiting for people, and since when it waits now.
    waited: Duration,
    since: Option<Instant>,
}

/// Shared by the task of the turn, which takes the slot and leaves it, and its cards.
pub struct Seat {
    limiter: TurnLimiter,
    back: Priority,
    state: Mutex<State>,
}

impl std::fmt::Debug for Seat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let taken = self.lock().permit.is_some();
        f.debug_struct("Seat").field("taken", &taken).finish()
    }
}

impl Seat {
    /// `back`: the class in which the turn waits for a slot again once its card is answered.
    pub fn new(limiter: TurnLimiter, back: Priority) -> Seat {
        Seat {
            limiter,
            back,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whose turn it is, so that people share the slots. Said before [`Self::take`].
    pub fn for_person(&self, who: &str) {
        who.clone_into(&mut self.lock().who);
    }

    /// Whether this turn's person already has as many turns running as one person may.
    pub fn at_own_limit(&self) -> bool {
        let who = self.lock().who.clone();
        self.limiter.at_own_limit(&who)
    }

    /// The first slot of the turn; `false` when `cancel` fires first.
    pub async fn take(&self, priority: Priority, cancel: &CancellationToken) -> bool {
        self.take_told(priority, cancel, |_| {}).await
    }

    /// [`Self::take`], saying with `tell` how many turns are served first while it waits.
    pub async fn take_told(
        &self,
        priority: Priority,
        cancel: &CancellationToken,
        tell: impl FnMut(usize) + Send,
    ) -> bool {
        let who = self.lock().who.clone();
        let Some(permit) = self
            .limiter
            .acquire_told(priority, &who, cancel, tell)
            .await
        else {
            return false;
        };
        self.lock().permit = Some(permit);
        true
    }

    /// The turn starts waiting for a person.
    pub fn park(&self) {
        let freed = {
            let mut s = self.lock();
            s.since.get_or_insert_with(Instant::now);
            if s.permit.is_none() {
                return; // another of its cards waits already
            }
            let Some(away) = self.limiter.park() else {
                return;
            };
            s.away = Some(away);
            s.permit.take()
        };
        drop(freed);
    }

    /// Whether the turn must wait for a slot before it goes on.
    pub fn is_away(&self) -> bool {
        self.lock().away.is_some()
    }

    /// The turn goes on: it has a slot when this returns `true`. `false` when `cancel` fires first.
    pub async fn resume(&self, cancel: &CancellationToken) -> bool {
        let permit = if self.is_away() {
            let who = self.lock().who.clone();
            match self.limiter.acquire_for(self.back, &who, cancel).await {
                Some(p) => Some(p),
                None => return false,
            }
        } else {
            None
        };
        let spare = {
            let mut s = self.lock();
            if let Some(since) = s.since.take() {
                s.waited += since.elapsed();
            }
            s.away = None;
            // Two cards answered together: one slot is enough.
            if s.permit.is_none() {
                s.permit = permit;
                None
            } else {
                permit
            }
        };
        drop(spare);
        true
    }

    /// The turn is over.
    pub fn leave(&self) {
        let state = std::mem::take(&mut *self.lock());
        drop(state);
    }

    /// Total time spent waiting for people, the current wait included: the longest duration of a turn does not count it.
    pub fn waited(&self) -> Duration {
        let s = self.lock();
        s.waited + s.since.map_or(Duration::ZERO, |t| t.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use super::super::limiter::PARKED_PER_SLOT;
    use super::*;

    async fn seated(lim: &TurnLimiter) -> Seat {
        let seat = Seat::new(lim.clone(), Priority::Resumed);
        assert!(
            seat.take(Priority::Interactive, &CancellationToken::new())
                .await
        );
        seat
    }

    #[tokio::test]
    async fn two_cards_of_a_turn_give_and_take_a_single_slot() {
        let (lim, go) = (TurnLimiter::new(2), CancellationToken::new());
        let seat = seated(&lim).await;
        seat.park();
        seat.park();
        assert_eq!(lim.available(), 2);
        assert_eq!(
            tokio::join!(seat.resume(&go), seat.resume(&go)),
            (true, true)
        );
        assert_eq!(lim.available(), 1);
        seat.leave();
        assert_eq!(lim.available(), 2);
    }

    #[tokio::test]
    async fn past_the_limit_a_turn_keeps_its_slot_while_it_waits() {
        let lim = TurnLimiter::new(1);
        let mut waiting = Vec::new();
        for _ in 0..PARKED_PER_SLOT {
            let seat = seated(&lim).await;
            seat.park();
            waiting.push(seat);
        }
        let last = seated(&lim).await;
        last.park();
        assert!(!last.is_away());
        assert_eq!(lim.available(), 0);
        // One of them is stopped: its place is free again.
        waiting.pop().unwrap().leave();
        last.park();
        assert_eq!(lim.available(), 1);
    }

    #[tokio::test]
    async fn stopped_while_it_waits_for_a_slot_again_a_turn_leaves_nothing() {
        let lim = TurnLimiter::new(1);
        let seat = seated(&lim).await;
        seat.park();
        let other = seated(&lim).await;
        let stop = CancellationToken::new();
        let (resumed, ()) = tokio::join!(seat.resume(&stop), async { stop.cancel() });
        assert!(!resumed);
        seat.leave();
        other.leave();
        assert_eq!(lim.available(), 1);
    }
}
