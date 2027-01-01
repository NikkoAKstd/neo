//! File d'attente des `prompt.submit {queued: true}` envoyés pendant qu'un tour tourne.
//!
//! Comme le serveur de référence en mode « legacy » (`session_auto_continue.py`,
//! `_handle_busy_submit`) : un seul emplacement par session. Un message mis en file pendant qu'un
//! autre attend s'y ajoute (`\n\n`) ; la réponse est `{status: "queued"}`, sans `admission_id`
//! (hermex fait la même fusion de son côté). Quand la session est libre, UN tour démarre avec le
//! texte de l'emplacement.
//!
//! Écarts assumés :
//! - La file est **en mémoire** : un redémarrage du serveur perd les messages en attente.
//! - Le message n'est enregistré dans la conversation qu'au démarrage de son tour (upstream
//!   l'enregistre dès l'acceptation).
//! - `session.interrupt`, `session.close` et la suppression de la session vident la file.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use neo_store::MAX_MESSAGE_BYTES;

use super::prompt::{start_turn_without_client, Background};
use super::SessionLayer;
use crate::tracing::Why;

/// Séparateur entre deux messages mis en file pour le même tour.
const JOIN: &str = "\n\n";

/// Attente maximale entre deux essais quand un signal de fin de tour est manqué.
const RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// Too much text already waits in this conversation.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Full;

#[derive(Debug, Default)]
struct Slot {
    /// Texte en attente ; `None` : la tâche d'écoulement va se terminer.
    text: Option<String>,
    hidden: bool,
    /// Text already accepted that does not fit in `text`: played next, as a turn of its own.
    later: Option<String>,
    /// Size of the text the task has taken and may put back ([`PromptQueue::restore`]).
    taken: usize,
}

/// Les messages en attente, par session stockée. Une entrée existe tant qu'une tâche d'écoulement
/// tourne pour la session.
#[derive(Debug, Default)]
pub struct PromptQueue {
    slots: Mutex<HashMap<String, Slot>>,
}

impl PromptQueue {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Le texte en attente de la session, s'il y en a un.
    pub fn pending(&self, stored: &str) -> Option<String> {
        self.lock().get(stored).and_then(|s| s.text.clone())
    }

    /// Ajoute `text` à l'emplacement de la session. `true` : il faut lancer la tâche d'écoulement
    /// (aucune ne tourne pour cette session). [`Full`] : le tour qui jouera ces messages dépasserait la taille
    /// d'un message ; rien n'est ajouté.
    fn push(&self, stored: &str, text: &str, hidden: bool) -> Result<bool, Full> {
        let mut g = self.lock();
        Ok(match g.get_mut(stored) {
            Some(slot) => {
                let held = |n: usize| if n == 0 { 0 } else { n + JOIN.len() };
                let waiting = slot.text.as_ref().map_or(0, String::len);
                if held(slot.taken) + held(waiting) + text.len() > MAX_MESSAGE_BYTES {
                    return Err(Full);
                }
                match slot.text.as_mut() {
                    Some(t) => {
                        t.push_str(JOIN);
                        t.push_str(text);
                    }
                    None => {
                        slot.text = Some(text.to_owned());
                        slot.hidden = hidden;
                    }
                }
                false
            }
            None => {
                g.insert(
                    stored.to_owned(),
                    Slot {
                        text: Some(text.to_owned()),
                        hidden,
                        ..Slot::default()
                    },
                );
                true
            }
        })
    }

    /// Like [`PromptQueue::push`], for a text the user was already told is accepted: never refused. Its size is bounded
    /// where it was accepted (`neo_core::ephemeral`: 8 messages of 16 KiB per turn).
    fn push_accepted(&self, stored: &str, text: &str) -> bool {
        self.push(stored, text, false).unwrap_or_else(|Full| {
            let mut g = self.lock();
            // The task may have taken the text, or ended, since the refusal.
            let ended = !g.contains_key(stored);
            let slot = g.entry(stored.to_owned()).or_default();
            if slot.text.is_none() {
                slot.text = Some(text.to_owned());
                slot.hidden = false;
                return ended;
            }
            slot.later = Some(match slot.later.take() {
                Some(l) => format!("{l}{JOIN}{text}"),
                None => text.to_owned(),
            });
            false
        })
    }

