//! The turn supervisor: the only owner of running turns.
//!
//! A turn belongs to its session, not to the WebSocket connection that
//! submitted the prompt. Handlers hand the turn task to [`TurnSupervisor::spawn`]
//! (bounded channel, never waits); [`SupervisorLoop::run`], driven by the
//! server next to the HTTP server, owns a `JoinSet` with every turn task. The
//! loop is the only autonomous loop of the turn machinery: it ends when the
//! server's shutdown token is cancelled, after waiting for the turns (which
//! observe that token through their own child token) for [`DRAIN_GRACE`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

pub use super::limiter::Priority;
use crate::ws::{ConnTask, SpawnError};

/// Longest a turn may run before it is interrupted.
pub const MAX_TURN_DURATION: Duration = Duration::from_secs(1800);
/// Turns accepted at once (waiting for a slot or running) when nothing else is asked for, in each class.
pub const DEFAULT_ACCEPTED: usize =
    neo_store::config::DEFAULT_MAX_CONCURRENT_TURNS + neo_store::config::DEFAULT_MAX_WAITING_TURNS;
/// How long, after shutdown, the loop waits for the turns to wind down
/// (persist their partial reply) before dropping them.
pub const DRAIN_GRACE: Duration = Duration::from_secs(5);

/// Handle used to hand turn tasks to the loop (cheap to share).
pub struct TurnSupervisor {
    tx: mpsc::Sender<ConnTask>,
    shutdown: CancellationToken,
    /// Set while [`SupervisorLoop::run`] is driving: a task handed over
    /// while nobody drives the loop would sit in the channel forever.
    running: Arc<AtomicBool>,
    /// Room for the turns someone waits for, and for the others: each class has its own, so that a crowd never makes
    /// a scheduled job fail, nor the jobs a person's message.
    interactive: Arc<Semaphore>,
    background: Arc<Semaphore>,
}

/// Room for one turn, from its acceptance to its end; see [`TurnSupervisor::reserve`].
#[must_use = "dropping the permit returns the reserved capacity"]
pub struct SpawnPermit {
    slot: mpsc::OwnedPermit<ConnTask>,
    tx: mpsc::Sender<ConnTask>,
    room: OwnedSemaphorePermit,
}

impl SpawnPermit {
    /// Hands the task to the loop in the reserved slot. Once the loop has stopped (shutdown
    /// between the reservation and now), the task is dropped instead: pushed into a channel that
    /// nobody reads any more, it would never run nor be dropped (every supervisor holds a
    /// sender), and whoever waits for its end would wait for ever.
    pub fn send(self, task: ConnTask) {
        if self.tx.is_closed() {
            return;
        }
        let room = self.room;
        let _ = self.slot.send(Box::pin(async move {
            let _room = room;
            task.await;
        }));
    }
}

/// The owning side: run it (once) for as long as the server runs.
#[must_use = "the supervisor loop must be driven or no turn ever starts"]
pub struct SupervisorLoop {
    rx: mpsc::Receiver<ConnTask>,
    shutdown: CancellationToken,
    running: Arc<AtomicBool>,
}

/// Clears the "running" flag when the loop ends, on every path.
struct RunningFlag(Arc<AtomicBool>);

impl Drop for RunningFlag {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl TurnSupervisor {
    /// A supervisor and its loop; `shutdown` is the server shutdown token.
    pub fn new(shutdown: CancellationToken) -> (Arc<TurnSupervisor>, SupervisorLoop) {
        TurnSupervisor::with_room(shutdown, DEFAULT_ACCEPTED)
    }

    /// [`TurnSupervisor::new`] that accepts at most `room` turns at once in each class.
    pub fn with_room(
        shutdown: CancellationToken,
        room: usize,
    ) -> (Arc<TurnSupervisor>, SupervisorLoop) {
        // The room is what bounds: a turn that has it always finds a place in the channel.
        let (tx, rx) = mpsc::channel(2 * room);
        let running = Arc::new(AtomicBool::new(false));
        (
            Arc::new(TurnSupervisor {
                tx,
                shutdown: shutdown.clone(),
                running: running.clone(),
                interactive: Arc::new(Semaphore::new(room)),
                background: Arc::new(Semaphore::new(room)),
            }),
            SupervisorLoop {
                rx,
                shutdown,
                running,
            },
        )
    }

    /// Whether the loop is being driven right now.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Hands a turn task to the loop. Does not wait: a full queue is an
    /// error, and so is a loop that is not being driven (`Closed`).
    pub fn spawn(&self, task: ConnTask) -> Result<(), SpawnError> {
        if !self.is_running() {
            return Err(SpawnError::Closed);
        }
        match self.tx.try_send(task) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => Err(SpawnError::Full),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(SpawnError::Closed),
        }
    }

    /// Reserves room for one turn task BEFORE any side effect (the caller
    /// persists the user message only once it holds a permit). Same errors as
    /// [`TurnSupervisor::spawn`]. The room is kept until the turn ends; dropping the permit returns it.
    pub fn reserve(&self, class: Priority) -> Result<SpawnPermit, SpawnError> {
        if !self.is_running() {
            return Err(SpawnError::Closed);
        }
        let room = match class {
            Priority::Interactive | Priority::Resumed => &self.interactive,
            Priority::Background => &self.background,
        };
        let room = room
            .clone()
            .try_acquire_owned()
            .map_err(|_| SpawnError::Full)?;
        match self.tx.clone().try_reserve_owned() {
            Ok(slot) => Ok(SpawnPermit {
                slot,
                tx: self.tx.clone(),
                room,
            }),
            Err(mpsc::error::TrySendError::Full(_)) => Err(SpawnError::Full),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(SpawnError::Closed),
        }
    }

    /// A fresh cancellation token for one turn: cancelled when the server
    /// shuts down (and on its own by interrupt or timeout), never by a
    /// connection closing.
    pub fn turn_token(&self) -> CancellationToken {
        self.shutdown.child_token()
    }
}

impl SupervisorLoop {
    /// Runs the turn tasks until shutdown, then drains them for
    /// [`DRAIN_GRACE`] (bounded), aborting the ones still running after it.
    pub async fn run(self) {
        self.run_with_grace(DRAIN_GRACE).await;
    }

    /// [`SupervisorLoop::run`] with an explicit drain grace. A test seam (it
    /// cannot be `cfg(test)`: integration tests use it).
    #[doc(hidden)]
    pub async fn run_with_grace(mut self, grace: Duration) {
        self.running.store(true, Ordering::SeqCst);
        let _flag = RunningFlag(self.running.clone());
        let mut set: JoinSet<()> = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => break,
                // Reap finished turns so the set never grows.
                Some(_) = set.join_next(), if !set.is_empty() => {}
                task = self.rx.recv() => match task {
                    Some(task) => { set.spawn(task); }
                    None => break,
                },
            }
        }
        // Nothing new starts: tasks still queued were never started and are
        // dropped with the receiver (releasing their guards).
        self.rx.close();
        let _ = timeout(grace, async { while set.join_next().await.is_some() {} }).await;
        set.shutdown().await;
    }
}
