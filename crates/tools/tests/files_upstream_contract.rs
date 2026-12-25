//! Contrat d'upstream des outils fichiers : `read_file` en lignes numérotées, `search_files` en
//! expression régulière / glob / contexte / modes, `patch_file` avec `replace_all`.
#![cfg(target_os = "linux")]

use neo_tools::daemon::files::run_file_tool;
use neo_tools::daemon::workspace::{glob_matches, Stop, WorkspaceRoot};
use serde_json::{json, Value};

const MIB: u64 = 1024 * 1024;

struct Env {
    _tmp: tempfile::TempDir,
    root: WorkspaceRoot,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&tmp.path().join("ws"), 10 * MIB).unwrap();
    Env { _tmp: tmp, root }
}

fn run(e: &Env, tool: &str, args: Value) -> (bool, String) {
    let o = run_file_tool(&e.root, "s1", tool, args, 64 * 1024, &Stop::none());
    (o.ok, o.content)
}

fn write(e: &Env, path: &str, text: &str) {
    let (ok, m) = run(e, "write_file", json!({"path": path, "content": text}));
    assert!(ok, "{m}");
}

#[test]
fn read_file_numbers_lines_and_pages_by_line() {
    let e = env();
    let body: String = (1..=5).map(|i| format!("row {i}\n")).collect();
    write(&e, "a.txt", &body);
    let (ok, out) = run(&e, "read_file", json!({"path": "a.txt"}));
    assert!(ok);
    assert_eq!(out, "1|row 1\n2|row 2\n3|row 3\n4|row 4\n5|row 5\n");
    let (_, out) = run(
        &e,
        "read_file",
        json!({"path": "a.txt", "offset": 2, "limit": 2}),
    );
    assert!(out.starts_with("2|row 2\n3|row 3\n"), "{out}");
    assert!(
        out.ends_with("[truncated: continue with offset=4]"),
        "{out}"
    );
    let (_, out) = run(&e, "read_file", json!({"path": "a.txt", "offset": 9}));
    assert!(out.contains("past the end"), "{out}");
}

#[test]
fn read_file_outlines_a_code_file_then_reads_one_symbol() {
    let e = env();
    let mut src = String::from("/// Adds.\nfn add(a: u8) -> u8 {\n    a + 1\n}\n\n");
    for i in 0..3000 {
        src.push_str(&format!("fn f{i}() {{}}\n"));
    }
    write(&e, "a.rs", &src);
    let read = |args: Value| run(&e, "read_file", args);
    let (ok, out) = read(json!({"path": "a.rs", "outline": true}));
    assert!(ok, "{out}");
    assert!(
        out.contains("2-4|fn add(a: u8) -> u8\n6-6|fn f0()\n"),
        "{out}"
    );
    // Exactly the lines of the symbol, its comment included, and nothing about the rest of the file.
    let (ok, out) = read(json!({"path": "a.rs", "symbol": "add"}));
    assert!(ok, "{out}");
    assert_eq!(
        out,
        "1|/// Adds.\n2|fn add(a: u8) -> u8 {\n3|    a + 1\n4|}\n"
    );
    // The whole file does not fit: the shorter way is named once, before the footer.
    let (_, out) = read(json!({"path": "a.rs"}));
    assert!(
        out.ends_with(
            "[`outline: true` lists what this file defines]\n[truncated: continue with offset=2001]"
        ),
        "{}",
        &out[out.len() - 200..]
    );
    let (_, out) = read(json!({"path": "a.rs", "offset": 1}));
    assert!(!out.contains("[`outline"));
    for (args, why) in [
        (json!({"path": "a.rs", "symbol": "ad"}), "close names: add"),
        (
            json!({"path": "a.rs", "symbol": "add", "outline": true}),
            "not both",
        ),
        (json!({"path": "a", "outline": true}), "a.rs"),
    ] {
        let (ok, m) = read(args);
        assert!(!ok && m.contains(why), "{m}");
    }
    write(&e, "a.txt", "x\n");
    let (ok, m) = read(json!({"path": "a.txt", "outline": true}));
    assert!(!ok && m.contains("no outline for this kind"), "{m}");
    // A symbol longer than a page goes on like any other reading.
    let long = format!(
        "fn long() {{\n{}}}\nfn end() {{}}\n",
        "    x();\n".repeat(2500)
    );
    write(&e, "long.rs", &long);
    let (_, out) = read(json!({"path": "long.rs", "symbol": "long"}));
    assert!(out.ends_with("[truncated: continue with offset=2001]"));
}

#[test]
fn read_file_refuses_offset_zero_binary_and_suggests_similar_names() {
    let e = env();
    write(&e, "notes.md", "x\n");
    let (ok, m) = run(&e, "read_file", json!({"path": "notes.md", "offset": 0}));
    assert!(!ok && m.contains("starting at 1"), "{m}");
    let (ok, m) = run(&e, "read_file", json!({"path": "note"}));
    assert!(!ok && m.contains("notes.md"), "{m}");
}

