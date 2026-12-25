//! `workspace_delete` : l'op du démon qui supprime un fichier ou un dossier VIDE choisi dans
//! l'explorateur. Réservée au serveur (le registre du modèle ne la liste pas).

use std::path::PathBuf;
use std::sync::Arc;

use neo_tools::daemon::files::FileRunner;
use neo_tools::daemon::server::{CallCtx, CallbackPort, ExecCall, ToolRunner};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::Output;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct Env {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    runner: FileRunner,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
    Env {
        dir: ws.join("s1"),
        runner: FileRunner::new(root),
        _tmp: tmp,
    }
}

impl Env {
    async fn call(&self, tool: &str, args: Value) -> Output {
        let (tx, _rx) = mpsc::channel(8);
        self.runner
            .exec(
                ExecCall {
                    env_secrets: Default::default(),
                    env_vars: Default::default(),
                    connection: 0,
                    call_id: "c".into(),
                    session_id: "s1".into(),
                    tool: tool.into(),
                    args,
                    limits: Limits {
                        timeout_s: 30,
                        max_output: 4096,
                    },
                },
                CallCtx {
                    cancel: CancellationToken::new(),
                    progress: tx,
                    callbacks: CallbackPort::detached(),
                },
            )
            .await
            .unwrap()
    }
    async fn write(&self, path: &str) {
        let o = self
            .call("write_file", json!({"path": path, "content": "x"}))
            .await;
        assert!(o.ok, "{}", o.content);
    }
    async fn delete(&self, path: &str) -> Output {
        self.call("workspace_delete", json!({"path": path})).await
    }
}

#[tokio::test]
async fn it_deletes_a_file() {
    let e = env();
    e.write("a.txt").await;
    let o = e.delete("a.txt").await;
    assert!(o.ok, "{}", o.content);
    assert!(!e.dir.join("a.txt").exists());
}

#[tokio::test]
async fn it_deletes_an_empty_folder_but_not_one_with_content() {
    let e = env();
    e.write("d/inner.txt").await;
    let o = e.delete("d").await;
    assert!(!o.ok);
    assert!(o.content.contains("not empty"), "{}", o.content);
    assert!(e.dir.join("d/inner.txt").exists(), "nothing was removed");
    assert!(e.delete("d/inner.txt").await.ok);
    let o = e.delete("d").await;
    assert!(o.ok, "{}", o.content);
    assert!(!e.dir.join("d").exists());
}

#[tokio::test]
async fn it_refuses_the_root_a_missing_path_and_an_escape() {
    let e = env();
    e.write("keep.txt").await;
    assert!(!e.delete(".").await.ok);
    assert!(!e.delete("nope.txt").await.ok);
    assert!(!e.delete("../s2/x").await.ok);
    assert!(e.dir.join("keep.txt").exists());
}

#[tokio::test]
async fn it_never_follows_a_symlink() {
    let e = env();
    e.write("real.txt").await;
    std::os::unix::fs::symlink(e.dir.join("real.txt"), e.dir.join("link")).unwrap();
    assert!(!e.delete("link").await.ok);
    assert!(e.dir.join("real.txt").exists());
}

#[tokio::test]
async fn recursive_delete_removes_a_tree_and_unlinks_links_without_following_them() {
    let e = env();
    e.write("keep.txt").await;
    e.write("t/a/b.txt").await;
    e.write("t/c.txt").await;
    std::os::unix::fs::symlink(e.dir.join("keep.txt"), e.dir.join("t/link")).unwrap();
    // without the flag a folder with content stays refused
    assert!(!e.delete("t").await.ok);
    let o = e
        .call("workspace_delete", json!({"path": "t", "recursive": true}))
        .await;
    assert!(o.ok, "{}", o.content);
    assert!(!e.dir.join("t").exists());
    assert!(
        e.dir.join("keep.txt").exists(),
        "the link's target survives"
    );
    // the root and a file are not trees
    let o = e
        .call("workspace_delete", json!({"path": ".", "recursive": true}))
        .await;
    assert!(!o.ok);
}

#[tokio::test]
async fn mkdir_creates_one_folder_and_never_overwrites() {
    let e = env();
    let o = e.call("workspace_mkdir", json!({"path": "new/sub"})).await;
    assert!(o.ok, "{}", o.content);
    assert!(e.dir.join("new/sub").is_dir());
    let o = e.call("workspace_mkdir", json!({"path": "new/sub"})).await;
    assert!(
        !o.ok && o.content.contains("already exists"),
        "{}",
        o.content
    );
    e.write("f.txt").await;
    assert!(!e.call("workspace_mkdir", json!({"path": "f.txt"})).await.ok);
    assert!(!e.call("workspace_mkdir", json!({"path": "../x"})).await.ok);
}

#[tokio::test]
async fn rename_moves_inside_the_workspace_and_never_replaces() {
    let e = env();
    e.write("a.txt").await;
    e.write("b.txt").await;
    e.write("d/x.txt").await;
    let mv = |from: &str, to: &str| {
        let (from, to) = (from.to_string(), to.to_string());
        let e = &e;
        async move {
            e.call("workspace_rename", json!({"from": from, "to": to}))
                .await
        }
    };
    let o = mv("a.txt", "renamed.txt").await;
    assert!(o.ok, "{}", o.content);
    assert!(e.dir.join("renamed.txt").exists() && !e.dir.join("a.txt").exists());
    // a move into a folder (created if needed) and a whole folder
    assert!(mv("renamed.txt", "d/inner/r.txt").await.ok);
    assert!(mv("d", "e").await.ok);
    assert!(e.dir.join("e/inner/r.txt").exists());
    // never over an existing entry, never out of the workspace, never into itself
    let o = mv("b.txt", "e/x.txt").await;
    assert!(
        !o.ok && o.content.contains("already exists"),
        "{}",
        o.content
    );
    assert!(!mv("b.txt", "../out.txt").await.ok);
    assert!(!mv("e", "e/inner/e2").await.ok);
    assert!(!mv(".", "z").await.ok);
    assert!(e.dir.join("b.txt").exists() && e.dir.join("e/x.txt").exists());
}

/// Les dossiers que le démon posait sous l'ancien nom suivent au démarrage, sans rien écraser.
#[cfg(target_os = "linux")]
#[test]
fn the_folders_of_the_former_name_are_adopted() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    for d in [
        "a/.hermes-checkpoints",
        "a/.hermes-envs/k/venv",
        "b/.hermes-checkpoints",
        "b/.neo-checkpoints",
    ] {
        std::fs::create_dir_all(ws.join(d)).unwrap();
    }
    std::fs::write(ws.join("a/.hermes-checkpoints/index.json"), "{}").unwrap();
    std::fs::write(ws.join("a/mine.txt"), "x").unwrap();
    let root = WorkspaceRoot::open(&ws, 200 << 20).unwrap();
    assert_eq!(root.adopt_old_names().unwrap(), 2);
    assert!(ws.join("a/.neo-checkpoints/index.json").exists());
    assert!(!ws.join("a/.hermes-envs").exists() && ws.join("a/mine.txt").exists());
    assert!(
        ws.join("b/.hermes-checkpoints").exists(),
        "never overwrites"
    );
    assert_eq!(root.adopt_old_names().unwrap(), 0);
}
