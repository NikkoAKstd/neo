//! What a `workflow` call asks: a graph of tasks. Everything is checked before anything starts: the
//! graph has no cycle, stays within the limits of `delegation.workflow`, and every task another one
//! waits for declares how its deliverable is checked (an agent saying it succeeded is not a check).

use std::collections::{HashMap, HashSet};

use neo_store::config::WorkflowSettings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::subagents::{structured, CHILD_TOOLSETS, MAX_CONTEXT_BYTES};

const MAX_ID: usize = 40;
const MAX_TITLE: usize = 120;
const MAX_GOAL_BYTES: usize = 8 * 1024;
/// A check command, or the criteria of a review.
const MAX_CHECK_BYTES: usize = 2000;
/// Entries of `expect` / `forbid`, and their length.
const MAX_WORDS: usize = 20;
const MAX_WORD_BYTES: usize = 200;
/// Longest a task runs, whatever it asks (the limit of any sub-agent applies too).
const MAX_TASK_SECONDS: u64 = 3600;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Check {
    /// A shell command in the session's workspace: exit code 0 passes.
    pub command: Option<String>,
    /// Texts the deliverable must hold (case ignored), and must not.
    pub expect: Vec<String>,
    pub forbid: Vec<String>,
    /// Criteria another agent, which can only read, judges the deliverable by.
    pub review: Option<String>,
}

impl Check {
    pub fn is_empty(&self) -> bool {
        self == &Check::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub goal: String,
    /// The tasks whose deliverables this one reads: it starts once they all completed.
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub context: Option<String>,
    /// A custom agent (`<data>/agents`) or a built-in one.
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub toolsets: Option<Vec<String>>,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default)]
    pub check: Check,
    /// New attempts after a failed one.
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub max_rounds: Option<usize>,
    /// Once spent, no new attempt.
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub timeout_s: Option<u64>,
    #[serde(default)]
    pub worktree: bool,
}

impl Task {
    /// Is its deliverable checked by something else than its own word?
    pub fn verified(&self) -> bool {
        !self.check.is_empty() || self.output_schema.is_some()
    }
}

/// Limits a call or a resume asks: they can only narrow those of the configuration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Asked {
    pub concurrency: Option<usize>,
    pub max_tokens: Option<u64>,
    pub max_cost_usd: Option<f64>,
    pub max_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub title: String,
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub limits: Asked,
    /// The first task that fails for good stops the whole run.
    #[serde(default)]
    pub fail_fast: bool,
}

/// The limits a run is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub concurrency: usize,
    pub max_tokens: u64,
    /// Billionths of a dollar; 0: no limit of its own.
    pub max_cost_nusd: i64,
    pub max_seconds: u64,
}

impl Limits {
    pub fn of(asked: &Asked, config: &WorkflowSettings) -> Limits {
        let narrow =
            |asked: Option<u64>, max: u64| asked.filter(|a| *a > 0).map_or(max, |a| a.min(max));
        let cost = |usd: f64| (usd * 1e9) as i64;
        let max_cost = cost(f64::from(config.max_cost_usd));
        let asked_cost = asked.max_cost_usd.map(cost).filter(|c| *c > 0);
        Limits {
            concurrency: asked
                .concurrency
                .filter(|c| *c > 0)
                .map_or(config.concurrency, |c| c.min(config.concurrency)),
            max_tokens: narrow(asked.max_tokens, config.max_tokens),
            max_cost_nusd: match (asked_cost, max_cost) {
                (Some(a), 0) => a,
                (Some(a), m) => a.min(m),
                (None, m) => m,
            },
            max_seconds: narrow(asked.max_seconds, config.max_seconds),
        }
    }
}

impl Spec {
    /// Reads the arguments of the tool (`action` set aside) and checks the graph.
    pub fn parse(args: &Value, config: &WorkflowSettings) -> Result<Spec, String> {
        let mut args = args.clone();
        if let Some(o) = args.as_object_mut() {
            o.remove("action");
            o.remove("run_id");
            o.retain(|_, v| !v.is_null());
        }
        let spec: Spec =
            serde_json::from_value(args).map_err(|e| format!("invalid workflow: {e}"))?;
        spec.check(config)?;
        Ok(spec)
    }

