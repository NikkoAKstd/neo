//! Bifurcation avec les fichiers : `session.branch` (et la route REST `branch`) avec
//! `workspace: true` donne à la copie SON espace de travail, tel qu'il était au message où l'on
//! bifurque (docs/fr/contributing/notes/session-forking.md).
//!
//! La copie est un espace PARTAGÉ `fork-<session>` dont le profil est propriétaire (le routage, les
//! quotas et les droits des espaces partagés servent tels quels) ; la session copiée y est liée
//! (`session_workspace`). Le démon copie les fichiers de l'espace d'origine et remet dans leur
//! état d'alors ceux que les outils de fichiers ont écrits depuis (instantanés avant écriture, donc
//! `tools.checkpoints.enabled`). Un fichier changé depuis par une commande n'a pas d'instantané :
//! il est copié tel quel et nommé dans `uncertain`.
//!
//! Jamais une erreur : l'historique est déjà copié ; si les fichiers ne peuvent pas l'être, la
//! réponse dit `not_forked` et pourquoi, et la copie garde l'espace d'origine (`same_files`).
//!
//! Un dossier de l'hôte n'est jamais copié : quand la conversation y travaille, `host_folder` le dit.

use neo_store::SessionRecord;
use neo_tools::client::shared_workspace_key;
use neo_tools::daemon::files::WORKSPACE_FORK;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::SessionLayer;

/// Durée maximale de la copie des fichiers.
const FORK_TIMEOUT_S: u64 = 120;

/// Rien n'est copié : la copie travaille sur les fichiers de l'original.
fn not_forked(reason: &str) -> Value {
    json!({"status": "not_forked", "reason": reason, "same_files": true})
}

/// Rien n'est copié, et il n'y a pas de fichiers en commun pour autant.
fn no_files(reason: &str) -> Value {
    json!({"status": "not_forked", "reason": reason, "same_files": false})
}

/// Nom de l'espace de la copie : `fork-` et le début de son identifiant (a-z, 0-9, `_`, `-`).
fn workspace_name(child: &SessionRecord) -> String {
    let id: String = child
        .id
        .0
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    format!("fork-{id}")
}

/// Copie l'espace de travail de `parent` pour `child`. `before_ms` : l'instant du message où l'on
/// bifurque (`None` : l'état actuel). Le résultat va dans la réponse, sous `workspace`.
pub(super) async fn fork_workspace(
    layer: &SessionLayer,
    parent: &str,
    child: &SessionRecord,
    before_ms: Option<i64>,
) -> Value {
    let Some(tools) = layer.tools.clone() else {
        return no_files("the tools are off");
    };
    if matches!(layer.store.code_session(parent).await, Ok(Some(_))) {
        return no_files("the copy of a code session starts from what was pushed on its branch");
    }
    let route = match tools.route_of(parent).await {
        Ok(r) => r,
        Err(_) => return not_forked("the workspace of the session is unknown"),
    };
    // Un espace d'un autre profil vit dans le démon d'un autre : pas de copie entre démons.
    if route.readonly || route.daemon != child.profile {
        return not_forked("the workspace belongs to another profile or is read-only");
    }
    let name = workspace_name(child);
    if let Err(e) = layer.store.create_shared(&child.profile, &name).await {
        return not_forked(&format!("cannot create the workspace: {e}"));
    }
    let mut args = json!({"to": shared_workspace_key(&name)});
    if let Some(ms) = before_ms {
        args["before"] = json!(u64::try_from(ms / 1000).unwrap_or(0));
    }
    let (tx, _rx) = mpsc::channel(1);
    let done = tools
        .exec(
            parent,
            &format!("fork-{}", child.id.0),
            WORKSPACE_FORK,
            args,
            Limits {
                timeout_s: FORK_TIMEOUT_S,
                max_output: 64 * 1024,
            },
            tx,
        )
        .await;
    let (report, why) = match done {
        Ok(o) => (
            serde_json::from_str::<Value>(&o.content).ok(),
            String::new(),
        ),
        Err(e) => (None, e.to_string()),
    };
    let linked = match &report {
        Some(_) => layer
            .store
            .set_session_workspace(&child.id.0, Some(&name))
            .await
            .is_ok(),
        None => false,
    };
    if !linked {
        // Nothing half-made is left behind.
        let _ = layer.store.delete_shared(&child.profile, &name).await;
        let _ = tools
            .workspace_drop_on(&child.profile, &shared_workspace_key(&name))
            .await;
        return not_forked(&if why.is_empty() {
            "the daemon could not copy the files".to_owned()
        } else {
            format!("the daemon could not copy the files: {why}")
        });
    }
    let mut out = report.unwrap_or_else(|| json!({}));
    out["status"] = json!("forked");
    out["name"] = json!(name);
    out["host_folder"] = json!(child
        .cwd
        .as_deref()
        .is_some_and(|c| layer.roots.designate(c).is_some()));
    out
}
