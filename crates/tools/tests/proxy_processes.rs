//! Outils proxy : `process`, `shell_exec` en arrière-plan, `checkpoint`, patch
//! multi-fichiers. Rien ne dépend d'un démon : schémas, approbations, plancher, arguments du
//! serveur.
#![cfg(unix)]

use std::sync::Arc;

use neo_core::approval::{ApprovalPolicy, Op};
use neo_core::{Tool, ToolCtx};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::checkpoint::CpLimits;
use neo_tools::daemon::files::FilePolicy;
use neo_tools::daemon::process::ProcPolicy;
use neo_tools::proxy::{proxy_tools, ProxyTool};
use serde_json::{json, Value};

fn client() -> Arc<ToolClient> {
    Arc::new(ToolClient::connect(
        "/nonexistent/neo-test.sock",
        ClientCaps::default(),
    ))
}

fn tool(name: &str) -> ProxyTool {
    ProxyTool::new(client(), name).unwrap()
}

fn ctx() -> ToolCtx {
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: tokio_util::sync::CancellationToken::new(),
        progress: tx,
        host: None,
    }
}

fn proc(pty: bool) -> ProcPolicy {
    ProcPolicy {
        enabled: true,
        max_session: 4,
        max_total: 16,
        lifetime_s: 3600,
        pty,
    }
}

fn files(multi: bool, cp: bool) -> FilePolicy {
    FilePolicy {
        read_before_write: true,
        refuse_binary: true,
        fuzzy_patch: false,
        syntax_check: false,
        multi_patch: multi,
        checkpoints: cp.then_some(CpLimits {
            max_n: 20,
            max_bytes: 1 << 24,
        }),
    }
}

fn props(s: &Value) -> Vec<String> {
    let mut k: Vec<String> = s["parameters"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    k.sort();
    k
}

#[tokio::test]
async fn the_default_tool_set_and_schemas_do_not_change_without_the_settings() {
    // `process` and `checkpoint` are not among the always-offered proxy tools.
    let names: Vec<String> = proxy_tools(client())
        .iter()
        .map(|t| t.name().to_string())
        .collect();
    assert_eq!(names.len(), 7);
    assert!(!names.contains(&"process".to_string()) && !names.contains(&"checkpoint".to_string()));
    // Same frozen schemas as before.
    assert_eq!(
        props(&tool("shell_exec").schema()),
        ["command", "timeout_s"]
    );
    assert_eq!(
        props(&tool("patch_file").schema()),
        ["new_string", "old_string", "path", "replace_all"]
    );
    // Even with the guards on, `patch_file` only grows `patch` when multi_patch is on.
    let t = tool("patch_file").with_files(files(false, true));
    assert_eq!(
        props(&t.schema()),
        ["new_string", "old_string", "path", "replace_all"]
    );
    let t = tool("patch_file").with_files(files(true, false));
    assert_eq!(
        props(&t.schema()),
        ["new_string", "old_string", "patch", "path", "replace_all"]
    );
    assert_eq!(t.schema()["parameters"]["required"], json!([]));
}

#[tokio::test]
async fn shell_exec_offers_background_options_only_when_enabled() {
    let t = tool("shell_exec").with_proc(proc(false));
    assert_eq!(
        props(&t.schema()),
        [
            "background",
            "command",
            "heartbeat_s",
            "notify_on_complete",
            "timeout_s",
            "watch_patterns"
        ]
    );
    let t = tool("shell_exec").with_proc(proc(true));
    assert!(props(&t.schema()).contains(&"pty".to_string()));
    // A disabled policy offers nothing.
    let mut p = proc(true);
    p.enabled = false;
    let t = tool("shell_exec").with_proc(p);
    assert_eq!(props(&t.schema()), ["command", "timeout_s"]);
}

#[tokio::test]
async fn the_process_schema_names_every_action() {
    let s = tool("process").with_proc(proc(false)).schema();
    let actions: Vec<&str> = s["parameters"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "list",
            "poll",
            "log",
            "wait",
            "write",
            "submit",
            "close_stdin",
            "resize",
            "kill",
            "forget"
        ]
    );
    assert_eq!(s["parameters"]["additionalProperties"], false);
}

