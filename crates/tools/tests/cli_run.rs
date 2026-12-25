//! `cli_run` côté démon : exclusivité, validation, secrets absents des journaux et des refus.
//! L'exécution réelle (cgroup) n'est pas testable ici : voir `shell_limits.rs` pour le banc privilégié.
#![cfg(target_os = "linux")]

use std::sync::Arc;
use std::time::Duration;

use neo_tools::daemon::cli::{validate, CliArgs, Gate};
use neo_tools::daemon::server::{CallCtx, CallbackPort, ExecCall, ToolRunner};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::DaemonRunner;
use neo_tools::wire::{Limits, Request};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const SECRET: &str = "ghp_SuperSecretToken123456";

fn args(v: Value) -> Result<CliArgs, serde_json::Error> {
    serde_json::from_value(v)
}

// --- validation ---------------------------------------------------------

#[test]
fn a_well_formed_call_validates() {
    let a = args(json!({"program": "gh", "args": ["pr", "list"], "env": {"GH_TOKEN": SECRET}}))
        .unwrap();
    assert_eq!(validate(&a), Ok(()));
    // env et args sont optionnels
    assert_eq!(validate(&args(json!({"program": "gh"})).unwrap()), Ok(()));
}

#[test]
fn unknown_fields_are_refused() {
    assert!(args(json!({"program": "gh", "shell": true})).is_err());
    assert!(args(json!({"args": []})).is_err());
}

#[test]
fn the_daemon_repeats_the_policy_checks() {
    let bad = |v: Value| validate(&args(v).unwrap()).unwrap_err();
    assert!(bad(json!({"program": "/usr/bin/gh"})).contains("plain file name"));
    assert!(bad(json!({"program": "bash"})).contains("cannot hold credentials"));
    assert!(bad(json!({"program": "gh", "env": {"PATH": "/x"}})).contains("reserved"));
    assert!(bad(json!({"program": "gh", "env": {"LD_PRELOAD": "/x"}})).contains("reserved"));
    assert!(bad(json!({"program": "gh", "env": {"lower": "x"}})).contains("A-Z"));
    assert!(bad(json!({"program": "gh", "args": ["a\u{0}b"]})).contains("NUL"));
    let many: serde_json::Map<String, Value> =
        (0..17).map(|i| (format!("V{i}"), json!("x"))).collect();
    assert!(bad(json!({"program": "gh", "env": many})).contains("at most 16"));
    assert!(bad(json!({"program": "gh", "env": {"A": "x".repeat(5000)}})).contains("too long"));
}

// --- secrets hors des traces --------------------------------------------

#[test]
fn exec_debug_never_shows_cli_run_arguments() {
    let req = |tool: &str| Request::Exec {
        call_id: "c".into(),
        session_id: "s".into(),
        tool: tool.into(),
        args: json!({"program": "gh", "env": {"GH_TOKEN": SECRET}}),
        limits: Limits {
            timeout_s: 5,
            max_output: 100,
        },
        env_secrets: Default::default(),
    };
    let shown = format!("{:?}", req("cli_run"));
    assert!(
        !shown.contains(SECRET) && !shown.contains("GH_TOKEN") && shown.contains("<redacted>"),
        "{shown}"
    );
    // les autres outils gardent leur affichage
    assert!(format!("{:?}", req("shell_exec")).contains("gh"));
}

fn runner() -> (DaemonRunner, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let root = Arc::new(WorkspaceRoot::open(&ws, 10 * 1024 * 1024).unwrap());
    (DaemonRunner::new(root, ws, None), tmp)
}

