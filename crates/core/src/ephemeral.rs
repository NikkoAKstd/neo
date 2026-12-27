//! Sub-agent support in the core: the in-memory history of a child
//! ([`EphemeralRepo`]), the tools a child may be offered
//! ([`SUBAGENT_TOOLS`]) and the steering inbox read between model calls
//! ([`SteerInbox`]).
//!
//! A child runs the ordinary turn loop ([`crate::Agent::fork`]) over an
//! `EphemeralRepo` whose single session carries the PARENT's id: tools act
//! in the parent's workspace, approvals are asked (and remembered) for the
//! parent's session. Nothing of the child is written to the store.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::agent::{HistoryMessage, NewHistoryMessage, RepoError, SessionRepo, SessionSnapshot};

/// Messages one child may hold (enough for the default 12 rounds; see [`ephemeral_message_limit`]).
pub const EPHEMERAL_MAX_MESSAGES: usize = 512;
/// Messages a child running `rounds` tool rounds may hold: a round stores one assistant message and
/// at most 16 tool results, plus the goal; never below [`EPHEMERAL_MAX_MESSAGES`].
pub fn ephemeral_message_limit(rounds: usize) -> usize {
    EPHEMERAL_MAX_MESSAGES.max(rounds.saturating_mul(17).saturating_add(8))
}
/// Bytes one child may hold (contents, calls and call ids).
pub const EPHEMERAL_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The tools a child may be offered, intersected with what
/// the parent session has. Everything else (`delegate_task`, `clarify`,
/// `execute_code`, `cronjob_manage`, …) is unavailable to a child.
pub const SUBAGENT_TOOLS: [&str; 9] = [
    "code_intel",
    "read_file",
    "list_dir",
    "search_files",
    "write_file",
    "patch_file",
    "shell_exec",
    "web_search",
    "web_fetch",
];

struct History {
    messages: Vec<HistoryMessage>,
    bytes: usize,
    next_id: i64,
}

/// In-memory [`SessionRepo`] holding one session (its snapshot is fixed at
/// creation), bounded in messages and bytes: an append past either cap is
/// refused with [`RepoError::TooLarge`] (the child's turn then fails).
pub struct EphemeralRepo {
    snapshot: SessionSnapshot,
    max_messages: usize,
    max_bytes: usize,
    history: Mutex<History>,
}

impl EphemeralRepo {
    /// With [`EPHEMERAL_MAX_MESSAGES`] and [`EPHEMERAL_MAX_BYTES`].
    pub fn new(snapshot: SessionSnapshot) -> EphemeralRepo {
        EphemeralRepo::with_limits(snapshot, EPHEMERAL_MAX_MESSAGES, EPHEMERAL_MAX_BYTES)
    }

