//! Garde de lecture avant écriture, refus du binaire, patch flou et multi-fichiers
//! atomique, contrôle json, instantanés et `checkpoint`. Cas portés de upstream
//! `tests/tools/test_file_state_registry.py`, `test_fuzzy_match.py`, `test_patch_parser.py`,
//! `tests/agent/checkpoints/test_checkpoint_manager.py`.
//!
//! Tout passe par `FileRunner::exec`, comme le démon : la clé `fp` est celle que le serveur ajoute.

use std::path::PathBuf;
use std::sync::Arc;

use neo_tools::daemon::files::FileRunner;
use neo_tools::daemon::server::{CallCtx, CallbackPort, ExecCall, ToolRunner};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::Output;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct Env {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    runner: FileRunner,
}

fn env_quota(quota: u64) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let root = Arc::new(WorkspaceRoot::open(&ws, quota).unwrap());
    Env {
        dir: ws.join("s1"),
        runner: FileRunner::new(root),
        _tmp: tmp,
    }
}

fn env() -> Env {
    env_quota(200 << 20)
}

fn fp() -> Value {
    json!({"read_before_write": true, "refuse_binary": true, "fuzzy_patch": false,
           "syntax_check": false, "multi_patch": true, "checkpoints": null})
}

fn fp_with(f: impl FnOnce(&mut Value)) -> Value {
    let mut v = fp();
    f(&mut v);
    v
}

fn cp(n: usize, bytes: u64) -> Value {
    json!({"max_n": n, "max_bytes": bytes})
}

impl Env {
    async fn call(&self, session: &str, tool: &str, mut args: Value, fp: Value) -> Output {
        args["fp"] = fp;
        let (tx, _rx) = mpsc::channel(8);
        self.runner
            .exec(
                ExecCall {
                    env_secrets: Default::default(),
                    env_vars: Default::default(),
                    connection: 0,
                    call_id: "c".into(),
                    session_id: session.into(),
                    tool: tool.into(),
                    args,
                    limits: Limits {
                        timeout_s: 30,
                        max_output: 256 * 1024,
                    },
                },
                CallCtx {
                    cancel: CancellationToken::new(),
                    progress: tx,
                    callbacks: CallbackPort::detached(),
                },
            )
            .await
            .unwrap()
    }

    async fn read(&self, path: &str, fp: &Value) -> Output {
        self.call("s1", "read_file", json!({"path": path}), fp.clone())
            .await
    }
    async fn write(&self, path: &str, content: &str, fp: &Value) -> Output {
        self.call(
            "s1",
            "write_file",
            json!({"path": path, "content": content}),
            fp.clone(),
        )
        .await
    }
    async fn patch(&self, path: &str, old: &str, new: &str, fp: &Value) -> Output {
        self.call(
            "s1",
            "patch_file",
            json!({"path": path, "old_string": old, "new_string": new}),
            fp.clone(),
        )
        .await
    }
    async fn multi(&self, patch: &str, fp: &Value) -> Output {
        self.call("s1", "patch_file", json!({"patch": patch}), fp.clone())
            .await
    }
    async fn cpt(&self, args: Value, fp: &Value) -> Output {
        self.call("s1", "checkpoint", args, fp.clone()).await
    }
    fn file(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }
    fn put(&self, rel: &str, content: &str) {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }
}

// ---------------------------------------------------------------- lecture avant écriture

#[tokio::test]
async fn an_existing_file_that_was_not_read_cannot_be_overwritten_or_patched() {
    let e = env();
    e.put("a.txt", "original");
    let f = fp();
    let w = e.write("a.txt", "clobber", &f).await;
    assert!(!w.ok && w.content.contains("was not read"), "{}", w.content);
    let p = e.patch("a.txt", "original", "x", &f).await;
    assert!(!p.ok && p.content.contains("was not read"), "{}", p.content);
    assert_eq!(e.file("a.txt"), "original");
}