#[test]
fn search_is_a_regex_by_default_and_a_literal_on_request() {
    let e = env();
    write(&e, "a.txt", "foo(1)\nfoo22\nbar\n");
    let (_, out) = run(&e, "search_files", json!({"pattern": r"foo\d+"}));
    assert!(out.starts_with("a.txt\n2: foo22"), "{out}");
    let (_, out) = run(
        &e,
        "search_files",
        json!({"pattern": "foo(1)", "literal": true}),
    );
    assert!(out.contains("a.txt\n1: foo(1)"), "{out}");
    // An invalid regular expression is searched as a literal, and says so.
    let (ok, out) = run(&e, "search_files", json!({"pattern": "foo("}));
    assert!(
        ok && out.contains("as a literal") && out.contains("a.txt\n1: foo(1)"),
        "{out}"
    );
    let (_, out) = run(
        &e,
        "search_files",
        json!({"pattern": "FOO", "ignore_case": true}),
    );
    assert!(out.contains("a.txt\n1:") && out.contains("\n2:"), "{out}");
}

#[test]
fn search_context_merges_windows_and_marks_context_lines() {
    let e = env();
    write(&e, "a.txt", "1\n2\nhit\n4\nhit\n6\n7\n8\n9\n");
    let (_, out) = run(&e, "search_files", json!({"pattern": "hit", "context": 1}));
    let rows: Vec<&str> = out
        .lines()
        .filter(|l| !l.starts_with("[complete:"))
        .collect();
    assert_eq!(rows, ["a.txt", "2- 2", "3: hit", "4- 4", "5: hit", "6- 6"]);
}

#[test]
fn search_modes_files_count_and_names() {
    let e = env();
    write(&e, "src/a.rs", "x\nx\n");
    write(&e, "src/b.py", "x\n");
    write(&e, "c.rs", "y\n");
    let (_, out) = run(
        &e,
        "search_files",
        json!({"pattern": "x", "output_mode": "files_only"}),
    );
    let mut v: Vec<&str> = out
        .lines()
        .filter(|l| !l.starts_with("[complete:"))
        .collect();
    v.sort();
    assert_eq!(v, ["src/a.rs", "src/b.py"]);
    let (_, out) = run(
        &e,
        "search_files",
        json!({"pattern": "x", "output_mode": "count", "file_glob": "*.rs"}),
    );
    assert_eq!(out, "src/a.rs: 2");
    let (_, out) = run(
        &e,
        "search_files",
        json!({"pattern": "*.rs", "target": "files"}),
    );
    let mut v: Vec<&str> = out.lines().collect();
    v.sort();
    assert_eq!(v, ["c.rs", "src/a.rs"]);
    let (_, out) = run(
        &e,
        "search_files",
        json!({"pattern": "src/**/*.py", "target": "files"}),
    );
    assert_eq!(out, "src/b.py");
}

#[test]
fn a_big_page_of_a_search_ends_on_a_whole_line_and_every_page_names_its_file() {
    let e = env();
    // 200 matches of 300 characters: more than the 16 KiB one answer may hold here.
    let long = "é".repeat(140);
    let body: String = (0..100).map(|i| format!("m{i} {long}\n")).collect();
    write(&e, "a.txt", &body);
    write(&e, "b.txt", &body);
    let mut seen = Vec::new();
    let mut offset = 0;
    loop {
        let args = json!({"pattern": "^m", "limit": 200, "offset": offset});
        let o = run_file_tool(
            &e.root,
            "s1",
            "search_files",
            args,
            16 * 1024,
            &Stop::none(),
        );
        assert!(o.ok && o.content.len() <= 16 * 1024, "{}", o.content.len());
        let mut file = None;
        for l in o.content.lines().filter(|l| !l.starts_with('[')) {
            match l.split_once(": ") {
                None => file = Some(l.to_owned()),
                Some((n, _)) => seen.push(format!("{}:{n}", file.as_deref().unwrap())),
            }
        }
        let Some(next) = o.content.split("continue with offset=").nth(1) else {
            break;
        };
        let end = next.find(']').unwrap();
        offset = next[..end].parse().unwrap();
    }
    seen.sort();
    let mut all: Vec<String> = (1..=100)
        .flat_map(|n| [format!("a.txt:{n}"), format!("b.txt:{n}")])
        .collect();
    all.sort();
    assert_eq!(seen, all);
}

#[test]
fn search_pagination_and_bad_modes() {
    let e = env();
    let body: String = (0..10).map(|i| format!("m{i}\n")).collect();
    write(&e, "a.txt", &body);
    let (_, out) = run(&e, "search_files", json!({"pattern": "m", "limit": 3}));
    assert_eq!(out.lines().count(), 5, "{out}");
    assert!(
        out.contains("7 more results; continue with offset=3"),
        "{out}"
    );
    let (_, out) = run(
        &e,
        "search_files",
        json!({"pattern": "m", "limit": 3, "offset": 9}),
    );
    assert!(out.starts_with("a.txt\n10: m9"), "{out}");
    let (ok, m) = run(&e, "search_files", json!({"pattern": "m", "target": "x"}));
    assert!(!ok && m.contains("target"), "{m}");
    let (ok, m) = run(
        &e,
        "search_files",
        json!({"pattern": "m", "output_mode": "x"}),
    );
    assert!(!ok && m.contains("output_mode"), "{m}");
}

