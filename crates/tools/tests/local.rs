//! The tools of an editor on a real folder: same outputs as the daemon's, and nothing outside the folder.
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_core::{ApprovalSpec, Tool, ToolCtx};
use neo_tools::daemon::files::FilePolicy;
use neo_tools::local::{as_sub_agent, disk::Disk, Local};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

struct Env {
    dir: tempfile::TempDir,
    local: Arc<Local>,
    tools: Vec<Box<dyn Tool>>,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {\n    old();\n}\n").unwrap();
    std::fs::write(root.join(".gitignore"), "target\n").unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("target")).unwrap();
    std::fs::write(root.join("target/out.rs"), "old\n").unwrap();
    std::fs::write(root.join(".env"), "KEY=old\n").unwrap();
    std::fs::write(dir.path().join("secret.txt"), "old\n").unwrap();
    let policy = FilePolicy {
        read_before_write: true,
        refuse_binary: true,
        fuzzy_patch: true,
        syntax_check: true,
        ..FilePolicy::default()
    };
    let local = Local::new(Arc::new(Disk::default()), 60, policy);
    local.open("s", &root).unwrap();
    Env {
        tools: local.tools(),
        dir,
        local,
    }
}

impl Env {
    fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("project")
    }

    fn tool(&self, name: &str) -> &dyn Tool {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .unwrap()
            .as_ref()
    }

    async fn call_with(
        &self,
        name: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let t = self.tool(name);
        let (progress, mut rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let ctx = ToolCtx {
            session_id: "s".into(),
            call_id: "c".into(),
            cancel,
            progress,
            host: None,
        };
        let args = t.prepare_args("s", args);
        t.call(ctx, args).await.map(|o| o.content)
    }

    async fn call(&self, name: &str, args: Value) -> Result<String, String> {
        self.call_with(name, args, CancellationToken::new()).await
    }
}

#[tokio::test]
async fn a_file_is_read_changed_and_created() {
    let e = env();
    let r = e.call("read_file", json!({"path": "src/main.rs"})).await;
    assert_eq!(r.unwrap(), "1|fn main() {\n2|    old();\n3|}\n");
    // An absolute path and a `file:` URI of the folder name the same file.
    let abs = e.root().join("src/main.rs");
    for p in [
        abs.display().to_string(),
        format!("file://{}", abs.display()),
    ] {
        assert!(e.call("read_file", json!({"path": p})).await.is_ok(), "{p}");
    }
    let patch = json!({"path": "src/main.rs", "old_string": "old()", "new_string": "new()"});
    let r = e.call("patch_file", patch).await.unwrap();
    assert!(r.starts_with("patched src/main.rs: 1 replacement\n"), "{r}");
    assert!(r.contains("-    old();\n+    new();"), "{r}");
    assert!(std::fs::read_to_string(&abs).unwrap().contains("new();"));
    let r = e.call("write_file", json!({"path": "a/b/c.json", "content": "{"}));
    let r = r.await.unwrap();
    assert!(r.contains("wrote 1 bytes to a/b/c.json"), "{r}");
    assert!(r.contains("not valid JSON"), "{r}");
    let r = e.call("read_file", json!({"path": "src/mai.rs"})).await;
    assert_eq!(r.unwrap_err(), "no such file");
    let r = e.call("read_file", json!({"path": "src/main"})).await;
    assert!(r.unwrap_err().contains("main.rs"));
}

#[tokio::test]
async fn a_file_is_not_overwritten_blindly() {
    let e = env();
    let write = json!({"path": "src/main.rs", "content": "x"});
    let r = e.call("write_file", write.clone()).await;
    assert!(r.unwrap_err().contains("was not read"));
    // An outline does not show what would be overwritten.
    let outline = json!({"path": "src/main.rs", "outline": true});
    assert!(e
        .call("read_file", outline)
        .await
        .unwrap()
        .contains("fn main()"));
    let r = e.call("write_file", write.clone()).await;
    assert!(r.unwrap_err().contains("was not read"));
    e.call("read_file", json!({"path": "src/main.rs"}))
        .await
        .unwrap();
    std::fs::write(e.root().join("src/main.rs"), "someone else\n").unwrap();
    let r = e.call("write_file", write).await;
    assert!(r.unwrap_err().contains("changed since you read it"));
}

