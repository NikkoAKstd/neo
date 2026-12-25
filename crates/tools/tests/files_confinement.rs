//! Confinement of the file tools to the session workspace (Linux only: the
//! resolution relies on openat2). Run on macOS through `scripts/linux-test.sh`.
#![cfg(target_os = "linux")]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use neo_tools::daemon::files::run_file_tool;
use neo_tools::daemon::workspace::{FsError, Stop, Workspace, WorkspaceRoot, READ_MAX};
use serde_json::json;
use tempfile::TempDir;

const MIB: u64 = 1024 * 1024;

struct Env {
    tmp: TempDir,
    root: WorkspaceRoot,
}

impl Env {
    fn new() -> Env {
        Env::with_quota(200 * MIB)
    }
    fn with_quota(quota: u64) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("outside")).unwrap();
        fs::write(tmp.path().join("outside/secret"), b"TOP SECRET").unwrap();
        let root = WorkspaceRoot::open(&tmp.path().join("ws"), quota).unwrap();
        Env { tmp, root }
    }
    fn ws(&self) -> Workspace {
        self.root.workspace("s1").unwrap()
    }
    /// Host path of the session directory.
    fn dir(&self) -> PathBuf {
        self.tmp.path().join("ws/s1")
    }
    fn outside(&self) -> PathBuf {
        self.tmp.path().join("outside")
    }
    fn outside_unchanged(&self) {
        let mut names: Vec<_> = fs::read_dir(self.outside())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, vec![std::ffi::OsString::from("secret")]);
        assert_eq!(
            fs::read(self.outside().join("secret")).unwrap(),
            b"TOP SECRET"
        );
    }
}

fn stop() -> Stop {
    Stop::none()
}

fn read_all(ws: &Workspace, path: &str) -> Result<String, FsError> {
    ws.read(path, 0, READ_MAX, READ_MAX).map(|r| r.text)
}

fn tool(env: &Env, name: &str, args: serde_json::Value) -> (bool, String) {
    let o = run_file_tool(&env.root, "s1", name, args, 64 * 1024, &stop());
    (o.ok, o.content)
}

// ---------------------------------------------------------------- basics

#[test]
fn write_read_round_trip_with_private_modes() {
    let env = Env::new();
    let ws = env.ws();
    ws.write_atomic("sub/dir/a.txt", b"hello", &stop()).unwrap();
    assert_eq!(read_all(&ws, "sub/dir/a.txt").unwrap(), "hello");
    let m = fs::metadata(env.dir().join("sub/dir/a.txt")).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o600);
    for d in ["sub", "sub/dir"] {
        let m = fs::metadata(env.dir().join(d)).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o700, "{d}");
    }
    let m = fs::metadata(env.dir()).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o700);
    // Replacing keeps no temp file behind.
    ws.write_atomic("sub/dir/a.txt", b"bye", &stop()).unwrap();
    assert_eq!(read_all(&ws, "sub/dir/a.txt").unwrap(), "bye");
    let names: Vec<_> = fs::read_dir(env.dir().join("sub/dir"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("a.txt")]);
}

#[test]
fn inner_dotdot_and_inner_symlinks_that_stay_inside_work() {
    let env = Env::new();
    let ws = env.ws();
    ws.write_atomic("a/b.txt", b"x", &stop()).unwrap();
    assert_eq!(read_all(&ws, "a/../a/b.txt").unwrap(), "x");
    symlink("a", env.dir().join("link")).unwrap();
    assert_eq!(read_all(&ws, "link/b.txt").unwrap(), "x");
}

// ---------------------------------------------------------------- escapes

#[test]
fn dotdot_out_of_the_workspace_is_refused() {
    let env = Env::new();
    let ws = env.ws();
    for p in [
        "../outside/secret",
        "../../outside/secret",
        "a/../../outside/secret",
        "..",
    ] {
        assert!(read_all(&ws, p).is_err(), "{p}");
    }
    for p in ["../outside/new", "../../outside/new", "../escape"] {
        assert!(ws.write_atomic(p, b"x", &stop()).is_err(), "{p}");
    }
    assert!(ws.list("..", 1, 500, &stop()).is_err());
    assert!(ws.search("..", "SECRET", false, &stop()).is_err());
    env.outside_unchanged();
    assert!(!env.tmp.path().join("ws/escape").exists());
}

