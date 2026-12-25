//! Bifurcation : l'outil du démon `workspace_fork` copie un espace de travail tel qu'il était à un
//! instant donné (instantanés avant écriture), vers un espace partagé vide. Réservé au serveur.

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

fn env_quota(quota: u64) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let root = Arc::new(WorkspaceRoot::open(&ws, quota).unwrap());
    Env {
        dir: ws.join("s1"),
        runner: FileRunner::new(root),
        _tmp: tmp,
    }
}

fn env() -> Env {
    env_quota(200 << 20)
}

fn fp_cp() -> Value {
    json!({"read_before_write": true, "refuse_binary": true, "fuzzy_patch": false,
           "syntax_check": false, "multi_patch": true, "checkpoints": {"max_n": 50, "max_bytes": 16777216}})
}

impl Env {
    async fn call(&self, session: &str, tool: &str, mut args: Value, fp: Value) -> Output {
        args["fp"] = fp;
        let (tx, _rx) = mpsc::channel(8);
        self.runner
            .exec(
                ExecCall {
                    env_secrets: Default::default(),
                    env_vars: Default::default(),
                    connection: 0,
                    call_id: "c".into(),
                    session_id: session.into(),
                    tool: tool.into(),
                    args,
                    limits: Limits {
                        timeout_s: 30,
                        max_output: 256 * 1024,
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

    async fn read(&self, path: &str, fp: &Value) -> Output {
        self.call("s1", "read_file", json!({"path": path}), fp.clone())
            .await
    }
    async fn write(&self, path: &str, content: &str, fp: &Value) -> Output {
        self.call(
            "s1",
            "write_file",
            json!({"path": path, "content": content}),
            fp.clone(),
        )
        .await
    }
    fn file(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }
    fn put(&self, rel: &str, content: &str) {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }
}

fn report(o: &Output) -> Value {
    assert!(o.ok, "{}", o.content);
    serde_json::from_str(&o.content).unwrap()
}

async fn fork(e: &Env, from: &str, to: &str, before: Option<u64>) -> Output {
    let mut args = json!({"to": to});
    if let Some(b) = before {
        args["before"] = json!(b);
    }
    e.runner_call(from, "workspace_fork", args).await
}

impl Env {
    async fn runner_call(&self, session: &str, tool: &str, args: Value) -> Output {
        let (tx, _rx) = mpsc::channel(8);
        self.runner
            .exec(
                ExecCall {
                    env_secrets: Default::default(),
                    env_vars: Default::default(),
                    connection: 0,
                    call_id: "c".into(),
                    session_id: session.into(),
                    tool: tool.into(),
                    args,
                    limits: Limits {
                        timeout_s: 30,
                        max_output: 256 * 1024,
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
    fn fork_dir(&self, name: &str) -> PathBuf {
        self.dir.parent().unwrap().join(name)
    }
}

/// An agent session: `old` existed, then the tools created `new.txt` and wrote `old.txt` twice.
async fn worked(e: &Env) {
    let fp = fp_cp();
    e.put("old.txt", "old");
    e.put("src/keep.txt", "keep");
    assert!(e.write("new.txt", "created", &fp).await.ok);
    assert!(e.read("old.txt", &fp).await.ok);
    assert!(e.write("old.txt", "v1", &fp).await.ok);
    assert!(e.write("old.txt", "v2", &fp).await.ok);
}

#[tokio::test]
async fn a_plain_fork_copies_the_files_as_they_are_and_not_the_checkpoints() {
    let e = env();
    worked(&e).await;
    let r = report(&fork(&e, "s1", "s_copy", None).await);
    assert_eq!(r["copied"], 3, "{r}");
    assert_eq!(r["rewound"], 0);
    let d = e.fork_dir("s_copy");
    assert_eq!(std::fs::read_to_string(d.join("old.txt")).unwrap(), "v2");
    assert_eq!(
        std::fs::read_to_string(d.join("new.txt")).unwrap(),
        "created"
    );
    assert_eq!(
        std::fs::read_to_string(d.join("src/keep.txt")).unwrap(),
        "keep"
    );
    assert!(
        !d.join(".neo-checkpoints").exists(),
        "a fork starts a new history"
    );
    // The source is untouched.
    assert_eq!(e.file("old.txt"), "v2");
}

#[tokio::test]
async fn a_fork_in_the_past_undoes_what_the_file_tools_did_since() {
    let e = env();
    worked(&e).await;
    // Something a command wrote: no checkpoint, so its earlier state is unknown.
    e.put("by_shell.txt", "from a command");
    let r = report(&fork(&e, "s1", "s_past", Some(0)).await);
    let d = e.fork_dir("s_past");
    // The earliest checkpoint wins: `old.txt` is what it was before the FIRST write.
    assert_eq!(std::fs::read_to_string(d.join("old.txt")).unwrap(), "old");
    assert_eq!(r["rewound"], 1, "{r}");
    // Created by a file tool after the instant: it did not exist then.
    assert!(!d.join("new.txt").exists());
    assert_eq!(r["removed"], 1);
    // Never touched by a file tool: copied, and named as unverifiable (changed after the instant).
    assert_eq!(
        std::fs::read_to_string(d.join("by_shell.txt")).unwrap(),
        "from a command"
    );
    let uncertain: Vec<&str> = r["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(uncertain.contains(&"by_shell.txt"), "{r}");
    assert!(
        !uncertain.contains(&"old.txt"),
        "a rewound file is certain: {r}"
    );
}

#[tokio::test]
async fn a_fork_after_every_write_changes_nothing() {
    let e = env();
    worked(&e).await;
    let r = report(&fork(&e, "s1", "s_late", Some(u64::from(u32::MAX))).await);
    assert_eq!(
        (r["rewound"].as_u64(), r["removed"].as_u64()),
        (Some(0), Some(0)),
        "{r}"
    );
    assert_eq!(
        std::fs::read_to_string(e.fork_dir("s_late").join("old.txt")).unwrap(),
        "v2"
    );
    assert_eq!(r["uncertain_total"], 0);
}

#[tokio::test]
async fn a_fork_only_goes_into_an_empty_other_shared_workspace() {
    let e = env();
    worked(&e).await;
    // Not a shared workspace, or itself.
    for to in ["p_default", "s1", "plain", "s_../x"] {
        let o = fork(&e, "s1", to, None).await;
        assert!(!o.ok, "{to}: {}", o.content);
    }
    assert!(!fork(&e, "s_x", "s_x", None).await.ok);
    // Not empty: refused, nothing merged.
    assert!(fork(&e, "s1", "s_once", None).await.ok);
    let again = fork(&e, "s1", "s_once", None).await;
    assert!(!again.ok);
    assert!(again.content.contains("not empty"), "{}", again.content);
    // Unknown fields are refused.
    let o = e
        .runner_call("s1", "workspace_fork", json!({"to": "s_z", "path": "/etc"}))
        .await;
    assert!(!o.ok);
}

#[tokio::test]
async fn a_full_destination_names_what_was_left_out() {
    let e = env_quota(10);
    e.put("a.txt", "12345678");
    e.put("b.txt", "12345678");
    let r = report(&fork(&e, "s1", "s_small", None).await);
    assert_eq!(r["copied"], 1, "{r}");
    assert_eq!(r["skipped_total"], 1);
    assert!(r["skipped"][0].as_str().unwrap().contains("quota"), "{r}");
}