#[tokio::test]
async fn reading_the_file_allows_the_write_and_a_new_file_needs_no_read() {
    let e = env();
    e.put("a.txt", "original");
    let f = fp();
    // Un plan ne montre pas le texte : il n'autorise rien.
    e.put("a.md", "# Title");
    let outline = json!({"path": "a.md", "outline": true});
    assert!(e.call("s1", "read_file", outline, f.clone()).await.ok);
    assert!(!e.write("a.md", "x", &f).await.ok);
    assert!(e.read("a.txt", &f).await.ok);
    let w = e.write("a.txt", "second", &f).await;
    assert!(w.ok, "{}", w.content);
    // Après sa propre écriture, l'état est à jour : une deuxième écriture passe sans relire.
    assert!(e.write("a.txt", "third", &f).await.ok);
    assert!(e.patch("a.txt", "third", "fourth", &f).await.ok);
    assert_eq!(e.file("a.txt"), "fourth");
    // Un fichier nouveau n'a rien à lire.
    assert!(e.write("brand/new.txt", "hello", &f).await.ok);
}

#[tokio::test]
async fn a_file_modified_after_the_read_is_refused_with_a_clear_message() {
    let e = env();
    e.put("a.txt", "v1");
    let f = fp();
    e.read("a.txt", &f).await;
    // Quelqu'un d'autre (une commande, un humain) la modifie.
    std::thread::sleep(std::time::Duration::from_millis(20));
    e.put("a.txt", "v2 longer");
    let w = e.write("a.txt", "mine", &f).await;
    assert!(
        !w.ok && w.content.contains("changed since you read it"),
        "{}",
        w.content
    );
    assert_eq!(e.file("a.txt"), "v2 longer");
    // Relire lève le refus.
    e.read("a.txt", &f).await;
    assert!(e.write("a.txt", "mine", &f).await.ok);
}

#[tokio::test]
async fn the_guard_is_off_without_the_setting_and_without_a_policy() {
    let e = env();
    e.put("a.txt", "original");
    let off = fp_with(|v| v["read_before_write"] = json!(false));
    assert!(e.write("a.txt", "ok", &off).await.ok);
    // Sans `fp`, comme avant ce lot.
    let (tx, _rx) = mpsc::channel(8);
    let out = e
        .runner
        .exec(
            ExecCall {
                env_secrets: Default::default(),
                env_vars: Default::default(),
                connection: 0,
                call_id: "c".into(),
                session_id: "s1".into(),
                tool: "write_file".into(),
                args: json!({"path": "a.txt", "content": "legacy"}),
                limits: Limits {
                    timeout_s: 30,
                    max_output: 1 << 16,
                },
            },
            CallCtx {
                cancel: CancellationToken::new(),
                progress: tx,
                callbacks: CallbackPort::detached(),
            },
        )
        .await
        .unwrap();
    assert!(out.ok, "{}", out.content);
}

#[tokio::test]
async fn read_state_is_per_session() {
    let e = env();
    e.put("a.txt", "x");
    let f = fp();
    e.read("a.txt", &f).await;
    // La session s2 a son propre espace : son `a.txt` est un autre fichier, jamais lu.
    let p = e.dir.parent().unwrap().join("s2");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("a.txt"), "other").unwrap();
    let w = e
        .call(
            "s2",
            "write_file",
            json!({"path": "a.txt", "content": "z"}),
            f,
        )
        .await;
    assert!(!w.ok && w.content.contains("was not read"), "{}", w.content);
}

// ---------------------------------------------------------------- binaire

#[tokio::test]
async fn binary_content_and_binary_files_are_refused_unless_allowed() {
    let e = env();
    let f = fp_with(|v| v["read_before_write"] = json!(false));
    let w = e.write("b.bin", "ab\u{0}cd", &f).await;
    assert!(!w.ok && w.content.contains("NUL"), "{}", w.content);
    assert!(!e.dir.join("b.bin").exists());
    std::fs::create_dir_all(&e.dir).unwrap();
    std::fs::write(e.dir.join("c.bin"), b"\x89PNG\0\0data data").unwrap();
    let p = e.patch("c.bin", "data data", "x", &f).await;
    assert!(!p.ok && p.content.contains("binary"), "{}", p.content);
    let allow = fp_with(|v| {
        v["read_before_write"] = json!(false);
        v["refuse_binary"] = json!(false);
    });
    assert!(e.write("b.bin", "ab\u{0}cd", &allow).await.ok);
}

