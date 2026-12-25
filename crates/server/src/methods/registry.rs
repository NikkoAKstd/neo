//! In-memory registry of the sessions known to this process.
//!
//! The wire carries a short RUNTIME id (8 hex digits, e.g. `04b67fb6`) while
//! the store keys sessions by their STORED id (`YYYYMMDD_HHMMSS_xxxxxx`). The
//! registry maps one to the other, owns the per-session event sequence
//! counter, the sinks (connections attached) and the "a turn is running"
//! state (at most one turn per session). Everything a turn needs lives here,
//! so the turn belongs to the session, not to a connection.
//!
//! It is bounded: when full, inserting evicts the least-recently-used entry
//! that has NO running turn; when every entry is running, inserting fails.
//! An evicted runtime id is simply re-registered (under a new id) the next
//! time its stored id is used, so eviction loses nothing durable.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::approvals::OpenCard;
use super::events::{random_turn_id, session_event_frame};
use super::inflight::{Inflight, InflightSnapshot};
use super::sinks::SinkSet;
use crate::ws::Emitter;

/// Sessions en yolo au plus (le yolo n'est jamais persisté ; la borne protège la mémoire).
pub const MAX_YOLO_SESSIONS: usize = 1024;

/// A registered session: the two ids, the shared event counter and the
/// connections attached to it.
#[derive(Debug, Clone)]
pub struct SessionRef {
    pub runtime_id: String,
    pub stored_id: String,
    /// Per-session event `seq` counter, stamped under the sink lock by `SessionRef::broadcast`.
    pub seq: Arc<AtomicU64>,
    /// Connections that receive the session's events.
    pub sinks: Arc<SinkSet>,
}

impl SessionRef {
    /// Sends one session event to every attached sink, stamped with the
    /// session's next `seq` (under the sink lock). Goes through the `Arc`s
    /// this handle holds, so it works even if the registry evicted the
    /// entry meanwhile (a turn concluding after its guard was dropped).
    pub fn broadcast(&self, kind: &str, payload: Value) {
        self.sinks.broadcast_with_seq(&self.seq, |seq| {
            session_event_frame(kind, &self.runtime_id, seq, payload)
        });
    }

    /// Like [`SessionRef::broadcast`] for a `message.delta`: `text` is added
    /// to the turn's in-flight state under the same lock as the send, so a
    /// connection attaching meanwhile ([`SessionRegistry::attach`]) sees the
    /// delta either in its snapshot or in its stream, never both, never none.
    pub fn broadcast_streamed(&self, kind: &str, payload: Value, inflight: &Inflight, text: &str) {
        self.sinks.broadcast_with_seq_and(
            &self.seq,
            || inflight.push_text(text),
            |seq| session_event_frame(kind, &self.runtime_id, seq, payload),
        );
    }

    /// Sends an already built frame (a global event: no `seq`).
    pub fn broadcast_frame(&self, frame: &str) {
        self.sinks.broadcast(frame);
    }
}

/// The turn running for a session: what interrupts it and what a client
/// attaching mid-turn needs to catch up.
#[derive(Debug, Clone)]
pub struct RunningTurn {
    /// Cancels the turn (`session.interrupt`, server shutdown, timeout). A
    /// child of the server shutdown token, NOT of any connection.
    pub cancel: CancellationToken,
    /// User text and assistant text streamed so far.
    pub inflight: Arc<Inflight>,
    /// Unix time, seconds.
    pub started_at: f64,
    /// Id carried by the turn's `message.*` events.
    pub turn_id: String,
}