#[test]
fn absolute_paths_are_refused() {
    let env = Env::new();
    let ws = env.ws();
    let abs = env.outside().join("secret");
    let abs = abs.to_str().unwrap();
    assert!(read_all(&ws, abs).is_err());
    assert!(read_all(&ws, "/etc/passwd").is_err());
    let target = format!("{}/new", env.outside().display());
    assert!(ws.write_atomic(&target, b"x", &stop()).is_err());
    assert!(ws.list("/", 1, 500, &stop()).is_err());
    env.outside_unchanged();
}

#[test]
fn symlinks_leaving_the_workspace_are_refused() {
    let env = Env::new();
    let ws = env.ws();
    // Absolute, relative and ancestor links.
    symlink(env.outside().join("secret"), env.dir().join("abs_file")).unwrap();
    symlink("../../outside/secret", env.dir().join("rel_file")).unwrap();
    symlink(env.outside(), env.dir().join("abs_dir")).unwrap();
    symlink("../../outside", env.dir().join("rel_dir")).unwrap();
    symlink("..", env.dir().join("parent")).unwrap();
    symlink("/", env.dir().join("root")).unwrap();
    for p in [
        "abs_file",
        "rel_file",
        "abs_dir/secret",
        "rel_dir/secret",
        "parent/s1/abs_file",
        "parent/../outside/secret",
        "root/etc/passwd",
    ] {
        let r = read_all(&ws, p);
        assert!(r.is_err(), "{p} -> {r:?}");
    }
    for p in ["abs_dir/new", "rel_dir/new", "parent/new", "root/tmp/new"] {
        assert!(ws.write_atomic(p, b"x", &stop()).is_err(), "{p}");
    }
    for p in ["abs_dir", "rel_dir", "parent", "root"] {
        assert!(ws.list(p, 2, 500, &stop()).is_err(), "{p}");
        assert!(ws.search(p, "SECRET", false, &stop()).is_err(), "{p}");
    }
    // A recursive listing / search of the root never follows the links.
    let l = ws.list(".", 8, 500, &stop()).unwrap();
    assert!(
        l.entries.iter().all(|e| !e.path.contains("secret")),
        "{l:?}"
    );
    let s = ws.search(".", "SECRET", false, &stop()).unwrap();
    assert!(s.hits.is_empty(), "{s:?}");
    // Writing onto a symlink (even an outgoing one) never writes through it.
    assert!(ws.write_atomic("abs_file", b"pwned", &stop()).is_err());
    assert!(ws.patch("rel_file", "TOP", "PWN", &stop()).is_err());
    env.outside_unchanged();
}

