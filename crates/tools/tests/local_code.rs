//! `execute_code` on this machine: its limits, what it leaves behind, and its calls to the other tools.
#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::{Tool, ToolCtx, ToolHost, ToolOutput};
use neo_tools::daemon::files::FilePolicy;
use neo_tools::local::{disk::Disk, Local, Scripts};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

/// The agent, as a script sees it: answers after `wait`, refuses `shell_exec`.
#[derive(Default)]
struct Agent {
    asked: Mutex<Vec<(String, Value)>>,
    wait: Duration,
}

#[async_trait::async_trait]
impl ToolHost for Agent {
    async fn call_nested(
        &self,
        session: &str,
        tool: &str,
        args: Value,
        _cancel: &CancellationToken,
    ) -> Result<ToolOutput, String> {
        assert_eq!(session, "s");
        self.asked.lock().unwrap().push((tool.into(), args));
        tokio::time::sleep(self.wait).await;
        match tool {
            "shell_exec" => Err("the user refused".into()),
            _ => Ok(ToolOutput {
                content: "1|hello".into(),
                truncated: false,
            }),
        }
    }
}

struct Env {
    dir: tempfile::TempDir,
    tool: Box<dyn Tool>,
    agent: Arc<Agent>,
}

/// `None`: no python3 on this machine.
fn env(limit: Duration, agent: Agent) -> Option<Env> {
    let Some(scripts) = Scripts::find(vec!["SOME_MODEL_KEY".into()]) else {
        neo_testkit::skip("python3 is missing");
        return None;
    };
    let dir = tempfile::tempdir().unwrap();
    let local = Local::new(Arc::new(Disk::default()), 60, FilePolicy::default());
    local.open("s", dir.path()).unwrap();
    local.allow_scripts(Scripts { limit, ..scripts });
    Some(Env {
        dir,
        tool: local.script_tool(true, false).unwrap(),
        agent: Arc::new(agent),
    })
}

fn quick() -> Option<Env> {
    env(Duration::from_secs(30), Agent::default())
}

