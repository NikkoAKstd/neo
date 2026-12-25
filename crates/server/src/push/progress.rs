//! Progression d'une session pour la Live Activity, avec regroupement par cinq secondes.
//!
//! Un changement d'état (`running` / `waiting` / `done` / `failed`) produit toujours un événement
//! tout de suite. Les débuts et fins d'outil d'un même état sont retenus : une session n'émet au plus
//! qu'un événement courant toutes les [`HOLD_SECONDS`] ; l'appelant envoie ce qui est retenu avec
//! [`ProgressCoalescer::due`] quand [`ProgressCoalescer::flush_delay`] dit qu'une attente est finie.
//!
//! Le relais répond `no_activity` quand aucun téléphone n'affiche de Live Activity pour la session :
//! l'appelant le signale avec [`ProgressCoalescer::unwatched`], ce qui (après [`GRACE_SECONDS`] de
//! tour) retient les mises à jour courantes pendant [`QUIET_SECONDS`]. La première qui part ensuite
//! sonde à nouveau ; toute autre réponse rappelle [`ProgressCoalescer::watched`] et rétablit le rythme.
//! Pur : l'heure vient de l'appelant.

use std::collections::HashMap;

pub const HOLD_SECONDS: f64 = 5.0;
/// Le téléphone enregistre son activité autour du premier événement du tour : les premières réponses
/// peuvent la précéder.
pub const GRACE_SECONDS: f64 = 30.0;
pub const QUIET_SECONDS: f64 = 60.0;
pub const MAX_SESSIONS: usize = 512;
/// Une session muette depuis aussi longtemps est oubliée (la date de péremption de l'activité).
pub const STALE_SECONDS: f64 = 15.0 * 60.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub session_id: String,
    pub status: &'static str,
    pub tool: Option<String>,
    pub tool_calls: u64,
    pub started_at: f64,
}

#[derive(Debug)]
struct Session {
    status: &'static str,
    tool: Option<String>,
    tool_calls: u64,
    started_at: f64,
    last_emit: f64,
    pending: bool,
    quiet_until: f64,
    /// Ordre d'arrivée : l'éviction retire les plus anciennes.
    seq: u64,
}

impl Session {
    fn new(started_at: f64, seq: u64) -> Session {
        Session {
            status: "running",
            tool: None,
            tool_calls: 0,
            started_at,
            last_emit: f64::NEG_INFINITY,
            pending: false,
            quiet_until: f64::NEG_INFINITY,
            seq,
        }
    }

    fn holding(&self, now: f64) -> bool {
        now - self.last_emit < HOLD_SECONDS || now < self.quiet_until
    }
}

#[derive(Debug, Default)]
pub struct ProgressCoalescer {
    sessions: HashMap<String, Session>,
    seq: u64,
}

impl ProgressCoalescer {
    fn snapshot(id: &str, s: &mut Session, now: f64) -> Snapshot {
        s.last_emit = now;
        s.pending = false;
        Snapshot {
            session_id: id.to_owned(),
            status: s.status,
            tool: s.tool.clone(),
            tool_calls: s.tool_calls,
            started_at: s.started_at,
        }
    }

    /// Oublie les sessions périmées, puis les plus anciennes au-delà du plafond : des agents qui
    /// n'atteignent jamais la fin du tour s'accumuleraient sans fin.
    fn evict(&mut self, now: f64) {
        self.sessions
            .retain(|_, s| now - s.last_emit.max(s.started_at) < STALE_SECONDS);
        while self.sessions.len() >= MAX_SESSIONS {
            let Some(oldest) = self
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.sessions.remove(&oldest);
        }
    }

