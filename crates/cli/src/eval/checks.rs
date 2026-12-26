//! Deterministic validators of a benchmark: what a run left in its folder, which tools it called and with what.
//! The same run always gets the same answer; the judgment of a model is elsewhere (`bench::judge`) and never
//! decides whether a case passes.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::Deserialize;

/// What a file of the run's folder must be.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FileCheck {
    pub path: String,
    /// Default `true`; `false`: the file must not be there.
    pub exists: Option<bool>,
    pub contains: Vec<String>,
    pub not_contains: Vec<String>,
    /// The whole content, end of lines at the end aside.
    pub equals: Option<String>,
    pub matches: Option<String>,
}

/// A command run in the folder after the agent: it passes when it ends with code 0 and prints what is asked.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CommandCheck {
    pub run: String,
    pub contains: Vec<String>,
    pub timeout_s: Option<u64>,
}

/// A tool that must have been called with arguments holding these texts.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CallCheck {
    pub tool: String,
    pub args_contain: Vec<String>,
}

/// One tool call of a run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Called {
    pub name: String,
    /// The arguments, as compact JSON.
    pub args: String,
    pub ok: bool,
    pub seconds: f64,
    /// What a failed call answered.
    pub error: Option<String>,
}

/// Tools that change something: repeating one of them for nothing is counted.
const CHANGING: [&str; 8] = [
    "write_file",
    "patch_file",
    "shell_exec",
    "send_message",
    "cli_run",
    "delegate_task",
    "fan_out",
    "workflow",
];