// ---------------------------------------------------------------- patch flou

#[tokio::test]
async fn patch_tolerates_indentation_only_when_enabled_and_reindents() {
    let e = env();
    e.put("m.py", "class A:\n    def f(self):\n        return 1\n");
    let strict = fp_with(|v| v["read_before_write"] = json!(false));
    let p = e
        .patch(
            "m.py",
            "def f(self):\n    return 1",
            "def f(self):\n    return 2",
            &strict,
        )
        .await;
    assert!(!p.ok && p.content.contains("fuzzy_patch"), "{}", p.content);
    let fuzzy = fp_with(|v| {
        v["read_before_write"] = json!(false);
        v["fuzzy_patch"] = json!(true);
    });
    let p = e
        .patch(
            "m.py",
            "def f(self):\n    return 1",
            "def f(self):\n    return 2",
            &fuzzy,
        )
        .await;
    assert!(p.ok && p.content.contains("line_trimmed"), "{}", p.content);
    assert_eq!(
        e.file("m.py"),
        "class A:\n    def f(self):\n        return 2\n"
    );
}

#[tokio::test]
async fn an_ambiguous_patch_is_refused_exact_or_fuzzy_and_nothing_changes() {
    let e = env();
    e.put("a.txt", "x = 1\ny\n  x = 1\n");
    let f = fp_with(|v| {
        v["read_before_write"] = json!(false);
        v["fuzzy_patch"] = json!(true);
    });
    let p = e.patch("a.txt", "x = 1", "x = 2", &f).await;
    assert!(!p.ok && p.content.contains("2 times"), "{}", p.content);
    e.put("b.txt", "foo()\nmid\n    foo()\n");
    let p = e.patch("b.txt", "\tfoo()\n", "bar()", &f).await;
    assert!(
        !p.ok && p.content.contains("several places"),
        "{}",
        p.content
    );
    assert_eq!(e.file("a.txt"), "x = 1\ny\n  x = 1\n");
    assert_eq!(e.file("b.txt"), "foo()\nmid\n    foo()\n");
}

#[tokio::test]
async fn an_empty_old_string_and_a_missing_one_are_refused() {
    let e = env();
    e.put("a.txt", "abc");
    let f = fp_with(|v| v["read_before_write"] = json!(false));
    assert!(!e.patch("a.txt", "", "x", &f).await.ok);
    let p = e.patch("a.txt", "zzz", "x", &f).await;
    assert!(!p.ok && p.content.contains("not found"), "{}", p.content);
}

// ---------------------------------------------------------------- patch multi-fichiers

const THREE: &str = "*** Begin Patch\n*** Update File: a.txt\n@@\n-one\n+uno\n\
                     *** Add File: sub/b.txt\n+new file\n*** Delete File: c.txt\n*** End Patch";

#[tokio::test]
async fn a_multi_file_patch_updates_adds_and_deletes() {
    let e = env();
    e.put("a.txt", "one\ntwo\n");
    e.put("c.txt", "bye\n");
    let f = fp_with(|v| v["read_before_write"] = json!(false));
    let o = e.multi(THREE, &f).await;
    assert!(o.ok, "{}", o.content);
    assert_eq!(e.file("a.txt"), "uno\ntwo\n");
    assert_eq!(e.file("sub/b.txt"), "new file\n");
    assert!(!e.dir.join("c.txt").exists());
    assert!(o.content.contains("modified a.txt") && o.content.contains("created sub/b.txt"));
    assert!(o.content.contains("deleted c.txt"));
}

#[tokio::test]
async fn a_multi_file_patch_with_one_bad_hunk_changes_nothing() {
    let e = env();
    e.put("a.txt", "one\ntwo\n");
    e.put("d.txt", "kept\n");
    let f = fp_with(|v| v["read_before_write"] = json!(false));
    let patch =
        "*** Update File: a.txt\n@@\n-one\n+uno\n*** Update File: d.txt\n@@ x @@\n-ghost\n+boo\n\
                 *** Add File: new.txt\n+n\n";
    let o = e.multi(patch, &f).await;
    assert!(
        !o.ok && o.content.contains("no files were modified"),
        "{}",
        o.content
    );
    assert!(o.content.contains("d.txt: hunk 1 'x'"), "{}", o.content);
    assert_eq!(e.file("a.txt"), "one\ntwo\n");
    assert!(!e.dir.join("new.txt").exists());
}

