//! The state of a run and the rules that move it: which tasks may start, what a failure blocks, when
//! a limit stops the run, what a resume takes up again. Pure: no agent, no clock, no database.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::spec::{Limits, Spec};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    #[default]
    Pending,
    Running,
    /// Its agent ended and its checks passed.
    Completed,
    Failed,
    /// Never started: a task it needs did not complete, or the run stopped.
    Skipped,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Pending => "pending",
            TaskStatus::Running => "running",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Skipped => "skipped",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    fn lost(self) -> bool {
        matches!(
            self,
            TaskStatus::Failed | TaskStatus::Skipped | TaskStatus::Cancelled
        )
    }
}

/// The answer of one check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    /// `schema`, `expect`, `forbid`, `command` or `review`.
    pub check: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskState {
    pub status: TaskStatus,
    pub attempts: u32,
    /// The sub-agent of the last attempt.
    pub subagent_id: Option<String>,
    pub output: String,
    pub structured: Option<Value>,
    pub checks: Vec<Verdict>,
    /// Why it did not complete.
    pub error: Option<String>,
    /// What the next attempt is told about the last one.
    pub feedback: Option<String>,
    /// Its last attempt was cut while it worked: part of it may be done.
    pub interrupted: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nusd: i64,
    pub seconds: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    #[default]
    Running,
    Completed,
    /// Some tasks completed, others did not.
    Partial,
    Failed,
    Cancelled,
    /// A token, cost or time limit stopped it.
    Limit,
    /// The server restarted under it.
    Interrupted,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Running => "running",
            RunStatus::Completed => "completed",
            RunStatus::Partial => "partial",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
            RunStatus::Limit => "limit",
            RunStatus::Interrupted => "interrupted",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub status: RunStatus,
    /// In the order of the spec.
    pub tasks: Vec<TaskState>,
    /// Seconds the run has worked, over all its starts.
    pub seconds: f64,
    /// Why it stopped before its end.
    pub note: Option<String>,
    /// The `neo` process at work on it, when it is not the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
}

/// How one attempt ended.
#[derive(Debug, Clone, Default)]
pub struct Attempt {
    pub output: String,
    pub structured: Option<Value>,
    pub checks: Vec<Verdict>,
    /// `None`: the agent ended and every check passed.
    pub error: Option<String>,
    /// Stopped from outside (cancel, limit): no retry.
    pub cancelled: bool,
    /// Another attempt cannot help (the day's budget, a refused launch).
    pub fatal: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nusd: i64,
    pub seconds: f64,
}

impl State {
    pub fn new(spec: &Spec) -> State {
        State {
            tasks: vec![TaskState::default(); spec.tasks.len()],
            ..Default::default()
        }
    }

    pub fn tokens(&self) -> u64 {
        self.tasks
            .iter()
            .map(|t| t.input_tokens + t.output_tokens)
            .sum()
    }

    pub fn cost_nusd(&self) -> i64 {
        self.tasks.iter().map(|t| t.cost_nusd).sum()
    }

    pub fn any_failed(&self) -> bool {
        self.tasks.iter().any(|t| t.status == TaskStatus::Failed)
    }

    /// The pending tasks whose needs all completed, in the order of the spec.
    pub fn ready(&self, spec: &Spec) -> Vec<usize> {
        let index = spec.index();
        spec.tasks
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                self.tasks[*i].status == TaskStatus::Pending
                    && t.needs
                        .iter()
                        .all(|n| self.tasks[index[n.as_str()]].status == TaskStatus::Completed)
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Skips every pending task that waits, directly or not, for one that will not complete.
    pub fn block(&mut self, spec: &Spec) {
        let index = spec.index();
        loop {
            let mut moved = false;
            for (i, t) in spec.tasks.iter().enumerate() {
                if self.tasks[i].status != TaskStatus::Pending {
                    continue;
                }
                let lost = t
                    .needs
                    .iter()
                    .find(|n| self.tasks[index[n.as_str()]].status.lost());
                if let Some(n) = lost {
                    self.tasks[i].status = TaskStatus::Skipped;
                    self.tasks[i].error = Some(format!("it needs `{n}`, which did not complete"));
                    moved = true;
                }
            }
            if !moved {
                return;
            }
        }
    }

    /// Why no other task may start, when a limit is reached.
    pub fn exceeded(&self, limits: &Limits, seconds: f64) -> Option<String> {
        if self.tokens() >= limits.max_tokens {
            return Some(format!(
                "the run reached its limit of {} tokens",
                limits.max_tokens
            ));
        }
        if limits.max_cost_nusd > 0 && self.cost_nusd() >= limits.max_cost_nusd {
            return Some(format!(
                "the run reached its limit of ${:.2}",
                limits.max_cost_nusd as f64 / 1e9
            ));
        }
        (seconds >= limits.max_seconds as f64).then(|| {
            format!(
                "the run reached its limit of {} seconds",
                limits.max_seconds
            )
        })
    }

    /// Records the end of an attempt of task `i`: completed, failed, cancelled, or pending again for
    /// a retry.
    pub fn settle(&mut self, spec: &Spec, i: usize, a: Attempt) {
        let task = &spec.tasks[i];
        let t = &mut self.tasks[i];
        t.input_tokens += a.input_tokens;
        t.output_tokens += a.output_tokens;
        t.cost_nusd += a.cost_nusd;
        t.seconds += a.seconds;
        t.output = a.output;
        t.structured = a.structured;
        t.checks = a.checks;
        t.error = a.error.clone();
        t.interrupted = a.cancelled;
        let spent = t.input_tokens + t.output_tokens;
        let may_retry =
            !a.fatal && t.attempts <= task.retries && task.max_tokens.is_none_or(|m| spent < m);
        t.status = match &a.error {
            None => TaskStatus::Completed,
            _ if a.cancelled => TaskStatus::Cancelled,
            Some(why) if may_retry => {
                t.feedback = Some(why.clone());
                TaskStatus::Pending
            }
            Some(_) => TaskStatus::Failed,
        };
    }

    /// No task will start any more: what is left pending is skipped, with `why`.
    pub fn close(&mut self, why: &str) {
        for t in &mut self.tasks {
            if t.status == TaskStatus::Pending {
                t.status = TaskStatus::Skipped;
                t.error.get_or_insert_with(|| why.to_owned());
            }
        }
    }

    /// The status of a run nothing stopped from outside.
    pub fn outcome(&self) -> RunStatus {
        let done = self
            .tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Completed)
            .count();
        match done {
            n if n == self.tasks.len() => RunStatus::Completed,
            0 => RunStatus::Failed,
            _ => RunStatus::Partial,
        }
    }