    pub fn with_limits(
        snapshot: SessionSnapshot,
        max_messages: usize,
        max_bytes: usize,
    ) -> EphemeralRepo {
        EphemeralRepo {
            snapshot,
            max_messages,
            max_bytes,
            history: Mutex::new(History {
                messages: Vec::new(),
                bytes: 0,
                next_id: 1,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, History> {
        self.history.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn check(&self, id: &str) -> Result<(), RepoError> {
        if id == self.snapshot.id {
            Ok(())
        } else {
            Err(RepoError::NotFound)
        }
    }
}

fn size(m: &NewHistoryMessage) -> usize {
    m.content.len()
        + m.tool_calls_json.as_ref().map_or(0, String::len)
        + m.tool_call_id.as_ref().map_or(0, String::len)
}

#[async_trait::async_trait]
impl SessionRepo for EphemeralRepo {
    async fn session(&self, id: &str) -> Result<SessionSnapshot, RepoError> {
        self.check(id)?;
        Ok(self.snapshot.clone())
    }

    async fn history(&self, id: &str) -> Result<Vec<HistoryMessage>, RepoError> {
        self.check(id)?;
        Ok(self.lock().messages.clone())
    }

    async fn append(&self, id: &str, msg: NewHistoryMessage) -> Result<i64, RepoError> {
        self.check(id)?;
        let n = size(&msg);
        let mut g = self.lock();
        if g.messages.len() >= self.max_messages || g.bytes + n > self.max_bytes {
            return Err(RepoError::TooLarge);
        }
        g.bytes += n;
        g.messages.push(HistoryMessage {
            role: msg.role,
            content: msg.content,
            interrupted: msg.interrupted,
            display_kind: msg.display_kind,
            tool_calls_json: msg.tool_calls_json,
            tool_call_id: msg.tool_call_id,
        });
        let row = g.next_id;
        g.next_id += 1;
        Ok(row)
    }
}

/// Steering messages queued for a child.
pub const MAX_STEER_QUEUE: usize = 8;
/// Longest steering message, in bytes.
pub const MAX_STEER_BYTES: usize = 16 * 1024;

/// Why a steering message was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SteerError {
    #[error("the steering text is empty")]
    Empty,
    #[error("the steering text is too large")]
    TooLarge,
    #[error("too many steering messages are waiting")]
    Full,
    /// The child has finished: nothing reads the inbox any more.
    #[error("the subagent has finished")]
    Closed,
}

#[derive(Default)]
struct Inbox {
    queue: VecDeque<String>,
    closed: bool,
}

/// Messages injected into a running child: the turn loop drains it before
/// each model call and appends every message as a `user` message (see
/// [`crate::Agent::with_steering`]). Bounded; closed once the child ends.
#[derive(Default)]
pub struct SteerInbox {
    inner: Mutex<Inbox>,
}

impl SteerInbox {
    pub fn new() -> SteerInbox {
        SteerInbox::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Queues `text` for the child's next model call.
    pub fn push(&self, text: String) -> Result<(), SteerError> {
        if text.trim().is_empty() {
            return Err(SteerError::Empty);
        }
        if text.len() > MAX_STEER_BYTES || text.contains('\0') {
            return Err(SteerError::TooLarge);
        }
        let mut g = self.lock();
        if g.closed {
            return Err(SteerError::Closed);
        }
        if g.queue.len() >= MAX_STEER_QUEUE {
            return Err(SteerError::Full);
        }
        g.queue.push_back(text);
        Ok(())
    }

    /// Refuses every later push (the child is over).
    pub fn close(&self) {
        let mut g = self.lock();
        g.closed = true;
        g.queue.clear();
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Everything queued, oldest first.
    pub(crate) fn drain(&self) -> Vec<String> {
        self.lock().queue.drain(..).collect()
    }
}

/// Steering messages for the turns of the PARENT sessions (one [`SteerInbox`] per session while a
/// turn runs). The server opens an inbox when a turn starts and closes it when it ends; the turn
/// loop drains the session's inbox before each model call, like a child's
/// ([`crate::Agent::with_steering`]). A session with no open inbox (idle) refuses with
/// [`SteerError::Closed`].
#[derive(Default)]
pub struct SessionSteering {
    inboxes: Mutex<HashMap<String, Arc<SteerInbox>>>,
}

impl SessionSteering {
    pub fn new() -> SessionSteering {
        SessionSteering::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<SteerInbox>>> {
        self.inboxes.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A turn of `session` starts: it can now be steered.
    pub fn open(&self, session: &str) {
        self.lock()
            .insert(session.to_owned(), Arc::new(SteerInbox::new()));
    }

    /// Queues `text` for the next model call of the running turn of `session`.
    pub fn push(&self, session: &str, text: String) -> Result<(), SteerError> {
        let inbox = self.lock().get(session).cloned();
        inbox.ok_or(SteerError::Closed)?.push(text)
    }

    /// Everything queued for `session`, oldest first.
    pub(crate) fn drain(&self, session: &str) -> Vec<String> {
        let inbox = self.lock().get(session).cloned();
        inbox.map(|i| i.drain()).unwrap_or_default()
    }

    /// The turn of `session` is over: the messages the loop never read, oldest first.
    pub fn close(&self, session: &str) -> Vec<String> {
        let Some(inbox) = self.lock().remove(session) else {
            return Vec::new();
        };
        let left = inbox.drain();
        inbox.close();
        left
    }
}

#[cfg(test)]
mod steering_tests {
    use super::*;

    #[test]
    fn a_session_is_steerable_only_while_a_turn_runs() {
        let s = SessionSteering::new();
        assert_eq!(s.push("a", "x".into()), Err(SteerError::Closed));
        s.open("a");
        assert_eq!(s.push("a", "one".into()), Ok(()));
        assert_eq!(s.push("a", "two".into()), Ok(()));
        assert_eq!(s.push("b", "x".into()), Err(SteerError::Closed));
        assert_eq!(s.drain("a"), ["one", "two"]);
        assert_eq!(s.push("a", "three".into()), Ok(()));
        assert_eq!(s.close("a"), ["three"]);
        assert_eq!(s.push("a", "late".into()), Err(SteerError::Closed));
        assert!(s.close("a").is_empty());
    }
}