#[tokio::test]
async fn every_path_of_a_multi_file_patch_is_confined() {
    let e = env();
    e.put("a.txt", "one\n");
    let f = fp_with(|v| v["read_before_write"] = json!(false));
    for bad in ["../escape.txt", "/etc/passwd", "a/../../x"] {
        let patch = format!("*** Update File: a.txt\n@@\n-one\n+two\n*** Add File: {bad}\n+pwn\n");
        let o = e.multi(&patch, &f).await;
        assert!(!o.ok, "{bad}: {}", o.content);
        assert_eq!(
            e.file("a.txt"),
            "one\n",
            "{bad}: the first file was changed"
        );
    }
    assert!(!e.dir.parent().unwrap().join("escape.txt").exists());
    // Le dossier réservé aux instantanés n'est pas accessible non plus.
    let o = e
        .multi("*** Add File: .neo-checkpoints/c1.bin\n+x\n", &f)
        .await;
    assert!(!o.ok && o.content.contains("reserved"), "{}", o.content);
}

#[tokio::test]
async fn a_failing_write_rolls_the_whole_patch_back() {
    // Quota minuscule : la première écriture passe, la seconde dépasse l'espace.
    let e = env_quota(4096);
    e.put("a.txt", "one\n");
    let f = fp_with(|v| v["read_before_write"] = json!(false));
    let big = "x".repeat(8000);
    let patch = format!("*** Update File: a.txt\n@@\n-one\n+two\n*** Add File: big.txt\n+{big}\n");
    let o = e.multi(&patch, &f).await;
    assert!(!o.ok, "{}", o.content);
    assert_eq!(e.file("a.txt"), "one\n", "{}", o.content);
    assert!(!e.dir.join("big.txt").exists());
}

#[tokio::test]
async fn a_multi_file_patch_follows_read_before_write_for_existing_files() {
    let e = env();
    e.put("a.txt", "one\n");
    let f = fp();
    let patch = "*** Update File: a.txt\n@@\n-one\n+two\n";
    let o = e.multi(patch, &f).await;
    assert!(!o.ok && o.content.contains("was not read"), "{}", o.content);
    e.read("a.txt", &f).await;
    assert!(e.multi(patch, &f).await.ok);
    // Un fichier nouveau n'a rien à lire.
    assert!(e.multi("*** Add File: n.txt\n+x\n", &f).await.ok);
}

#[tokio::test]
async fn a_multi_file_patch_is_refused_unless_enabled() {
    let e = env();
    let off = fp_with(|v| v["multi_patch"] = json!(false));
    let o = e.multi("*** Add File: x\n+y\n", &off).await;
    assert!(!o.ok && o.content.contains("multi_patch"), "{}", o.content);
    assert!(!e.dir.join("x").exists());
}

#[tokio::test]
async fn patch_and_path_forms_cannot_be_mixed() {
    let e = env();
    let f = fp();
    let o = e
        .call(
            "s1",
            "patch_file",
            json!({"patch": "*** Add File: x\n+y\n", "path": "x"}),
            f,
        )
        .await;
    assert!(!o.ok && o.content.contains("either"), "{}", o.content);
}

#[tokio::test]
async fn move_in_a_patch_relocates_the_content() {
    let e = env();
    e.put("old.txt", "text\n");
    let f = fp_with(|v| v["read_before_write"] = json!(false));
    let o = e
        .multi("*** Move File: old.txt -> moved/new.txt\n", &f)
        .await;
    assert!(o.ok, "{}", o.content);
    assert!(!e.dir.join("old.txt").exists());
    assert_eq!(e.file("moved/new.txt"), "text\n");
}

// ---------------------------------------------------------------- syntaxe