#[test]
fn special_files_are_refused() {
    use rustix::fs::{mknodat, FileType, Mode, CWD};
    let env = Env::new();
    let ws = env.ws();
    mknodat(
        CWD,
        env.dir().join("fifo"),
        FileType::Fifo,
        Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    let _sock = std::os::unix::net::UnixListener::bind(env.dir().join("sock")).unwrap();
    let mut specials = vec!["fifo", "sock"];
    // A device node needs CAP_MKNOD (root in the container); skip otherwise.
    if mknodat(
        CWD,
        env.dir().join("null"),
        FileType::CharacterDevice,
        Mode::from_raw_mode(0o600),
        rustix::fs::makedev(1, 3),
    )
    .is_ok()
    {
        specials.push("null");
    }
    for p in &specials {
        // Must fail fast (a FIFO must not block the read).
        assert!(
            matches!(read_all(&ws, p), Err(FsError::SpecialFile)),
            "{p}: {:?}",
            read_all(&ws, p)
        );
        assert!(ws.write_atomic(p, b"x", &stop()).is_err(), "{p}");
        assert!(ws.patch(p, "a", "b", &stop()).is_err(), "{p}");
    }
    // The search skips them instead of blocking.
    ws.write_atomic("plain.txt", b"needle", &stop()).unwrap();
    let s = ws.search(".", "needle", false, &stop()).unwrap();
    assert_eq!(s.hits.len(), 1);
    // They still show up in a listing.
    let l = ws.list(".", 1, 500, &stop()).unwrap();
    assert!(l.entries.iter().any(|e| e.path == "fifo"));
}

#[test]
fn hard_links_are_refused() {
    let env = Env::new();
    let ws = env.ws();
    // Same filesystem (both in the temp dir): a hard link to an outside file.
    fs::hard_link(env.outside().join("secret"), env.dir().join("hl")).unwrap();
    assert!(matches!(read_all(&ws, "hl"), Err(FsError::HardLinked)));
    assert!(matches!(
        ws.write_atomic("hl", b"pwned", &stop()),
        Err(FsError::HardLinked)
    ));
    assert!(matches!(
        ws.patch("hl", "TOP", "PWN", &stop()),
        Err(FsError::HardLinked)
    ));
    let s = ws.search(".", "SECRET", false, &stop()).unwrap();
    assert!(s.hits.is_empty());
    env.outside_unchanged();
    assert_eq!(
        fs::metadata(env.outside().join("secret")).unwrap().nlink(),
        2
    );
}

#[test]
fn name_lengths_255_ok_300_refused() {
    let env = Env::new();
    let ws = env.ws();
    let n255 = "a".repeat(255);
    ws.write_atomic(&n255, b"x", &stop()).unwrap();
    assert_eq!(read_all(&ws, &n255).unwrap(), "x");
    let n300 = "b".repeat(300);
    assert!(matches!(
        ws.write_atomic(&n300, b"x", &stop()),
        Err(FsError::NameTooLong)
    ));
    assert!(read_all(&ws, &n300).is_err());
    let deep = format!("{}/x", "d/".repeat(3000));
    assert!(ws.write_atomic(&deep, b"x", &stop()).is_err());
}

#[test]
fn non_utf8_names_are_listed_and_searched_safely() {
    let env = Env::new();
    let ws = env.ws();
    let raw = OsStr::from_bytes(b"bad\xff\xfename");
    fs::write(env.dir().join(raw), b"needle here").unwrap();
    // A name with a newline cannot forge extra lines in the output.
    fs::write(env.dir().join("evil\nname"), b"x").unwrap();
    let l = ws.list(".", 1, 500, &stop()).unwrap();
    let bad = l
        .entries
        .iter()
        .find(|e| e.path.starts_with("bad"))
        .unwrap();
    assert!(bad.non_utf8);
    assert!(bad.path.contains('\u{FFFD}'));
    let (ok, out) = tool(&env, "list_dir", json!({}));
    assert!(ok);
    assert!(out.contains("evil\\nname"), "{out}");
    assert!(!out.contains("evil\nname"));
    let s = ws.search(".", "needle", false, &stop()).unwrap();
    assert_eq!(s.hits.len(), 1);
    assert!(s.hits[0].path.contains('\u{FFFD}'));
}

#[test]
fn workspace_replaced_by_symlink_race_never_escapes() {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    let env = Env::new();
    let ws = env.ws();
    ws.write_atomic("d/f", b"inside", &stop()).unwrap();
    // `x` points outside; a thread keeps swapping `d` and `x` atomically.
    symlink("../../outside", env.dir().join("x")).unwrap();
    fs::write(env.outside().join("f"), b"TOP SECRET").unwrap();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let dir = env.dir();
    let swapper = {
        let stop_flag = stop_flag.clone();
        std::thread::spawn(move || {
            let mut n = 0u64;
            while !stop_flag.load(Ordering::Relaxed) {
                renameat_with(
                    CWD,
                    dir.join("d"),
                    CWD,
                    dir.join("x"),
                    RenameFlags::EXCHANGE,
                )
                .unwrap();
                n += 1;
            }
            n
        })
    };
    let mut inside_reads = 0;
    for i in 0..3000 {
        if let Ok(t) = read_all(&ws, "d/f") {
            assert_eq!(t, "inside", "read escaped at iteration {i}");
            inside_reads += 1;
        }
        let _ = ws.write_atomic(&format!("d/w{i}"), b"w", &stop());
        let _ = ws.patch("d/f", "inside", "inside", &stop());
        if let Ok(l) = ws.list("d", 1, 500, &stop()) {
            assert!(l.entries.iter().all(|e| e.path != "d/secret"));
        }
        if let Ok(s) = ws.search("d", "SECRET", false, &stop()) {
            assert!(s.hits.is_empty());
        }
    }
    stop_flag.store(true, Ordering::Relaxed);
    let swaps = swapper.join().unwrap();
    assert!(swaps > 100, "the race did not run ({swaps} swaps)");
    assert!(inside_reads > 0, "never read the inside file");
    // Nothing was written outside, and the secret was never touched.
    let mut names: Vec<_> = fs::read_dir(env.outside())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["f", "secret"]);
    assert_eq!(fs::read(env.outside().join("f")).unwrap(), b"TOP SECRET");
}