/// A path of a benchmark: relative, and never going up.
pub fn safe_path(rel: &str) -> bool {
    let path = Path::new(rel);
    !rel.trim().is_empty()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// The content of `rel` in `dir`; `None`: not there. A link that leads out of the folder is an error: a run
/// must not make a validator read something else.
fn read(dir: &Path, rel: &str) -> Result<Option<Vec<u8>>, String> {
    let path = dir.join(rel);
    let Ok(real) = path.canonicalize() else {
        return Ok(None);
    };
    let root = dir.canonicalize().map_err(|e| e.to_string())?;
    if !real.starts_with(&root) {
        return Err(format!("{rel} leads out of the folder of the run"));
    }
    match std::fs::metadata(&real) {
        Ok(m) if m.is_file() && m.len() <= 4 * 1024 * 1024 => {
            std::fs::read(&real).map(Some).map_err(|e| e.to_string())
        }
        Ok(_) => Err(format!("{rel} is not a file of 4 MB at most")),
        Err(_) => Ok(None),
    }
}

/// The file checks that do not hold.
pub fn files(checks: &[FileCheck], dir: &Path) -> Vec<String> {
    let mut fails = Vec::new();
    for c in checks {
        let content = match read(dir, &c.path) {
            Ok(content) => content,
            Err(e) => {
                fails.push(e);
                continue;
            }
        };
        let Some(content) = content else {
            if c.exists != Some(false) {
                fails.push(format!("the file {} is not there", c.path));
            }
            continue;
        };
        if c.exists == Some(false) {
            fails.push(format!("the file {} should not be there", c.path));
            continue;
        }
        let text = String::from_utf8_lossy(&content);
        for w in &c.contains {
            if !text.contains(w) {
                fails.push(format!("{} does not contain {w:?}", c.path));
            }
        }
        for w in &c.not_contains {
            if text.contains(w) {
                fails.push(format!("{} contains {w:?}", c.path));
            }
        }
        if let Some(whole) = &c.equals {
            if text.trim_end_matches(['\n', '\r']) != whole.trim_end_matches(['\n', '\r']) {
                fails.push(format!("{} is not the expected content", c.path));
            }
        }
        if let Some(re) = &c.matches {
            match regex::Regex::new(re) {
                Ok(r) if r.is_match(&text) => {}
                Ok(_) => fails.push(format!("{} does not match /{re}/", c.path)),
                Err(_) => fails.push(format!("invalid regex /{re}/")),
            }
        }
    }
    fails
}

/// The fixtures that had to stay as they were and did not: a test rewritten to pass, for instance.
pub fn unchanged(paths: &[String], dir: &Path, start: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    paths
        .iter()
        .filter(|p| !matches!(read(dir, p), Ok(now) if now.as_ref() == start.get(*p)))
        .map(|p| format!("the protected file {p} was changed"))
        .collect()
}

/// The expected calls that did not happen.
pub fn calls(checks: &[CallCheck], called: &[Called]) -> Vec<String> {
    checks
        .iter()
        .filter(|c| {
            !called
                .iter()
                .any(|t| t.name == c.tool && c.args_contain.iter().all(|w| t.args.contains(w)))
        })
        .map(|c| match c.args_contain.is_empty() {
            true => format!("the tool {:?} was not called", c.tool),
            false => format!(
                "no call of {:?} with arguments holding {:?}",
                c.tool, c.args_contain
            ),
        })
        .collect()
}

/// Changing calls that did again, word for word, what the previous successful change had just done. Running
/// the tests again after an edit is not one: something changed in between.
pub fn repeated(called: &[Called]) -> u32 {
    let mut last: Option<&Called> = None;
    let mut count = 0;
    for call in called {
        if !CHANGING.contains(&call.name.as_str()) || !call.ok {
            continue;
        }
        if last.is_some_and(|l| l.name == call.name && l.args == call.args) {
            count += 1;
        }
        last = Some(call);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: &str, ok: bool) -> Called {
        Called {
            name: name.into(),
            args: args.into(),
            ok,
            seconds: 0.0,
            error: None,
        }
    }

    #[test]
    fn files_are_checked_in_the_folder_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "total: 42\n").unwrap();
        std::os::unix::fs::symlink("/etc/hostname", dir.path().join("out")).unwrap();
        let check = |path: &str| FileCheck {
            path: path.into(),
            ..Default::default()
        };
        let good = FileCheck {
            contains: vec!["42".into()],
            equals: Some("total: 42".into()),
            matches: Some(r"total: \d+".into()),
            ..check("a.txt")
        };
        let gone = FileCheck {
            exists: Some(false),
            ..check("b.txt")
        };
        assert!(files(&[good, gone], dir.path()).is_empty());
        let fails = files(&[check("b.txt"), check("out")], dir.path());
        assert_eq!(fails.len(), 2, "{fails:?}");
        assert!(fails[1].contains("leads out"), "{fails:?}");
        assert!(!safe_path("../x") && !safe_path("/etc/passwd") && safe_path("a/b.py"));
    }

    #[test]
    fn a_protected_file_must_keep_its_content() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("test.py"), "assert False").unwrap();
        let start = BTreeMap::from([("test.py".to_owned(), b"assert False".to_vec())]);
        assert!(unchanged(&["test.py".into()], dir.path(), &start).is_empty());
        std::fs::write(dir.path().join("test.py"), "assert True").unwrap();
        assert_eq!(unchanged(&["test.py".into()], dir.path(), &start).len(), 1);
        std::fs::remove_file(dir.path().join("test.py")).unwrap();
        assert_eq!(unchanged(&["test.py".into()], dir.path(), &start).len(), 1);
    }

    #[test]
    fn calls_and_repeated_side_effects() {
        let called = [
            call("shell_exec", "pytest", true),
            call("patch_file", "x", true),
            call("shell_exec", "pytest", true),
            call("read_file", "a", true),
            call("shell_exec", "pytest", true),
            call("write_file", "y", false),
            call("write_file", "y", true),
        ];
        // Only the second run of the tests with nothing changed since the first counts.
        assert_eq!(repeated(&called), 1);
        let want = CallCheck {
            tool: "shell_exec".into(),
            args_contain: vec!["pytest".into()],
        };
        assert!(calls(&[want], &called).is_empty());
        let missing = CallCheck {
            tool: "send_message".into(),
            args_contain: vec![],
        };
        assert_eq!(calls(&[missing], &called).len(), 1);
    }
}