/// What a connection learns when it attaches to a session.
#[derive(Debug, Clone, PartialEq)]
pub struct Attached {
    /// The running turn's state as of the attachment, `None` when idle.
    pub running: Option<InflightSnapshot>,
    /// `RunningTurn::started_at` of that turn (same source as
    /// [`SessionRegistry::running_since`] and `session.info`).
    pub started_at: Option<f64>,
    /// Cards asked outside any turn (the sub-agents'), open at the
    /// attachment, oldest first.
    pub background: Vec<OpenCard>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryError {
    /// Every entry has a running turn: nothing can be evicted.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeginError {
    /// A turn is already running for this session.
    Busy,
    /// The runtime id is not (or no longer) registered.
    Unknown,
}

struct Running {
    run_id: u64,
    turn: RunningTurn,
}

struct Entry {
    session: SessionRef,
    running: Option<Running>,
    /// A REST delete of the session is in progress: no turn may start.
    deleting: bool,
    last_used: u64,
    /// Live [`HoldGuard`]s (running sub-agents): the entry is never evicted
    /// nor deleted while held, so the children's cards and events keep the
    /// runtime id the clients know.
    holds: usize,
    /// Cards asked outside any turn (the sub-agents'), while held.
    background: Option<Arc<Inflight>>,
}

impl Entry {
    /// Neither running, nor being deleted, nor held.
    fn evictable(&self) -> bool {
        self.running.is_none() && !self.deleting && self.holds == 0
    }
}

#[derive(Default)]
struct Inner {
    by_runtime: HashMap<String, Entry>,
    /// stored id -> runtime id.
    by_stored: HashMap<String, String>,
    /// Logical clock for LRU ordering.
    tick: u64,
    next_run_id: u64,
}

impl Inner {
    fn touch(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }
}

/// Bounded registry, cheap to clone (shared state).
#[derive(Clone)]
pub struct SessionRegistry {
    cap: usize,
    inner: Arc<Mutex<Inner>>,
    /// Sessions en yolo (par id STOCKÉ, jamais persisté : un redémarrage les efface ; effacé à la
    /// suppression de la session). Hors de `Inner` : l'éviction d'une entrée inactive ne le perd pas.
    yolo: Arc<Mutex<HashSet<String>>>,
    /// Mode d'approbation choisi pour une session (par id STOCKÉ), qui remplace celui de sa
    /// politique. Jamais persisté, comme le yolo (`off` n'ouvre rien que le yolo n'ouvre déjà :
    /// le plancher reste) ; effacé à la suppression de la session.
    approval_override: Arc<Mutex<std::collections::HashMap<String, neo_core::ApprovalMode>>>,
    /// Notified each time a turn ends (a [`RunGuard`] is dropped).
    idle: Arc<Notify>,
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn random_runtime_id() -> String {
    let mut b = [0u8; 4];
    if getrandom::fill(&mut b).is_err() {
        // Practically unreachable; the caller retries on collision anyway.
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        b = n.to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

use crate::clock::now_secs_f64;

impl SessionRegistry {
    pub fn new(cap: usize) -> SessionRegistry {
        SessionRegistry {
            cap: cap.max(1),
            inner: Arc::new(Mutex::new(Inner::default())),
            yolo: Arc::default(),
            approval_override: Arc::default(),
            idle: Arc::new(Notify::new()),
        }
    }

    /// La session (id stocké) est-elle en yolo ?
    pub fn yolo(&self, stored: &str) -> bool {
        self.yolo
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(stored)
    }

    /// Active ou coupe le yolo d'une session. `false` : trop de sessions en yolo (refusé, rien
    /// n'est changé). Couper ne peut pas échouer.
    pub fn set_yolo(&self, stored: &str, on: bool) -> bool {
        let mut g = self.yolo.lock().unwrap_or_else(|p| p.into_inner());
        if !on {
            g.remove(stored);
            return true;
        }
        if g.len() >= MAX_YOLO_SESSIONS && !g.contains(stored) {
            return false;
        }
        g.insert(stored.to_owned());
        true
    }

    /// Le mode d'approbation choisi pour la session, s'il y en a un.
    pub fn approval_override(&self, stored: &str) -> Option<neo_core::ApprovalMode> {
        self.approval_override
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(stored)
            .copied()
    }

    /// Choisit (ou, avec `None`, oublie) le mode d'approbation d'une session. `false` : trop de
    /// sessions ont un mode choisi (refusé, rien n'est changé).
    pub fn set_approval_override(
        &self,
        stored: &str,
        mode: Option<neo_core::ApprovalMode>,
    ) -> bool {
        let mut g = self
            .approval_override
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match mode {
            None => {
                g.remove(stored);
                true
            }
            Some(m) => {
                if g.len() >= MAX_YOLO_SESSIONS && !g.contains_key(stored) {
                    return false;
                }
                g.insert(stored.to_owned(), m);
                true
            }
        }
    }

    /// Notified (`notify_waiters`) each time a turn of any session ends.
    pub fn idle_signal(&self) -> Arc<Notify> {
        self.idle.clone()
    }

    /// Holds the session (registering it if needed) for background work
    /// (sub-agents): while a guard lives, the entry is neither evicted nor
    /// deleted, and it has a [`SessionRegistry::background`] card holder.
    pub fn hold(&self, stored: &str) -> Result<HoldGuard, RegistryError> {
        let session = self.ensure(stored)?;
        let mut g = lock(&self.inner);
        let e = g
            .by_runtime
            .get_mut(&session.runtime_id)
            .ok_or(RegistryError::Full)?;
        e.holds += 1;
        e.background
            .get_or_insert_with(|| Arc::new(Inflight::new(String::new())));
        Ok(HoldGuard {
            inner: self.inner.clone(),
            runtime_id: session.runtime_id.clone(),
            session,
        })
    }

    /// The holder of the cards asked outside any turn, by runtime id (only
    /// while the session is held).
    pub fn background(&self, runtime_id: &str) -> Option<Arc<Inflight>> {
        lock(&self.inner)
            .by_runtime
            .get(runtime_id)
            .and_then(|e| e.background.clone())
    }

    /// The session and its background card holder, by stored id.
    pub fn background_by_stored(&self, stored: &str) -> Option<(SessionRef, Arc<Inflight>)> {
        let g = lock(&self.inner);
        let e = g.by_runtime.get(g.by_stored.get(stored)?)?;
        Some((e.session.clone(), e.background.clone()?))
    }

    /// The session registered under `stored`, WITHOUT registering it.
    pub fn session_by_stored(&self, stored: &str) -> Option<SessionRef> {
        let g = lock(&self.inner);
        g.by_runtime
            .get(g.by_stored.get(stored)?)
            .map(|e| e.session.clone())
    }

    pub fn len(&self) -> usize {
        lock(&self.inner).by_runtime.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The session registered under `stored`, registering it if needed
    /// (evicting the least-recently-used idle entry when full).
    pub fn ensure(&self, stored: &str) -> Result<SessionRef, RegistryError> {
        let mut g = lock(&self.inner);
        let tick = g.touch();
        if let Some(rt) = g.by_stored.get(stored).cloned() {
            if let Some(e) = g.by_runtime.get_mut(&rt) {
                e.last_used = tick;
                return Ok(e.session.clone());
            }
        }
        self.insert(&mut g, stored, tick, false)
    }

    /// Registers a new entry (evicting the least-recently-used entry that is
    /// neither running nor being deleted when full).
    fn insert(
        &self,
        g: &mut Inner,
        stored: &str,
        tick: u64,
        deleting: bool,
    ) -> Result<SessionRef, RegistryError> {
        if g.by_runtime.len() >= self.cap {
            let victim = g
                .by_runtime
                .iter()
                .filter(|(_, e)| e.evictable())
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else {
                return Err(RegistryError::Full);
            };
            if let Some(e) = g.by_runtime.remove(&victim) {
                g.by_stored.remove(&e.session.stored_id);
            }
        }
        let mut runtime_id = random_runtime_id();
        while g.by_runtime.contains_key(&runtime_id) {
            runtime_id = random_runtime_id();
        }
        let session = SessionRef {
            runtime_id: runtime_id.clone(),
            stored_id: stored.to_owned(),
            seq: Arc::new(AtomicU64::new(0)),
            sinks: Arc::default(),
        };
        g.by_stored.insert(stored.to_owned(), runtime_id.clone());
        g.by_runtime.insert(
            runtime_id,
            Entry {
                session: session.clone(),
                running: None,
                deleting,
                last_used: tick,
                holds: 0,
                background: None,
            },
        );
        Ok(session)
    }

    /// The session registered under this runtime id (marks it recently used).
    pub fn get_runtime(&self, runtime_id: &str) -> Option<SessionRef> {
        let mut g = lock(&self.inner);
        let tick = g.touch();
        let e = g.by_runtime.get_mut(runtime_id)?;
        e.last_used = tick;
        Some(e.session.clone())
    }

    /// Marks a turn as running for the session, or says why it cannot.
    /// `cancel` is what [`SessionRegistry::interrupt`] cancels and `user_text`
    /// seeds the in-flight state. The returned guard carries the
    /// [`RunningTurn`] (see [`RunGuard::turn`]) and clears the state when
    /// dropped, on EVERY exit path (completion, error, cancellation, panic,
    /// task abort).
    pub fn begin_turn(
        &self,
        runtime_id: &str,
        cancel: CancellationToken,
        user_text: String,
    ) -> Result<RunGuard, BeginError> {
        let mut g = lock(&self.inner);
        let tick = g.touch();
        g.next_run_id += 1;
        let run_id = g.next_run_id;
        let e = g
            .by_runtime
            .get_mut(runtime_id)
            .ok_or(BeginError::Unknown)?;
        if e.running.is_some() || e.deleting {
            return Err(BeginError::Busy);
        }
        e.last_used = tick;
        let turn = RunningTurn {
            cancel,
            inflight: Arc::new(Inflight::new(user_text)),
            started_at: now_secs_f64(),
            turn_id: random_turn_id(),
        };
        e.running = Some(Running {
            run_id,
            turn: turn.clone(),
        });
        Ok(RunGuard {
            inner: self.inner.clone(),
            runtime_id: runtime_id.to_owned(),
            run_id,
            turn,
            idle: self.idle.clone(),
        })
    }

    /// Prepares the deletion of a stored session: `Err(Busy)` when a turn runs
    /// for it, another delete is in progress, or the registry is full of
    /// running turns. Otherwise the session is marked `deleting` under the
    /// same lock (a never-registered id gets a tombstone entry), so no turn
    /// can start until the guard is dropped (deletion failed or the session
    /// did not exist: the flag is cleared, or the tombstone removed again) or
    /// [`DeleteGuard::commit`]ted (the session is gone: its idle entry and
    /// its sinks are removed).
    pub fn begin_delete(&self, stored: &str) -> Result<DeleteGuard, BeginError> {
        let mut g = lock(&self.inner);
        let tick = g.touch();
        let mut tombstone = false;
        let existing = g.by_stored.get(stored).cloned();
        match existing.and_then(|rt| g.by_runtime.get_mut(&rt)) {
            Some(e) => {
                if e.running.is_some() || e.deleting || e.holds > 0 {
                    return Err(BeginError::Busy);
                }
                e.deleting = true;
                e.last_used = tick;
            }
            None => {
                self.insert(&mut g, stored, tick, true)
                    .map_err(|_| BeginError::Busy)?;
                tombstone = true;
            }
        }
        Ok(DeleteGuard {
            inner: self.inner.clone(),
            yolo: self.yolo.clone(),
            stored: stored.to_owned(),
            tombstone,
            committed: false,
        })
    }

    /// Forgets the idle entry of a stored session (nothing if it is running
    /// or absent). Used when a runtime id turns out to name a deleted session.
    pub fn forget_idle(&self, stored: &str) {
        // Une session supprimée n'a plus de yolo, qu'elle ait ou non une entrée.
        self.set_yolo(stored, false);
        self.set_approval_override(stored, None);
        let mut g = lock(&self.inner);
        let Some(rt) = g.by_stored.get(stored).cloned() else {
            return;
        };
        if g.by_runtime.get(&rt).is_some_and(Entry::evictable) {
            g.by_runtime.remove(&rt);
            g.by_stored.remove(stored);
        }
    }

    /// Sends one session event to every sink attached to the session, stamped
    /// with the session's next `seq` (monotonic while the entry lives).
    /// Returns false when the session is not registered. With no sink the
    /// frame is dropped.
    pub fn broadcast(&self, runtime_id: &str, kind: &str, payload: Value) -> bool {
        match self.sinks_of(runtime_id) {
            Some(s) => {
                s.broadcast(kind, payload);
                true
            }
            None => false,
        }
    }

    /// Sends an already built frame (a global event: no `seq`) to the session's
    /// sinks.
    pub fn broadcast_frame(&self, runtime_id: &str, frame: &str) -> bool {
        match self.sinks_of(runtime_id) {
            Some(s) => {
                s.broadcast_frame(frame);
                true
            }
            None => false,
        }
    }

    /// The registered session, without marking it used.
    fn sinks_of(&self, runtime_id: &str) -> Option<SessionRef> {
        lock(&self.inner)
            .by_runtime
            .get(runtime_id)
            .map(|e| e.session.clone())
    }

    /// Attaches a connection to the session and reports the running turn, if
    /// any, atomically with respect to the turn's broadcasts: the returned
    /// in-flight text is exactly what was sent to the sinks before the
    /// attachment, and everything the turn sends later reaches `emitter`.
    /// The running state is read under the sink lock, so a turn reported as
    /// running has not yet sent its terminal (it follows the guard release).
    /// `None` when the session is not registered. Lock order: sinks, then
    /// registry (nothing takes them the other way round).
    pub fn attach(&self, runtime_id: &str, emitter: Emitter) -> Option<Attached> {
        let session = self.sinks_of(runtime_id)?;
        // The background cards are read under the sink lock too: a card is
        // either in this snapshot or sent to `emitter` later, never both.
        let ((running, started_at), background) = session.sinks.attach_with(emitter, || {
            let g = lock(&self.inner);
            let e = g.by_runtime.get(runtime_id);
            let running = e
                .and_then(|e| e.running.as_ref())
                .map(|r| (r.turn.inflight.snapshot(), r.turn.started_at))
                .unzip();
            let background = e
                .and_then(|e| e.background.as_ref())
                .map(|b| b.cards.open())
                .unwrap_or_default();
            (running, background)
        });
        Some(Attached {
            running,
            started_at,
            background,
        })
    }

    /// Cancels the running turn, if any; returns whether one was running.
    pub fn interrupt(&self, runtime_id: &str) -> bool {
        let g = lock(&self.inner);
        match g
            .by_runtime
            .get(runtime_id)
            .and_then(|e| e.running.as_ref())
        {
            Some(r) => {
                r.turn.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// The running turn of a session, by runtime id.
    pub fn running_turn(&self, runtime_id: &str) -> Option<RunningTurn> {
        let g = lock(&self.inner);
        g.by_runtime
            .get(runtime_id)
            .and_then(|e| e.running.as_ref())
            .map(|r| r.turn.clone())
    }

    /// The session and its running turn, by stored id (what the core knows).
    pub fn running_by_stored(&self, stored: &str) -> Option<(SessionRef, RunningTurn)> {
        let g = lock(&self.inner);
        let e = g.by_runtime.get(g.by_stored.get(stored)?)?;
        let r = e.running.as_ref()?;
        Some((e.session.clone(), r.turn.clone()))
    }

    /// Every running turn with its session (at most a few: turns are capped).
    pub fn running_turns(&self) -> Vec<(SessionRef, RunningTurn)> {
        lock(&self.inner)
            .by_runtime
            .values()
            .filter_map(|e| Some((e.session.clone(), e.running.as_ref()?.turn.clone())))
            .collect()
    }

    /// Unix time (seconds) at which the running turn started, if one runs.
    pub fn running_since(&self, runtime_id: &str) -> Option<f64> {
        let g = lock(&self.inner);
        g.by_runtime
            .get(runtime_id)
            .and_then(|e| e.running.as_ref())
            .map(|r| r.turn.started_at)
    }

    /// Drops every entry without a running turn (memory pressure). Evicted
    /// runtime ids are re-registered under a new id when their stored id is
    /// used again, so nothing durable is lost. Returns how many were dropped.
    pub fn evict_idle(&self) -> usize {
        let mut g = lock(&self.inner);
        let idle: Vec<String> = g
            .by_runtime
            .iter()
            .filter(|(_, e)| e.evictable())
            .map(|(k, _)| k.clone())
            .collect();
        for k in &idle {
            if let Some(e) = g.by_runtime.remove(k) {
                g.by_stored.remove(&e.session.stored_id);
            }
        }
        idle.len()
    }

    /// Number of sessions with a running turn.
    pub fn running_count(&self) -> usize {
        lock(&self.inner)
            .by_runtime
            .values()
            .filter(|e| e.running.is_some())
            .count()
    }
}

/// Clears a session's "turn running" state on drop.
#[must_use = "dropping the guard marks the session idle again"]
pub struct RunGuard {
    inner: Arc<Mutex<Inner>>,
    runtime_id: String,
    run_id: u64,
    turn: RunningTurn,
    idle: Arc<Notify>,
}

impl RunGuard {
    /// The turn this guard stands for.
    pub fn turn(&self) -> &RunningTurn {
        &self.turn
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        let mut g = lock(&self.inner);
        if let Some(e) = g.by_runtime.get_mut(&self.runtime_id) {
            if e.running.as_ref().is_some_and(|r| r.run_id == self.run_id) {
                e.running = None;
            }
        }
        drop(g);
        self.idle.notify_waiters();
    }
}

/// Keeps a session registered for background work; see
/// [`SessionRegistry::hold`].
#[must_use = "dropping the guard releases the session"]
pub struct HoldGuard {
    inner: Arc<Mutex<Inner>>,
    runtime_id: String,
    session: SessionRef,
}

impl HoldGuard {
    pub fn session(&self) -> &SessionRef {
        &self.session
    }
}

impl Drop for HoldGuard {
    fn drop(&mut self) {
        let mut g = lock(&self.inner);
        if let Some(e) = g.by_runtime.get_mut(&self.runtime_id) {
            e.holds = e.holds.saturating_sub(1);
            if e.holds == 0 {
                e.background = None;
            }
        }
    }
}

/// Holds a session against new turns while it is being deleted.
#[must_use = "dropping the guard lets turns start again"]
pub struct DeleteGuard {
    inner: Arc<Mutex<Inner>>,
    yolo: Arc<Mutex<HashSet<String>>>,
    stored: String,
    /// The entry was created by `begin_delete`: removed again unless committed.
    tombstone: bool,
    committed: bool,
}

impl DeleteGuard {
    /// The session is deleted: forgets its registry entry (and so its sinks).
    pub fn commit(mut self) {
        self.committed = true;
        // La session n'existe plus : son yolo non plus.
        self.yolo
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.stored);
        let mut g = lock(&self.inner);
        if let Some(rt) = g.by_stored.remove(&self.stored) {
            g.by_runtime.remove(&rt);
        }
    }
}

impl Drop for DeleteGuard {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut g = lock(&self.inner);
        if let Some(rt) = g.by_stored.get(&self.stored).cloned() {
            if self.tombstone {
                g.by_runtime.remove(&rt);
                g.by_stored.remove(&self.stored);
            } else if let Some(e) = g.by_runtime.get_mut(&rt) {
                e.deleting = false;
            }
        }
    }
}

#[cfg(test)]
mod delete_guard_tests {
    use super::*;

    #[test]
    fn delete_guard_blocks_turns_and_commit_forgets_the_entry() {
        let reg = SessionRegistry::new(4);
        let s = reg.ensure("stored-1").unwrap();
        let guard = reg.begin_delete("stored-1").unwrap();
        // no turn may start, and a second delete is refused
        assert_eq!(
            reg.begin_turn(&s.runtime_id, CancellationToken::new(), "x".into())
                .err(),
            Some(BeginError::Busy)
        );
        assert!(reg.begin_delete("stored-1").is_err());
        // a failed delete (guard dropped) lets turns start again
        drop(guard);
        let run = reg
            .begin_turn(&s.runtime_id, CancellationToken::new(), "x".into())
            .unwrap();
        // a running turn refuses the delete
        assert!(reg.begin_delete("stored-1").is_err());
        drop(run);
        // commit removes the entry
        reg.begin_delete("stored-1").unwrap().commit();
        assert!(reg.is_empty());
        assert!(reg.get_runtime(&s.runtime_id).is_none());
        // an unregistered id gets a tombstone entry, removed again at commit
        reg.begin_delete("never-seen").unwrap().commit();
        assert!(reg.is_empty());
    }

    #[test]
    fn begin_delete_on_unregistered_id_blocks_a_concurrent_turn() {
        let reg = SessionRegistry::new(4);
        let guard = reg.begin_delete("fresh").unwrap();
        // a concurrent resolve() registers (here: finds) the entry, but no
        // turn may start on it
        let s = reg.ensure("fresh").unwrap();
        assert_eq!(
            reg.begin_turn(&s.runtime_id, CancellationToken::new(), "x".into())
                .err(),
            Some(BeginError::Busy)
        );
        assert_eq!(reg.running_count(), 0);
        // dropped uncommitted: no tombstone remains, the id is usable again
        drop(guard);
        assert!(reg.is_empty());
        assert!(reg.get_runtime(&s.runtime_id).is_none());
        let s2 = reg.ensure("fresh").unwrap();
        let run = reg
            .begin_turn(&s2.runtime_id, CancellationToken::new(), "x".into())
            .unwrap();
        drop(run);
        // committed: the entry is gone too
        reg.evict_idle();
        reg.begin_delete("fresh").unwrap().commit();
        assert!(reg.is_empty());
    }

    #[test]
    fn deleting_entry_is_never_evicted_by_lru_or_evict_idle() {
        let reg = SessionRegistry::new(2);
        let guard = reg.begin_delete("doomed").unwrap();
        // the cap is 2: filling it and inserting more evicts other idle
        // entries, never the deleting one
        reg.ensure("a").unwrap();
        reg.ensure("b").unwrap();
        reg.ensure("c").unwrap();
        assert!(
            reg.begin_delete("doomed").is_err(),
            "flag kept: still deleting"
        );
        assert_eq!(reg.evict_idle(), 1);
        assert_eq!(reg.len(), 1);
        assert!(reg.begin_delete("doomed").is_err());
        // when everything left is deleting or running the registry is full
        let _g2 = reg.begin_delete("other").unwrap();
        assert_eq!(reg.ensure("x").err(), Some(RegistryError::Full));
        drop(guard);
        assert_eq!(reg.len(), 1);
    }
}