#[test]
fn a_hostile_regex_is_bounded() {
    let e = env();
    write(&e, "a.txt", &"a".repeat(10_000));
    // Catastrophic for a backtracking engine; linear here.
    let (_, out) = run(&e, "search_files", json!({"pattern": "(a+)+$"}));
    assert!(out.contains("a.txt\n1:"), "{out}");
    // Too big once compiled: refused, then searched as a literal.
    let big = format!("({}){{1000}}", "a{1000}");
    let (_, out) = run(&e, "search_files", json!({"pattern": big}));
    assert!(
        out.contains("as a literal") || out.contains("no matches"),
        "{out}"
    );
}

#[test]
fn patch_replace_all_replaces_every_occurrence() {
    let e = env();
    write(&e, "a.txt", "cat dog cat\n");
    let (ok, m) = run(
        &e,
        "patch_file",
        json!({"path": "a.txt", "old_string": "cat", "new_string": "owl"}),
    );
    assert!(!ok && m.contains("2 times"), "{m}");
    let (ok, m) = run(
        &e,
        "patch_file",
        json!({"path": "a.txt", "old_string": "cat", "new_string": "owl", "replace_all": true}),
    );
    assert!(ok && m.contains("2 replacements"), "{m}");
    let (_, out) = run(&e, "read_file", json!({"path": "a.txt"}));
    assert_eq!(out, "1|owl dog owl\n");
}

#[test]
fn globs() {
    assert!(glob_matches("*.py", "a/b/c.py"));
    assert!(!glob_matches("*.py", "a/b/c.pyc"));
    assert!(glob_matches("src/*.rs", "src/a.rs"));
    assert!(!glob_matches("src/*.rs", "src/x/a.rs"));
    assert!(glob_matches("src/**/*.rs", "src/x/y/a.rs"));
    assert!(glob_matches("src/**/*.rs", "src/a.rs"));
    assert!(glob_matches("*.{js,ts}", "x/y.ts"));
    assert!(glob_matches("file?.txt", "file1.txt"));
    assert!(!glob_matches("file?.txt", "file12.txt"));
    assert!(glob_matches("[a-c]x", "bx"));
    assert!(!glob_matches("[!a-c]x", "bx"));
    // Hostile glob: bounded, no hang.
    assert!(!glob_matches(&"*a".repeat(30), &"a".repeat(29)));
}

#[test]
fn read_file_tails_with_a_negative_offset_and_lists_a_directory() {
    let e = env();
    let body: String = (1..=5).map(|i| format!("row {i}\n")).collect();
    write(&e, "a.txt", &body);
    let (ok, out) = run(&e, "read_file", json!({"path": "a.txt", "offset": -2}));
    assert!(ok, "{out}");
    assert_eq!(out, "4|row 4\n5|row 5\n");
    // More than the file has: the whole file.
    let (_, out) = run(&e, "read_file", json!({"path": "a.txt", "offset": -50}));
    assert!(out.starts_with("1|row 1\n"), "{out}");
    // A directory is listed, with sizes.
    write(&e, "d/b.txt", "x");
    let (ok, out) = run(&e, "read_file", json!({"path": "d"}));
    assert!(ok, "{out}");
    assert!(out.contains("b.txt") && out.contains("bytes"), "{out}");
}

#[test]
fn patch_file_recovers_an_old_string_pasted_with_the_read_file_gutter() {
    let e = env();
    write(&e, "m.rs", "fn a() {\n    1\n}\n");
    let (ok, m) = run(
        &e,
        "patch_file",
        json!({"path": "m.rs", "old_string": "2|    1\n", "new_string": "2|    2\n"}),
    );
    assert!(ok, "{m}");
    let (_, out) = run(&e, "read_file", json!({"path": "m.rs"}));
    assert!(out.contains("2|    2"), "{out}");
    // A gutter paste that is only a blank is not matched.
    let (ok, _) = run(
        &e,
        "patch_file",
        json!({"path": "m.rs", "old_string": "9|   ", "new_string": "x"}),
    );
    assert!(!ok);
}

#[test]
fn a_content_search_says_when_it_is_the_whole_answer() {
    let e = env();
    write(&e, ".hidden/n.txt", "needle\n");
    let (_, out) = run(&e, "search_files", json!({"pattern": "needle"}));
    assert!(out.contains("n.txt\n1: "), "{out}");
    assert!(out.contains("[complete:"), "{out}");
}

#[test]
fn patch_accepts_the_legacy_mode_of_a_replayed_call() {
    // Upstream v0.23.6 no longer advertises `mode` but still accepts it (recorded calls replay).
    let e = env();
    write(&e, "a.txt", "cat\n");
    let (ok, m) = run(
        &e,
        "patch_file",
        json!({"mode": "replace", "path": "a.txt", "old_string": "cat", "new_string": "owl"}),
    );
    assert!(ok, "{m}");
    let (_, out) = run(&e, "read_file", json!({"path": "a.txt"}));
    assert_eq!(out, "1|owl\n");
}