    pub fn index(&self) -> HashMap<&str, usize> {
        self.tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.as_str(), i))
            .collect()
    }

    /// The tasks that wait for `id`.
    pub fn dependents(&self, id: &str) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.needs.iter().any(|n| n == id))
            .count()
    }

    fn check(&self, config: &WorkflowSettings) -> Result<(), String> {
        if self.title.trim().is_empty() || self.title.chars().count() > MAX_TITLE {
            return Err(format!("`title` must be 1..={MAX_TITLE} characters"));
        }
        if self.tasks.is_empty() || self.tasks.len() > config.max_tasks {
            return Err(format!(
                "`tasks` must hold 1..={} tasks (delegation.workflow.max_tasks)",
                config.max_tasks
            ));
        }
        let mut seen = HashSet::new();
        for t in &self.tasks {
            let id = t.id.as_str();
            let well_formed = !id.is_empty()
                && id.len() <= MAX_ID
                && id.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'
                });
            if !well_formed {
                return Err(format!(
                    "a task id is 1..={MAX_ID} characters among a-z, 0-9, `_` and `-`"
                ));
            }
            if !seen.insert(id) {
                return Err(format!("two tasks are named `{id}`"));
            }
        }
        for t in &self.tasks {
            self.check_task(t, config)
                .map_err(|e| format!("task `{}`: {e}", t.id))?;
        }
        let depth = self.depth()?;
        if depth > config.max_depth {
            return Err(format!(
                "the longest chain has {depth} tasks, at most {} (delegation.workflow.max_depth)",
                config.max_depth
            ));
        }
        Ok(())
    }

    fn check_task(&self, t: &Task, config: &WorkflowSettings) -> Result<(), String> {
        let text =
            |s: &str, max: usize| !s.trim().is_empty() && s.len() <= max && !s.contains('\0');
        if !text(&t.goal, MAX_GOAL_BYTES) {
            return Err(format!("`goal` must be 1..={MAX_GOAL_BYTES} bytes"));
        }
        if t.context
            .as_ref()
            .is_some_and(|c| c.len() > MAX_CONTEXT_BYTES / 2)
        {
            return Err(format!(
                "`context` is at most {} bytes",
                MAX_CONTEXT_BYTES / 2
            ));
        }
        let mut needed = HashSet::new();
        for n in &t.needs {
            if n == &t.id {
                return Err("it cannot need itself".into());
            }
            if !self.tasks.iter().any(|o| &o.id == n) {
                return Err(format!("it needs `{}`, which is no task", clip(n)));
            }
            if !needed.insert(n) {
                return Err(format!("it names `{n}` twice in `needs`"));
            }
        }
        let dependents = self.dependents(&t.id);
        if dependents > config.max_fan_out {
            return Err(format!(
                "{dependents} tasks wait for it, at most {} (delegation.workflow.max_fan_out)",
                config.max_fan_out
            ));
        }
        if t.retries > config.max_retries {
            return Err(format!(
                "`retries` is at most {} (delegation.workflow.max_retries)",
                config.max_retries
            ));
        }
        if let Some(sets) = &t.toolsets {
            if sets.is_empty()
                || sets
                    .iter()
                    .any(|s| !CHILD_TOOLSETS.iter().any(|(n, _)| n == s))
            {
                return Err("`toolsets` holds read, file, terminal, web or search".into());
            }
        }
        if let Some(schema) = &t.output_schema {
            structured::check_schema(schema)?;
        }
        if t.timeout_s.is_some_and(|s| s == 0 || s > MAX_TASK_SECONDS) {
            return Err(format!("`timeout_s` must be 1..={MAX_TASK_SECONDS}"));
        }
        if t.worktree && t.check.command.is_some() {
            return Err("a command check runs in the session's folder, not in a worktree".into());
        }
        for c in [&t.check.command, &t.check.review].into_iter().flatten() {
            if !text(c, MAX_CHECK_BYTES) {
                return Err(format!("a check is 1..={MAX_CHECK_BYTES} bytes"));
            }
        }
        let words = t.check.expect.iter().chain(&t.check.forbid);
        if words.clone().count() > MAX_WORDS || words.clone().any(|w| !text(w, MAX_WORD_BYTES)) {
            return Err(format!(
                "`expect` and `forbid` hold at most {MAX_WORDS} texts of {MAX_WORD_BYTES} bytes"
            ));
        }
        if dependents > 0 && !t.verified() {
            return Err(
                "other tasks wait for it: give it an `output_schema` or a `check` (command, review, \
                 expect, forbid), so that its own word does not decide whether they start"
                    .into(),
            );
        }
        Ok(())
    }

    /// Tasks of the longest chain of the graph; an error when it has a cycle.
    fn depth(&self) -> Result<usize, String> {
        let index = self.index();
        let mut depth = vec![0usize; self.tasks.len()];
        let mut done = 0;
        loop {
            let mut moved = false;
            for (i, t) in self.tasks.iter().enumerate() {
                if depth[i] > 0 {
                    continue;
                }
                let needed: Vec<usize> = t.needs.iter().map(|n| depth[index[n.as_str()]]).collect();
                if needed.iter().all(|d| *d > 0) {
                    depth[i] = 1 + needed.into_iter().max().unwrap_or(0);
                    done += 1;
                    moved = true;
                }
            }
            if done == self.tasks.len() {
                return Ok(depth.into_iter().max().unwrap_or(0));
            }
            if !moved {
                let stuck: Vec<&str> = self
                    .tasks
                    .iter()
                    .zip(&depth)
                    .filter(|(_, d)| **d == 0)
                    .map(|(t, _)| t.id.as_str())
                    .collect();
                return Err(format!(
                    "the tasks wait for each other: {}",
                    stuck.join(", ")
                ));
            }
        }
    }
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_ID).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config() -> WorkflowSettings {
        WorkflowSettings {
            max_tasks: 5,
            max_depth: 3,
            max_fan_out: 2,
            ..Default::default()
        }
    }

    fn task(id: &str, needs: &[&str]) -> Value {
        json!({"id": id, "goal": "do it", "needs": needs, "check": {"expect": ["done"]}})
    }

    fn parse(tasks: Vec<Value>) -> Result<Spec, String> {
        Spec::parse(&json!({"title": "t", "tasks": tasks}), &config())
    }

    #[test]
    fn a_diamond_is_accepted() {
        let spec = parse(vec![
            task("a", &[]),
            task("b", &["a"]),
            task("c", &["a"]),
            task("d", &["b", "c"]),
        ])
        .unwrap();
        assert_eq!(spec.dependents("a"), 2);
    }

    #[test]
    fn what_cannot_run_is_refused_before_it_starts() {
        let refused = |tasks, why: &str| {
            let e = parse(tasks).unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        refused(
            vec![task("a", &["b"]), task("b", &["a"])],
            "wait for each other",
        );
        refused(vec![task("a", &["a"])], "need itself");
        refused(vec![task("a", &["nope"])], "is no task");
        refused(vec![task("a", &[]), task("a", &[])], "two tasks");
        refused(vec![task("A b", &[])], "task id");
        refused(
            (0..6).map(|i| task(&format!("t{i}"), &[])).collect(),
            "max_tasks",
        );
        refused(
            vec![
                task("a", &[]),
                task("b", &["a"]),
                task("c", &["b"]),
                task("d", &["c"]),
            ],
            "max_depth",
        );
        refused(
            vec![
                task("a", &[]),
                task("b", &["a"]),
                task("c", &["a"]),
                task("d", &["a"]),
            ],
            "max_fan_out",
        );
        // Its own word is not a check for those who wait.
        refused(
            vec![json!({"id": "a", "goal": "g"}), task("b", &["a"])],
            "own word",
        );
        refused(
            vec![json!({"id": "a", "goal": "g", "retries": 9})],
            "retries",
        );
    }

    #[test]
    fn a_leaf_needs_no_check_and_limits_only_narrow() {
        assert!(parse(vec![json!({"id": "a", "goal": "g"})]).is_ok());
        let asked = Asked {
            concurrency: Some(99),
            max_tokens: Some(10),
            max_cost_usd: Some(2.0),
            max_seconds: Some(u64::MAX),
        };
        let l = Limits::of(&asked, &config());
        assert_eq!(l.concurrency, config().concurrency);
        assert_eq!(l.max_tokens, 10);
        assert_eq!(l.max_cost_nusd, 2_000_000_000);
        assert_eq!(l.max_seconds, config().max_seconds);
    }
}
