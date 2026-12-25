//! `rollback.list|diff|restore` : le retour en arrière sur les fichiers que l'agent a écrits, par
//! l'outil `checkpoint` du démon (ici un démon factice qui répond selon un script).
#![cfg(unix)]

mod support;

use serde_json::{json, Value};
use support::*;

const LISTING: &str = "c3 12s ago write_file src/a b.rs (120 bytes)\n\
                       c2 90s ago patch_file notes.md (7 bytes, file did not exist)";

async fn enabled() -> Srv {
    start_with(vec![], |c| c.tools.checkpoints.enabled = true).await
}

fn script(srv: &Srv, ok: bool, content: &str) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("checkpoint".into(), (ok, content.into()));
}

fn calls(srv: &Srv) -> Vec<Value> {
    srv.daemon
        .execs()
        .into_iter()
        .filter(|(_, tool, _)| tool == "checkpoint")
        .map(|(_, _, args)| args)
        .collect()
}

fn code(r: &Value) -> i64 {
    r["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error in {r}"))
}

#[tokio::test]
async fn list_gives_one_row_per_saved_file_with_its_age_and_tool() {
    let srv = enabled().await;
    script(&srv, true, LISTING);
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let r = call(&mut c, 1, "rollback.list", json!({"session_id": rt})).await;
    let res = &r["result"];
    assert_eq!(res["enabled"], true, "{r}");
    let rows = res["checkpoints"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{r}");
    assert_eq!(rows[0]["hash"], "c3");
    assert_eq!(rows[0]["message"], "write_file: src/a b.rs");
    assert_eq!(rows[1]["hash"], "c2");
    assert_eq!(rows[1]["message"], "patch_file: notes.md");
    // An ISO-8601 time (`2026-11-25T15:04:05Z`), older for the older checkpoint.
    let (t0, t1) = (
        rows[0]["timestamp"].as_str().unwrap(),
        rows[1]["timestamp"].as_str().unwrap(),
    );
    assert!(t0.len() == 20 && t0.ends_with('Z') && t1 < t0, "{t0} {t1}");
    // Asked of this session's workspace.
    let (session, tool, args) = srv.daemon.execs().pop().unwrap();
    assert_eq!(
        (session.as_str(), tool.as_str()),
        ("p_default", "checkpoint")
    );
    assert_eq!(args["action"], "list");

    script(&srv, true, "no checkpoints");
    let r = call(&mut c, 2, "rollback.list", json!({"session_id": rt})).await;
    assert_eq!(
        r["result"],
        json!({"enabled": true, "checkpoints": []}),
        "{r}"
    );
}

#[tokio::test]
async fn without_checkpoints_the_list_says_so_and_the_daemon_is_never_asked() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let r = call(&mut c, 1, "rollback.list", json!({"session_id": rt})).await;
    assert_eq!(
        r["result"],
        json!({"enabled": false, "checkpoints": []}),
        "{r}"
    );
    let r = call(
        &mut c,
        2,
        "rollback.diff",
        json!({"session_id": rt, "hash": "c1"}),
    )
    .await;
    assert_eq!(code(&r), 5022, "{r}");
    let r = call(
        &mut c,
        3,
        "rollback.restore",
        json!({"session_id": rt, "hash": "c1"}),
    )
    .await;
    assert_eq!(code(&r), 5021, "{r}");
    assert!(calls(&srv).is_empty());
}

