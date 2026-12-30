//! Ce que les sous-agents renvoient à l'éditeur. Le processus sert plusieurs conversations : chaque
//! rapport va à la sienne, qui le lit dans son tour (comme le terminal, voir [`crate::chat::Chat::turn`]),
//! et l'avancement d'une dispersion (mode Matrix) s'affiche comme un appel d'outil qui se met à jour.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use neo_server::methods::SessionLayer;
use neo_server::subagents::LocalEvent;
use neo_store::SessionId;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::client::{lock, Client};
use super::content::text;
use crate::chat::append;

/// Les conversations ouvertes, et leurs dispersions en cours.
#[derive(Default)]
pub(super) struct Subagents {
    routes: Mutex<HashMap<String, mpsc::UnboundedSender<LocalEvent>>>,
    runs: Mutex<HashMap<String, HashSet<String>>>,
}

impl Subagents {
    /// Reçoit désormais les rapports et l'avancement, à la place de tours lancés par le serveur.
    pub(super) fn attach(self: &Arc<Self>, layer: &SessionLayer, client: Arc<Client>) {
        let store = layer.store.clone();
        let here = tokio::runtime::Handle::current();
        let all = self.clone();
        layer.set_local(Box::new(move |event| {
            match event {
                LocalEvent::Run { parent, run } => {
                    if let Some(update) = all.progress(&parent, &run) {
                        client.update(&parent, update);
                    }
                }
                LocalEvent::Report { parent, text, of } => {
                    let to = lock(&all.routes).get(&parent).cloned();
                    let report = LocalEvent::Report { parent, text, of };
                    let unread = match to {
                        Some(to) => to.send(report).err().map(|e| e.0),
                        None => Some(report),
                    };
                    // Une conversation fermée : elle lira le rapport quand on la rouvrira.
                    if let Some(LocalEvent::Report { parent, text, .. }) = unread {
                        let store = store.clone();
                        here.spawn(async move {
                            let _ = append(&store, &SessionId(parent), text, true).await;
                        });
                    }
                }
            }
            true
        }));
    }

    /// Les rapports d'une conversation qui s'ouvre.
    pub(super) fn open(&self, session: &str) -> mpsc::UnboundedReceiver<LocalEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        lock(&self.routes).insert(session.to_owned(), tx);
        rx
    }

    pub(super) fn close(&self, session: &str) {
        lock(&self.routes).remove(session);
    }

    /// Une dispersion de la conversation est-elle affichée en cours ?
    pub(super) fn running(&self, session: &str) -> bool {
        lock(&self.runs).contains_key(session)
    }

    /// L'état d'une dispersion en mise à jour `session/update`.
    fn progress(&self, session: &str, run: &Value) -> Option<Value> {
        let id = run["run_id"].as_str()?;
        let seen = crate::fan::Run::read(run);
        let mut runs = lock(&self.runs);
        let known = runs.get(session).is_some_and(|r| r.contains(id));
        let over = seen.over();
        // L'état final d'une dispersion déjà close n'ouvre pas une carte.
        if over && !known {
            return None;
        }
        if over {
            if let Some(r) = runs.get_mut(session) {
                r.remove(id);
                if r.is_empty() {
                    runs.remove(session);
                }
            }
        } else {
            runs.entry(session.to_owned())
                .or_default()
                .insert(id.to_owned());
        }
        let status = match run["status"].as_str() {
            _ if !over => "in_progress",
            Some("completed") => "completed",
            _ => "failed",
        };
        let mut update = json!({
            "sessionUpdate": if known { "tool_call_update" } else { "tool_call" },
            "toolCallId": format!("matrix-{id}"),
            "status": status,
            "content": [{"type": "content", "content": text(&seen.lines().join("\n"))}],
            "_meta": {"neo": {"fanOut": brief(run)}}
        });
        if !known {
            update["title"] = json!(format!("{}: {}", neo_core::fan_out::NAME, seen.title));
            update["kind"] = json!("other");
        }
        Some(update)
    }
}

/// De quoi dessiner la dispersion : les phases et l'état de chaque agent.
fn brief(run: &Value) -> Value {
    let phases: Vec<Value> = run["phases"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let agents: Vec<&Value> = p["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| &a["status"])
                .collect();
            json!({"name": p["name"], "agents": agents})
        })
        .collect();
    json!({
        "title": run["title"], "status": run["status"], "seconds": run["seconds"],
        "tokens": run["input_tokens"].as_u64().unwrap_or(0) + run["output_tokens"].as_u64().unwrap_or(0),
        "phases": phases
    })
}