#[tokio::test]
async fn invalid_json_is_reported_without_blocking_the_write() {
    let e = env();
    let f = fp_with(|v| {
        v["read_before_write"] = json!(false);
        v["syntax_check"] = json!(true);
    });
    let o = e.write("c.json", "{\"a\": }", &f).await;
    assert!(
        o.ok && o.content.contains("not valid JSON"),
        "{}",
        o.content
    );
    assert_eq!(e.file("c.json"), "{\"a\": }");
    let o = e.write("d.json", "{\"a\": 1}", &f).await;
    assert!(o.ok && !o.content.contains("warning"), "{}", o.content);
    let o = e.write("e.txt", "{not json", &f).await;
    assert!(!o.content.contains("warning"), "{}", o.content);
}

// ---------------------------------------------------------------- instantanés

#[tokio::test]
async fn checkpoints_are_off_without_the_setting() {
    let e = env();
    let f = fp();
    let o = e.cpt(json!({"action": "list"}), &f).await;
    assert!(!o.ok && o.content.contains("disabled"), "{}", o.content);
    e.write("a.txt", "x", &f).await;
    assert!(!e.dir.join(".neo-checkpoints").exists());
}

fn cp_fp() -> Value {
    fp_with(|v| {
        v["read_before_write"] = json!(false);
        v["checkpoints"] = cp(20, 16 << 20);
    })
}

#[tokio::test]
async fn a_write_keeps_the_old_version_and_restore_brings_it_back() {
    let e = env();
    e.put("a.txt", "version one\n");
    let f = cp_fp();
    let w = e.write("a.txt", "version two\n", &f).await;
    assert!(
        w.ok && w.content.contains("[checkpoint c1]"),
        "{}",
        w.content
    );
    let l = e.cpt(json!({"action": "list"}), &f).await;
    assert!(
        l.ok && l.content.contains("c1") && l.content.contains("a.txt"),
        "{}",
        l.content
    );
    let d = e.cpt(json!({"action": "diff", "id": "c1"}), &f).await;
    assert!(
        d.ok && d.content.contains("-version one") && d.content.contains("+version two"),
        "{}",
        d.content
    );
    let r = e
        .cpt(
            json!({"action": "restore", "id": "c1", "path": "a.txt"}),
            &f,
        )
        .await;
    assert!(r.ok && r.content.contains("restored"), "{}", r.content);
    assert_eq!(e.file("a.txt"), "version one\n");
    // Restaurer est annulable : l'état d'avant la restauration a son instantané.
    assert!(r.content.contains("[checkpoint c2]"), "{}", r.content);
    let back = e
        .cpt(
            json!({"action": "restore", "id": "c2", "path": "a.txt"}),
            &f,
        )
        .await;
    assert!(back.ok, "{}", back.content);
    assert_eq!(e.file("a.txt"), "version two\n");
}

#[tokio::test]
async fn restoring_a_file_that_did_not_exist_removes_it() {
    let e = env();
    let f = cp_fp();
    let w = e.write("fresh.txt", "x", &f).await;
    assert!(w.content.contains("[checkpoint c1]"), "{}", w.content);
    let r = e
        .cpt(
            json!({"action": "restore", "id": "c1", "path": "fresh.txt"}),
            &f,
        )
        .await;
    assert!(r.ok && r.content.contains("did not exist"), "{}", r.content);
    assert!(!e.dir.join("fresh.txt").exists());
}

#[tokio::test]
async fn patch_and_multi_patch_take_checkpoints_too() {
    let e = env();
    e.put("a.txt", "one\n");
    e.put("b.txt", "bee\n");
    let f = cp_fp();
    let p = e.patch("a.txt", "one", "two", &f).await;
    assert!(p.content.contains("[checkpoint c1]"), "{}", p.content);
    let m = e
        .multi(
            "*** Update File: b.txt\n@@\n-bee\n+BEE\n*** Add File: n.txt\n+n\n",
            &f,
        )
        .await;
    assert!(
        m.ok && m.content.contains("[checkpoint c2]") && m.content.contains("[checkpoint c3]"),
        "{}",
        m.content
    );
}

