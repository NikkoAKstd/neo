//! `rollback.list|diff|restore` : retour en arrière sur les fichiers qu'a écrits l'agent. Formes de
//! `methods_tools.py` de hermes-agent (`{enabled, checkpoints: [{hash, timestamp, message}]}`,
//! `{stat, diff}`, `{success, restored_files, skipped_user_edits, history_removed}`) ; rien n'a été
//! essayé avec l'app réelle.
//!
//! Upstream garde des instantanés git de TOUT l'arbre ; ce serveur garde, avant chaque écriture,
//! une copie du SEUL fichier qu'on allait remplacer (`checkpoint` du démon). Un
//! « checkpoint » est donc un fichier à un moment donné.
//!
//! Écarts assumés :
//! - Hors de `tools.checkpoints.enabled`, la réponse de `rollback.list` est `{enabled: false}` et
//!   les autres RPC répondent une erreur (comme upstream sans gestionnaire de checkpoints).
//! - `hash` est l'identifiant `c<N>` du démon ; le texte du démon est relu pour retrouver le
//!   fichier, l'âge (`timestamp` = maintenant moins l'âge, à la seconde près) et l'outil
//!   (`message`: « write_file: chemin »).
//! - `rollback.restore` rétablit CE fichier ; `file_path`, s'il est donné, doit être le sien. Il ne
//!   rembobine jamais l'historique (`history_removed` vaut 0) et ignore `all`. Restaurer est
//!   annulable : le démon garde d'abord l'état actuel.
//! - Pas pendant un tour (4009), pour ne pas écraser un fichier que l'agent écrit.
//! - `diff` : la différence entre l'instantané et le fichier actuel, 4000 caractères au plus.

use std::sync::Arc;

use neo_protocol::RpcError;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::front::Saved;
use super::{handler, invalid_params, opt_string, params_object, SessionLayer};
use crate::ws::Ctx;

/// `hash` manquant (upstream : 4014).
const HASH_REQUIRED: i64 = 4014;
/// Session occupée par un tour (upstream : 4009).
const SESSION_BUSY: i64 = 4009;
/// Échec de `diff` (upstream : 5022) et de `restore` (5021).
const DIFF_FAILED: i64 = 5022;
const RESTORE_FAILED: i64 = 5021;
/// Longueur du diff rendu (upstream : 4000).
const DIFF_CHARS: usize = 4000;

/// Enregistre les méthodes de ce module.
pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("rollback.list", handler(layer, list));
    d.register("rollback.diff", handler(layer, diff));
    d.register("rollback.restore", handler(layer, restore));
}

/// Une ligne de `checkpoint list` : `c3 12s ago write_file src/a.rs (120 bytes)`.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: String,
    age_s: i64,
    tool: String,
    key: String,
}

/// Les lignes du texte du démon ; ce qu'on ne comprend pas est laissé de côté.
fn parse_list(text: &str) -> Vec<Row> {
    text.lines()
        .filter_map(|line| {
            let (id, rest) = line.split_once(' ')?;
            let (age, rest) = rest.split_once(" ago ")?;
            let age_s = age.strip_suffix('s')?.parse().ok()?;
            let (tool, rest) = rest.split_once(' ')?;
            // « (N bytes) » ou « (N bytes, file did not exist) » termine la ligne.
            let key = &rest[..rest.rfind(" (")?];
            (!key.is_empty()).then(|| Row {
                id: id.to_owned(),
                age_s,
                tool: tool.to_owned(),
                key: key.to_owned(),
            })
        })
        .collect()
}

/// Ce que rend l'outil `checkpoint` du démon, ou pourquoi on ne peut pas l'appeler.
enum Failure {
    /// `tools.checkpoints.enabled` est faux : l'outil n'existe pas.
    Disabled,
    Tool(String),
}

async fn checkpoint(
    layer: &SessionLayer,
    cancel: &CancellationToken,
    stored: &str,
    args: Value,
) -> Result<String, Failure> {
    let call = layer
        .agent
        .call_tool("checkpoint", stored, args, cancel.clone())
        .ok_or(Failure::Disabled)?;
    call.await.map(|o| o.content).map_err(Failure::Tool)
}

fn disabled(code: i64) -> RpcError {
    RpcError::new(code, "checkpoints are disabled (tools.checkpoints.enabled)")
}

/// `rollback.list {session_id}` → `{enabled, checkpoints}`.
async fn list(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let text = match checkpoint(&layer, &ctx.cancel, &s.stored_id, json!({"action": "list"})).await
    {
        Ok(t) => t,
        Err(Failure::Disabled) => return Ok(json!({"enabled": false, "checkpoints": []})),
        Err(Failure::Tool(m)) => return Err(RpcError::new(RESTORE_FAILED, m)),
    };
    let now = chrono::Utc::now();
    let rows: Vec<Value> = parse_list(&text)
        .into_iter()
        .map(|r| {
            let at = now - chrono::Duration::seconds(r.age_s);
            json!({
                "hash": r.id,
                "timestamp": at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                "message": format!("{}: {}", r.tool, r.key),
            })
        })
        .collect();
    Ok(json!({ "enabled": true, "checkpoints": rows }))
}

fn hash_of(p: &serde_json::Map<String, Value>) -> Result<String, RpcError> {
    opt_string(p, "hash")?
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| RpcError::new(HASH_REQUIRED, "hash required"))
}

/// `+` et `-` du diff : `N insertion(s)(+), M deletion(s)(-)`.
fn stat_of(diff: &str) -> String {
    let (mut add, mut del) = (0, 0);
    for l in diff.lines() {
        if l.starts_with('+') && !l.starts_with("+++") {
            add += 1;
        } else if l.starts_with('-') && !l.starts_with("---") {
            del += 1;
        }
    }
    format!("{add} insertion(s)(+), {del} deletion(s)(-)")
}