    /// Prend le texte à jouer. Sans texte, l'entrée disparaît (la tâche se termine) : un `push`
    /// ultérieur en lancera une nouvelle.
    fn take(&self, stored: &str) -> Option<(String, bool)> {
        let mut g = self.lock();
        let slot = g.get_mut(stored)?;
        match slot.text.take() {
            Some(t) => {
                slot.taken = t.len();
                slot.text = slot.later.take();
                Some((t, slot.hidden))
            }
            None => {
                g.remove(stored);
                None
            }
        }
    }

    /// Remet un texte non joué EN TÊTE (ce qui a été ajouté entre-temps le suit).
    fn restore(&self, stored: &str, text: String, hidden: bool) {
        let mut g = self.lock();
        let slot = g.entry(stored.to_owned()).or_default();
        slot.taken = 0;
        slot.text = Some(match slot.text.take() {
            Some(next) if text.len() + JOIN.len() + next.len() > MAX_MESSAGE_BYTES => {
                slot.later = Some(match slot.later.take() {
                    Some(l) => format!("{next}{JOIN}{l}"),
                    None => next,
                });
                text
            }
            Some(next) => format!("{text}{JOIN}{next}"),
            None => text,
        });
        slot.hidden = hidden;
    }

    /// Oublie la session : plus de texte, plus de tâche attendue.
    fn forget(&self, stored: &str) {
        self.lock().remove(stored);
    }

    /// Vide l'emplacement (interruption, fermeture, suppression). La tâche d'écoulement, si elle
    /// tourne, trouve l'emplacement vide et se termine.
    pub fn clear(&self, stored: &str) {
        if let Some(slot) = self.lock().get_mut(stored) {
            slot.text = None;
            slot.later = None;
            slot.taken = 0;
        }
    }
}

/// Met `text` en file pour la session et lance la tâche d'écoulement si besoin.
pub(super) fn enqueue(
    layer: &Arc<SessionLayer>,
    stored: &str,
    text: &str,
    hidden: bool,
) -> Result<(), Full> {
    if layer.prompt_queue.push(stored, text, hidden)? {
        let layer = layer.clone();
        let stored = stored.to_owned();
        tokio::spawn(drain(layer, stored));
    }
    Ok(())
}

/// [`enqueue`] for a text already accepted (a correction the turn ended too soon to read).
pub(super) fn enqueue_accepted(layer: &Arc<SessionLayer>, stored: &str, text: &str) {
    if layer.prompt_queue.push_accepted(stored, text) {
        tokio::spawn(drain(layer.clone(), stored.to_owned()));
    }
}

