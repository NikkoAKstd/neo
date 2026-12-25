//! A compute-time budget: a stopwatch that stops while a call waits for the
//! server (a callback: an approval, a nested tool).
//!
//! Both ends of a call use it. The daemon pauses it while a callback of the
//! call is outstanding ([`ComputeClock::run_out`] follows the waiting count
//! of the call's callbacks); the server-side client pauses it while it
//! serves a callback. Neither end bounds the waits themselves: each wait is
//! bounded by the callback timeout, and the whole call by an explicit wall
//! ceiling (`max_call_wall`, one hour by default on both ends).

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

#[derive(Debug)]
struct State {
    /// Compute time used before the current running stretch.
    used: Duration,
    /// Start of the current running stretch; `None` while paused.
    since: Option<Instant>,
}

/// A compute-time budget, running from its creation.
#[derive(Debug)]
pub struct ComputeClock {
    budget: Duration,
    state: Mutex<State>,
}

impl ComputeClock {
    /// A running clock with `budget` of compute time.
    pub fn new(budget: Duration) -> ComputeClock {
        ComputeClock {
            budget,
            state: Mutex::new(State {
                used: Duration::ZERO,
                since: Some(Instant::now()),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn budget(&self) -> Duration {
        self.budget
    }

    /// Stops counting (idempotent).
    pub fn pause(&self) {
        let mut st = self.lock();
        if let Some(s) = st.since.take() {
            st.used += s.elapsed();
        }
    }

    /// Counts again (idempotent).
    pub fn resume(&self) {
        let mut st = self.lock();
        if st.since.is_none() {
            st.since = Some(Instant::now());
        }
    }

    pub fn is_paused(&self) -> bool {
        self.lock().since.is_none()
    }

    /// Compute time used so far.
    pub fn used(&self) -> Duration {
        let st = self.lock();
        st.used + st.since.map_or(Duration::ZERO, |s| s.elapsed())
    }

    pub fn exhausted(&self) -> bool {
        self.used() >= self.budget
    }

    /// When the budget runs out if the clock keeps running; `None` while
    /// paused.
    pub fn deadline(&self) -> Option<Instant> {
        let st = self.lock();
        st.since.map(|s| s + self.budget.saturating_sub(st.used))
    }

    /// Resolves once the budget is used up. While `waiting` (the number of
    /// callbacks outstanding) is above zero the clock is paused; `None`, or
    /// a closed channel, never pauses it.
    pub async fn run_out(&self, mut waiting: Option<watch::Receiver<usize>>) {
        loop {
            let busy = match waiting.as_mut() {
                Some(w) => *w.borrow_and_update() > 0,
                None => false,
            };
            if busy {
                self.pause();
            } else {
                self.resume();
            }
            if self.exhausted() {
                return;
            }
            let deadline = self.deadline();
            let changed = async {
                match waiting.as_mut() {
                    Some(w) => w.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = async {
                    match deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending().await,
                    }
                } => {}
                open = changed => {
                    if !open {
                        waiting = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[tokio::test]
    async fn counts_only_while_running() {
        let c = ComputeClock::new(Duration::from_secs(10));
        tokio::time::sleep(50 * MS).await;
        c.pause();
        let at_pause = c.used();
        assert!(at_pause >= 50 * MS, "{at_pause:?}");
        assert!(c.deadline().is_none());
        tokio::time::sleep(100 * MS).await;
        assert_eq!(c.used(), at_pause, "a paused clock moved");
        c.resume();
        tokio::time::sleep(50 * MS).await;
        assert!(c.used() >= at_pause + 50 * MS);
        assert!(c.used() < at_pause + 140 * MS, "{:?}", c.used());
        assert!(!c.exhausted());
    }

    #[tokio::test]
    async fn run_out_without_waiting_is_a_plain_timer() {
        let c = ComputeClock::new(100 * MS);
        let start = Instant::now();
        c.run_out(None).await;
        assert!(start.elapsed() >= 100 * MS);
        assert!(c.exhausted());
    }

    #[tokio::test]
    async fn run_out_pauses_while_a_callback_waits() {
        let (tx, rx) = watch::channel(0usize);
        let c = ComputeClock::new(200 * MS);
        let start = Instant::now();
        let driver = async {
            tokio::time::sleep(50 * MS).await;
            tx.send_replace(1); // a callback goes out
            tokio::time::sleep(300 * MS).await;
            tx.send_replace(0); // answered
        };
        tokio::join!(c.run_out(Some(rx)), driver);
        // 200 ms of compute plus the 300 ms wait.
        assert!(start.elapsed() >= 500 * MS, "{:?}", start.elapsed());
        assert!(start.elapsed() < 900 * MS, "{:?}", start.elapsed());
    }

    #[tokio::test]
    async fn a_closed_channel_stops_pausing() {
        let (tx, rx) = watch::channel(1usize);
        let c = ComputeClock::new(100 * MS);
        let start = Instant::now();
        let driver = async {
            tokio::time::sleep(50 * MS).await;
            drop(tx);
        };
        tokio::join!(c.run_out(Some(rx)), driver);
        assert!(start.elapsed() >= 150 * MS, "{:?}", start.elapsed());
    }
}