/// `rollback.diff {session_id, hash}` → `{stat, diff}`.
async fn diff(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let hash = hash_of(&p)?;
    let s = layer.resolve(&p).await?;
    let text = checkpoint(
        &layer,
        &ctx.cancel,
        &s.stored_id,
        json!({"action": "diff", "id": hash}),
    )
    .await
    .map_err(|f| match f {
        Failure::Disabled => disabled(DIFF_FAILED),
        Failure::Tool(m) => RpcError::new(DIFF_FAILED, m),
    })?;
    let raw: String = text.chars().take(DIFF_CHARS).collect();
    Ok(json!({ "stat": stat_of(&text), "diff": raw }))
}

/// `rollback.restore {session_id, hash, file_path?}` →
/// `{success, restored_files, skipped_user_edits, history_removed}` (plus `error` si échec).
async fn restore(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let hash = hash_of(&p)?;
    let file_path = opt_string(&p, "file_path")?.filter(|f| !f.trim().is_empty());
    if p.get("all")
        .is_some_and(|a| !a.is_null() && !a.is_boolean())
    {
        return Err(invalid_params("all must be a boolean"));
    }
    let s = layer.resolve(&p).await?;
    if layer.registry.running_turn(&s.runtime_id).is_some() {
        return Err(RpcError::new(SESSION_BUSY, "session busy"));
    }
    let fail = |m: String| Ok(json!({"success": false, "error": m, "history_removed": 0}));
    // Le fichier de l'instantané : il faut le chemin pour que le démon accepte de restaurer.
    let listed =
        match checkpoint(&layer, &ctx.cancel, &s.stored_id, json!({"action": "list"})).await {
            Ok(t) => t,
            Err(Failure::Disabled) => return Err(disabled(RESTORE_FAILED)),
            Err(Failure::Tool(m)) => return fail(m),
        };
    let Some(row) = parse_list(&listed).into_iter().find(|r| r.id == hash) else {
        return fail(format!(
            "no checkpoint `{}`",
            hash.chars().take(40).collect::<String>()
        ));
    };
    if file_path.as_deref().is_some_and(|f| f != row.key) {
        return fail(format!("checkpoint {} is for another file", row.id));
    }
    match checkpoint(
        &layer,
        &ctx.cancel,
        &s.stored_id,
        json!({"action": "restore", "id": row.id, "path": row.key}),
    )
    .await
    {
        Ok(_) => Ok(json!({
            "success": true,
            "restored_files": [row.key],
            "skipped_user_edits": [],
            "history_removed": 0,
        })),
        Err(Failure::Disabled) => Err(disabled(RESTORE_FAILED)),
        Err(Failure::Tool(m)) => fail(m),
    }
}

fn why(f: Failure) -> String {
    match f {
        Failure::Disabled => "checkpoints are disabled (tools.checkpoints.enabled)".to_owned(),
        Failure::Tool(m) => m,
    }
}

/// [`SessionLayer::saved_files`].
pub(super) async fn saved(
    layer: &SessionLayer,
    stored: &str,
) -> Result<Option<Vec<Saved>>, String> {
    let args = json!({"action": "list"});
    let text = match checkpoint(layer, &CancellationToken::new(), stored, args).await {
        Ok(t) => t,
        Err(Failure::Disabled) => return Ok(None),
        Err(f) => return Err(why(f)),
    };
    let mut rows: Vec<Saved> = parse_list(&text)
        .into_iter()
        .map(|r| Saved {
            id: r.id,
            age_s: r.age_s,
            tool: r.tool,
            path: r.key,
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(number(&r.id)));
    Ok(Some(rows))
}

/// `c12` -> 12: checkpoints are numbered in the order they were made.
fn number(id: &str) -> u64 {
    id.trim_start_matches('c').parse().unwrap_or(0)
}

/// [`SessionLayer::saved_diff`].
pub(super) async fn saved_diff(
    layer: &SessionLayer,
    stored: &str,
    id: &str,
) -> Result<String, String> {
    let args = json!({"action": "diff", "id": id});
    checkpoint(layer, &CancellationToken::new(), stored, args)
        .await
        .map_err(why)
}

/// [`SessionLayer::restore_saved`].
pub(super) async fn put_back(
    layer: &SessionLayer,
    cancel: &CancellationToken,
    stored: &str,
    file: &Saved,
) -> Result<(), String> {
    let args = json!({"action": "restore", "id": file.id, "path": file.path});
    let done = checkpoint(layer, cancel, stored, args).await;
    done.map(|_| ()).map_err(why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemons_list_is_read_back_line_by_line() {
        let text = "c3 12s ago write_file src/a b.rs (120 bytes)\n\
                    c2 90s ago patch_file notes.md (7 bytes, file did not exist)\n\
                    garbage\n\
                    c1 x ago write_file z (1 bytes)";
        let rows = parse_list(text);
        assert_eq!(
            rows,
            [
                Row {
                    id: "c3".into(),
                    age_s: 12,
                    tool: "write_file".into(),
                    key: "src/a b.rs".into()
                },
                Row {
                    id: "c2".into(),
                    age_s: 90,
                    tool: "patch_file".into(),
                    key: "notes.md".into()
                },
            ]
        );
        assert!(parse_list("no checkpoints").is_empty());
    }

    #[test]
    fn the_stat_counts_changed_lines_only() {
        let d = "--- a\n+++ a\n@@ -1 +1,2 @@\n-old\n+new\n+more\n unchanged";
        assert_eq!(stat_of(d), "2 insertion(s)(+), 1 deletion(s)(-)");
        assert_eq!(stat_of(""), "0 insertion(s)(+), 0 deletion(s)(-)");
    }
}
