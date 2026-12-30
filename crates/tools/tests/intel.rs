//! `code_intel` on a real folder, as the CLI and the editor offer it: navigation, updates, what is left out,
//! and the fallback without a language server. Two ignored tests measure it on this repository:
//! `cargo test -p neo-tools --test intel -- --ignored --nocapture` (release for meaningful times).
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use neo_core::{Tool, ToolCtx};
use neo_tools::daemon::files::FilePolicy;
use neo_tools::local::{disk::Disk, Local};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

fn tools(folder: &Path, language_server: bool) -> Vec<Box<dyn Tool>> {
    let local = Local::new(Arc::new(Disk::default()), 60, FilePolicy::default());
    local.allow_code_intel(language_server, false);
    local.open("s", folder).unwrap();
    local.tools()
}

async fn call(tools: &[Box<dyn Tool>], name: &str, args: Value) -> Result<String, String> {
    let t = tools.iter().find(|t| t.name() == name).unwrap();
    let (progress, mut rx) = tokio::sync::mpsc::channel(64);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let ctx = ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: CancellationToken::new(),
        progress,
        host: None,
    };
    let args = t.prepare_args("s", args);
    t.call(ctx, args).await.map(|o| o.content)
}

/// A small workspace, with everything the index must not look at.
fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let put = |path: &str, content: &str| {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    };
    put(
        "src/lib.rs",
        "pub mod store;\n\n/// Uses `open`.\npub fn start() {\n    store::open();\n}\n",
    );
    put("src/store.rs", "pub fn open() {}\n");
    put("web/app.ts", "export function open(): void {}\nopen();\n");
    put(".gitignore", "generated/\n*.gen.rs\n");
    put("generated/out.rs", "pub fn open() {}\n");
    put("src/x.gen.rs", "pub fn open() {}\n");
    put(
        "target/CACHEDIR.TAG",
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    );
    put("target/debug/build.rs", "pub fn open() {}\n");
    put("node_modules/lib/index.ts", "export function open() {}\n");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    // Outside the folder, reachable only through a link.
    std::fs::write(dir.path().join("outside.rs"), "pub fn open() {}\n").unwrap();
    std::os::unix::fs::symlink(dir.path().join("outside.rs"), root.join("src/link.rs")).unwrap();
    (dir, root)
}

#[test]
fn the_tool_is_only_offered_when_asked_for() {
    let local = Local::new(Arc::new(Disk::default()), 60, FilePolicy::default());
    assert!(local.tools().iter().all(|t| t.name() != "code_intel"));
}

#[tokio::test]
async fn names_are_found_in_the_folder_and_nowhere_else() {
    let (_dir, root) = project();
    let t = tools(&root, false);
    let r = call(
        &t,
        "code_intel",
        json!({"action": "definition", "symbol": "open"}),
    )
    .await
    .unwrap();
    assert_eq!(
        r,
        "[syntax index: definitions named `open`]\n\
         src/store.rs\n\
         1: pub fn open()\n\
         web/app.ts\n\
         1: function open(): void",
    );
    let r = call(
        &t,
        "code_intel",
        json!({"action": "references", "symbol": "open", "path": "src"}),
    )
    .await
    .unwrap();
    // Not the doc comment of `start`, nothing of `web`.
    assert!(
        r.contains("src/lib.rs\n5: store::open();  [call, in start]"),
        "{r}"
    );
    assert!(
        r.contains("src/store.rs\n1: pub fn open() {}  [definition]"),
        "{r}"
    );
    assert!(!r.contains("Uses") && !r.contains("app.ts"), "{r}");
    let e = call(
        &t,
        "code_intel",
        json!({"action": "definition", "symbol": "open", "path": "../"}),
    )
    .await
    .unwrap_err();
    assert!(e.contains("outside the project folder"), "{e}");
    let e = call(&t, "code_intel", json!({"action": "rename"}))
        .await
        .unwrap_err();
    assert!(e.contains("definition, references, callers"), "{e}");
}

