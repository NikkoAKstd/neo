//! What the running turn has produced so far, kept for clients that attach
//! mid-turn (see `session.resume`): the user text, the assistant text
//! streamed up to now, and the open approval / clarify cards. Bounded like
//! the core's reply cap (text) and by [`super::approvals::MAX_CARDS`] (cards).

use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc;

use super::approvals::{OpenCard, PendingCards, Publish, MAX_CARDS};
use super::seat::Seat;

/// Largest assistant text kept, in bytes.
pub const MAX_INFLIGHT_BYTES: usize = 1024 * 1024;

/// A copy of the in-flight state at one instant.
#[derive(Debug, Clone, PartialEq)]
pub struct InflightSnapshot {
    pub user: String,
    pub assistant: String,
    /// Cards waiting for an answer, oldest first.
    pub cards: Vec<OpenCard>,
}

/// Shared between the turn task (writer) and the handlers (readers). The
/// locks are short and never held across an `await`.
#[derive(Debug)]
pub struct Inflight {
    user: String,
    assistant: Mutex<String>,
    /// Open cards of the turn.
    pub cards: PendingCards,
    /// Cards on their way to the turn's event collector, which publishes
    /// them after the events already queued (see `approvals`).
    publish_tx: mpsc::Sender<Publish>,
    publish_rx: Mutex<Option<mpsc::Receiver<Publish>>>,
    /// `srq` ids of the cards the user approved (newest last, bounded).
    approved: Mutex<Vec<String>>,
    /// The tool that runs now, for the views that only show what an agent does.
    tool: Mutex<Option<String>>,
    /// The slot of the turn, which its cards give back while they wait (none: a sub-agent's cards, outside any turn).
    seat: std::sync::OnceLock<Arc<Seat>>,
}

/// Approved cards remembered per turn (more than the 12 rounds of a turn).
const MAX_APPROVED: usize = 32;

impl Inflight {
    pub fn new(user_text: String) -> Inflight {
        let (publish_tx, rx) = mpsc::channel(MAX_CARDS);
        Inflight {
            user: user_text,
            assistant: Mutex::new(String::new()),
            cards: PendingCards::default(),
            publish_tx,
            publish_rx: Mutex::new(Some(rx)),
            approved: Mutex::new(Vec::new()),
            tool: Mutex::new(None),
            seat: std::sync::OnceLock::new(),
        }
    }

    pub(super) fn set_seat(&self, seat: Arc<Seat>) {
        let _ = self.seat.set(seat);
    }

    pub(super) fn seat(&self) -> Option<Arc<Seat>> {
        self.seat.get().cloned()
    }

    pub(crate) fn set_tool(&self, name: Option<String>) {
        *self.tool.lock().unwrap_or_else(|p| p.into_inner()) = name;
    }

    pub fn tool(&self) -> Option<String> {
        self.tool.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn approved(&self) -> MutexGuard<'_, Vec<String>> {
        self.approved.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Records that the user approved the card `srq_id`.
    pub(crate) fn mark_approved(&self, srq_id: &str) {
        let mut g = self.approved();
        if g.len() >= MAX_APPROVED {
            g.remove(0);
        }
        g.push(srq_id.to_owned());
    }

    pub(crate) fn was_approved(&self, srq_id: &str) -> bool {
        self.approved().iter().any(|s| s == srq_id)
    }

    fn lock(&self) -> MutexGuard<'_, String> {
        self.assistant.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Appends streamed assistant text; whatever does not fit under
    /// [`MAX_INFLIGHT_BYTES`] is dropped (cut on a character boundary).
    pub fn push_text(&self, s: &str) {
        let mut g = self.lock();
        let room = MAX_INFLIGHT_BYTES.saturating_sub(g.len());
        if room == 0 {
            return;
        }
        let mut end = s.len().min(room);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        g.push_str(&s[..end]);
    }

    pub fn snapshot(&self) -> InflightSnapshot {
        InflightSnapshot {
            user: self.user.clone(),
            assistant: self.lock().clone(),
            cards: self.cards.open(),
        }
    }

    /// Hands a card to the collector; fails once the turn's collector is gone.
    pub(crate) async fn publish(&self, p: Publish) -> Result<(), ()> {
        self.publish_tx.send(p).await.map_err(|_| ())
    }

    /// The collector's end of the card channel (once).
    pub(crate) fn take_publisher(&self) -> Option<mpsc::Receiver<Publish>> {
        self.publish_rx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }
}
