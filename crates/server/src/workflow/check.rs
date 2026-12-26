//! The checks of a deliverable that need no model: the schema its agent was held to, the texts it
//! must hold or not, the exit code of a command.

use serde_json::Value;

use super::schedule::Verdict;
use super::spec::Task;
use crate::subagents::cut;

/// Bytes of a command's output kept with its verdict (its end).
const MAX_DETAIL_BYTES: usize = 1500;

pub fn verdict(check: &str, passed: bool, detail: impl Into<String>) -> Verdict {
    Verdict {
        check: check.to_owned(),
        passed,
        detail: detail.into(),
    }
}

/// `schema`, `expect` and `forbid`, in this order; stops at the first one that fails.
pub fn deterministic(
    task: &Task,
    output: &str,
    structured: Option<&Value>,
    structured_error: Option<&str>,
) -> Vec<Verdict> {
    let mut all = Vec::new();
    if task.output_schema.is_some() {
        all.push(match structured {
            Some(_) => verdict("schema", true, ""),
            None => verdict("schema", false, structured_error.unwrap_or("no JSON reply")),
        });
    }
    let text = match structured {
        Some(v) => v.to_string(),
        None => output.to_owned(),
    }
    .to_lowercase();
    let holds = |w: &str| text.contains(&w.to_lowercase());
    if !task.check.expect.is_empty() && all.iter().all(|v| v.passed) {
        let missing: Vec<&str> = task
            .check
            .expect
            .iter()
            .filter(|w| !holds(w))
            .map(String::as_str)
            .collect();
        all.push(verdict(
            "expect",
            missing.is_empty(),
            match missing.as_slice() {
                [] => String::new(),
                m => format!("missing: {}", m.join(", ")),
            },
        ));
    }
    if !task.check.forbid.is_empty() && all.iter().all(|v| v.passed) {
        let found: Vec<&str> = task
            .check
            .forbid
            .iter()
            .filter(|w| holds(w))
            .map(String::as_str)
            .collect();
        all.push(verdict(
            "forbid",
            found.is_empty(),
            match found.as_slice() {
                [] => String::new(),
                f => format!("present: {}", f.join(", ")),
            },
        ));
    }
    all
}

/// The verdict of the check command, from the result of the shell tool: it passes on exit code 0.
pub fn command(result: Result<&str, &str>) -> Verdict {
    let (ok, text) = match result {
        Ok(t) => (t.trim_end().ends_with("[exit code 0]"), t),
        Err(e) => (false, e),
    };
    let mut from = text.len().saturating_sub(MAX_DETAIL_BYTES);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    verdict("command", ok, &text[from..])
}

/// What the reviewer replied, as validated by its schema.
pub fn review(structured: Option<&Value>, why: &str) -> Verdict {
    match structured {
        Some(v) => verdict(
            "review",
            v["approved"] == true,
            cut(v["reasons"].as_str().unwrap_or_default(), MAX_DETAIL_BYTES),
        ),
        None => verdict(
            "review",
            false,
            format!("the reviewer gave no verdict: {}", cut(why, 300)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(v: Value) -> Task {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn texts_are_compared_without_case_and_the_first_failure_stops() {
        let t = task(json!({"id": "a", "goal": "g",
            "check": {"expect": ["Done", "tests"], "forbid": ["TODO"]}}));
        let all = deterministic(&t, "done: the tests pass", None, None);
        assert!(all.iter().all(|v| v.passed));
        let all = deterministic(&t, "done, todo left", None, None);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].detail, "missing: tests");
    }

    #[test]
    fn only_exit_code_zero_passes() {
        assert!(command(Ok("ok\n[exit code 0]")).passed);
        assert!(!command(Ok("ok\n[exit code 1]")).passed);
        assert!(!command(Ok("it says [exit code 0] then died")).passed);
        assert!(!command(Err("BLOCKED: denied")).passed);
        let long = "é".repeat(4000);
        assert!(command(Err(&long)).detail.len() <= MAX_DETAIL_BYTES);
    }

    #[test]
    fn a_review_passes_only_when_it_says_so() {
        assert!(review(Some(&json!({"approved": true})), "").passed);
        assert!(!review(Some(&json!({"approved": "yes"})), "").passed);
        assert!(!review(None, "timeout").passed);
    }
}
