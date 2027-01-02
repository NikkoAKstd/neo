//! Audit de `cli_run` : un événement par appel refusé, exécuté ou en échec, sans argument ni secret.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::{Tool, ToolCtx};
use neo_tools::cli_tool::{CliEvent, CliSecrets, CliSpec, CliTool};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::server::{serve, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const SECRET: &str = "ghp_SuperSecretToken123456";

/// Démon factice : réussit sauf si le deuxième argument est `fail`.
struct Runner;

#[async_trait::async_trait]
impl ToolRunner for Runner {
    async fn exec(&self, call: ExecCall, _: CallCtx) -> Result<Output, String> {
        let fail = call.args["args"][1] == "fail";
        Ok(Output {
            ok: !fail,
            content: format!(
                "out {}",
                call.args["env"]["GH_TOKEN"].as_str().unwrap_or("")
            ),
            truncated: false,
        })
    }
    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

struct Secrets(bool);
#[async_trait::async_trait]
impl CliSecrets for Secrets {
    fn env(&self, _: &str) -> Result<BTreeMap<String, String>, String> {
        if self.0 {
            Ok([("GH_TOKEN".to_string(), SECRET.to_string())].into())
        } else {
            Err("environment variable GITHUB_TOKEN is not set".into())
        }
    }
}

async fn tool(has_secret: bool) -> (CliTool, Arc<Mutex<Vec<CliEvent>>>, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let sock = tmp.path().join("t.sock");
    tokio::spawn(serve(
        UnixListener::bind(&sock).unwrap(),
        Arc::new(Runner),
        ServerCaps::default(),
    ));
    let client = Arc::new(ToolClient::connect(&sock, ClientCaps::default()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !client.is_available() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let spec = CliSpec {
        name: "github".into(),
        program: "gh".into(),
        allow: vec![vec!["pr".into()], vec!["issue".into(), "list".into()]],
        deny: vec!["merge".into(), "--admin".into()],
        read: vec![],
        deny_write: vec![],
        timeout_s: 30,
    };
    let t = CliTool::new(client, vec![spec], Arc::new(Secrets(has_secret)))
        .unwrap()
        .with_audit(Arc::new(move |e| sink.lock().unwrap().push(e.clone())));
    (t, events, tmp)
}

fn ctx() -> ToolCtx {
    let (tx, _rx) = mpsc::channel(8);
    ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: CancellationToken::new(),
        progress: tx,
        host: None,
    }
}

async fn run(t: &CliTool, a: Value) -> Result<String, String> {
    t.call(ctx(), a).await.map(|o| o.content)
}

fn refused(command: &str, reason: &'static str) -> CliEvent {
    CliEvent::Refused {
        command: command.into(),
        reason,
    }
}

#[tokio::test]
async fn a_successful_call_is_one_done_event_with_the_matched_prefix() {
    let (t, events, _tmp) = tool(true).await;
    let out = run(
        &t,
        json!({"cli": "github", "args": ["issue", "list", "-L", "3"]}),
    )
    .await
    .unwrap();
    // le démon factice a renvoyé le secret : expurgé
    assert_eq!(out, "out [REDACTED]");
    assert_eq!(
        *events.lock().unwrap(),
        [CliEvent::Done {
            command: "github".into(),
            prefix: "issue list".into(),
            ok: true
        }]
    );
}

#[tokio::test]
async fn a_failing_program_is_done_not_ok() {
    let (t, events, _tmp) = tool(true).await;
    assert!(run(&t, json!({"cli": "github", "args": ["pr", "fail"]}))
        .await
        .is_err());
    assert_eq!(
        *events.lock().unwrap(),
        [CliEvent::Done {
            command: "github".into(),
            prefix: "pr".into(),
            ok: false
        }]
    );
}

#[tokio::test]
async fn missing_secrets_are_a_failed_event() {
    let (t, events, _tmp) = tool(false).await;
    let e = run(&t, json!({"cli": "github", "args": ["pr"]}))
        .await
        .unwrap_err();
    assert!(e.contains("GITHUB_TOKEN is not set"));
    assert_eq!(
        *events.lock().unwrap(),
        [CliEvent::Failed {
            command: "github".into(),
            prefix: "pr".into()
        }]
    );
}

#[tokio::test]
async fn every_policy_refusal_is_recorded_with_its_reason() {
    let (t, events, _tmp) = tool(true).await;
    for a in [
        json!({"cli": "github", "args": ["api", "/user"]}),
        json!({"cli": "github", "args": ["pr", "merge", "7"]}),
        json!({"cli": "github", "args": ["pr", "--admin"]}),
        json!({"cli": "github", "args": "pr"}),
        json!({"cli": "gitlab", "args": ["pr"]}),
        json!({"args": ["pr"]}),
    ] {
        assert!(run(&t, a.clone()).await.is_err(), "{a}");
    }
    assert_eq!(
        *events.lock().unwrap(),
        [
            refused("github", "not_allowed"),
            refused("github", "denied"),
            refused("github", "denied"),
            refused("github", "invalid"),
            refused("", "unknown_command"),
            refused("", "invalid"),
        ]
    );
}

#[tokio::test]
async fn events_never_carry_arguments_or_secrets() {
    let (t, events, _tmp) = tool(true).await;
    let _ = run(
        &t,
        json!({"cli": "github", "args": ["pr", "create", "--body", "hostile-text-xyz"]}),
    )
    .await;
    let _ = run(
        &t,
        json!({"cli": "github", "args": ["pr", "merge", "hostile-text-xyz"]}),
    )
    .await;
    let dump = format!("{:?}", events.lock().unwrap());
    assert!(
        !dump.contains("hostile-text-xyz") && !dump.contains(SECRET) && !dump.contains("--body"),
        "{dump}"
    );
}

#[tokio::test]
async fn asking_for_the_approval_card_is_not_a_call() {
    let (t, events, _tmp) = tool(true).await;
    assert!(t
        .approval(&json!({"cli": "github", "args": ["pr", "view"]}))
        .is_some());
    assert!(t
        .approval(&json!({"cli": "github", "args": ["pr", "merge"]}))
        .is_none());
    assert!(events.lock().unwrap().is_empty());
}
