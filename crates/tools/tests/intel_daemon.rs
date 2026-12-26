//! `code_intel` as the tool daemon serves it: the confinement of the file tools holds for the index too.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use neo_core::roots::{RootMode, RootSpec};
use neo_tools::daemon::files::run_file_tool;
use neo_tools::daemon::workspace::{HostRoots, Stop, WorkspaceRoot};
use serde_json::{json, Value};

fn call(root: &WorkspaceRoot, args: Value) -> (bool, String) {
    let o = run_file_tool(root, "s1", "code_intel", args, 100_000, &Stop::none());
    (o.ok, o.content)
}

fn put(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[test]
fn the_session_folder_is_indexed_within_its_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let root = WorkspaceRoot::open(&ws, 10 << 20).unwrap();
    let session = ws.join("s1");
    put(
        &session.join("repo/.gitignore"),
        "generated/\n*.gen.rs\n!keep.gen.rs\n",
    );
    put(
        &session.join("repo/src/lib.rs"),
        "pub fn open() {}\npub fn start() {\n    open();\n}\n",
    );
    put(&session.join("repo/src/keep.gen.rs"), "pub fn open() {}\n");
    put(&session.join("repo/src/drop.gen.rs"), "pub fn open() {}\n");
    put(&session.join("repo/generated/out.rs"), "pub fn open() {}\n");
    put(&session.join("repo/target/CACHEDIR.TAG"), "Signature\n");
    put(&session.join("repo/target/build.rs"), "pub fn open() {}\n");
    put(
        &session.join("repo/node_modules/x.ts"),
        "function open() {}\n",
    );
    put(&session.join("repo/.git/hooks.rs"), "pub fn open() {}\n");
    put(&tmp.path().join("outside.rs"), "pub fn open() {}\n");
    symlink(
        tmp.path().join("outside.rs"),
        session.join("repo/src/link.rs"),
    )
    .unwrap();
    symlink(tmp.path(), session.join("repo/up")).unwrap();

    let definition = json!({"action": "definition", "symbol": "open"});
    let (ok, r) = call(&root, definition.clone());
    assert!(ok, "{r}");
    assert_eq!(
        r,
        "[syntax index: definitions named `open`]\n\
         repo/src/keep.gen.rs\n\
         1: pub fn open()\n\
         repo/src/lib.rs\n\
         1: pub fn open()"
    );
    // A folder below: the rules of the folders above still apply.
    let (ok, r) = call(
        &root,
        json!({"action": "references", "symbol": "open", "path": "repo/src"}),
    );
    assert!(ok, "{r}");
    assert!(
        r.contains("3: open();  [call, in start]") && !r.contains("drop.gen"),
        "{r}"
    );
    // Changed since the last call: the index follows.
    put(
        &session.join("repo/src/lib.rs"),
        "pub fn closed_for_good() {}\n",
    );
    let (_, r) = call(&root, definition);
    assert!(!r.contains("repo/src/lib.rs"), "{r}");

    for path in ["..", "../..", "repo/up", "repo/src/link.rs", "/etc"] {
        let (ok, r) = call(&root, json!({"action": "diagnostics", "path": path}));
        assert!(!ok, "{path}: {r}");
    }
    let (ok, r) = call(&root, json!({"action": "definition"}));
    assert!(!ok && r.contains("`symbol`"), "{r}");
}

#[test]
fn a_host_folder_keeps_its_refusals_and_sessions_do_not_share_an_index() {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    put(&projects.join("app/main.py"), "def serve():\n    pass\n");
    put(&projects.join(".ssh/keys.py"), "def serve():\n    pass\n");
    let ws = tmp.path().join("ws");
    let spec = RootSpec {
        name: "projects".into(),
        path: projects.to_str().unwrap().into(),
        mode: RootMode::Ro,
    };
    let (host, _) = HostRoots::open(&[spec], 10 << 20, Some(&ws));
    let root = WorkspaceRoot::open(&ws, 10 << 20)
        .unwrap()
        .with_host_roots(host);
    let ask = json!({"action": "definition", "symbol": "serve", "path": "@projects"});
    let (ok, r) = call(&root, ask);
    assert!(ok, "{r}");
    assert!(
        r.contains("@projects/app/main.py\n1: def serve()") && !r.contains(".ssh"),
        "{r}"
    );

    put(&ws.join("s1/mine.py"), "def only_mine():\n    pass\n");
    let ask = json!({"action": "definition", "symbol": "only_mine"});
    assert!(call(&root, ask.clone()).1.contains("mine.py"));
    let other = run_file_tool(&root, "s2", "code_intel", ask, 100_000, &Stop::none());
    assert!(
        other.content.ends_with("nothing found"),
        "{}",
        other.content
    );
}
