//! Questions posées à un client distant (un script en `--input-format stream-json`, un éditeur en
//! ACP) : chaque question reçoit un identifiant, la réponse arrive plus tard sur le même canal.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::oneshot;

#[derive(Default)]
pub struct Pending {
    map: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    next: AtomicU64,
}

/// Plus de questions en attente à la fois (une réponse jamais reçue ne fait pas fuir la mémoire).
const MAX_PENDING: usize = 64;

impl Pending {
    /// Ouvre une question : son identifiant (`<prefix>1`, `<prefix>2`…) et l'attente de la réponse.
    /// `None` : trop de questions déjà ouvertes.
    pub fn open(&self, prefix: &str) -> Option<(String, oneshot::Receiver<Value>)> {
        let mut g = self.map.lock().unwrap_or_else(|p| p.into_inner());
        if g.len() >= MAX_PENDING {
            return None;
        }
        let id = format!("{prefix}{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
        let (tx, rx) = oneshot::channel();
        g.insert(id.clone(), tx);
        Some((id, rx))
    }

    /// Livre la réponse de la question `id`. `false` : question inconnue (ou déjà fermée).
    pub fn resolve(&self, id: &str, answer: Value) -> bool {
        let tx = self
            .map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        tx.is_some_and(|tx| tx.send(answer).is_ok())
    }

    /// Abandonne la question (délai, annulation) : sa réponse tardive sera ignorée.
    pub fn close(&self, id: &str) {
        self.map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_answer_reaches_its_question_once() {
        let p = Pending::default();
        let (a, ra) = p.open("a").unwrap();
        let (b, _rb) = p.open("a").unwrap();
        assert_ne!(a, b);
        assert!(p.resolve(&a, Value::from("yes")));
        assert_eq!(ra.await.unwrap(), Value::from("yes"));
        assert!(!p.resolve(&a, Value::Null), "already answered");
        p.close(&b);
        assert!(!p.resolve(&b, Value::Null), "closed");
    }

    #[test]
    fn open_questions_are_bounded() {
        let p = Pending::default();
        let kept: Vec<_> = (0..MAX_PENDING).map(|_| p.open("q").unwrap()).collect();
        assert!(p.open("q").is_none());
        drop(kept);
    }
}
