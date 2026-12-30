//! A command stopped by its cancellation, or because neo leaves. Alone in its process: leaving stops every call.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use neo_core::ToolCtx;
use neo_tools::daemon::files::FilePolicy;
use neo_tools::local::{disk::Disk, proc, Local, Scripts};
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn alive(pid: i32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

/// A command: what it detached goes with it when it is stopped, and when neo itself leaves.
#[tokio::test]
async fn a_stopped_command_takes_what_it_detached() {
    let dir = tempfile::tempdir().unwrap();
    let local = Local::new(Arc::new(Disk::default()), 60, FilePolicy::default());
    local.open("s", dir.path()).unwrap();
    let tools = local.tools();
    let shell = tools.iter().find(|t| t.name() == "shell_exec").unwrap();
    if Scripts::find(vec![]).is_none() {
        return neo_testkit::skip("python3 is missing");
    }
    let command = "python3 -c \"import subprocess; print(subprocess.Popen(['sleep','300'],start_new_session=True).pid)\" \
                   > pids; sleep 301 & echo $! >> pids; echo done > ready; sleep 302";
    for by_leaving in [false, true] {
        let ready = dir.path().join("ready");
        let _ = std::fs::remove_file(&ready);
        let (progress, _rx) = tokio::sync::mpsc::channel(64);
        let cancel = CancellationToken::new();
        let ctx = ToolCtx {
            session_id: "s".into(),
            call_id: "c".into(),
            cancel: cancel.clone(),
            progress,
            host: None,
        };
        let stop = async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if by_leaving {
                proc::stop_all();
            } else {
                cancel.cancel();
            }
        };
        let (r, ()) = tokio::join!(shell.call(ctx, json!({"command": command})), stop);
        let out = r.unwrap().content;
        assert!(out.contains("[killed"), "{out}");
        let text = std::fs::read_to_string(dir.path().join("pids")).unwrap();
        let pids: Vec<i32> = text.lines().map(|l| l.parse().unwrap()).collect();
        assert_eq!(pids.len(), 2);
        for p in pids {
            assert!(!alive(p), "{p} still runs");
        }
    }
}