impl Env {
    async fn run_until(&self, code: &str, cancel: CancellationToken) -> Result<String, String> {
        let (progress, mut rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let ctx = ToolCtx {
            session_id: "s".into(),
            call_id: "c".into(),
            cancel,
            progress,
            host: Some(self.agent.clone()),
        };
        let args = self.tool.prepare_args("s", json!({"code": code}));
        self.tool.call(ctx, args).await.map(|o| o.content)
    }

    async fn run(&self, code: &str) -> Result<String, String> {
        self.run_until(code, CancellationToken::new()).await
    }

    /// The numbers the script wrote in `pids`, one per line.
    fn pids(&self) -> Vec<i32> {
        let text = std::fs::read_to_string(self.dir.path().join("pids")).unwrap_or_default();
        text.lines().filter_map(|l| l.trim().parse().ok()).collect()
    }
}

fn alive(pid: i32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

fn assert_gone(pids: &[i32], how_many: usize) {
    assert_eq!(pids.len(), how_many, "{pids:?}");
    for p in pids {
        assert!(!alive(*p), "{p} still runs");
    }
}

/// Children of every kind: in the group, in a session of their own, and orphans of a process already gone.
const CHILDREN: &str = r#"
import os, subprocess, sys, time
def note(pid):
    with open("pids", "a") as f:
        f.write(f"{pid}\n")
note(subprocess.Popen(["sleep", "300"]).pid)
note(subprocess.Popen(["sleep", "301"], start_new_session=True, env={}).pid)
daemon = "import os,sys,time\nif os.fork(): os._exit(0)\nos.setsid()\nif os.fork(): os._exit(0)\nopen('pids','a').write(str(os.getpid())+chr(10))\ntime.sleep(302)"
subprocess.run([sys.executable, "-c", daemon])
while len(open("pids").readlines()) < 3:
    time.sleep(0.01)
"#;

#[tokio::test]
async fn a_script_runs_in_the_folder_and_its_calls_go_through_the_agent() {
    let Some(e) = quick() else { return };
    let out = e
        .run(
            "import neo_tools, os\nprint(os.path.realpath('.'))\nprint(neo_tools.read_file('a.txt'))\n\
             try:\n    neo_tools.terminal('rm x')\nexcept neo_tools.ToolError as e:\n    print('refused:', e)",
        )
        .await
        .unwrap();
    let folder = e.dir.path().canonicalize().unwrap();
    assert!(out.starts_with(&format!("{}\n", folder.display())), "{out}");
    assert!(out.contains("1|hello\nrefused: the user refused"), "{out}");
    assert!(out.contains("[exit code 0]\n[tool calls: 2]"), "{out}");
    assert!(out.contains("[tool calls made by the script: 2]"), "{out}");
    let asked = e.agent.asked.lock().unwrap().clone();
    assert_eq!(asked[0], ("read_file".into(), json!({"path": "a.txt"})));
    assert_eq!(asked[1].0, "shell_exec");
}

#[tokio::test]
async fn a_failing_script_says_why() {
    let Some(e) = quick() else { return };
    let err = e.run("raise ValueError('no')").await.unwrap_err();
    assert!(err.contains("ValueError: no"), "{err}");
    assert!(err.contains("[exit code 1]"), "{err}");
    let err = e.run("import sys\nsys.exit(3)").await.unwrap_err();
    assert!(err.contains("[exit code 3]"), "{err}");
}

#[tokio::test]
async fn what_a_script_defines_is_kept_for_the_next_one_only_out_of_the_folder() {
    let Some(e) = quick() else { return };
    e.run("total = 41\ndef more(n):\n    return n + 1")
        .await
        .unwrap();
    assert!(e
        .run("print(more(total))")
        .await
        .unwrap()
        .starts_with("42\n"));
    assert_eq!(std::fs::read_dir(e.dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn only_the_import_is_kept_from_a_line_that_does_more() {
    let Some(e) = quick() else { return };
    let out = e.run("import math; print('once')").await.unwrap();
    assert!(out.contains("once"), "{out}");
    let out = e.run("print(math.floor(2.5))").await.unwrap();
    assert!(out.starts_with('2') && !out.contains("once"), "{out}");
}

#[tokio::test]
async fn neither_the_keys_nor_the_settings_of_neo_reach_a_script() {
    std::env::set_var("SOME_MODEL_KEY", "sk-1");
    std::env::set_var("NEO_SOMETHING", "x");
    let Some(e) = quick() else { return };
    let out = e
        .run("import os\nprint([k for k in os.environ if k == 'SOME_MODEL_KEY' or k.startswith('NEO_')])")
        .await
        .unwrap();
    assert!(out.starts_with("[]\n"), "{out}");
}

#[tokio::test]
async fn nothing_outlives_a_script() {
    let Some(e) = quick() else { return };
    e.run(CHILDREN).await.unwrap();
    assert_gone(&e.pids(), 3);
}

#[tokio::test]
async fn a_script_that_loops_is_stopped_at_the_limit_with_its_children() {
    let Some(e) = env(Duration::from_secs(3), Agent::default()) else {
        return;
    };
    let start = Instant::now();
    let err = e.run(&format!("{CHILDREN}\nwhile True: pass")).await;
    let err = err.unwrap_err();
    assert!(err.contains("[killed: time limit of 3 s reached]"), "{err}");
    assert!(start.elapsed() < Duration::from_secs(15));
    assert_gone(&e.pids(), 3);
}

#[tokio::test]
async fn a_cancelled_script_leaves_nothing() {
    let Some(e) = quick() else { return };
    let cancel = CancellationToken::new();
    let code = format!("{CHILDREN}\ntime.sleep(300)");
    let ready = async {
        while e.pids().len() < 3 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cancel.cancel();
    };
    let (r, ()) = tokio::join!(e.run_until(&code, cancel.clone()), ready);
    assert!(r.unwrap_err().contains("the call was cancelled"));
    assert_gone(&e.pids(), 3);
}

#[tokio::test]
async fn a_dropped_call_leaves_nothing() {
    let Some(e) = quick() else { return };
    let code = format!("{CHILDREN}\ntime.sleep(300)");
    tokio::select! {
        r = e.run(&code) => panic!("{r:?}"),
        () = async {
            while e.pids().len() < 3 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        } => {}
    }
    assert_gone(&e.pids(), 3);
}

#[tokio::test]
async fn waiting_for_an_answer_does_not_count() {
    let slow = Agent {
        wait: Duration::from_secs(3),
        ..Agent::default()
    };
    let Some(e) = env(Duration::from_secs(2), slow) else {
        return;
    };
    let out = e
        .run("import neo_tools\nprint(neo_tools.read_file('a'))")
        .await;
    assert!(out.unwrap().contains("1|hello"));
}

#[tokio::test]
async fn the_card_says_that_nothing_is_isolated_and_is_asked_each_time() {
    let Some(e) = quick() else { return };
    let card = e.tool.approval(&json!({"code": "print(1)"})).unwrap();
    assert!(card.description.contains("as you, without isolation"));
    assert_eq!(card.command, "print(1)");
    assert!(!card.allow_session && !card.allow_permanent);
}
