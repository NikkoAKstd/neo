//! A turn of `neo` cut off by the death of the process: seen, settled and gone on with from the
//! command line, without running its call twice.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output as Ran, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use neo_store::config::Config;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::daemon::server::{serve, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::json;

/// The first write never comes back: the process is killed while it is out.
#[derive(Default)]
struct Runner {
    writes: Mutex<usize>,
}

#[async_trait]
impl ToolRunner for Runner {
    async fn exec(&self, call: ExecCall, _ctx: CallCtx) -> Result<Output, String> {
        if call.tool == "write_file" {
            *self.writes.lock().unwrap() += 1;
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
        Ok(Output {
            ok: true,
            content: "ok".into(),
            truncated: false,
        })
    }
    async fn drop_workspace(&self, _session_id: &str) -> Result<(), String> {
        Ok(())
    }
}

fn command(home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_neo"));
    c.args(args)
        .env("NEO_HOME", home)
        .env_remove("NEO_DATA_DIR")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    c
}

async fn neo(home: &Path, args: &[&str]) -> Ran {
    let mut c = command(home, args);
    tokio::task::spawn_blocking(move || c.output().unwrap())
        .await
        .unwrap()
}

fn out(r: &Ran) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&r.stdout),
        String::from_utf8_lossy(&r.stderr)
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_turn_is_settled_and_resumed_from_the_command_line() {
    let fake = FakeLlm::start(vec![
        Scripted::ToolCalls(vec![ScriptedToolCall {
            id: "c1".into(),
            name: "write_file".into(),
            args_json: json!({"path": "a.txt", "content": "x"}).to_string(),
        }]),
        Scripted::Text(vec!["finished".into()]),
    ]);
    let home = tempfile::tempdir().unwrap();
    let sockets = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let socket: PathBuf = sockets.path().join("t.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let runner = Arc::new(Runner::default());
    tokio::spawn(serve(listener, runner.clone(), ServerCaps::default()));

    let mut config = Config::default_for(home.path());
    config.llm.base_url = format!("{}/v1", fake.base_url);
    config.llm.model = "fake-model".into();
    config.tools.enabled = true;
    config.tools.socket = socket;
    config.save_atomic(home.path()).unwrap();

    let mut child = command(home.path(), &["chat", "--yolo", "-q", "write it"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    while *runner.writes.lock().unwrap() == 0 {
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "the call never came"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let store = neo_store::Store::open(&home.path().join(neo_server::DB_FILE)).unwrap();
    let session = store
        .session_page(neo_store::SessionQuery {
            limit: 1,
            offset: 0,
            min_messages: 0,
            archived: neo_store::ArchivedFilter::Include,
            order: neo_store::SessionOrder::Recent,
        })
        .await
        .unwrap()
        .rows[0]
        .id
        .0
        .clone();

    // While the process lives, its turn is going on: nobody takes it over.
    let seen = neo(home.path(), &["sessions", "runs", &session]).await;
    assert!(out(&seen).contains("running"), "{}", out(&seen));

    child.kill().unwrap();
    child.wait().unwrap();

    let seen = neo(home.path(), &["sessions", "runs", &session]).await;
    let text = out(&seen);
    assert!(text.contains("UNKNOWN OUTCOME"), "{text}");
    assert!(text.contains("neo sessions reconcile"), "{text}");

    // Not before a person has said what happened, and never by default.
    let early = neo(home.path(), &["sessions", "resume", &session]).await;
    assert!(!early.status.success(), "{}", out(&early));
    let silent = neo(home.path(), &["sessions", "reconcile", &session, "1"]).await;
    assert!(!silent.status.success(), "{}", out(&silent));

    let settled = neo(
        home.path(),
        &["sessions", "reconcile", &session, "1", "--done"],
    )
    .await;
    assert!(settled.status.success(), "{}", out(&settled));

    let resumed = neo(home.path(), &["sessions", "resume", &session]).await;
    assert!(resumed.status.success(), "{}", out(&resumed));
    assert!(out(&resumed).contains("finished"), "{}", out(&resumed));
    assert_eq!(*runner.writes.lock().unwrap(), 1, "the call ran twice");
}