#[tokio::test]
async fn the_server_sets_proc_and_fp_and_drops_the_models_values() {
    let sh = tool("shell_exec").with_proc(proc(false));
    let a = sh.prepare_args(
        "s",
        json!({"command": "x", "background": true, "proc": {"enabled": true, "max_session": 999,
               "max_total": 999, "lifetime_s": 99999, "pty": true}}),
    );
    assert_eq!(a["proc"]["max_session"], 4);
    assert_eq!(a["proc"]["pty"], false);
    // Disabled: the model's value is simply removed.
    let sh = tool("shell_exec");
    let a = sh.prepare_args("s", json!({"command": "x", "proc": {"enabled": true}}));
    assert!(a.get("proc").is_none());
    // fp: the model cannot turn the guards off.
    let w = tool("write_file").with_files(files(false, false));
    let a = w.prepare_args(
        "s",
        json!({"path": "a", "content": "", "fp": {"read_before_write": false}}),
    );
    assert_eq!(a["fp"]["read_before_write"], true);
    assert_eq!(a["fp"]["refuse_binary"], true);
    // Every guard off: no `fp` at all, the daemon call is exactly what it was before.
    let inert = tool("write_file").with_files(FilePolicy::default());
    let a = inert.prepare_args(
        "s",
        json!({"path": "a", "content": "", "fp": {"refuse_binary": true}}),
    );
    assert!(a.get("fp").is_none(), "{a}");
}

#[tokio::test]
async fn background_and_process_are_refused_without_the_policy() {
    let e = tool("shell_exec")
        .call(ctx(), json!({"command": "x", "background": true}))
        .await
        .unwrap_err();
    assert!(e.contains("disabled"), "{e}");
    let e = tool("process")
        .call(ctx(), json!({"action": "list"}))
        .await
        .unwrap_err();
    assert!(e.contains("disabled"), "{e}");
    let e = tool("checkpoint")
        .call(ctx(), json!({"action": "list"}))
        .await
        .unwrap_err();
    assert!(e.contains("disabled"), "{e}");
}

#[tokio::test]
async fn a_background_start_has_the_same_card_key_as_a_foreground_command() {
    let t = tool("shell_exec").with_proc(proc(false));
    let fg = t.approval(&json!({"command": "make"})).unwrap();
    let bg = t
        .approval(&json!({"command": "make", "background": true}))
        .unwrap();
    assert_eq!(fg.pattern_key, bg.pattern_key);
    assert_eq!(fg.command, bg.command);
    assert!(bg.description.contains("BACKGROUND"), "{}", bg.description);
    assert!(!fg.description.contains("BACKGROUND"));
}

#[tokio::test]
async fn process_asks_a_card_only_for_what_a_process_reads() {
    let t = tool("process").with_proc(proc(false));
    for a in [
        "list",
        "poll",
        "log",
        "wait",
        "kill",
        "close_stdin",
        "resize",
        "forget",
    ] {
        assert!(
            t.approval(&json!({"action": a, "id": "p1", "rows": 1, "cols": 1}))
                .is_none(),
            "{a}"
        );
    }
    let w = t
        .approval(&json!({"action": "write", "id": "p1", "data": "ls -la\n"}))
        .unwrap();
    // Judged like a command: same key, so the same floor, deny rules and allowlist apply.
    assert_eq!(w.pattern_key, "shell_exec:ls -la");
    assert!(w.description.contains("p1"));
    let s = t
        .approval(&json!({"action": "submit", "id": "p1", "data": "x"}))
        .unwrap();
    assert_eq!(s.pattern_key, "shell_exec:x");
    // An over-long input is refused without a card.
    assert!(t
        .approval(&json!({"action": "write", "id": "p1", "data": "a".repeat(5000)}))
        .is_none());
}