// ---------------------------------------------------------------- quota

#[test]
fn quota_is_enforced_on_write_and_patch() {
    let env = Env::with_quota(1000);
    let ws = env.ws();
    ws.write_atomic("a", &[b'a'; 600], &stop()).unwrap();
    assert!(matches!(
        ws.write_atomic("b", &[b'b'; 600], &stop()),
        Err(FsError::QuotaExceeded { .. })
    ));
    assert!(!env.dir().join("b").exists());
    // Replacing a file counts only the difference.
    ws.write_atomic("a", &[b'a'; 900], &stop()).unwrap();
    ws.write_atomic("c", &[b'c'; 100], &stop()).unwrap();
    assert!(matches!(
        ws.patch("c", "cc", "ccc", &stop()),
        Err(FsError::QuotaExceeded { .. })
    ));
    // Files created behind the daemon's back are seen after a refresh.
    fs::write(env.dir().join("big"), vec![0u8; 2000]).unwrap();
    ws.invalidate_usage();
    assert!(matches!(
        ws.write_atomic("d", b"x", &stop()),
        Err(FsError::QuotaExceeded { .. })
    ));
    // And the quota is per workspace.
    let other = env.root.workspace("s2").unwrap();
    other.write_atomic("a", &[b'a'; 900], &stop()).unwrap();
}

// ---------------------------------------------------------------- patch

#[test]
fn patch_requires_exactly_one_match() {
    let env = Env::new();
    let ws = env.ws();
    ws.write_atomic("p.txt", b"one two two", &stop()).unwrap();
    assert!(matches!(
        ws.patch("p.txt", "three", "x", &stop()),
        Err(FsError::NoMatch)
    ));
    assert!(matches!(
        ws.patch("p.txt", "two", "x", &stop()),
        Err(FsError::MultipleMatches(2))
    ));
    ws.patch("p.txt", "one", "ONE", &stop()).unwrap();
    assert_eq!(read_all(&ws, "p.txt").unwrap(), "ONE two two");
    assert!(matches!(
        ws.patch("p.txt", "", "x", &stop()),
        Err(FsError::InvalidArgument(_))
    ));
    assert!(matches!(
        ws.patch("missing", "a", "b", &stop()),
        Err(FsError::NotFound)
    ));
}

// ---------------------------------------------------------------- read