#[tokio::test]
async fn an_edit_shows_in_the_next_answer() {
    let (_dir, root) = project();
    let t = tools(&root, false);
    let ask = json!({"action": "definition", "symbol": "close"});
    let r = call(&t, "code_intel", ask.clone()).await.unwrap();
    assert!(r.ends_with("nothing found"), "{r}");
    std::fs::write(
        root.join("src/store.rs"),
        "pub fn open() {}\npub fn close() {}\n",
    )
    .unwrap();
    let r = call(&t, "code_intel", ask).await.unwrap();
    assert!(r.contains("src/store.rs\n2: pub fn close()"), "{r}");
    let r = call(&t, "code_intel", json!({"action": "diagnostics"}))
        .await
        .unwrap();
    assert!(r.contains("0 syntax errors"), "{r}");
    std::fs::write(root.join("src/store.rs"), "pub fn open( {\n").unwrap();
    let r = call(
        &t,
        "code_intel",
        json!({"action": "diagnostics", "path": "src/store.rs"}),
    )
    .await
    .unwrap();
    assert!(
        r.contains("1 source files parsed") && r.contains("src/store.rs\n1: "),
        "{r}"
    );
}

#[tokio::test]
async fn without_a_language_server_the_index_answers_and_says_why() {
    let (_dir, root) = project();
    // No `Cargo.toml`: rust-analyzer is not for this folder, installed or not.
    let t = tools(&root, true);
    let r = call(
        &t,
        "code_intel",
        json!({"action": "definition", "symbol": "start"}),
    )
    .await
    .unwrap();
    assert!(
        r.starts_with("[language server unavailable: the folder has no Cargo.toml]\n"),
        "{r}"
    );
    assert!(r.contains("src/lib.rs\n4: pub fn start()"), "{r}");
}

/// The repository this crate is in.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Matches of a tool answer: the lines that give a place (`12: …`).
fn places(answer: &str) -> usize {
    answer
        .lines()
        .filter(|l| {
            l.split_once(':')
                .is_some_and(|(n, _)| n.parse::<u64>().is_ok())
        })
        .count()
}

#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn measure_the_index_against_a_search() {
    let t = tools(&repository(), false);
    let timed = |name: &'static str, args: Value| {
        let t = &t;
        async move {
            let start = Instant::now();
            let r = call(t, name, args).await.unwrap();
            (start.elapsed().as_millis(), places(&r), r.len())
        }
    };
    let first = timed("code_intel", json!({"action": "diagnostics"})).await;
    let again = timed("code_intel", json!({"action": "diagnostics"})).await;
    println!(
        "index: built in {} ms, checked again in {} ms",
        first.0, again.0
    );
    println!("symbol | question | tool | ms | places | bytes of answer");
    for symbol in [
        "run_events",
        "ToolCtx",
        "reason_of_path",
        "new_session",
        "lock",
    ] {
        let rows = [
            (
                "defined",
                "code_intel",
                json!({"action": "definition", "symbol": symbol}),
            ),
            (
                "defined",
                "search_files",
                json!({"pattern": format!("(fn|struct|enum|trait|type|const|mod) {symbol}\\b"), "limit": 200}),
            ),
            (
                "used",
                "code_intel",
                json!({"action": "references", "symbol": symbol}),
            ),
            (
                "used",
                "search_files",
                json!({"pattern": format!("\\b{symbol}\\b"), "limit": 200}),
            ),
        ];
        for (question, tool, args) in rows {
            let (ms, places, bytes) = timed(tool, args).await;
            println!("{symbol} | {question} | {tool} | {ms} | {places} | {bytes}");
        }
    }
}

#[tokio::test]
#[ignore = "needs rust-analyzer and takes its loading time"]
async fn measure_rust_analyzer() {
    let t = tools(&repository(), true);
    for (action, symbol) in [
        ("definition", "reason_of_path"),
        ("definition", "reason_of_path"),
        ("references", "reason_of_path"),
        ("callers", "reason_of_path"),
        ("callees", "reason_of_path"),
        ("diagnostics", ""),
    ] {
        let start = Instant::now();
        let mut args = json!({"action": action, "symbol": symbol});
        if action == "diagnostics" {
            args["path"] = "crates/core/src/sensitive.rs".into();
        }
        let r = call(&t, "code_intel", args).await.unwrap();
        println!(
            "--- {action} {symbol}: {} ms\n{r}",
            start.elapsed().as_millis()
        );
    }
}
