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

async fn latest_session(home: &Path) -> String {
    let store = neo_store::Store::open(&home.join(neo_server::DB_FILE)).unwrap();
    let page = store
        .session_page(neo_store::SessionQuery {
            limit: 1,
            offset: 0,
            min_messages: 0,
            archived: neo_store::ArchivedFilter::Include,
            order: neo_store::SessionOrder::Recent,
        })
        .await
        .unwrap();
    page.rows[0].id.0.clone()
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
    let session = latest_session(home.path()).await;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_workflow_is_seen_and_resumed_from_the_command_line() {
    let fake = FakeLlm::start_routed(vec![
        (
            "The long work",
            vec![
                Scripted::Hang("…".into()),
                Scripted::Text(vec!["all done".into()]),
            ],
        ),
        (
            "go",
            vec![
                Scripted::ToolCalls(vec![ScriptedToolCall {
                    id: "w".into(),
                    name: "workflow".into(),
                    args_json:
                        json!({"title": "Long", "tasks": [{"id": "a", "goal": "The long work"}]})
                            .to_string(),
                }]),
                Scripted::Text(vec!["Dispatched.".into()]),
                Scripted::Text(vec!["Reported.".into()]),
            ],
        ),
    ]);
    let home = tempfile::tempdir().unwrap();
    let sockets = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
    let socket: PathBuf = sockets.path().join("t.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    tokio::spawn(serve(
        listener,
        Arc::new(Runner::default()),
        ServerCaps::default(),
    ));
    let mut config = Config::default_for(home.path());
    config.llm.base_url = format!("{}/v1", fake.base_url);
    config.llm.model = "fake-model".into();
    config.tools.enabled = true;
    config.tools.socket = socket;
    config.delegation.workflow.enabled = true;
    // Nobody answers the card of the graph in a pipe.
    config.tools.allow.always = vec!["workflow:run".into()];
    config.save_atomic(home.path()).unwrap();

    let mut child = command(home.path(), &["chat", "--yolo", "-q", "go"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    while fake.requests_for("The long work").is_empty() {
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "no agent started"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let session = latest_session(home.path()).await;
    let seen = neo(home.path(), &["sessions", "workflows", &session]).await;
    let text = out(&seen);
    assert!(text.contains("interrupted"), "{text}");
    let run = text
        .split_whitespace()
        .find(|w| w.starts_with("wf_"))
        .unwrap()
        .to_owned();

    let resumed = neo(
        home.path(),
        &["sessions", "resume", &session, "--workflow", &run],
    )
    .await;
    assert!(resumed.status.success(), "{}", out(&resumed));
    let after = neo(home.path(), &["sessions", "workflows", &session]).await;
    assert!(out(&after).contains("completed"), "{}", out(&after));

    // Both passes under the id of the run, with the end nobody saw and the restart between them.
    let told = ["sessions", "trace", &session, "--timeline", &run];
    let told = neo(home.path(), &told).await;
    let text = out(&told);
    assert!(told.status.success(), "{text}");
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}: {text}"));
    let cut = at(&format!(
        "workflow {run}  delegate  interrupted  end unknown"
    ));
    let again = at(&format!("workflow {run}  resume  ok"));
    assert!(cut < at("-- neo restarted --") && at("-- neo restarted --") < again);
    assert!(!text.contains("The long work"), "{text}");
    let sent = ["sessions", "trace", &session, "--timeline", &run, "--otlp"];
    let sent = neo(home.path(), &sent).await;
    let doc: serde_json::Value = serde_json::from_slice(&sent.stdout).unwrap();
    let spans = &doc["resourceSpans"][0]["scopeSpans"][0]["spans"];
    let linked = |s: &serde_json::Value| s["name"] == "workflow" && s["links"].is_array();
    assert!(spans.as_array().unwrap().iter().any(linked), "{doc}");
}
