//! The connections attached to a session: where its events are sent.
//!
//! A session streams to every attached [`Emitter`] (at most
//! [`MAX_SINKS_PER_SESSION`]; a further attachment evicts the oldest). A
//! sink whose connection is closed, or whose outbound queue is full (the
//! peer does not read: that connection is closed with 1013 by the emit
//! policy), is detached on the spot. With no sink attached a frame is simply
//! dropped: nothing is buffered on behalf of absent clients.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use crate::ws::Emitter;

/// Connections attached to one session at once.
pub const MAX_SINKS_PER_SESSION: usize = 4;

/// Bounded set of emitters; the lock is short and never held across an
/// `await` (sending is a non-blocking `try_send`).
#[derive(Default)]
pub struct SinkSet {
    sinks: Mutex<Vec<Emitter>>,
}

impl std::fmt::Debug for SinkSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SinkSet").field("len", &self.len()).finish()
    }
}

impl SinkSet {
    fn lock(&self) -> MutexGuard<'_, Vec<Emitter>> {
        self.sinks.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Attaches a connection. Attaching one that is already attached keeps
    /// its place; otherwise it becomes the newest, evicting the oldest when
    /// the set is full.
    pub fn attach(&self, e: Emitter) {
        self.attach_with(e, || {});
    }

    /// Sends `frame` to every sink; those that fail or are closed are removed.
    pub fn broadcast(&self, frame: &str) {
        let mut g = self.lock();
        g.retain(|s| !s.is_closed() && s.emit(frame.to_owned()).is_ok());
    }

    /// Stamps the next `seq` from `seq` and sends the frame `build(seq)` to
    /// every sink, all under the sink lock (no `.await`): two broadcasters
    /// can never deliver out of order to a given sink.
    pub fn broadcast_with_seq(&self, seq: &AtomicU64, build: impl FnOnce(u64) -> String) {
        self.broadcast_with_seq_and(seq, || {}, build);
    }

    /// Like [`SinkSet::broadcast_with_seq`], and runs `side` under the same
    /// lock, before the send. A turn uses it to record a streamed delta in
    /// its in-flight state in the same critical section as the send, so that
    /// [`SinkSet::attach_with`] sees either both or neither. `side` must be
    /// short and must not touch this set.
    pub fn broadcast_with_seq_and(
        &self,
        seq: &AtomicU64,
        side: impl FnOnce(),
        build: impl FnOnce(u64) -> String,
    ) {
        let mut g = self.lock();
        side();
        let frame = build(seq.fetch_add(1, Ordering::SeqCst) + 1);
        g.retain(|s| !s.is_closed() && s.emit(frame.clone()).is_ok());
    }

    /// Sends a server request (an `srq-…` card) to the sinks that announced
    /// `server_requests`, if `admit` agrees. `admit` runs under the sink lock
    /// with `(attached, capable)` counts, so a card it records is seen by
    /// [`SinkSet::attach_with`] exactly when the frame went out before the
    /// attachment. `admit` must be short and must not touch this set.
    pub fn publish_request(&self, frame: &str, admit: impl FnOnce(usize, usize) -> bool) {
        let mut g = self.lock();
        g.retain(|s| !s.is_closed());
        let capable = g.iter().filter(|s| s.server_requests()).count();
        if admit(g.len(), capable) {
            g.retain(|s| !s.server_requests() || s.emit(frame.to_owned()).is_ok());
        }
    }

    /// Attaches a connection (see [`SinkSet::attach`]) and runs `read` under
    /// the same lock: what `read` observes is exactly what was broadcast
    /// before the attachment, and every later frame reaches the new sink.
    /// No gap, no duplicate. `read` must be short and must not touch this set.
    pub fn attach_with<R>(&self, e: Emitter, read: impl FnOnce() -> R) -> R {
        let mut g = self.lock();
        g.retain(|s| !s.is_closed());
        if !g.iter().any(|s| s.conn_id() == e.conn_id()) {
            if g.len() >= MAX_SINKS_PER_SESSION {
                // The evicted connection would hear nothing more (not even
                // the terminal): close it so that its client reconnects.
                g.remove(0).close_overloaded();
            }
            g.push(e);
        }
        read()
    }

    /// Sinks currently attached.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