#[tokio::test]
async fn restore_needs_the_path_of_the_checkpoint_and_is_confined() {
    let e = env();
    e.put("a.txt", "one\n");
    let f = cp_fp();
    e.write("a.txt", "two\n", &f).await;
    let r = e
        .cpt(
            json!({"action": "restore", "id": "c1", "path": "other.txt"}),
            &f,
        )
        .await;
    assert!(
        !r.ok && r.content.contains("does not match"),
        "{}",
        r.content
    );
    let r = e.cpt(json!({"action": "restore", "id": "c1"}), &f).await;
    assert!(
        !r.ok && r.content.contains("`path` is required"),
        "{}",
        r.content
    );
    let r = e
        .cpt(
            json!({"action": "restore", "id": "c99", "path": "a.txt"}),
            &f,
        )
        .await;
    assert!(
        !r.ok && r.content.contains("no checkpoint"),
        "{}",
        r.content
    );
    let r = e.cpt(json!({"action": "explode"}), &f).await;
    assert!(!r.ok, "{}", r.content);
}

#[tokio::test]
async fn a_tampered_index_cannot_make_restore_leave_the_workspace() {
    let e = env();
    e.put("a.txt", "one\n");
    let f = cp_fp();
    e.write("a.txt", "two\n", &f).await;
    // Une commande du shell réécrit l'index : un chemin hors de l'espace et un id piégé.
    let idx = e.dir.join(".neo-checkpoints/index.json");
    std::fs::write(
        &idx,
        json!({"next": 5, "entries": [
            {"id": "c1", "key": "../../etc/hosts", "existed": true, "size": 1, "at": 0, "tool": "x"},
            {"id": "../c2", "key": "a.txt", "existed": true, "size": 1, "at": 0, "tool": "x"}
        ]})
        .to_string(),
    )
    .unwrap();
    // Nouvelle session d'état : l'index est relu depuis le disque.
    let e2 = Env {
        runner: FileRunner::new(Arc::new(
            WorkspaceRoot::open(e.dir.parent().unwrap(), 200 << 20).unwrap(),
        )),
        dir: e.dir.clone(),
        _tmp: tempfile::tempdir().unwrap(),
    };
    let l = e2.cpt(json!({"action": "list"}), &f).await;
    assert!(!l.content.contains("../c2"), "{}", l.content);
    let r = e2
        .cpt(
            json!({"action": "restore", "id": "c1", "path": "../../etc/hosts"}),
            &f,
        )
        .await;
    assert!(!r.ok, "{}", r.content);
    assert!(
        std::fs::read_to_string("/etc/hosts").map_or(true, |h| h != "x"),
        "hosts was touched"
    );
}

#[tokio::test]
async fn checkpoints_are_bounded_in_number_and_size() {
    let e = env();
    e.put("a.txt", "0\n");
    let f = fp_with(|v| {
        v["read_before_write"] = json!(false);
        v["checkpoints"] = cp(3, 16 << 20);
    });
    for i in 1..=6 {
        assert!(e.write("a.txt", &format!("{i}\n"), &f).await.ok);
    }
    let l = e.cpt(json!({"action": "list"}), &f).await.content;
    assert_eq!(l.lines().count(), 3, "{l}");
    assert!(l.contains("c6") && !l.contains("c1 "), "{l}");
    // Les fichiers des instantanés supprimés ont disparu du disque.
    let files = std::fs::read_dir(e.dir.join(".neo-checkpoints"))
        .unwrap()
        .count();
    assert_eq!(files, 3 + 1, "3 snapshots and the index");

    // Un fichier plus gros que la borne n'est pas sauvegardé, l'écriture a lieu quand même.
    let tiny = fp_with(|v| {
        v["read_before_write"] = json!(false);
        v["checkpoints"] = cp(10, 1 << 20);
    });
    e.put("big.txt", &"y".repeat(2 << 20));
    let o = e.write("big.txt", "small now", &tiny).await;
    assert!(
        o.ok && o.content.contains("too large to checkpoint"),
        "{}",
        o.content
    );
    assert_eq!(e.file("big.txt"), "small now");
}

