//! The full path of the session's own folder, written by the model: what the card shows, what a rule matches and
//! what the daemon receives.
#![cfg(unix)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use neo_core::{Tool, ToolCtx};
use neo_tools::client::{BoxFuture, ClientCaps, ToolClient, WorkspaceResolver, WorkspaceRoute};
use neo_tools::proxy::proxy_tools;
use neo_tools::wire::{Request, Response};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

const HOME: &str = "/var/lib/neo-tools/workspaces/p_default";

/// The profile's workspace, then a shared one once the session has moved.
struct Moving(Arc<AtomicBool>);

impl WorkspaceResolver for Moving {
    fn route<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Option<WorkspaceRoute>> {
        let moved = self.0.load(Ordering::SeqCst);
        Box::pin(async move {
            Some(WorkspaceRoute {
                key: if moved { "s_docs" } else { "p_default" }.into(),
                daemon: "default".into(),
                readonly: false,
            })
        })
    }
}

/// Answers every call with the arguments it received.
fn serve(listener: UnixListener) {
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = s.into_split();
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut b = match Request::parse(line.as_bytes()) {
                        Ok(Request::Exec { call_id, args, .. }) => {
                            serde_json::to_vec(&Response::Result {
                                call_id,
                                ok: true,
                                content: args.to_string(),
                                truncated: false,
                            })
                            .unwrap()
                        }
                        _ => b"{\"op\":\"pong\"}".to_vec(),
                    };
                    b.push(b'\n');
                    let _ = w.write_all(&b).await;
                }
            });
        }
    });
}

async fn run(tool: &dyn Tool, args: Value) -> Result<Value, String> {
    let (progress, _rx) = tokio::sync::mpsc::channel(4);
    let ctx = ToolCtx {
        session_id: "s1".into(),
        call_id: "c".into(),
        cancel: Default::default(),
        progress,
        host: None,
    };
    let out = tool.call(ctx, args).await?;
    Ok(serde_json::from_str(&out.content).unwrap())
}

#[tokio::test]
async fn the_card_and_the_daemon_get_the_call_without_the_path_of_the_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("t.sock");
    serve(UnixListener::bind(&socket).unwrap());
    let client = ToolClient::connect(&socket, ClientCaps::default());
    let moved = Arc::new(AtomicBool::new(false));
    client.set_workspace_resolver(Arc::new(Moving(moved.clone())));
    for _ in 0..200 {
        if client.is_available() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let tools = proxy_tools(Arc::new(client));
    let tool = |n: &str| tools.iter().find(|t| t.name() == n).unwrap();
    let shell = tool("shell_exec");
    let long = json!({"command": format!("cd {HOME} && npm test")});

    // The folder of the session is not known before its first call: nothing is guessed.
    assert_eq!(
        shell.prepare_args("s1", long.clone())["command"],
        long["command"]
    );
    run(shell, json!({"command": "pwd"})).await.unwrap();

    let args = shell.prepare_args("s1", long.clone());
    let card = shell.approval(&args).unwrap();
    assert_eq!(card.command, "npm test");
    assert_eq!(card.pattern_key, "shell_exec:npm test");
    let sent = run(shell, args.clone()).await.unwrap();
    assert_eq!(sent["command"], "npm test");
    assert_eq!(
        sent.get("own_folder"),
        None,
        "the daemon does not get the mark: {sent}"
    );

    // The file tools refused this path: it is read as the relative one.
    let read = tool("read_file");
    let path = |p: String| read.prepare_args("s1", json!({ "path": p }))["path"].clone();
    assert_eq!(path(format!("{HOME}/src/a.rs")), "src/a.rs");
    assert_eq!(
        path(format!("{HOME}/@types/a.ts")),
        "@workspace/@types/a.ts"
    );
    assert_eq!(path("/etc/passwd".into()), "/etc/passwd");
    let write = tool("write_file");
    let w = write.prepare_args(
        "s1",
        json!({"path": format!("{HOME}/a.txt"), "content": "x"}),
    );
    assert_eq!(write.approval(&w).unwrap().pattern_key, "write_file:a.txt");

    // Another session of the same server knows nothing of this folder; the model cannot set the mark.
    assert_eq!(
        shell.prepare_args("s2", long.clone())["command"],
        long["command"]
    );
    let forged = json!({"command": "ls", "own_folder": "p_default"});
    assert_eq!(shell.prepare_args("s1", forged).get("own_folder"), None);

    // The session moves between the card and the call: the shortened command would run elsewhere.
    moved.store(true, Ordering::SeqCst);
    let e = run(shell, args).await.unwrap_err();
    assert!(e.starts_with("not run:"), "{e}");
    // The next one is not shortened for a folder the session has left.
    run(shell, json!({"command": "pwd"})).await.unwrap();
    assert_eq!(
        shell.prepare_args("s1", long.clone())["command"],
        long["command"]
    );
}
