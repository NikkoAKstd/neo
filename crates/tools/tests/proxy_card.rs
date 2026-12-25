//! Approval card hygiene and argument validation of the proxy tools.
#![cfg(unix)]

use std::sync::Arc;

use neo_core::{Tool, ToolCtx};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::proxy::ProxyTool;
use serde_json::json;

fn tool(name: &str) -> ProxyTool {
    let c = Arc::new(ToolClient::connect(
        "/nonexistent/neo-test.sock",
        ClientCaps::default(),
    ));
    ProxyTool::new(c, name).unwrap()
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

fn clean(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

#[tokio::test]
async fn card_text_escapes_control_characters() {
    let w = tool("write_file")
        .approval(&json!({
            "path": "x (create or replace, 0 bytes)\nwrite_file notes.txt\u{1b}[31m",
            "content": ""
        }))
        .unwrap();
    assert!(
        clean(&w.command) && clean(&w.description),
        "{:?}",
        w.command
    );
    assert!(w.command.contains("\\n") && w.command.contains("\\u{1b}"));
    let s = tool("shell_exec")
        .approval(&json!({"command": "echo a\n\u{1b}[2Jrm -rf ~"}))
        .unwrap();
    assert!(clean(&s.command));
    assert_eq!(s.command, "echo a\\n\\u{1b}[2Jrm -rf ~");
}

const CAP: usize = 8192;

#[tokio::test]
async fn over_cap_command_or_path_is_refused_without_a_card() {
    for (n, args) in [
        ("shell_exec", json!({"command": "x".repeat(CAP + 1)})),
        ("shell_exec", json!({"command": "x".repeat(1024 * 1024)})),
        (
            "write_file",
            json!({"path": "a".repeat(CAP + 1), "content": ""}),
        ),
        (
            "patch_file",
            json!({"path": "a".repeat(CAP + 1), "old_string": "a", "new_string": "b"}),
        ),
    ] {
        assert!(tool(n).approval(&args).is_none(), "{n}");
        let e = tool(n).call(ctx(), args).await.unwrap_err();
        assert!(e.starts_with("invalid arguments"), "{e}");
        assert!(e.contains("too long") && e.contains("write_file"), "{e}");
    }
}

#[tokio::test]
async fn exactly_at_cap_is_shown_in_full_without_truncation() {
    let cmd = "x".repeat(CAP);
    let s = tool("shell_exec")
        .approval(&json!({"command": cmd}))
        .unwrap();
    assert_eq!(s.command, cmd);
    // Escaped text is shown in full too, byte for byte.
    let cmd = format!("echo{}", "\n".repeat(CAP - 4));
    let s = tool("shell_exec")
        .approval(&json!({"command": cmd}))
        .unwrap();
    assert_eq!(s.command, format!("echo{}", "\\n".repeat(CAP - 4)));
    let path = "p".repeat(CAP);
    let w = tool("write_file")
        .approval(&json!({"path": path, "content": "c"}))
        .unwrap();
    assert_eq!(
        w.command,
        format!("write_file {path} (create or replace, 1 bytes)")
    );
    for spec in [s, w] {
        assert!(!spec.command.contains("truncated"));
        assert!(!spec.description.contains("truncated"));
    }
}

#[tokio::test]
async fn write_and_patch_cards_preview_the_text_bounded_and_escaped() {
    let w = tool("write_file")
        .approval(
            &json!({"path": "a", "content": format!("line1\n\u{1b}[31m{}", "z".repeat(1000))}),
        )
        .unwrap();
    assert!(clean(&w.description), "{:?}", w.description);
    assert!(w.description.contains("line1\\n\\u{1b}[31m"));
    assert!(w.description.contains("(1005 more bytes)") || w.description.contains("more bytes)"));
    assert!(w.description.len() < 1000, "{}", w.description.len());
    let p = tool("patch_file")
        .approval(&json!({
            "path": "a",
            "old_string": format!("old\n\u{1b}[1m{}", "o".repeat(600)),
            "new_string": "new\r\nline"
        }))
        .unwrap();
    assert!(clean(&p.description), "{:?}", p.description);
    assert!(p.description.contains("old\\n\\u{1b}[1m"));
    assert!(p.description.contains("new\\r\\nline"));
    assert!(p.description.contains("more bytes)"));
    assert!(p.description.len() < 1500, "{}", p.description.len());
    // A short text carries no marker.
    let w = tool("write_file")
        .approval(&json!({"path": "a", "content": "hi"}))
        .unwrap();
    assert!(w.description.contains("hi") && !w.description.contains("more bytes"));
}

#[tokio::test]
async fn malformed_arguments_get_no_card_and_the_call_is_refused() {
    for (n, args) in [
        ("write_file", json!({"content": "x"})),
        ("write_file", json!({"path": 5, "content": "x"})),
        ("write_file", json!({"path": "", "content": "x"})),
        ("write_file", json!({"path": "./", "content": "x"})),
        ("write_file", json!({"path": "a"})),
        ("patch_file", json!({"path": "a", "old_string": "x"})),
        ("shell_exec", json!({})),
        ("shell_exec", json!({"command": 3})),
        ("shell_exec", json!({"command": "  "})),
        ("write_file", json!("x")),
    ] {
        assert!(tool(n).approval(&args).is_none(), "{n} {args}");
        let e = tool(n).call(ctx(), args.clone()).await.unwrap_err();
        assert!(e.starts_with("invalid arguments"), "{n} {args}: {e}");
    }
}

/// Format (Cf), line separator (Zl) and paragraph separator (Zp) characters
/// that can make the visible text differ from what runs: bidi embeddings,
/// overrides and isolates, zero-width characters, the BOM, invisible
/// operators, tags, the soft hyphen, U+2028 and U+2029.
const INVISIBLE: [char; 24] = [
    '\u{00AD}',
    '\u{061C}',
    '\u{180E}',
    '\u{200B}',
    '\u{200C}',
    '\u{200D}',
    '\u{200E}',
    '\u{200F}',
    '\u{202A}',
    '\u{202B}',
    '\u{202C}',
    '\u{202D}',
    '\u{202E}',
    '\u{2060}',
    '\u{2066}',
    '\u{2067}',
    '\u{2068}',
    '\u{2069}',
    '\u{FEFF}',
    '\u{FFF9}',
    '\u{E0001}',
    '\u{E0041}',
    '\u{2028}',
    '\u{2029}',
];

fn visible(s: &str) -> bool {
    clean(s) && !s.chars().any(|c| INVISIBLE.contains(&c))
}

/// A right-to-left override cannot reorder what the card shows: it is shown
/// as a visible escape, like every format/separator character, in the
/// command and in the paths of write_file and patch_file.
#[tokio::test]
async fn card_escapes_bidi_and_other_invisible_characters() {
    let s = tool("shell_exec")
        .approval(&json!({"command": "echo safe \u{202E}fdsa\u{202C} && rm -rf ~"}))
        .unwrap();
    assert_eq!(s.command, "echo safe \\u{202e}fdsa\\u{202c} && rm -rf ~");
    for c in INVISIBLE {
        let cmd = format!("ls{c}x");
        let s = tool("shell_exec")
            .approval(&json!({"command": cmd}))
            .unwrap();
        assert!(visible(&s.command), "{:?}", s.command);
        assert_eq!(s.command, format!("ls\\u{{{:x}}}x", c as u32));
        let path = format!("a{c}b.txt");
        let w = tool("write_file")
            .approval(&json!({"path": path, "content": format!("x{c}")}))
            .unwrap();
        assert!(visible(&w.command) && visible(&w.description), "{:?}", w);
        assert!(w.command.contains(&format!("a\\u{{{:x}}}b.txt", c as u32)));
        let p = tool("patch_file")
            .approval(&json!({"path": path, "old_string": format!("o{c}"), "new_string": "n"}))
            .unwrap();
        assert!(visible(&p.command) && visible(&p.description), "{:?}", p);
        assert!(p.command.contains(&format!("a\\u{{{:x}}}b.txt", c as u32)));
    }
}

/// The escaping is injective: two different commands never show the same
/// card text (a real newline and the two characters `\n` differ, so do a
/// real ESC and the text `\u{1b}`).
#[tokio::test]
async fn card_escaping_is_injective() {
    let shown = |cmd: &str| {
        tool("shell_exec")
            .approval(&json!({"command": cmd}))
            .unwrap()
            .command
    };
    for (a, b) in [
        ("echo a\nb", "echo a\\nb"),
        ("echo \t", "echo \\t"),
        ("echo \u{1b}", "echo \\u{1b}"),
        ("echo \u{202e}", "echo \\u{202e}"),
        ("echo \\", "echo \\\\"),
    ] {
        assert_ne!(shown(a), shown(b), "{a:?} vs {b:?}");
    }
    assert_eq!(shown("echo a\\nb"), "echo a\\\\nb");
    assert_eq!(shown("echo \\"), "echo \\\\");
    let w = tool("write_file")
        .approval(&json!({"path": "dir\\name", "content": ""}))
        .unwrap();
    assert!(
        w.command.starts_with("write_file dir\\\\name "),
        "{}",
        w.command
    );
}
