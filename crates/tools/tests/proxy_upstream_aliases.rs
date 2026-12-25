//! Les arguments d'upstream (`timeout`, `workdir`, `notify`, `heartbeat`, `session_id`, chemins
//! absolus d'une racine déclarée) sont ramenés aux arguments de l'outil, sans rien élargir.
#![cfg(unix)]

use std::sync::Arc;

use neo_core::Tool;
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::process::ProcPolicy;
use neo_tools::proxy::{proxy_tools_with_roots, ProxyTool, RootsView};
use serde_json::{json, Value};

struct Roots;

impl RootsView for Roots {
    fn has_roots(&self) -> bool {
        true
    }
    fn root_cwd(&self, _s: &str) -> Option<String> {
        None
    }
    fn designate_path(&self, abs: &str) -> Option<String> {
        abs.strip_prefix("/srv/projects")
            .map(|rel| format!("@projects{}", rel.trim_end_matches('/')))
    }
}

fn tool(name: &str, proc_on: bool) -> ProxyTool {
    let client = Arc::new(ToolClient::connect(
        "/nonexistent/neo-test.sock",
        ClientCaps::default(),
    ));
    let policy = ProcPolicy {
        enabled: true,
        max_session: 4,
        max_total: 16,
        lifetime_s: 3600,
        pty: false,
    };
    if name == "process" {
        return ProxyTool::process_tool(client, policy, Some(Arc::new(Roots)));
    }
    let mut t = proxy_tools_with_roots(client, 60, Some(Arc::new(Roots)))
        .into_iter()
        .find(|t| t.name() == name)
        .unwrap();
    if proc_on {
        t = t.with_proc(ProcPolicy {
            enabled: true,
            max_session: 4,
            max_total: 16,
            lifetime_s: 3600,
            pty: false,
        });
    }
    t
}

fn prep(name: &str, proc_on: bool, args: Value) -> Value {
    tool(name, proc_on).prepare_args("s", args)
}

#[tokio::test]
async fn terminal_arguments_become_shell_exec_arguments() {
    let a = prep(
        "shell_exec",
        false,
        json!({"command": "ls", "timeout": 120, "workdir": "/srv/projects/app"}),
    );
    assert_eq!(a["timeout_s"], 120);
    assert_eq!(a["cwd"], "@projects/app");
    assert!(a.get("timeout").is_none() && a.get("workdir").is_none());
    // The foreground ceiling holds: more than 300 s is clamped without background processes.
    let a = prep(
        "shell_exec",
        false,
        json!({"command": "make", "timeout": 900}),
    );
    assert_eq!(a["timeout_s"], 300);
    assert!(a.get("background").is_none());
    // With background processes enabled, upstream's behaviour: a tracked process that notifies.
    let a = prep(
        "shell_exec",
        true,
        json!({"command": "make", "timeout": 900}),
    );
    assert_eq!(a["background"], true);
    assert_eq!(a["notify_on_complete"], true);
    assert!(a.get("timeout_s").is_none());
}

#[tokio::test]
async fn a_workdir_outside_every_root_is_not_widened() {
    let a = prep(
        "shell_exec",
        false,
        json!({"command": "ls", "workdir": "/etc"}),
    );
    // Kept as written: the daemon refuses it (never mapped to something else).
    assert_eq!(a["cwd"], "/etc");
    let a = prep("shell_exec", false, json!({"command": "ls", "cwd": "/etc"}));
    assert_eq!(a["cwd"], "/etc");
}

#[tokio::test]
async fn notify_and_heartbeat_map_to_the_background_options() {
    let a = prep(
        "shell_exec",
        true,
        json!({"command": "x", "background": true, "notify": true, "heartbeat": 120}),
    );
    assert_eq!(a["notify_on_complete"], true);
    assert_eq!(a["heartbeat_s"], 120);
    let a = prep(
        "shell_exec",
        true,
        json!({"command": "x", "background": true, "notify": ["ready"]}),
    );
    assert_eq!(a["watch_patterns"], json!(["ready"]));
    // The model's explicit native option wins.
    let a = prep(
        "shell_exec",
        true,
        json!({"command": "x", "background": true, "notify": true, "notify_on_complete": false}),
    );
    assert_eq!(a["notify_on_complete"], false);
}

#[tokio::test]
async fn process_manage_arguments() {
    let a = prep(
        "process",
        true,
        json!({"action": "close", "session_id": "p1", "timeout": 5}),
    );
    assert_eq!(a["action"], "close_stdin");
    assert_eq!(a["id"], "p1");
    assert_eq!(a["timeout_s"], 5);
}

#[tokio::test]
async fn absolute_paths_inside_a_root_become_root_paths_and_others_stay_refused() {
    for name in [
        "read_file",
        "write_file",
        "patch_file",
        "list_dir",
        "search_files",
    ] {
        let a = prep(
            name,
            false,
            json!({"path": "/srv/projects/app/src/main.rs", "pattern": "x"}),
        );
        assert_eq!(a["path"], "@projects/app/src/main.rs", "{name}");
        let a = prep(name, false, json!({"path": "/etc/passwd", "pattern": "x"}));
        assert_eq!(a["path"], "/etc/passwd", "{name}");
        // A relative path is never touched.
        let a = prep(name, false, json!({"path": "src/a.rs", "pattern": "x"}));
        assert_eq!(a["path"], "src/a.rs", "{name}");
    }
}