#[tokio::test]
async fn nothing_leaves_the_folder_and_credentials_stay_closed() {
    let e = env();
    let out = e.dir.path().join("secret.txt");
    std::os::unix::fs::symlink(&out, e.root().join("link")).unwrap();
    std::os::unix::fs::symlink(e.dir.path().join("nowhere"), e.root().join("dangling")).unwrap();
    std::os::unix::fs::symlink(e.dir.path(), e.root().join("up")).unwrap();
    for p in [
        "../secret.txt",
        "src/../../secret.txt",
        "link",
        "up/secret.txt",
        "up/new.txt",
        "dangling",
        "~/x",
        "/etc/passwd",
        &out.display().to_string(),
        ".env",
        "src/../.env",
    ] {
        let r = e.call("read_file", json!({"path": p})).await;
        assert!(r.as_ref().unwrap_err().starts_with("refused"), "{p}: {r:?}");
        let r = e
            .call("write_file", json!({"path": p, "content": "x"}))
            .await;
        let why = r.unwrap_err();
        assert!(
            why.starts_with("refused") || why.starts_with("BLOCKED"),
            "{p}: {why}"
        );
    }
    assert_eq!(std::fs::read_to_string(out).unwrap(), "old\n");
    assert!(!e.dir.path().join("nowhere").exists());
    assert!(!e.dir.path().join("new.txt").exists());
    let r = e
        .call("shell_exec", json!({"command": "pwd", "cwd": ".."}))
        .await;
    assert!(r.unwrap_err().starts_with("refused"));
    // Another session has no folder.
    e.local.close("s");
    let r = e.call("read_file", json!({"path": "src/main.rs"})).await;
    assert!(r.unwrap_err().contains("no folder"));
}

#[tokio::test]
async fn listing_and_searching_follow_gitignore_and_hide_credentials() {
    let e = env();
    let l = e.call("list_dir", json!({"depth": 3})).await.unwrap();
    assert!(l.contains("src/\n") && l.contains("src/main.rs ("), "{l}");
    assert!(!l.contains("target") && !l.contains(".env"), "{l}");
    let l = e.call("list_dir", json!({"path": "src"})).await.unwrap();
    assert!(l.starts_with("src/main.rs ("), "{l}");
    let s = e.call("search_files", json!({"pattern": "old"})).await;
    assert_eq!(s.unwrap(), "src/main.rs\n2:     old();");
    let s = e.call("search_files", json!({"pattern": "o.d\\(", "context": 1}));
    let s = s.await.unwrap();
    assert_eq!(s, "src/main.rs\n1- fn main() {\n2:     old();\n3- }");
    let s = e.call(
        "search_files",
        json!({"pattern": "old(", "output_mode": "count"}),
    );
    assert!(s.await.unwrap().ends_with("src/main.rs: 1"));
    let s = e.call(
        "search_files",
        json!({"pattern": "*.rs", "target": "files"}),
    );
    assert_eq!(s.await.unwrap(), "src/main.rs");
    let s = e.call(
        "search_files",
        json!({"pattern": "old", "file_glob": "*.py"}),
    );
    assert_eq!(s.await.unwrap(), "no matches");
}

#[tokio::test]
async fn a_command_runs_in_the_folder_and_can_be_stopped() {
    let e = env();
    let run = |c: &str| json!({"command": c});
    let r = e.call("shell_exec", run("basename $PWD; exit 3")).await;
    assert_eq!(r.unwrap(), "project\n[exit code 3]");
    let r = e
        .call(
            "shell_exec",
            json!({"command": "basename $PWD", "workdir": "src"}),
        )
        .await;
    assert_eq!(r.unwrap(), "src\n[exit code 0]");
    let t = Instant::now();
    let slow = json!({"command": "echo a; sleep 30 & sleep 30", "timeout_s": 1});
    let r = e.call("shell_exec", slow).await.unwrap();
    assert_eq!(r, "a\n[killed: time limit of 1 s reached]");
    // What a finished command left in the background goes with it.
    let r = e.call("shell_exec", run("sleep 30 & echo b")).await;
    assert_eq!(r.unwrap(), "b\n[exit code 0]");
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c.cancel();
    });
    let r = e.call_with("shell_exec", run("sleep 30"), cancel).await;
    assert_eq!(r.unwrap(), "[killed: the call was cancelled]");
    assert!(t.elapsed() < Duration::from_secs(10));
    let big = e.call("shell_exec", run("yes | head -c 300000")).await;
    let big = big.unwrap();
    assert!(
        big.len() < 66_000 && big.contains("bytes left out"),
        "{}",
        big.len()
    );
}

