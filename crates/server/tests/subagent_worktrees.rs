//! `delegate_task` `worktree: true` : de vrais dépôts git, un exécuteur qui lance réellement `sh` à la
//! place du démon (la confinement du démon a ses propres tests), un faux modèle.
#![cfg(unix)]

mod a4w;
mod support;

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use a4w::*;
use async_trait::async_trait;
use neo_tools::daemon::server::{CallCtx, ExecCall, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::{json, Value};
use support::*;

/// Runs `shell_exec` with `sh -c` in `dir`; every other tool answers an error.
struct ShellRunner {
    dir: PathBuf,
}

#[async_trait]
impl ToolRunner for ShellRunner {
    async fn exec(&self, call: ExecCall, _ctx: CallCtx) -> Result<Output, String> {
        if call.tool != "shell_exec" {
            return Ok(Output {
                ok: false,
                content: "not available in this test".into(),
                truncated: false,
            });
        }
        let cmd = call.args["command"].as_str().unwrap_or("").to_owned();
        let o = Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .current_dir(&self.dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .map_err(|e| e.to_string())?;
        let mut content = String::from_utf8_lossy(&o.stdout).into_owned();
        content.push_str(&String::from_utf8_lossy(&o.stderr));
        let code = o.status.code().unwrap_or(-1);
        if code != 0 {
            content.push_str(&format!("\n[exit code {code}]"));
        }
        Ok(Output {
            ok: code == 0,
            content,
            truncated: false,
        })
    }

    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(d.path().join("a.txt"), "one\n").unwrap();
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "first"]);
    d
}

/// Runs the turn, answering every card with `once`. Returns the text of the tool results.
async fn run(srv: &Srv) -> Vec<String> {
    let mut c = connect(srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut results = vec![];
    loop {
        let frames = read_until(&mut c, |f| is_card(f) || is_event(f, "message.complete")).await;
        for f in frames.iter().filter(|f| is_event(f, "tool.complete")) {
            results.push(f["params"]["payload"]["result"].to_string());
        }
        let last = frames.last().unwrap().clone();
        if is_card(&last) {
            send(
                &mut c,
                9,
                "approval.respond",
                json!({"session_id": rt, "choice": "once", "request_id": last["params"]["request_id"]}),
            )
            .await;
            continue;
        }
        break;
    }
    results
}

#[tokio::test]
async fn off_by_default_a_worktree_task_is_refused_and_asks_nothing() {
    let r = repo();
    let srv = start_with_runner(
        vec![(
            "go",
            vec![
                tool_call(
                    "t",
                    "delegate_task",
                    json!({"tasks": [{"goal": "x", "worktree": true}]}),
                ),
                text("done"),
            ],
        )],
        |_| {},
        Arc::new(ShellRunner {
            dir: r.path().into(),
        }),
    )
    .await;
    let out = run(&srv).await.join("\n");
    assert!(out.contains("worktrees are off"), "{out}");
    assert!(!r.path().join(".neo-worktrees").exists());
}

#[tokio::test]
async fn a_child_works_in_its_own_worktree_clean_ones_vanish_and_changed_ones_stay() {
    let r = repo();
    let srv = start_with_runner(
        vec![
            (
                "go",
                vec![
                    tool_call(
                        "t",
                        "delegate_task",
                        json!({"tasks": [{"goal": "WORKER writes", "worktree": true}, {"goal": "LOOKER only reads", "worktree": true}]}),
                    ),
                    text("dispatched"),
                    text("ok"),
                ],
            ),
            (
                "WORKER",
                vec![
                    tool_call(
                        "w",
                        "shell_exec",
                        json!({"command": "cd .neo-worktrees/sa-0-* && echo two > b.txt && git add b.txt && git commit -q -m child"}),
                    ),
                    text("committed"),
                ],
            ),
            ("LOOKER", vec![text("nothing to do")]),
        ],
        |c| {
            c.delegation.worktrees = true;
            // The children run on their own: no card to answer after the parent turn ended.
            c.approvals.mode = neo_core::approval::ApprovalMode::Off;
        },
        Arc::new(ShellRunner { dir: r.path().into() }),
    )
    .await;
    let out = run(&srv).await.join("\n");
    assert!(out.contains("dispatched"), "{out}");
    // Wait for both children to end (their results are delivered as a new parent turn).
    eventually("children settled", || {
        srv.fake
            .requests()
            .iter()
            .any(|q| q.to_string().contains("Subagent results"))
    })
    .await;
    let branches = git(r.path(), &["branch", "--list", "neo/*"]);
    // The worker committed: its branch and folder are kept; the looker's are gone.
    assert!(branches.contains("neo/sa-0-"), "{branches}");
    assert!(!branches.contains("neo/sa-1-"), "{branches}");
    let dirs: Vec<_> = std::fs::read_dir(r.path().join(".neo-worktrees"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    assert!(dirs[0].starts_with("sa-0-"));
    assert_eq!(
        std::fs::read_to_string(r.path().join(".neo-worktrees").join(&dirs[0]).join("b.txt"))
            .unwrap(),
        "two\n"
    );
    // The main work tree is untouched, and the folder is ignored by git.
    assert!(!r.path().join("b.txt").exists());
    assert_eq!(git(r.path(), &["status", "--porcelain"]).trim(), "");
    // The result says where the work is.
    let reports = srv
        .fake
        .requests()
        .iter()
        .map(Value::to_string)
        .find(|q| q.contains("Subagent results"))
        .unwrap();
    assert!(
        reports.contains("Worktree kept") && reports.contains("1 commit(s)"),
        "{reports}"
    );
    assert!(reports.contains("no change, removed"), "{reports}");
}

#[tokio::test]
async fn a_worktree_task_asks_for_a_card_that_says_what_it_does() {
    let r = repo();
    let srv = start_with_runner(
        vec![(
            "go",
            vec![
                tool_call(
                    "t",
                    "delegate_task",
                    json!({"tasks": [{"goal": "x", "worktree": true}]}),
                ),
                text("dispatched"),
            ],
        )],
        |c| c.delegation.worktrees = true,
        Arc::new(ShellRunner {
            dir: r.path().into(),
        }),
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let frames = read_until(&mut c, is_card).await;
    let card = frames.last().unwrap().to_string();
    assert!(
        card.contains("git worktree") && card.contains("neo/<id>"),
        "{card}"
    );
    assert!(card.contains("delegate_task:worktree"), "{card}");
    assert!(
        !r.path().join(".neo-worktrees").exists(),
        "nothing before the answer"
    );
    send(
        &mut c,
        9,
        "approval.respond",
        json!({"session_id": rt, "choice": "deny", "request_id": frames.last().unwrap()["params"]["request_id"]}),
    )
    .await;
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    assert!(!r.path().join(".neo-worktrees").exists());
}
