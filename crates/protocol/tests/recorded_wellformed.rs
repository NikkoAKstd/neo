//! Reference traffic recorded against the real Python server.
//! Every scenario listed in `docs/fr/contributing/contract/tier1.md` (bullets
//! ``- scénario `name` ``) must have `tests/contract/recorded/<name>.jsonl`
//! unless the doc carries an explicit `justified-exception: <name> — <reason>`
//! line. Every line of a recording is JSON with `dir` (WS frame) or `http`.

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn tier1() -> String {
    fs::read_to_string(root().join("docs/fr/contributing/contract/tier1.md"))
        .expect("tier1.md readable")
}

/// Names from lines of the form ``- scénario `name` …``.
fn listed_scenarios(doc: &str) -> Vec<String> {
    doc.lines()
        .filter_map(|l| l.trim().strip_prefix("- scénario `"))
        .filter_map(|rest| rest.split('`').next())
        .map(str::to_string)
        .collect()
}

/// Lines of the form `justified-exception: <name> — <non-empty reason>`.
fn justified_exceptions(doc: &str) -> Vec<String> {
    doc.lines()
        .filter_map(|l| l.trim().strip_prefix("justified-exception:"))
        .filter_map(|rest| {
            let (name, reason) = rest.split_once('—')?;
            (!reason.trim().is_empty()).then(|| name.trim().to_string())
        })
        .collect()
}

#[test]
fn recorded_scenarios_cover_tier1() {
    let doc = tier1();
    let scenarios = listed_scenarios(&doc);
    for required in [
        "auth_native",
        "ws_ready",
        "session_create_prompt_stream",
        "session_list_resume_title",
        "session_interrupt",
        "model_options",
        "approval_and_clarify",
    ] {
        assert!(
            scenarios.iter().any(|s| s == required),
            "tier1.md does not list scenario {required}"
        );
    }
    let exceptions = justified_exceptions(&doc);
    for name in &scenarios {
        let path = root().join(format!("tests/contract/recorded/{name}.jsonl"));
        if path.exists() {
            let text = fs::read_to_string(&path).unwrap();
            let mut lines = 0;
            for (i, line) in text.lines().enumerate() {
                let n = i + 1;
                let v: Value =
                    serde_json::from_str(line).unwrap_or_else(|e| panic!("{name}:{n}: {e}"));
                assert!(
                    v.get("dir").is_some() || v.get("http").is_some(),
                    "{name}:{n}: neither dir nor http"
                );
                if v.get("dir").is_some() {
                    assert!(
                        v["dir"] == "c2s" || v["dir"] == "s2c",
                        "{name}:{n}: bad dir"
                    );
                    assert!(v["t"].is_u64() && v.get("frame").is_some(), "{name}:{n}");
                }
                lines += 1;
            }
            assert!(lines > 0, "{name}: empty recording");
        } else {
            assert!(
                exceptions.contains(name),
                "{name}: no recording and no justified-exception line"
            );
        }
    }
}

/// REST session routes recorded against the real server.
#[test]
fn rest_scenarios_are_recorded_and_documented() {
    let doc = tier1();
    for name in [
        "rest_sessions_list",
        "rest_session_messages",
        "rest_session_patch_delete",
        "rest_doc_only",
    ] {
        let path = root().join(format!("tests/contract/recorded/{name}.jsonl"));
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(text.lines().count() > 0, "{name}: empty recording");
        for (i, line) in text.lines().enumerate() {
            let n = i + 1;
            let v: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{name}:{n}: {e}"));
            let http = v
                .get("http")
                .unwrap_or_else(|| panic!("{name}:{n}: no http object"));
            assert!(http["method"].is_string(), "{name}:{n}: method");
            assert!(http["path"].is_string(), "{name}:{n}: path");
            assert!(http["status"].is_u64(), "{name}:{n}: status");
        }
        assert!(
            doc.contains(&format!("{name}.jsonl")),
            "tier1.md does not cite {name}.jsonl"
        );
    }
    for id in [
        "rest.sessions.list",
        "rest.sessions.messages",
        "rest.sessions.patch",
        "rest.sessions.delete",
        "rest.sessions.mutation_snapshot",
        "rest.sessions.search",
    ] {
        let row = doc
            .lines()
            .find(|l| l.starts_with(&format!("| `{id}` |")))
            .unwrap_or_else(|| panic!("tier1.md lacks a table row for {id}"));
        let status = row.split('|').nth(2).map(str::trim);
        assert_eq!(status, Some("enregistré"), "{id}: status column");
    }
    assert_recording_references_in_bounds(&doc);
    let fixture: Value = serde_json::from_str(
        &fs::read_to_string(
            root().join("tests/contract/fixtures/rpc.prompt.submit.unsupported_param_refusal.json"),
        )
        .expect("refusal fixture"),
    )
    .unwrap();
    assert!(fixture["source"].is_string());
    assert_eq!(fixture["kind"], "static");
    let error = &fixture["frame"]["error"];
    assert_eq!(error["code"], 4000);
    let message = error["message"].as_str().expect("error message");
    assert!(message.contains("invalid params"), "{message}");
    assert!(message.contains("display_kind"), "{message}");
}

/// Every `<file>.jsonl:<line>[-<line>]` reference of the doc must point to
/// existing lines of that recording.
fn assert_recording_references_in_bounds(doc: &str) {
    let mut checked = 0;
    for (i, _) in doc.match_indices(".jsonl:") {
        let name_start = doc[..i]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(0, |p| p + 1);
        let name = &doc[name_start..i];
        let spec: String = doc[i + ".jsonl:".len()..]
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '-')
            .collect();
        let path = root().join(format!("tests/contract/recorded/{name}.jsonl"));
        let count = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{name}.jsonl:{spec}: {e}"))
            .lines()
            .count();
        let (lo, hi) = spec.split_once('-').unwrap_or((&spec, &spec));
        let lo: usize = lo.parse().unwrap_or_else(|_| panic!("{name}:{spec}"));
        let hi: usize = hi.parse().unwrap_or_else(|_| panic!("{name}:{spec}"));
        assert!(
            1 <= lo && lo <= hi && hi <= count,
            "{name}.jsonl:{spec} is out of bounds (recording has {count} lines)"
        );
        checked += 1;
    }
    assert!(checked >= 10, "only {checked} references parsed");
}
