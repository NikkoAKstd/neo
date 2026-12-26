//! A fan-out run followed from the terminal: one line per phase, one sign per agent, and where it stands.

use neo_core::fan_out::NAME;
use serde_json::Value;

use crate::fx::{self, Agent};
use crate::ui::Style;
use crate::util::{one_line, truncate};

/// Lines of signs one phase may take.
const PHASE_LINES: usize = 3;
const NAME_WIDTH: usize = 14;

/// The state of a run, as the server publishes it (`fan_out.update`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    pub title: String,
    pub status: String,
    seconds: u64,
    tokens: u64,
    phases: Vec<(String, Vec<Agent>)>,
}

impl Run {
    pub fn read(v: &Value) -> Run {
        let text = |v: &Value, k: &str| one_line(v[k].as_str().unwrap_or_default());
        let agent = |a: &Value| match a["status"].as_str() {
            Some("queued") => Agent::Queued,
            Some("running") => Agent::Running,
            Some("completed") => Agent::Done,
            _ => Agent::Missed,
        };
        Run {
            title: text(v, "title"),
            status: text(v, "status"),
            seconds: v["seconds"].as_f64().unwrap_or_default() as u64,
            tokens: v["input_tokens"].as_u64().unwrap_or(0)
                + v["output_tokens"].as_u64().unwrap_or(0),
            phases: v["phases"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| {
                    let agents = p["agents"].as_array().into_iter().flatten().map(agent);
                    (text(p, "name"), agents.collect())
                })
                .collect(),
        }
    }

    pub fn over(&self) -> bool {
        !matches!(self.status.as_str(), "running" | "paused")
    }

    fn count(&self, what: Agent) -> usize {
        let all = self.phases.iter().flat_map(|(_, a)| a);
        all.filter(|a| **a == what).count()
    }

    fn total(&self) -> usize {
        self.phases.iter().map(|(_, a)| a.len()).sum()
    }

    fn spent(&self) -> String {
        let time = match self.seconds {
            s @ 0..=59 => format!("{s}s"),
            s => format!("{}m{:02}s", s / 60, s % 60),
        };
        match self.tokens {
            0 => time,
            n @ 1..=999 => format!("{time}, {n} tokens"),
            n => format!("{time}, {}k tokens", n / 1000),
        }
    }

    /// The picture of the run at a time of its scene, no line wider than the terminal.
    pub fn scene(&self, st: Style, t: f32, width: usize) -> Vec<String> {
        let room = width.saturating_sub(4).max(20);
        let cells = room.saturating_sub(NAME_WIDTH + 1).max(4);
        let mut out = vec![format!(
            "  {} {}",
            st.green(NAME),
            st.bold(&truncate(&self.title, room.saturating_sub(NAME.len() + 1)))
        )];
        for (i, (name, agents)) in self.phases.iter().enumerate() {
            let head = |s: &str| {
                let s = truncate(s, NAME_WIDTH);
                format!(
                    "  {}{}",
                    st.dim(&s),
                    " ".repeat(NAME_WIDTH + 1 - s.chars().count())
                )
            };
            if agents.is_empty() {
                out.push(format!("{}{}", head(name), st.dim("to come")));
                continue;
            }
            let lines = fx::agents(st, agents, i, t, cells);
            // The last lines: that is where the work is.
            let from = lines.len().saturating_sub(PHASE_LINES);
            for (n, l) in lines[from..].iter().enumerate() {
                out.push(format!("{}{l}", head(if n == 0 { name } else { "" })));
            }
        }
        let state = if self.status == "paused" {
            "paused".to_owned()
        } else {
            format!("{} working", self.count(Agent::Running))
        };
        let foot = format!(
            "{state}, {} of {} done, {} (Ctrl-C stops)",
            self.count(Agent::Done),
            self.total(),
            self.spent()
        );
        out.push(format!("  {}", st.dim(&truncate(&foot, room))));
        out
    }

    /// The run in plain lines (an editor): each phase with what is done of it, then what it spent.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .phases
            .iter()
            .map(|(name, agents)| {
                let done = agents.iter().filter(|a| **a == Agent::Done).count();
                match agents.len() {
                    0 => format!("{name}: to come"),
                    n => format!("{name}: {done} of {n} done"),
                }
            })
            .collect();
        out.push(format!(
            "{} working, {}",
            self.count(Agent::Running),
            self.spent()
        ));
        out
    }

    /// The line left on screen once the run is over.
    pub fn summary(&self, st: Style) -> String {
        let (done, total) = (self.count(Agent::Done), self.total());
        let ok = self.status == "completed" && done == total;
        let mark = match self.status.as_str() {
            _ if ok => st.green(st.g_ok()),
            "failed" => st.red(st.g_fail()),
            _ => st.yellow(st.g_warn()),
        };
        let stopped = if self.status == "stopped" {
            "stopped, "
        } else {
            ""
        };
        format!(
            "  {mark} {NAME}: {} {}",
            truncate(&self.title, 60),
            st.dim(&format!(
                "({stopped}{done} of {total} agents, {})",
                self.spent()
            ))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{visible_len, Depth};
    use serde_json::json;

    fn run(status: &str) -> Run {
        let agents =
            |list: &[&str]| -> Vec<Value> { list.iter().map(|s| json!({"status": s})).collect() };
        Run::read(&json!({
            "title": "Audit of\nthe repository", "status": status, "seconds": 146.4,
            "input_tokens": 412_000, "output_tokens": 38_500,
            "phases": [
                {"name": "read", "agents": agents(&["completed", "completed", "timeout"])},
                {"name": "verify every single finding", "agents": agents(&["running", "queued"])},
                {"name": "report", "agents": []},
            ],
        }))
    }

    #[test]
    fn the_scene_shows_each_phase_and_fits() {
        let plain = Style {
            color: false,
            depth: Depth::Ansi16,
            ascii: true,
        };
        let l = run("running").scene(plain, 0.0, 80);
        assert_eq!(l[0], "  Matrix Audit of the repository");
        assert_eq!(l[1], "  read           ##x");
        assert!(
            l[2].starts_with("  verify every") && l[2].ends_with('.'),
            "{l:?}"
        );
        assert_eq!(l[3], "  report         to come");
        assert_eq!(
            l[4],
            "  1 working, 2 of 5 done, 2m26s, 450k tokens (Ctrl-C stops)"
        );
        for width in [30, 60, 200] {
            for l in run("running").scene(Style::fixed(true), 3.0, width) {
                assert!(visible_len(&l) < width, "{width}: {l:?}");
            }
        }
    }

    #[test]
    fn the_summary_says_how_it_ended() {
        let plain = Style {
            color: false,
            depth: Depth::Ansi16,
            ascii: true,
        };
        assert!(!run("paused").over());
        assert!(run("stopped").over());
        assert_eq!(
            run("stopped").summary(plain),
            "  ! Matrix: Audit of the repository (stopped, 2 of 5 agents, 2m26s, 450k tokens)"
        );
    }
}