#[tokio::test]
async fn a_card_says_what_runs_and_its_preview_is_the_change() {
    let e = env();
    e.call("read_file", json!({"path": "src/main.rs"}))
        .await
        .unwrap();
    let t = e.tool("patch_file");
    let abs = e.root().join("src/main.rs").canonicalize().unwrap();
    let args = t.prepare_args(
        "s",
        json!({"path": abs, "old_string": "old", "new_string": "new"}),
    );
    let card = t.approval(&args).unwrap();
    // The absolute path became the path in the folder, so approvals are remembered under one name.
    assert_eq!(card.pattern_key, "patch_file:src/main.rs");
    let change = e.local.preview("s", &card).await.unwrap();
    assert_eq!(change.path, abs);
    assert!(change.old.unwrap().contains("old();") && change.new.contains("new();"));
    let other = ApprovalSpec {
        pattern_key: "patch_file:other".into(),
        ..card.clone()
    };
    assert!(e.local.preview("s", &other).await.is_none());
    // What is put before the description on the way (who asks, what was read) changes nothing.
    let told = ApprovalSpec {
        description: format!("sub-agent 2: {}", card.description),
        ..card.clone()
    };
    assert!(e.local.preview("s", &told).await.is_some());
    e.local.refused("s", &told);
    assert!(e.local.preview("s", &card).await.is_none());
    let t = e.tool("shell_exec");
    let card = |c: &str| t.approval(&json!({"command": c})).unwrap();
    assert_eq!(card("cargo test").pattern_key, "shell_exec:cargo test");
    assert!(card("cargo test").description.contains("without isolation"));
    assert!(card("cargo test").allow_permanent);
    assert!(!card("npm install left-pad").allow_session);
    for t in ["read_file", "list_dir", "search_files"] {
        assert!(e
            .tool(t)
            .approval(&json!({"path": "a", "pattern": "a"}))
            .is_none());
    }
    assert!(Path::new(&abs).exists());
}

#[tokio::test]
async fn documents_of_the_folder_are_searched_and_those_it_hides_are_not() {
    let e = env();
    std::fs::create_dir_all(e.root().join("papiers")).unwrap();
    std::fs::write(
        e.root().join("papiers/bail.md"),
        "Le préavis est de trois mois.\n",
    )
    .unwrap();
    std::fs::write(e.root().join("target/copie.md"), "Le préavis.\n").unwrap();
    std::fs::write(e.root().join(".git/x.md"), "Le préavis.\n").unwrap();
    std::fs::write(e.dir.path().join("dehors.md"), "Le préavis.\n").unwrap();
    let ask = json!({"pattern": "preavis", "target": "documents"});
    let s = e.call("search_files", ask).await.unwrap();
    assert!(s.starts_with("[1 passage found in 1 document;"), "{s}");
    let cited = format!("1. [bail.md]({}) (read_file line 1)", "papiers/bail.md");
    assert!(s.contains(&cited), "{s}");
    let out = json!({"pattern": "preavis", "target": "documents", "path": ".."});
    assert!(e.call("search_files", out).await.is_err());
}

/// The card of `write_file` on `a.txt`, asked and not answered yet.
fn asks(e: &Env, content: &str) -> ApprovalSpec {
    let t = e.tool("write_file");
    let args = t.prepare_args("s", json!({"path": "a.txt", "content": content}));
    t.approval(&args).unwrap()
}

#[tokio::test]
async fn writes_that_wait_together_each_show_their_own_change() {
    let e = env();
    // Same file, same size: nothing on the cards tells them apart but who asks.
    let one = as_sub_agent("one".into(), async { asks(&e, "11") }).await;
    let two = as_sub_agent("two".into(), async { asks(&e, "22") }).await;
    assert_eq!(one, two);
    for (who, card, new) in [("one", &one, "11"), ("two", &two, "22")] {
        let shown = as_sub_agent(who.into(), e.local.preview("s", card)).await;
        assert_eq!(shown.unwrap().new, new);
    }
    assert!(
        e.local.preview("s", &one).await.is_none(),
        "neither is ours"
    );
    // One agent, two different writes with the same card: no diff rather than the wrong one.
    let same = asks(&e, "33");
    assert_eq!(e.local.preview("s", &same).await.unwrap().new, "33");
    asks(&e, "44");
    assert!(e.local.preview("s", &same).await.is_none());
    // Once the first is made, the card can only be about the second.
    let first = json!({"path": "a.txt", "content": "33"});
    let (progress, _rx) = tokio::sync::mpsc::channel(1);
    let ctx = ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: CancellationToken::new(),
        progress,
        host: None,
    };
    e.tool("write_file").call(ctx, first).await.unwrap();
    assert_eq!(e.local.preview("s", &same).await.unwrap().new, "44");
}

#[tokio::test]
async fn an_agent_does_not_write_over_what_another_changed() {
    let e = env();
    let by = |who: &str, name: &'static str, args: Value| {
        let e = &e;
        as_sub_agent(who.to_owned(), async move { e.call(name, args).await })
    };
    let read = json!({"path": "src/main.rs"});
    let write = |c: &str| json!({"path": "src/main.rs", "content": c});
    by("one", "read_file", read.clone()).await.unwrap();
    // Reading is each one's own.
    let r = by("two", "write_file", write("two")).await;
    assert!(r.unwrap_err().contains("was not read"));
    by("two", "read_file", read.clone()).await.unwrap();
    by("two", "write_file", write("two")).await.unwrap();
    let r = by("one", "write_file", write("one")).await;
    assert!(r.unwrap_err().contains("changed since you read it"));
    by("one", "read_file", read).await.unwrap();
    by("one", "write_file", write("one")).await.unwrap();
    let now = std::fs::read_to_string(e.root().join("src/main.rs")).unwrap();
    assert_eq!(now, "one");
}