#[test]
fn read_paginates_on_utf8_boundaries() {
    let env = Env::new();
    let ws = env.ws();
    // "é" is two bytes: a page of 3 bytes cuts in the middle of the 2nd one.
    ws.write_atomic("u.txt", "éééé".as_bytes(), &stop())
        .unwrap();
    let r = ws.read("u.txt", 0, 3, READ_MAX).unwrap();
    assert_eq!(r.text, "é");
    assert_eq!(r.next_offset, 2);
    assert_eq!(r.size, 8);
    assert!(!r.lossy);
    let r = ws.read("u.txt", r.next_offset, 4, READ_MAX).unwrap();
    assert_eq!(r.text, "éé");
    assert_eq!(r.next_offset, 6);
    let r = ws.read("u.txt", 6, 100, READ_MAX).unwrap();
    assert_eq!(r.text, "é");
    assert_eq!(r.next_offset, 8);
    assert!(r.next_offset >= r.size);
    // Starting inside a character: replaced, flagged.
    let r = ws.read("u.txt", 1, 100, READ_MAX).unwrap();
    assert!(r.lossy);
    assert!(r.text.starts_with('\u{FFFD}'));
    // Past the end: empty.
    let r = ws.read("u.txt", 100, 10, READ_MAX).unwrap();
    assert_eq!(r.text, "");
    // A limit too small for one character still progresses.
    let r = ws.read("u.txt", 0, 1, READ_MAX).unwrap();
    assert!(r.next_offset >= 1);
}

#[test]
fn read_is_capped_and_lossy_on_binary() {
    let env = Env::new();
    let ws = env.ws();
    let big = vec![b'x'; 300 * 1024];
    ws.write_atomic("big", &big, &stop()).unwrap();
    let r = ws.read("big", 0, usize::MAX, READ_MAX).unwrap();
    assert_eq!(r.text.len(), READ_MAX);
    assert_eq!(r.next_offset, READ_MAX as u64);
    // The output budget bounds the text even when invalid bytes expand.
    ws.write_atomic("bin", &[0xffu8; 1000], &stop()).unwrap();
    let r = ws.read("bin", 0, 1000, 600).unwrap();
    assert!(r.lossy);
    assert!(r.text.len() <= 600);
    assert!(r.next_offset > 0 && r.next_offset < 1000);
    // Through the tool (lines): a footer tells how to continue, within max_output.
    let rows: String = (0..2000).map(|i| format!("line number {i}\n")).collect();
    ws.write_atomic("rows", rows.as_bytes(), &stop()).unwrap();
    let o = run_file_tool(
        &env.root,
        "s1",
        "read_file",
        json!({"path":"rows"}),
        4096,
        &stop(),
    );
    assert!(o.ok);
    assert!(o.truncated);
    assert!(o.content.len() <= 4096);
    assert!(
        o.content.contains("offset="),
        "{}",
        &o.content[o.content.len() - 200..]
    );
    // Reading a directory is refused.
    ws.write_atomic("dir/f", b"x", &stop()).unwrap();
    assert!(matches!(read_all(&ws, "dir"), Err(FsError::IsADirectory)));
}

// ---------------------------------------------------------------- list

#[test]
fn list_is_bounded_in_entries_and_depth() {
    let env = Env::new();
    let ws = env.ws();
    for i in 0..600 {
        fs::write(env.dir().join(format!("f{i:03}")), b"x").unwrap();
    }
    let l = ws.list(".", 1, 500, &stop()).unwrap();
    assert_eq!(l.entries.len(), 500);
    assert!(l.truncated);
    let env = Env::new();
    let ws = env.ws();
    ws.write_atomic("a/b/c/d/e.txt", b"x", &stop()).unwrap();
    let l = ws.list(".", 2, 500, &stop()).unwrap();
    let paths: Vec<_> = l.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["a", "a/b"]);
    let l = ws.list("a/b", 1, 500, &stop()).unwrap();
    let paths: Vec<_> = l.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["a/b/c"]);
    let (ok, _) = tool(&env, "list_dir", json!({"depth": 100}));
    assert!(ok, "depth is clamped");
    assert!(matches!(
        ws.list("a/b/c/d/e.txt", 1, 500, &stop()),
        Err(FsError::NotADirectory)
    ));
}