#[tokio::test]
async fn text_sent_to_a_process_meets_the_same_hardline_floor_as_a_command() {
    let t = tool("process").with_proc(proc(false));
    let w = t
        .approval(&json!({"action": "submit", "id": "p1", "data": "rm -rf /"}))
        .unwrap();
    let op = Op::from_spec(&w).expect("a shell-like action");
    assert!(
        ApprovalPolicy::default().floor(&op).is_some(),
        "stdin text must hit the floor of commands"
    );
}

#[tokio::test]
async fn a_multi_file_patch_has_one_card_for_all_its_paths_and_no_permanent_approval() {
    let t = tool("patch_file").with_files(files(true, false));
    let patch =
        "*** Begin Patch\n*** Update File: a.txt\n@@\n-x\n+y\n*** Add File: sub/b.txt\n+n\n\
                 *** End Patch";
    let c = t.approval(&json!({"patch": patch})).unwrap();
    assert!(
        c.command.contains("a.txt") && c.command.contains("sub/b.txt"),
        "{}",
        c.command
    );
    assert!(
        c.pattern_key.starts_with("patch_files:"),
        "{}",
        c.pattern_key
    );
    assert!(!c.allow_permanent);
    // Never mistaken for a single-file key by the policy.
    assert!(Op::from_spec(&c).is_none());
    // Disabled or malformed: no card, the call is refused.
    let off = tool("patch_file").with_files(files(false, false));
    assert!(off.approval(&json!({"patch": patch})).is_none());
    assert!(t
        .approval(&json!({"patch": "*** Update File: x\n"}))
        .is_none());
    assert!(t
        .approval(&json!({"patch": patch, "path": "a.txt"}))
        .is_none());
}

#[tokio::test]
async fn a_multi_file_patch_to_a_protected_path_is_blocked_before_any_card() {
    let t = tool("patch_file").with_files(files(true, false));
    for bad in ["/etc/passwd", "home/u/.ssh/id_rsa", "x/.netrc"] {
        let patch = format!("*** Add File: ok.txt\n+a\n*** Add File: {bad}\n+b\n");
        let e = t.call(ctx(), json!({"patch": patch})).await.unwrap_err();
        assert!(e.starts_with("BLOCKED"), "{bad}: {e}");
    }
}

#[tokio::test]
async fn checkpoint_restore_is_judged_like_writing_the_file() {
    let t = tool("checkpoint").with_files(files(false, true));
    assert!(t.approval(&json!({"action": "list"})).is_none());
    assert!(t.approval(&json!({"action": "diff", "id": "c1"})).is_none());
    let r = t
        .approval(&json!({"action": "restore", "id": "c1", "path": "./src//a.rs"}))
        .unwrap();
    assert_eq!(r.pattern_key, "write_file:src/a.rs");
    // A protected path meets the write floor through the same key.
    let r = t
        .approval(&json!({"action": "restore", "id": "c1", "path": "/etc/hosts"}))
        .unwrap();
    assert!(ApprovalPolicy::default()
        .floor(&Op::from_spec(&r).unwrap())
        .is_some());
    // Restore needs both id and path.
    assert!(t
        .approval(&json!({"action": "restore", "id": "c1"}))
        .is_none());
}

/// `tools.shell.compact_output`: a card for every command but the plain re-reading of an output
/// that was shortened, which only the daemon's own rtk serves.
#[tokio::test]
async fn reading_a_shortened_output_again_needs_no_card() {
    let on = tool("shell_exec").with_compact_output(true);
    let off = tool("shell_exec");
    let recall = json!({"command": "rtk recall 70225f4458a83f44 --full"});
    assert!(on.approval(&recall).is_none());
    assert!(off.approval(&recall).is_some());
    for command in ["cargo test", "rtk recall 70225f44; id", "rtk run id"] {
        assert!(
            on.approval(&json!({"command": command})).is_some(),
            "{command}"
        );
    }
    let background = json!({"command": "rtk recall 70225f44", "background": true});
    assert!(on.with_proc(proc(false)).approval(&background).is_some());
    let text = |t: ProxyTool| t.schema()["description"].as_str().unwrap().to_string();
    assert!(text(tool("shell_exec").with_compact_output(true)).contains("rtk recall"));
    assert!(!text(off).contains("rtk"));
}