/// Joue le texte en attente dès que la session est libre.
async fn drain(layer: Arc<SessionLayer>, stored: String) {
    let idle = layer.registry.idle_signal();
    let shutdown = layer.supervisor.turn_token();
    loop {
        let notified = idle.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if shutdown.is_cancelled() {
            layer.prompt_queue.forget(&stored);
            return;
        }
        let Some((text, hidden)) = layer.prompt_queue.take(&stored) else {
            return;
        };
        // A restart waits: the text is kept for after it, not started now.
        if let Some(m) = layer.maintenance.get().filter(|m| m.draining()) {
            let login = layer.queued_login(&stored);
            if m.hold(crate::maintenance::Held {
                session: stored.clone(),
                text: text.clone(),
                hidden,
                login,
            }) {
                continue;
            }
        }
        layer.play_queued_actor(&stored);
        match start_turn_without_client(&layer, &stored, &text, hidden, None, Why::of("queued"))
            .await
        {
            // Le tour suivant (ou la fin) se décide à l'itération suivante.
            Background::Started => {}
            Background::Gone => {
                layer.log.warn(&format!(
                    "queued prompt dropped session={stored} (session gone)"
                ));
                layer.prompt_queue.forget(&stored);
                return;
            }
            Background::Busy => {
                layer.prompt_queue.restore(&stored, text, hidden);
                tokio::select! {
                    _ = &mut notified => {}
                    _ = tokio::time::sleep(RETRY) => {}
                    _ = shutdown.cancelled() => {
                        layer.prompt_queue.forget(&stored);
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_join_in_one_slot_and_only_the_first_starts_a_task() {
        let q = PromptQueue::default();
        assert_eq!(
            q.push("s", "one", false),
            Ok(true),
            "first push starts the drain task"
        );
        assert_eq!(q.push("s", "two", false), Ok(false));
        assert_eq!(q.pending("s").as_deref(), Some("one\n\ntwo"));
        assert_eq!(q.take("s"), Some(("one\n\ntwo".to_owned(), false)));
        assert_eq!(q.pending("s"), None);
        // Slot present but empty: the task is still alive, a push does not start a second one.
        assert_eq!(q.push("s", "three", false), Ok(false));
        assert_eq!(q.take("s"), Some(("three".to_owned(), false)));
        assert_eq!(q.take("s"), None, "empty slot ends the task");
        assert_eq!(
            q.push("s", "four", false),
            Ok(true),
            "after that a push starts a new task"
        );
    }

    #[test]
    fn restore_keeps_the_unplayed_text_first() {
        let q = PromptQueue::default();
        assert_eq!(q.push("s", "one", false), Ok(true));
        let (text, hidden) = q.take("s").unwrap();
        assert_eq!(q.push("s", "two", false), Ok(false));
        q.restore("s", text, hidden);
        assert_eq!(q.pending("s").as_deref(), Some("one\n\ntwo"));
    }

    #[test]
    fn clear_drops_the_text_and_forget_drops_the_slot() {
        let q = PromptQueue::default();
        q.push("s", "one", false).unwrap();
        q.clear("s");
        assert_eq!(q.pending("s"), None);
        assert_eq!(q.take("s"), None);
        q.push("s", "two", false).unwrap();
        q.forget("s");
        assert_eq!(q.push("s", "three", false), Ok(true));
    }

    #[test]
    fn a_text_already_accepted_is_never_lost() {
        let q = PromptQueue::default();
        let full = "x".repeat(MAX_MESSAGE_BYTES);
        q.push("s", &full, false).unwrap();
        assert!(!q.push_accepted("s", "a correction"));
        let (text, hidden) = q.take("s").unwrap();
        assert_eq!(text, full);
        // Put back because the conversation is busy: still in order, still two turns.
        q.restore("s", text, hidden);
        assert_eq!(q.take("s"), Some((full, false)));
        assert_eq!(q.take("s"), Some(("a correction".to_owned(), false)));
        assert_eq!(q.take("s"), None);
    }

    #[test]
    fn what_waits_never_exceeds_one_message() {
        let q = PromptQueue::default();
        let half = "x".repeat(MAX_MESSAGE_BYTES / 2);
        assert_eq!(q.push("s", &half, false), Ok(true));
        assert_eq!(q.push("s", &half, false), Err(Full));
        assert_eq!(q.push("s", "small", false), Ok(false));
        // What the task holds counts too: it comes back when the conversation is still busy.
        let (text, hidden) = q.take("s").unwrap();
        assert_eq!(q.push("s", &half, false), Err(Full));
        q.restore("s", text, hidden);
        // Once played, there is room again.
        q.take("s").unwrap();
        assert_eq!(q.take("s"), None);
        assert_eq!(q.push("s", &half, false), Ok(true));
    }
}