// ---------------------------------------------------------------- search

#[test]
fn search_is_bounded_and_skips_big_and_binary_files() {
    let env = Env::new();
    let ws = env.ws();
    let many: String = (0..250).map(|i| format!("needle {i}\n")).collect();
    ws.write_atomic("many.txt", many.as_bytes(), &stop())
        .unwrap();
    let s = ws.search(".", "needle", false, &stop()).unwrap();
    assert_eq!(s.hits.len(), 200);
    assert!(s.truncated);
    assert_eq!(s.hits[0].line, 1);
    assert_eq!(s.hits[0].path, "many.txt");

    let env = Env::new();
    let ws = env.ws();
    let mut big = vec![b'a'; (2 * MIB + 10) as usize];
    big[..6].copy_from_slice(b"needle");
    fs::write(env.dir().join("big.txt"), &big).unwrap();
    fs::write(env.dir().join("bin"), b"needle\0binary").unwrap();
    fs::write(env.dir().join("Text.txt"), b"x\nNEEDLE up\nneedle low\n").unwrap();
    let s = ws.search(".", "needle", false, &stop()).unwrap();
    assert_eq!(s.hits.len(), 1);
    assert_eq!(s.hits[0].line, 3);
    assert!(s.skipped >= 2, "{s:?}");
    let s = ws.search(".", "needle", true, &stop()).unwrap();
    assert_eq!(s.hits.len(), 2);
    // Search a single file.
    let s = ws.search("Text.txt", "up", false, &stop()).unwrap();
    assert_eq!(s.hits.len(), 1);
    // Long lines are cut in the output.
    fs::write(
        env.dir().join("long.txt"),
        format!("needle{}", "z".repeat(5000)),
    )
    .unwrap();
    let (ok, out) = tool(&env, "search_files", json!({"pattern":"needle"}));
    assert!(ok);
    assert!(out.len() < 4000, "{}", out.len());
}

// ---------------------------------------------------------------- cancel

#[test]
fn a_stopped_operation_does_nothing() {
    let env = Env::new();
    let ws = env.ws();
    let s = Stop::cancelled();
    assert!(matches!(
        ws.write_atomic("a", b"x", &s),
        Err(FsError::Cancelled)
    ));
    assert!(!env.dir().join("a").exists());
    assert!(matches!(
        ws.search(".", "x", false, &s),
        Err(FsError::Cancelled)
    ));
}

// ---------------------------------------------------------------- sessions

#[test]
fn session_ids_are_validated() {
    let env = Env::new();
    for bad in [
        "",
        "..",
        ".",
        "a/b",
        "/",
        "a b",
        "é",
        &"a".repeat(67),
        "a\0",
    ] {
        assert!(
            matches!(env.root.workspace(bad), Err(FsError::InvalidSession)),
            "{bad:?}"
        );
        assert!(env.root.drop_workspace(bad).is_err(), "{bad:?}");
    }
    env.root.workspace(&"a".repeat(66)).unwrap();
    env.root.workspace("A-z_09").unwrap();
    // A symlink planted in place of a workspace is not used.
    symlink(env.outside(), env.tmp.path().join("ws/planted")).unwrap();
    assert!(env.root.workspace("planted").is_err());
}

#[test]
fn drop_removes_the_tree_without_following_symlinks() {
    let env = Env::new();
    let ws = env.ws();
    ws.write_atomic("a/b/c.txt", b"x", &stop()).unwrap();
    symlink(env.outside(), env.dir().join("a/out")).unwrap();
    symlink(env.outside().join("secret"), env.dir().join("sf")).unwrap();
    drop(ws);
    env.root.drop_workspace("s1").unwrap();
    assert!(!env.dir().exists());
    env.outside_unchanged();
    // Dropping a missing workspace is fine.
    env.root.drop_workspace("s1").unwrap();
}

