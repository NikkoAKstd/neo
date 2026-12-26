//! End to end: the server's proxy tools talk to the real daemon library over a
//! temporary unix socket, and the daemon touches real files (Linux only).
#![cfg(target_os = "linux")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_core::{Tool, ToolCtx};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::server::{serve, ServerCaps};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::DaemonRunner;
use neo_tools::proxy::ProxyTool;
use serde_json::{json, Value};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn ctx(session: &str, call: &str) -> ToolCtx {
    let (tx, _rx) = mpsc::channel(8);
    ToolCtx {
        session_id: session.into(),
        call_id: call.into(),
        cancel: CancellationToken::new(),
        progress: tx,
        host: None,
    }
}

async fn call(
    client: &Arc<ToolClient>,
    tool: &str,
    session: &str,
    args: Value,
) -> Result<String, String> {
    let t = ProxyTool::new(client.clone(), tool).unwrap();
    t.call(ctx(session, "call_1"), args)
        .await
        .map(|o| o.content)
}

#[tokio::test]
async fn a_tool_turn_goes_through_proxy_daemon_and_files() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("secret"), "TOP SECRET").unwrap();
    let ws_root = tmp.path().join("ws");
    let root = Arc::new(WorkspaceRoot::open(&ws_root, 200 * 1024 * 1024).unwrap());
    let sock = tmp.path().join("tools.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    tokio::spawn(serve(
        listener,
        Arc::new(DaemonRunner::new(root, ws_root.clone(), None)),
        ServerCaps::default(),
    ));

    let client = Arc::new(ToolClient::connect(&sock, ClientCaps::default()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !client.is_available() {
        assert!(Instant::now() < deadline, "daemon not reachable");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let out = call(
        &client,
        "write_file",
        "sess_a",
        json!({"path": "notes/a.md", "content": "hello\nworld\n"}),
    )
    .await
    .unwrap();
    assert!(out.contains("12 bytes"), "{out}");
    assert_eq!(
        std::fs::read_to_string(ws_root.join("sess_a/notes/a.md")).unwrap(),
        "hello\nworld\n"
    );
    let out = call(
        &client,
        "read_file",
        "sess_a",
        json!({"path": "notes/a.md"}),
    )
    .await
    .unwrap();
    assert_eq!(out, "1|hello\n2|world\n");
    call(
        &client,
        "patch_file",
        "sess_a",
        json!({"path": "notes/a.md", "old_string": "world", "new_string": "there"}),
    )
    .await
    .unwrap();
    let out = call(
        &client,
        "search_files",
        "sess_a",
        json!({"pattern": "there"}),
    )
    .await
    .unwrap();
    assert!(out.contains("notes/a.md\n2:"), "{out}");
    let out = call(&client, "list_dir", "sess_a", json!({"depth": 2}))
        .await
        .unwrap();
    assert!(out.contains("notes/a.md"), "{out}");

    // The code tool: offered by the server as its own proxy tool, answered by the daemon, never asked.
    let intel = ProxyTool::code_intel_tool(client.clone(), None);
    assert_eq!(intel.schema()["name"], "code_intel");
    let ask = json!({"action": "definition", "symbol": "serve"});
    assert!(intel.approval(&ask).is_none());
    call(
        &client,
        "write_file",
        "sess_a",
        json!({"path": "app/main.py", "content": "def serve():\n    pass\n"}),
    )
    .await
    .unwrap();
    let out = call(&client, "code_intel", "sess_a", ask).await.unwrap();
    assert!(out.ends_with("app/main.py\n1: def serve()"), "{out}");
    let e = call(&client, "code_intel", "sess_a", json!({"action": "rename"}))
        .await
        .unwrap_err();
    assert!(e.contains("definition, references or diagnostics"), "{e}");

    // Sessions are isolated, escapes fail as tool errors.
    let e = call(
        &client,
        "read_file",
        "sess_b",
        json!({"path": "../sess_a/notes/a.md"}),
    )
    .await;
    assert!(e.is_err());
    let e = call(
        &client,
        "read_file",
        "sess_a",
        json!({"path": "../../secret"}),
    )
    .await
    .unwrap_err();
    assert!(!e.contains("TOP SECRET"));
    // No delegated cgroup here: shell_exec is routed to the shell runner,
    // which refuses to run unconfined.
    let e = call(
        &client,
        "shell_exec",
        "sess_a",
        json!({"command": "touch ran"}),
    )
    .await
    .unwrap_err();
    assert!(e.contains("cgroup"), "{e}");
    assert!(!ws_root.join("sess_a/ran").exists());

    client.workspace_drop("sess_a").await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while ws_root.join("sess_a").exists() {
        assert!(Instant::now() < deadline, "workspace not dropped");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
