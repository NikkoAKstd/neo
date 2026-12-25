//! Proxy tool schemas and approval rule (no daemon needed).
#![cfg(unix)]

use std::sync::Arc;

use neo_core::{Tool, ToolCtx};
use neo_tools::client::{ClientCaps, ToolClient};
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

#[tokio::test]
async fn exactly_the_seven_tools_in_order() {
    let names: Vec<String> = proxy_tools(client())
        .iter()
        .map(|t| t.name().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "read_file",
            "list_dir",
            "search_files",
            "write_file",
            "patch_file",
            "shell_exec",
            "web_fetch"
        ]
    );
    assert!(ProxyTool::new(client(), "clarify").is_none());
}

fn keys(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
    k.sort();
    k
}

#[tokio::test]
async fn schemas_are_frozen() {
    // (name, properties, required)
    let table: [(&str, &[&str], &[&str]); 7] = [
        (
            "read_file",
            &["limit", "offset", "outline", "path", "symbol"],
            &["path"],
        ),
        ("list_dir", &["depth", "path"], &[]),
        (
            "search_files",
            &[
                "context",
                "file_glob",
                "ignore_case",
                "limit",
                "literal",
                "offset",
                "order",
                "output_mode",
                "path",
                "pattern",
                "target",
            ],
            &["pattern"],
        ),
        ("write_file", &["content", "path"], &["path", "content"]),
        (
            "patch_file",
            &["new_string", "old_string", "path", "replace_all"],
            &["path", "old_string", "new_string"],
        ),
        ("shell_exec", &["command", "timeout_s"], &["command"]),
        ("web_fetch", &["url"], &["url"]),
    ];
    for (name, props, req) in table {
        let s = tool(name).schema();
        assert_eq!(s["name"], name);
        assert!(s["description"].as_str().unwrap().len() > 20);
        let p = &s["parameters"];
        assert_eq!(p["type"], "object");
        assert_eq!(p["additionalProperties"], false, "{name}");
        assert_eq!(keys(&p["properties"]), props, "{name}");
        assert_eq!(p["required"], json!(req), "{name}");
    }
    let s = tool("shell_exec").schema();
    assert_eq!(s["parameters"]["properties"]["timeout_s"]["maximum"], 300);
    assert_eq!(s["parameters"]["properties"]["command"]["type"], "string");
}

#[tokio::test]
async fn read_only_tools_need_no_approval() {
    for (n, a) in [
        ("read_file", json!({"path": "a"})),
        ("list_dir", json!({})),
        ("search_files", json!({"pattern": "x"})),
        ("web_fetch", json!({"url": "https://example.com/"})),
        ("web_fetch", json!({})),
    ] {
        assert!(tool(n).approval(&a).is_none(), "{n}");
    }
}

#[tokio::test]
async fn shell_exec_shows_the_exact_command() {
    let spec = tool("shell_exec")
        .approval(&json!({"command": "  rm -rf  build/ && ls\n"}))
        .unwrap();
    assert_eq!(spec.command, "  rm -rf  build/ && ls\\n");
    assert_eq!(spec.pattern_key, "shell_exec:rm -rf  build/ && ls");
    assert!(spec.allow_session && spec.allow_permanent);
    assert!(spec.description.contains("shell"));
}

#[tokio::test]
async fn write_tools_show_path_and_operation() {
    let w = tool("write_file")
        .approval(&json!({"path": "./src//a.txt", "content": "hello"}))
        .unwrap();
    assert_eq!(
        w.command,
        "write_file src/a.txt (create or replace, 5 bytes)"
    );
    assert_eq!(w.pattern_key, "write_file:src/a.txt");
    assert!(w.allow_session && w.allow_permanent);
    let p = tool("patch_file")
        .approval(&json!({"path": "src/a.txt", "old_string": "a", "new_string": "b"}))
        .unwrap();
    assert_eq!(p.command, "patch_file src/a.txt (replace one exact match)");
    assert_eq!(p.pattern_key, "patch_file:src/a.txt");
}

#[tokio::test]
async fn approval_keys_are_distinct_per_tool_and_target() {
    let w = |p: &str| json!({"path": p, "content": ""});
    let a = tool("write_file").approval(&w("x")).unwrap();
    let b = tool("patch_file")
        .approval(&json!({"path": "x", "old_string": "a", "new_string": "b"}))
        .unwrap();
    let c = tool("write_file").approval(&w("y")).unwrap();
    assert_ne!(a.pattern_key, b.pattern_key);
    assert_ne!(a.pattern_key, c.pattern_key);
}

#[tokio::test]
async fn call_without_daemon_is_a_tool_error() {
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let ctx = ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: tokio_util::sync::CancellationToken::new(),
        progress: tx,
        host: None,
    };
    let e = tool("read_file")
        .call(ctx, json!({"path": "a"}))
        .await
        .unwrap_err();
    assert!(e.contains("unavailable"), "{e}");
}

#[tokio::test]
async fn web_fetch_validates_its_argument() {
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let ctx = ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: tokio_util::sync::CancellationToken::new(),
        progress: tx,
        host: None,
    };
    let e = tool("web_fetch").call(ctx, json!({})).await.unwrap_err();
    assert!(e.contains("url"), "{e}");
    assert_eq!(tool("web_fetch").max_output_bytes(), 50 * 1024);
}
