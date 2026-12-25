//! Leak guard over the committed contract material: recordings, fixtures and
//! the contract doc must not carry host paths, uids, bearer tokens, JWTs or
//! API keys (mirrors the post-write check of
//! `scripts/contract/record.py`).

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn files(dir: &str, ext: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(root().join(dir))
        .unwrap_or_else(|e| panic!("{dir}: {e}"))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == ext))
        .collect();
    v.sort();
    v
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._~+/=-".contains(c)
}

/// Every occurrence of `needle` in `text`, as (text before, text after).
fn around<'a>(text: &'a str, needle: &str) -> Vec<(&'a str, &'a str)> {
    text.match_indices(needle)
        .map(|(i, _)| (&text[..i], &text[i + needle.len()..]))
        .collect()
}

/// Returns a description of every leak found in `text`.
fn leaks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for lit in [
        "/Users/",
        "/var/folders",
        "/private/var",
        "eyJ",
        "OPEN_ROUTER",
    ] {
        if text.contains(lit) {
            out.push(format!("contains `{lit}`"));
        }
    }
    for (_, rest) in around(text, "uid:") {
        let rest = rest.trim_start_matches([' ', '"', '\'']);
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() && digits != "1000" {
            out.push(format!("`uid:{digits}` (only uid:1000 is allowed)"));
        }
    }
    for (_, rest) in around(text, "Bearer ") {
        if rest.chars().take_while(|c| is_token_char(*c)).count() >= 20 {
            out.push("`Bearer ` followed by a long token".into());
        }
    }
    for (before, rest) in around(text, "sk-") {
        let standalone = !before
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let n = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .count();
        if standalone && n >= 20 {
            out.push("`sk-` followed by a long token".into());
        }
    }
    out
}

fn check(path: &Path) {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let found = leaks(&text);
    assert!(found.is_empty(), "{}: {found:?}", path.display());
}

#[test]
fn contract_material_carries_no_host_or_secret_data() {
    let mut all = files("tests/contract/recorded", "jsonl");
    all.extend(files("tests/contract/fixtures", "json"));
    all.push(root().join("docs/fr/contributing/contract/tier1.md"));
    assert!(all.len() > 20, "suspiciously few files scanned");
    for p in &all {
        check(p);
    }
}

#[test]
fn leak_patterns_detect_what_they_claim_to() {
    assert!(!leaks("/Users/bob/x").is_empty());
    assert!(!leaks("/var/folders/ab").is_empty());
    assert!(!leaks("/private/var/x").is_empty());
    assert!(!leaks("uid:501").is_empty());
    assert!(!leaks("uid: 0 gid").is_empty());
    assert!(leaks("uid:1000").is_empty());
    assert!(!leaks("Authorization: Bearer abcdefghijklmnopqrstuvwxyz").is_empty());
    assert!(leaks("Bearer <access_token>").is_empty());
    assert!(!leaks("eyJhbGciOi").is_empty());
    assert!(!leaks("key sk-abcdefghijklmnopqrstuvwx").is_empty());
    assert!(leaks("task-abcdefghijklmnopqrstuvwxyz").is_empty());
    assert!(!leaks("OPEN_ROUTER_KEY").is_empty());
}