#[test]
fn purge_removes_only_invalid_entries() {
    let env = Env::new();
    env.ws().write_atomic("keep", b"x", &stop()).unwrap();
    let root = env.tmp.path().join("ws");
    fs::create_dir_all(root.join("bad name/sub")).unwrap();
    fs::create_dir(root.join(".hidden")).unwrap();
    fs::write(root.join("stray-file"), b"x").unwrap();
    symlink(env.outside(), root.join("..x")).unwrap();
    let n = env.root.purge_orphans().unwrap();
    assert_eq!(n, 4);
    let mut names: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["s1"]);
    env.outside_unchanged();
}

#[test]
fn tool_arguments_are_strict() {
    let env = Env::new();
    for (name, args) in [
        ("read_file", json!({"path": "a", "extra": 1})),
        ("read_file", json!({})),
        ("read_file", json!({"path": "a", "limit": 0})),
        ("write_file", json!({"path": "a"})),
        ("patch_file", json!({"path": "a", "old_string": "x"})),
        ("list_dir", json!({"recursive": true})),
        ("search_files", json!({"pattern": ""})),
        ("write_file", json!("not an object")),
    ] {
        let (ok, out) = tool(&env, name, args.clone());
        assert!(!ok, "{name} {args}");
        assert!(out.starts_with("invalid arguments"), "{out}");
    }
    let (ok, out) = tool(
        &env,
        "write_file",
        json!({"path": "w/x.txt", "content": "hi"}),
    );
    assert!(ok, "{out}");
    let (ok, out) = tool(&env, "read_file", json!({"path": "w/x.txt"}));
    assert!(ok);
    assert_eq!(out, "     1|hi\n");
    let (ok, out) = tool(&env, "read_file", json!({"path": "../outside/secret"}));
    assert!(!ok);
    assert!(!out.contains("TOP SECRET"));
    // Error messages never reveal host paths.
    assert!(!out.contains(env.tmp.path().to_str().unwrap()), "{out}");
}

// ------------------------------------------------- fix round 1 (review)

#[test]
fn over_deep_paths_are_refused_and_leave_nothing_behind() {
    let env = Env::new();
    let ws = env.ws();
    // ~2000 components: would build a tree the daemon cannot measure or delete.
    let deep = format!("{}f", "a/".repeat(1999));
    assert!(deep.len() <= 4096);
    let err = ws.write_atomic(&deep, b"x", &stop()).unwrap_err();
    assert!(matches!(err, FsError::InvalidArgument(_)), "{err:?}");
    assert!(!env.dir().join("a").exists(), "no directory was created");
    assert!(ws.patch(&deep, "x", "y", &stop()).is_err());
    assert!(read_all(&ws, &deep).is_err());
    // Everything accepted stays within what the walkers handle: the limit
    // itself works, and the workspace can still be measured and deleted.
    let max = format!("{}f", "d/".repeat(127));
    ws.write_atomic(&max, b"ok", &stop()).unwrap();
    assert_eq!(read_all(&ws, &max).unwrap(), "ok");
    let over = format!("{}f", "e/".repeat(128));
    assert!(ws.write_atomic(&over, b"no", &stop()).is_err());
    ws.invalidate_usage();
    ws.write_atomic("normal.txt", b"hi", &stop()).unwrap();
    env.root.drop_workspace("s1").unwrap();
    assert!(!env.dir().exists());
}

#[test]
fn patch_accounting_survives_concurrent_writes() {
    let env = Env::with_quota(4 * MIB);
    let ws = env.ws();
    let big = |n: usize| {
        let mut v = vec![b'p'; n];
        v[0] = b'x';
        v
    };
    ws.write_atomic("f", &big(10), &stop()).unwrap();
    std::thread::scope(|s| {
        for t in 0..4 {
            let ws = &ws;
            s.spawn(move || {
                for i in 0..300 {
                    if t % 2 == 0 {
                        let n = if i % 2 == 0 { 600 * 1024 } else { 10 };
                        ws.write_atomic("f", &big(n), &stop()).unwrap();
                    } else {
                        // Fails with NoMatch when a writer replaced the file
                        // by one without the marker: only accounting matters.
                        let _ = ws.patch("f", "x", "xx", &stop());
                    }
                }
            });
        }
    });
    let size = fs::metadata(env.dir().join("f")).unwrap().len();
    // The cached usage must equal the real one: fill exactly to the quota,
    // then one more byte must be refused.
    let room = 4 * MIB - size;
    ws.write_atomic("g", &vec![b'g'; room as usize], &stop())
        .expect("usage was over-counted");
    assert!(
        matches!(
            ws.write_atomic("h", b"x", &stop()),
            Err(FsError::QuotaExceeded { .. })
        ),
        "usage was under-counted: quota bypassed"
    );
}