    fn update(
        &mut self,
        id: &str,
        now: f64,
        status: Option<&'static str>,
        tool: Option<String>,
        count_call: bool,
    ) -> Option<Snapshot> {
        let changed = if !self.sessions.contains_key(id) {
            self.evict(now);
            self.seq += 1;
            self.sessions
                .insert(id.to_owned(), Session::new(now, self.seq));
            true
        } else {
            let s = &self.sessions[id];
            status.is_some_and(|st| st != s.status)
        };
        let s = self.sessions.get_mut(id)?;
        if let Some(st) = status {
            s.status = st;
        }
        s.tool = tool;
        if count_call {
            s.tool_calls += 1;
        }
        if changed || !s.holding(now) {
            return Some(Self::snapshot(id, s, now));
        }
        s.pending = true;
        None
    }

    pub fn turn_started(&mut self, id: &str, now: f64) -> Option<Snapshot> {
        let fresh = self
            .sessions
            .get(id)
            .is_none_or(|s| matches!(s.status, "done" | "failed"));
        if fresh {
            self.evict(now);
            self.seq += 1;
            let mut s = Session::new(now, self.seq);
            let snap = Self::snapshot(id, &mut s, now);
            self.sessions.insert(id.to_owned(), s);
            return Some(snap);
        }
        self.update(id, now, Some("running"), None, false)
    }

    pub fn tool_started(&mut self, id: &str, tool: &str, now: f64) -> Option<Snapshot> {
        self.update(id, now, Some("running"), Some(tool.to_owned()), true)
    }

    #[cfg(test)]
    pub fn tool_finished(&mut self, id: &str, now: f64) -> Option<Snapshot> {
        self.update(id, now, None, None, false)
    }

    pub fn waiting(&mut self, id: &str, now: f64) -> Option<Snapshot> {
        self.update(id, now, Some("waiting"), None, false)
    }

    pub fn resumed(&mut self, id: &str, now: f64) -> Option<Snapshot> {
        self.update(id, now, Some("running"), None, false)
    }

    pub fn turn_ended(&mut self, id: &str, now: f64, failed: bool) -> Option<Snapshot> {
        if !self.sessions.contains_key(id) {
            return None;
        }
        let snap = self.update(
            id,
            now,
            Some(if failed { "failed" } else { "done" }),
            None,
            false,
        );
        self.sessions.remove(id);
        snap
    }

    /// Le relais n'a trouvé aucune Live Activity : ses mises à jour courantes se taisent, sauf dans
    /// la période de grâce du tour. Une session dont le tour est fini est ignorée.
    pub fn unwatched(&mut self, id: &str, now: f64) {
        if let Some(s) = self.sessions.get_mut(id) {
            if now - s.started_at >= GRACE_SECONDS {
                s.quiet_until = now + QUIET_SECONDS;
            }
        }
    }

    /// Un téléphone affiche une Live Activity pour la session : retour au rythme normal.
    pub fn watched(&mut self, id: &str) {
        if let Some(s) = self.sessions.get_mut(id) {
            s.quiet_until = f64::NEG_INFINITY;
        }
    }

    /// Les mises à jour retenues dont l'attente (et le silence) est passée.
    pub fn due(&mut self, now: f64) -> Vec<Snapshot> {
        self.evict(now);
        let mut out = Vec::new();
        for (id, s) in &mut self.sessions {
            if s.pending && !s.holding(now) {
                out.push(Self::snapshot(id, s, now));
            }
        }
        out
    }