    /// Takes the run up again: what completed stays, the rest is pending with fresh attempts.
    pub fn reopen(&mut self) {
        self.status = RunStatus::Running;
        self.note = None;
        for t in &mut self.tasks {
            if t.status == TaskStatus::Running {
                t.interrupted = true;
            }
            if t.status != TaskStatus::Completed {
                t.status = TaskStatus::Pending;
                t.attempts = 0;
                t.feedback = t.error.take();
                t.checks.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::spec::Asked;
    use neo_store::config::WorkflowSettings;
    use serde_json::json;

    fn spec() -> Spec {
        let t = |id: &str, needs: &[&str], retries: u32| {
            json!({"id": id, "goal": "g", "needs": needs, "retries": retries,
                   "check": {"expect": ["x"]}})
        };
        Spec::parse(
            &json!({"title": "t", "tasks": [
                t("plan", &[], 0),
                t("left", &["plan"], 1),
                t("right", &["plan"], 0),
                t("join", &["left", "right"], 0),
            ]}),
            &WorkflowSettings::default(),
        )
        .unwrap()
    }

    fn run(s: &mut State, spec: &Spec, i: usize, error: Option<&str>) {
        s.tasks[i].status = TaskStatus::Running;
        s.tasks[i].attempts += 1;
        s.settle(
            spec,
            i,
            Attempt {
                error: error.map(str::to_owned),
                input_tokens: 10,
                ..Default::default()
            },
        );
        s.block(spec);
    }

    #[test]
    fn independent_tasks_are_ready_together_and_dependent_ones_wait() {
        let spec = spec();
        let mut s = State::new(&spec);
        assert_eq!(s.ready(&spec), vec![0]);
        run(&mut s, &spec, 0, None);
        assert_eq!(s.ready(&spec), vec![1, 2]);
        run(&mut s, &spec, 1, None);
        assert_eq!(s.ready(&spec), vec![2]);
        run(&mut s, &spec, 2, None);
        assert_eq!(s.ready(&spec), vec![3]);
        run(&mut s, &spec, 3, None);
        assert_eq!(s.outcome(), RunStatus::Completed);
    }

    #[test]
    fn a_failure_retries_then_blocks_only_what_waits_for_it() {
        let spec = spec();
        let mut s = State::new(&spec);
        run(&mut s, &spec, 0, None);
        run(&mut s, &spec, 1, Some("boom"));
        assert_eq!(s.tasks[1].status, TaskStatus::Pending);
        assert_eq!(s.tasks[1].feedback.as_deref(), Some("boom"));
        run(&mut s, &spec, 1, Some("boom again"));
        assert_eq!(s.tasks[1].status, TaskStatus::Failed);
        assert_eq!(s.tasks[3].status, TaskStatus::Skipped);
        assert_eq!(s.ready(&spec), vec![2]);
        run(&mut s, &spec, 2, None);
        assert_eq!(s.outcome(), RunStatus::Partial);

        s.reopen();
        assert_eq!(s.ready(&spec), vec![1], "what completed stays");
        assert_eq!(s.tasks[1].attempts, 0);
    }

    #[test]
    fn a_limit_is_seen_before_the_next_task() {
        let spec = spec();
        let mut s = State::new(&spec);
        let limits = Limits::of(
            &Asked {
                max_tokens: Some(10),
                max_seconds: Some(5),
                ..Default::default()
            },
            &WorkflowSettings::default(),
        );
        assert_eq!(s.exceeded(&limits, 0.0), None);
        assert!(s.exceeded(&limits, 5.0).unwrap().contains("seconds"));
        run(&mut s, &spec, 0, None);
        assert!(s.exceeded(&limits, 0.0).unwrap().contains("tokens"));
        s.close("stopped");
        assert!(s.tasks[1..].iter().all(|t| t.status == TaskStatus::Skipped));
    }
}
