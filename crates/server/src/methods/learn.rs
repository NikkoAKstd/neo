//! `session.learn {session_id?}` : la personne demande la relecture de la conversation ouverte,
//! maintenant : ce qui vaut d'être retenu va dans la mémoire (`memory`), ce qui est une procédure
//! réutilisable devient un skill (`skill_create`). Même mécanique, mêmes garde-fous que les
//! relectures automatiques (`skill_review`), mais sans attendre le seuil ; la réponse dit ce qui a
//! été écrit.
//!
//! Réponse : `{skills_created, skills_changed, remembered: [..], skills: [{name, description}],
//! notes: [..]}` ; `notes` porte les raisons d'une relecture qui n'a pas eu lieu.

use std::sync::Arc;

use neo_protocol::RpcError;
use serde_json::{json, Value};

use super::{params_object, SessionLayer};
use crate::ws::Ctx;

pub(super) async fn learn(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    learn_stored(&layer, &s.stored_id).await
}

/// Reads a stored session again for what is worth keeping.
pub(super) async fn learn_stored(layer: &SessionLayer, stored: &str) -> Result<Value, RpcError> {
    let mut out = json!({
        "skills_created": 0, "skills_changed": 0,
        "remembered": [], "skills": [], "notes": [],
    });
    let (Some(skills), Some(memory)) = (
        layer.skill_review.get().cloned(),
        layer.memory_review.get().cloned(),
    ) else {
        return Err(RpcError::new(5032, "the review is not available"));
    };
    for (label, r) in [("memory", memory), ("skills", skills)] {
        match r.run_now(stored).await {
            Ok(o) => {
                out["skills_created"] =
                    json!(out["skills_created"].as_u64().unwrap_or(0) + o.created as u64);
                if label == "skills" {
                    out["skills_changed"] = json!(o.changed);
                }
                if let Some(a) = out["remembered"].as_array_mut() {
                    a.extend(o.remembered.iter().map(|n| json!(n)));
                }
                if let Some(a) = out["skills"].as_array_mut() {
                    a.extend(
                        o.made
                            .iter()
                            .map(|(n, d)| json!({"name": n, "description": d})),
                    );
                }
            }
            Err(why) => {
                if let Some(a) = out["notes"].as_array_mut() {
                    a.push(json!(format!("{label}: {why}")));
                }
            }
        }
    }
    Ok(out)
}