    /// Secondes avant la fin de l'attente de la plus proche mise à jour retenue, `None` sans rien.
    pub fn flush_delay(&self, now: f64) -> Option<f64> {
        self.sessions
            .values()
            .filter(|s| s.pending)
            .map(|s| (HOLD_SECONDS - (now - s.last_emit)).max(s.quiet_until - now))
            .reduce(f64::min)
            .map(|d| d.max(0.0))
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.sessions.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_changes_always_emit_and_routine_updates_coalesce() {
        let mut c = ProgressCoalescer::default();
        assert_eq!(c.turn_started("s", 0.0).unwrap().status, "running");
        assert!(c.tool_started("s", "terminal", 1.0).is_none());
        assert!(c.tool_finished("s", 2.0).is_none());
        assert!(c.tool_started("s", "read_file", 3.0).is_none());
        assert!(c.tool_finished("s", 4.0).is_none());
        assert_eq!(c.flush_delay(4.0), Some(1.0), "due when the hold ends");
        assert!(c.due(4.9).is_empty());
        let flushed = c.due(5.0);
        assert_eq!(flushed.len(), 1);
        assert_eq!((flushed[0].tool_calls, flushed[0].tool.clone()), (2, None));
        assert_eq!(c.flush_delay(5.0), None);
        // A status change inside the next hold goes out at once.
        assert_eq!(c.waiting("s", 6.0).unwrap().status, "waiting");
        assert_eq!(c.resumed("s", 7.0).unwrap().status, "running");
    }

    #[test]
    fn the_end_of_a_turn_emits_and_forgets_the_session() {
        let mut c = ProgressCoalescer::default();
        c.turn_started("s", 0.0);
        c.tool_started("s", "read_file", 0.1);
        let ended = c.turn_ended("s", 0.2, true).unwrap();
        assert_eq!((ended.status, ended.tool_calls), ("failed", 1));
        assert!(c.turn_ended("s", 0.3, false).is_none());
        assert!(c.due(5.0).is_empty());
    }

    #[test]
    fn sessions_are_independent() {
        let mut c = ProgressCoalescer::default();
        c.turn_started("a", 0.0);
        assert_eq!(c.turn_started("b", 0.1).unwrap().session_id, "b");
        assert!(c.tool_started("a", "terminal", 0.2).is_none());
        assert_eq!(c.turn_ended("b", 0.3, false).unwrap().session_id, "b");
        let due = c.due(5.0);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].session_id, "a");
    }

    #[test]
    fn sessions_that_never_end_are_bounded_and_stale_ones_forgotten() {
        let mut c = ProgressCoalescer::default();
        for i in 0..(MAX_SESSIONS + 100) {
            c.tool_started(&format!("s{i}"), "terminal", i as f64 * 0.001);
        }
        assert!(c.len() <= MAX_SESSIONS);
        assert!(!c.sessions.contains_key("s0"), "the oldest went first");
        c.due(1.0 + STALE_SECONDS + 10.0);
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn an_unwatched_answer_inside_the_grace_period_is_ignored() {
        let mut c = ProgressCoalescer::default();
        c.turn_started("s", 0.0);
        c.unwatched("s", GRACE_SECONDS - 1.0);
        assert!(c.tool_started("s", "terminal", GRACE_SECONDS).is_some());
    }

    #[test]
    fn an_unwatched_session_goes_quiet_and_a_watched_answer_restores_the_cadence() {
        let mut c = ProgressCoalescer::default();
        c.turn_started("s", 0.0);
        c.unwatched("s", GRACE_SECONDS + 1.0);
        let t = GRACE_SECONDS + 10.0;
        assert!(c.tool_started("s", "terminal", t).is_none());
        let wait = c.flush_delay(t).unwrap();
        assert!(
            wait > HOLD_SECONDS,
            "held for the quiet window, not five seconds: {wait}"
        );
        // A status change still goes through while quiet.
        assert_eq!(c.waiting("s", t + 1.0).unwrap().status, "waiting");
        c.watched("s");
        assert!(
            c.tool_started("s", "read_file", t + 7.0).is_some(),
            "cadence restored"
        );
    }

    #[test]
    fn a_new_turn_after_the_last_one_ended_starts_fresh() {
        let mut c = ProgressCoalescer::default();
        c.turn_started("s", 0.0);
        c.tool_started("s", "terminal", 0.1);
        c.turn_ended("s", 0.2, false);
        let again = c.turn_started("s", 1.0).unwrap();
        assert_eq!((again.tool_calls, again.started_at), (0, 1.0));
    }
}