#[tokio::test]
async fn diff_returns_the_text_and_a_count_of_changed_lines() {
    let srv = enabled().await;
    script(
        &srv,
        true,
        "--- a\n+++ a\n@@ -1 +1,2 @@\n-old\n+new\n+more\n",
    );
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let r = call(
        &mut c,
        1,
        "rollback.diff",
        json!({"session_id": rt, "hash": "c3"}),
    )
    .await;
    assert_eq!(
        r["result"]["stat"], "2 insertion(s)(+), 1 deletion(s)(-)",
        "{r}"
    );
    assert!(r["result"]["diff"].as_str().unwrap().contains("+more"));
    let last = calls(&srv).pop().unwrap();
    assert_eq!(
        (last["action"].as_str(), last["id"].as_str()),
        (Some("diff"), Some("c3"))
    );
    // No hash; and a daemon refusal comes back as the error of the call.
    let r = call(&mut c, 2, "rollback.diff", json!({"session_id": rt})).await;
    assert_eq!(code(&r), 4014, "{r}");
    script(&srv, false, "no checkpoint `c9`");
    let r = call(
        &mut c,
        3,
        "rollback.diff",
        json!({"session_id": rt, "hash": "c9"}),
    )
    .await;
    assert_eq!(code(&r), 5022, "{r}");
}

#[tokio::test]
async fn restore_puts_back_the_file_of_the_checkpoint() {
    let srv = enabled().await;
    script(&srv, true, LISTING);
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let r = call(
        &mut c,
        1,
        "rollback.restore",
        json!({"session_id": rt, "hash": "c3"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"success": true, "restored_files": ["src/a b.rs"], "skipped_user_edits": [], "history_removed": 0}),
        "{r}"
    );
    // The daemon is told the file path of the checkpoint, as it requires.
    let last = calls(&srv).pop().unwrap();
    assert_eq!(
        (
            last["action"].as_str(),
            last["id"].as_str(),
            last["path"].as_str()
        ),
        (Some("restore"), Some("c3"), Some("src/a b.rs"))
    );
    // The same file named explicitly is fine; another one is refused before anything is restored.
    let n = calls(&srv).len();
    let r = call(
        &mut c,
        2,
        "rollback.restore",
        json!({"session_id": rt, "hash": "c3", "file_path": "src/a b.rs", "all": false}),
    )
    .await;
    assert_eq!(r["result"]["success"], true, "{r}");
    let n2 = calls(&srv).len();
    assert_eq!(n2, n + 2, "list then restore");
    let r = call(
        &mut c,
        3,
        "rollback.restore",
        json!({"session_id": rt, "hash": "c3", "file_path": "other.rs"}),
    )
    .await;
    assert_eq!(r["result"]["success"], false, "{r}");
    assert!(r["result"]["error"]
        .as_str()
        .unwrap()
        .contains("another file"));
    assert_eq!(
        calls(&srv)
            .iter()
            .filter(|a| a["action"] == "restore")
            .count(),
        2
    );
}

#[tokio::test]
async fn restore_that_cannot_happen_says_why() {
    let srv = enabled().await;
    script(&srv, true, LISTING);
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    // An unknown checkpoint.
    let r = call(
        &mut c,
        1,
        "rollback.restore",
        json!({"session_id": rt, "hash": "c99"}),
    )
    .await;
    assert_eq!(r["result"]["success"], false, "{r}");
    assert!(r["result"]["error"]
        .as_str()
        .unwrap()
        .starts_with("no checkpoint"));
    // The daemon refuses (a file changed since: read-before-write, a sensitive path…).
    script(&srv, false, "refused: the file changed since it was read");
    let r = call(
        &mut c,
        2,
        "rollback.restore",
        json!({"session_id": rt, "hash": "c3"}),
    )
    .await;
    assert_eq!(r["result"]["success"], false, "{r}");
    assert!(r["result"]["error"]
        .as_str()
        .unwrap()
        .contains("changed since"));
    // Bad parameters.
    for (id, p) in [
        (3, json!({"session_id": rt})),
        (4, json!({"session_id": rt, "hash": "c3", "all": "yes"})),
    ] {
        let r = call(&mut c, id, "rollback.restore", p).await;
        assert!(r["error"].is_object(), "{r}");
    }
    let r = call(
        &mut c,
        5,
        "rollback.restore",
        json!({"session_id": "nope", "hash": "c3"}),
    )
    .await;
    assert_eq!(code(&r), 4001, "{r}");
}