#[tokio::test]
async fn the_reserved_folder_is_invisible_and_untouchable_by_the_file_tools() {
    let e = env();
    e.put("a.txt", "one\n");
    let f = cp_fp();
    e.write("a.txt", "two\n", &f).await;
    assert!(e.dir.join(".neo-checkpoints").is_dir());
    let r = e.read(".neo-checkpoints/c1.bin", &f).await;
    assert!(!r.ok && r.content.contains("reserved"), "{}", r.content);
    let w = e.write(".neo-checkpoints/c1.bin", "evil", &f).await;
    assert!(!w.ok && w.content.contains("reserved"), "{}", w.content);
    let p = e.patch(".neo-checkpoints/index.json", "a", "b", &f).await;
    assert!(!p.ok, "{}", p.content);
    let l = e
        .call(
            "s1",
            "list_dir",
            json!({"path": ".", "depth": 3}),
            f.clone(),
        )
        .await;
    assert!(
        l.ok && !l.content.contains("neo-checkpoints"),
        "{}",
        l.content
    );
    let s = e
        .call("s1", "search_files", json!({"pattern": "one"}), f.clone())
        .await;
    assert!(!s.content.contains("neo-checkpoints"), "{}", s.content);
    // Même sans `fp` (comportement d'avant), le dossier reste réservé.
    let legacy = e
        .runner
        .exec(
            ExecCall {
                env_secrets: Default::default(),
                env_vars: Default::default(),
                connection: 0,
                call_id: "c".into(),
                session_id: "s1".into(),
                tool: "read_file".into(),
                args: json!({"path": ".neo-checkpoints/index.json"}),
                limits: Limits {
                    timeout_s: 30,
                    max_output: 1 << 16,
                },
            },
            CallCtx {
                cancel: CancellationToken::new(),
                progress: mpsc::channel(1).0,
                callbacks: CallbackPort::detached(),
            },
        )
        .await
        .unwrap();
    assert!(!legacy.ok, "{}", legacy.content);
}

#[tokio::test]
async fn checkpoints_do_not_cross_sessions() {
    let e = env();
    e.put("a.txt", "one\n");
    let f = cp_fp();
    e.write("a.txt", "two\n", &f).await;
    let other = e
        .call("s2", "checkpoint", json!({"action": "list"}), f.clone())
        .await;
    assert!(
        other.ok && other.content == "no checkpoints",
        "{}",
        other.content
    );
    let r = e
        .call(
            "s2",
            "checkpoint",
            json!({"action": "restore", "id": "c1", "path": "a.txt"}),
            f,
        )
        .await;
    assert!(!r.ok, "{}", r.content);
}

#[tokio::test]
async fn restore_obeys_read_before_write_when_the_file_changed() {
    let e = env();
    e.put("a.txt", "one\n");
    let f = fp_with(|v| v["checkpoints"] = cp(20, 16 << 20));
    e.read("a.txt", &f).await;
    assert!(e.write("a.txt", "two\n", &f).await.ok);
    std::thread::sleep(std::time::Duration::from_millis(20));
    e.put("a.txt", "someone else edited this\n");
    let r = e
        .cpt(
            json!({"action": "restore", "id": "c1", "path": "a.txt"}),
            &f,
        )
        .await;
    assert!(
        !r.ok && r.content.contains("changed since you read it"),
        "{}",
        r.content
    );
    // `diff` montre l'état courant et vaut lecture.
    assert!(e.cpt(json!({"action": "diff", "id": "c1"}), &f).await.ok);
    let r = e
        .cpt(
            json!({"action": "restore", "id": "c1", "path": "a.txt"}),
            &f,
        )
        .await;
    assert!(r.ok, "{}", r.content);
    assert_eq!(e.file("a.txt"), "one\n");
}

#[tokio::test]
async fn dropping_the_workspace_forgets_the_session_state() {
    let e = env();
    e.put("a.txt", "x");
    let f = fp();
    e.read("a.txt", &f).await;
    e.runner.drop_workspace("s1").await.unwrap();
    e.put("a.txt", "x");
    let w = e.write("a.txt", "y", &f).await;
    assert!(!w.ok && w.content.contains("was not read"), "{}", w.content);
}