/// Runs `f` on a thread whose uid is not root, so permission checks apply
/// (the test container runs as root). The raw `setresuid` behind
/// `set_thread_res_uid` changes this thread only, and drops its capabilities.
fn as_non_root<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        s.spawn(|| {
            if rustix::process::geteuid().is_root() {
                let nobody = rustix::process::Uid::from_raw(65534);
                rustix::thread::set_thread_res_uid(nobody, nobody, nobody).unwrap();
            }
            f()
        })
        .join()
        .unwrap()
    })
}

/// A tree `levels` directories deep under `top`, with a file at the bottom.
fn deep_tree(top: &std::path::Path, levels: usize) {
    let mut p = top.to_path_buf();
    for _ in 0..levels {
        p.push("d");
    }
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("f"), b"bottom").unwrap();
}

#[test]
fn unreadable_directories_are_measured_and_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    // The non-root thread must reach the workspaces directory.
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o777)).unwrap();
    let path = tmp.path().join("ws");
    as_non_root(|| {
        let root = WorkspaceRoot::open(&path, 1500).unwrap();
        let ws = root.workspace("s1").unwrap();
        ws.write_atomic("a/b/big", &[b'x'; 1000], &stop()).unwrap();
        drop(ws);
        // What a shell can do: `chmod 600 a/b`, then `chmod 000 a`.
        fs::set_permissions(path.join("s1/a/b"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(path.join("s1/a"), fs::Permissions::from_mode(0o000)).unwrap();

        // A fresh measure (as after a restart) must not lose the hidden 1000
        // bytes: the write fails, it never slips past the quota.
        let root = WorkspaceRoot::open(&path, 1500).unwrap();
        let ws = root.workspace("s1").unwrap();
        assert!(
            ws.write_atomic("c", &[b'y'; 600], &stop()).is_err(),
            "an unreadable directory escaped the quota"
        );
        drop(ws);

        root.drop_workspace("s1")
            .expect("drop must repair the modes");
        assert!(!path.join("s1").exists());
    });
}

#[test]
fn unreadable_session_directory_is_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o777)).unwrap();
    let path = tmp.path().join("ws");
    as_non_root(|| {
        let root = WorkspaceRoot::open(&path, MIB).unwrap();
        root.workspace("s1")
            .unwrap()
            .write_atomic("f", b"x", &stop())
            .unwrap();
        fs::set_permissions(path.join("s1"), fs::Permissions::from_mode(0o000)).unwrap();
        root.drop_workspace("s1").unwrap();
        assert!(!path.join("s1").exists());
    });
}

#[test]
fn trees_deeper_than_the_walk_limit_are_still_dropped() {
    // A shell is not bound by the 128 components of the file tools.
    let env = Env::new();
    env.ws();
    deep_tree(&env.dir(), 1000);
    deep_tree(&env.dir().join("e"), 300);
    env.root.drop_workspace("s1").unwrap();
    assert!(!env.dir().exists());
    env.outside_unchanged();
}

#[test]
fn deep_orphans_are_purged() {
    let env = Env::new();
    deep_tree(&env.tmp.path().join("ws/not a session"), 600);
    assert_eq!(env.root.purge_orphans().unwrap(), 1);
    assert!(!env.tmp.path().join("ws/not a session").exists());
}