async fn run(r: &DaemonRunner, tool: &str, a: Value) -> Result<neo_tools::daemon::Output, String> {
    let (tx, _rx) = mpsc::channel(8);
    r.exec(
        ExecCall {
            env_secrets: Default::default(),
            env_vars: Default::default(),
            connection: 0,
            call_id: "c1".into(),
            session_id: "s1".into(),
            tool: tool.into(),
            args: a,
            limits: Limits {
                timeout_s: 5,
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
}

#[tokio::test]
async fn refusals_never_echo_the_secret() {
    let (r, _tmp) = runner();
    for a in [
        json!({"program": "bash", "env": {"GH_TOKEN": SECRET}}),
        json!({"program": "gh", "env": {"GH_TOKEN": SECRET}, "unknown": 1}),
        json!({"program": "definitely-not-installed-xyz", "env": {"GH_TOKEN": SECRET}}),
        // programme présent mais pas de cgroup délégué : refus du runner, rien n'a été lancé
        json!({"program": "ls", "args": ["-l"], "env": {"GH_TOKEN": SECRET}}),
    ] {
        let out = run(&r, "cli_run", a.clone()).await.unwrap();
        assert!(!out.ok, "{a}: {out:?}");
        assert!(!out.content.contains(SECRET), "{a}: {}", out.content);
    }
    let out = run(
        &r,
        "cli_run",
        json!({"program": "definitely-not-installed-xyz"}),
    )
    .await
    .unwrap();
    assert!(out.content.contains("not installed"), "{}", out.content);
    let out = run(&r, "cli_run", json!({"program": "ls"})).await.unwrap();
    assert!(out.content.contains("cgroup"), "{}", out.content);
}

// --- porte d'exclusivité -------------------------------------------------

#[tokio::test]
async fn shared_entries_run_together() {
    let g = Gate::new();
    let (a, b) = (g.shared().await, g.shared().await);
    drop((a, b));
}

#[tokio::test]
async fn exclusive_waits_for_every_shared_call() {
    let g = Gate::new();
    let shared = g.shared().await;
    // pas libre tant qu'un appel court
    assert!(g.exclusive(Duration::from_millis(50)).await.is_none());
    let g2 = g.clone();
    let waiter = tokio::spawn(async move { g2.exclusive(Duration::from_secs(5)).await.is_some() });
    tokio::time::sleep(Duration::from_millis(30)).await;
    drop(shared);
    assert!(waiter.await.unwrap());
}

#[tokio::test]
async fn new_shared_calls_wait_while_exclusive_runs() {
    let g = Gate::new();
    let alone = g.exclusive(Duration::from_secs(1)).await.unwrap();
    let g2 = g.clone();
    let blocked = tokio::spawn(async move {
        let _s = g2.shared().await;
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !blocked.is_finished(),
        "un appel ordinaire a démarré pendant cli_run"
    );
    drop(alone);
    tokio::time::timeout(Duration::from_secs(2), blocked)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn a_second_exclusive_waits_for_the_first() {
    let g = Gate::new();
    let first = g.exclusive(Duration::from_secs(1)).await.unwrap();
    assert!(g.exclusive(Duration::from_millis(50)).await.is_none());
    drop(first);
    assert!(g.exclusive(Duration::from_millis(500)).await.is_some());
}

#[tokio::test]
async fn a_waiting_exclusive_does_not_block_a_nested_shared_entry() {
    // `execute_code` tient une entrée et en demande une seconde (rappel d'outil) : si un cli_run
    // attend entre-temps, la seconde ne doit pas rester derrière lui (interblocage).
    let g = Gate::new();
    let outer = g.shared().await;
    let g2 = g.clone();
    let waiting = tokio::spawn(async move { g2.exclusive(Duration::from_secs(5)).await.is_some() });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let nested = tokio::time::timeout(Duration::from_secs(1), g.shared())
        .await
        .expect("l'entrée imbriquée ne doit pas attendre le cli_run");
    drop(nested);
    drop(outer);
    assert!(waiting.await.unwrap());
}

#[tokio::test]
async fn exclusive_times_out_without_taking_the_gate() {
    let g = Gate::new();
    let shared = g.shared().await;
    assert!(g.exclusive(Duration::from_millis(30)).await.is_none());
    drop(shared);
    // la porte n'est pas restée « exclusive » après l'abandon
    let _s = tokio::time::timeout(Duration::from_secs(1), g.shared())
        .await
        .unwrap();
}

#[tokio::test]
async fn gate_survives_many_interleavings() {
    let g = Gate::new();
    let mut tasks = vec![];
    for i in 0..40 {
        let g = g.clone();
        tasks.push(tokio::spawn(async move {
            if i % 8 == 0 {
                if let Some(_a) = g.exclusive(Duration::from_secs(5)).await {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            } else {
                let _s = g.shared().await;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }));
    }
    for t in tasks {
        tokio::time::timeout(Duration::from_secs(10), t)
            .await
            .unwrap()
            .unwrap();
    }
    assert!(g.exclusive(Duration::from_millis(200)).await.is_some());
}
