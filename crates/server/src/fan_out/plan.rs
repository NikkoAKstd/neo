//! What a `fan_out` call asks for, checked, and how each phase becomes a list of agents. Pure.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::subagents::{
    cut, structured, ChildResult, SubagentStatus, TaskSpec, MAX_CONTEXT_BYTES, MAX_GOAL_BYTES,
};

/// Phases of one run.
pub const MAX_PHASES: usize = 6;
/// Longest title or phase name, in characters.
const MAX_NAME_CHARS: usize = 80;
/// Longest item written inside the goal itself; a longer one is only in the context.
const INLINE_ITEM_BYTES: usize = 400;
/// Longest label of an agent, in characters.
const LABEL_CHARS: usize = 80;

/// Where the agents of a phase come from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Source {
    /// One agent per item of the list.
    Items(Vec<String>),
    /// One agent per result of an earlier phase (its index).
    Phase(usize),
    /// One agent, which reads the results of these phases.
    Single(Vec<usize>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Phase {
    pub name: String,
    pub goal: String,
    pub context: Option<String>,
    pub source: Source,
    pub agent: Option<String>,
    pub toolsets: Option<Vec<String>>,
    pub schema: Option<Value>,
    pub worktree: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub title: String,
    pub phases: Vec<Phase>,
}

/// One agent to launch.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub label: String,
    pub task: TaskSpec,
}

/// The result of one agent of a phase, as the later ones read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Output {
    pub label: String,
    pub text: String,
    pub structured: Option<Value>,
}

impl Output {
    /// `None` for an agent that did not complete: the later phases do without it.
    pub fn of(label: &str, r: &ChildResult) -> Option<Output> {
        (r.status == SubagentStatus::Completed).then(|| Output {
            label: label.to_owned(),
            text: r.summary.clone(),
            structured: r.structured.clone(),
        })
    }
}

/// One line, at most `max` characters.
pub fn label(s: &str, max: usize) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut out: String = line.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn opt_str(p: &Value, key: &str) -> Result<Option<String>, String> {
    match &p[key] {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => Ok(Some(s.trim().to_owned())),
        _ => Err(format!("a phase's `{key}` must be a string")),
    }
}

fn opt_list(p: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match &p[key] {
        Value::Null => Ok(None),
        Value::Array(a) => a
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(Some)
            .ok_or_else(|| format!("a phase's `{key}` must be a list of names")),
        _ => Err(format!("a phase's `{key}` must be a list of names")),
    }
}

/// Agents the plan announces: the listed items, plus one per single phase. A phase fed by another one
/// is only known once that one is done.
pub fn announced(args: &Value) -> usize {
    args["phases"].as_array().map_or(0, |l| {
        l.iter()
            .map(|p| match &p["items"] {
                Value::Array(a) => a.len(),
                _ => 1,
            })
            .sum()
    })
}

pub fn parse(args: &Value, max_agents: usize) -> Result<Plan, String> {
    let list = args["phases"]
        .as_array()
        .filter(|l| !l.is_empty() && l.len() <= MAX_PHASES)
        .ok_or_else(|| format!("`phases` must hold 1..={MAX_PHASES} phases"))?;
    let mut phases: Vec<Phase> = Vec::with_capacity(list.len());
    for (i, p) in list.iter().enumerate() {
        let name = opt_str(p, "name")?.unwrap_or_else(|| format!("phase {}", i + 1));
        let name = label(&name, MAX_NAME_CHARS);
        if phases.iter().any(|q| q.name == name) {
            return Err(format!("two phases are named \"{name}\""));
        }
        let goal = opt_str(p, "goal")?.ok_or_else(|| format!("phase \"{name}\" has no `goal`"))?;
        if goal.len() > MAX_GOAL_BYTES / 2 {
            return Err(format!(
                "the goal of phase \"{name}\" is too long: put the details in `context`"
            ));
        }
        let find = |wanted: &str| {
            phases
                .iter()
                .position(|q| q.name == label(wanted, MAX_NAME_CHARS))
                .ok_or_else(|| {
                    format!("phase \"{name}\" reads \"{wanted}\", which is not an earlier phase")
                })
        };
        let source = match (&p["items"], opt_str(p, "items_from")?) {
            (Value::Null, None) => {
                let from = match opt_list(p, "results_from")? {
                    Some(names) => names
                        .iter()
                        .map(|n| find(n))
                        .collect::<Result<Vec<_>, _>>()?,
                    None => i.checked_sub(1).into_iter().collect(),
                };
                Source::Single(from)
            }
            (Value::Null, Some(from)) => Source::Phase(find(&from)?),
            (Value::Array(a), None) => {
                let items: Vec<String> = a.iter().filter_map(text_of).collect();
                if items.is_empty() {
                    return Err(format!("phase \"{name}\" has an empty `items` list"));
                }
                Source::Items(items)
            }
            (Value::Array(_), Some(_)) => {
                return Err(format!(
                    "phase \"{name}\": give `items` or `items_from`, not both"
                ))
            }
            _ => return Err(format!("phase \"{name}\": `items` must be a list")),
        };
        let schema = match &p["output_schema"] {
            Value::Null => None,
            v @ Value::Object(_) => {
                structured::check_schema(v)?;
                Some(v.clone())
            }
            _ => return Err("a phase's `output_schema` must be a JSON schema object".into()),
        };
        phases.push(Phase {
            goal,
            context: opt_str(p, "context")?,
            source,
            agent: opt_str(p, "agent")?,
            toolsets: opt_list(p, "toolsets")?,
            schema,
            worktree: p["worktree"] == true,
            name,
        });
    }
    let n = announced(args);
    if n > max_agents {
        return Err(format!(
            "{n} agents asked, at most {max_agents} per run (delegation.fan_out.max_agents): group the \
             items, for example several files per agent"
        ));
    }
    let title = args["title"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(&phases[0].name);
    Ok(Plan {
        title: label(title, MAX_NAME_CHARS),
        phases,
    })
}

/// The items a phase hands to the next one: each element of a JSON list (or of the only list of an
/// object), else the whole result. The same item twice is one item.
fn items_of(outputs: &[Output]) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for o in outputs {
        let list = match &o.structured {
            Some(Value::Array(a)) => a.iter().filter_map(text_of).collect(),
            Some(Value::Object(m)) => {
                let mut lists = m.values().filter_map(Value::as_array);
                match (lists.next(), lists.next()) {
                    (Some(a), None) => a.iter().filter_map(text_of).collect(),
                    _ => vec![Value::Object(m.clone()).to_string()],
                }
            }
            Some(v) => text_of(v).into_iter().collect(),
            None => vec![o.text.clone()],
        };
        for item in list {
            if seen.insert(item.clone()) {
                out.push((o.label.clone(), item));
            }
        }
    }
    out
}

fn job(phase: &Phase, label_text: String, goal: String, parts: Vec<String>) -> Job {
    let mut context = phase.context.clone().unwrap_or_default();
    for p in parts {
        if !context.is_empty() {
            context.push_str("\n\n");
        }
        context.push_str(&p);
    }
    Job {
        label: label_text,
        task: TaskSpec {
            worktree: phase.worktree,
            agent: phase.agent.clone(),
            goal,
            context: (!context.is_empty()).then(|| cut(&context, MAX_CONTEXT_BYTES).to_owned()),
            schema: phase.schema.clone(),
            toolsets: phase.toolsets.clone(),
        },
    }
}

fn item_job(phase: &Phase, item: &str, from: Option<&str>) -> Job {
    let short = item.len() <= INLINE_ITEM_BYTES && !item.contains('\n');
    let shown = if short {
        item
    } else {
        "the item given in the context"
    };
    let goal = if phase.goal.contains("{item}") {
        phase.goal.replace("{item}", shown)
    } else if short {
        format!("{}\n\nItem: {item}", phase.goal)
    } else {
        phase.goal.clone()
    };
    let mut parts = Vec::new();
    if !short {
        parts.push(format!("Item:\n{item}"));
    }
    if let Some(from) = from {
        parts.push(format!("The item comes from: {from}"));
    }
    job(
        phase,
        label(item, LABEL_CHARS),
        cut(&goal, MAX_GOAL_BYTES).to_owned(),
        parts,
    )
}

/// The agents of `phase`, given the results of the phases before it (by index).
pub fn jobs(phase: &Phase, names: &[String], outputs: &[Vec<Output>]) -> Vec<Job> {
    match &phase.source {
        Source::Items(items) => items.iter().map(|i| item_job(phase, i, None)).collect(),
        Source::Phase(p) => items_of(&outputs[*p])
            .iter()
            .map(|(from, item)| item_job(phase, item, Some(from)))
            .collect(),
        Source::Single(from) => {
            let total: usize = from.iter().map(|p| outputs[*p].len()).sum();
            // Every result gets the same room, so that none pushes the last ones out.
            let room = (MAX_CONTEXT_BYTES * 9 / 10
                - phase
                    .context
                    .as_ref()
                    .map_or(0, |c| c.len().min(MAX_CONTEXT_BYTES / 2)))
                / total.max(1);
            let parts = from
                .iter()
                .filter(|p| !outputs[**p].is_empty())
                .map(|p| {
                    let mut s = format!("Results of the phase \"{}\":", names[*p]);
                    for o in &outputs[*p] {
                        let body = match &o.structured {
                            Some(v) => v.to_string(),
                            None => o.text.clone(),
                        };
                        let body = cut(&body, room.saturating_sub(o.label.len() + 12));
                        s.push_str(&format!("\n\n[{}]\n{body}", o.label));
                    }
                    s
                })
                .collect();
            vec![job(phase, phase.name.clone(), phase.goal.clone(), parts)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn out(label: &str, text: &str, structured: Option<Value>) -> Output {
        Output {
            label: label.into(),
            text: text.into(),
            structured,
        }
    }

    #[test]
    fn a_plan_is_checked_before_anything_starts() {
        let ok = |v: Value| parse(&v, 10);
        let p = ok(json!({"title": "Audit", "phases": [
            {"name": "find", "goal": "Read {item}", "items": ["a.rs", "b.rs"]},
            {"name": "check", "goal": "Verify", "items_from": "find"},
            {"goal": "Write the report"},
        ]}))
        .unwrap();
        assert_eq!(p.phases[1].source, Source::Phase(0));
        // Without a list: one agent, which reads the phase before it.
        assert_eq!(p.phases[2].source, Source::Single(vec![1]));
        assert_eq!(p.phases[2].name, "phase 3");
        for (bad, why) in [
            (json!({"phases": []}), "1..=6"),
            (json!({"phases": [{"items": ["a"]}]}), "no `goal`"),
            (json!({"phases": [{"goal": "x", "items": []}]}), "empty"),
            (
                json!({"phases": [{"goal": "x", "items_from": "later"}]}),
                "not an earlier phase",
            ),
            (
                json!({"phases": [{"name": "a", "goal": "x"}, {"name": "a", "goal": "y"}]}),
                "named",
            ),
            (
                json!({"phases": [{"goal": "x", "items": vec!["i"; 11]}]}),
                "at most 10",
            ),
            (
                json!({"phases": [{"goal": "x", "output_schema": {"type": "wat"}}]}),
                "type",
            ),
        ] {
            let e = parse(&bad, 10).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn an_item_goes_in_the_goal_or_in_the_context_when_long() {
        let p = parse(
            &json!({"phases": [{"goal": "Read {item} twice", "context": "Rust", "items": ["a.rs", "l1\nl2", {"id": 1}]}]}),
            10,
        )
        .unwrap();
        let j = jobs(&p.phases[0], &[], &[]);
        assert_eq!(j[0].task.goal, "Read a.rs twice");
        assert_eq!(j[0].task.context.as_deref(), Some("Rust"));
        assert!(j[1].task.goal.contains("given in the context"));
        assert!(j[1].task.context.as_ref().unwrap().contains("l1\nl2"));
        assert_eq!(j[1].label, "l1 l2");
        assert_eq!(j[2].task.goal, "Read {\"id\":1} twice");
    }

    #[test]
    fn a_phase_fed_by_another_gets_each_element_of_its_lists_once() {
        let p = parse(
            &json!({"phases": [{"name": "f", "goal": "g", "items": ["a"]}, {"goal": "Check {item}", "items_from": "f"}]}),
            10,
        )
        .unwrap();
        let outputs = vec![vec![
            out("a", "", Some(json!({"bugs": ["x", "y"]}))),
            out("b", "", Some(json!(["y", "z"]))),
            out("c", "plain text", None),
            out("d", "", Some(json!({"bugs": []}))),
        ]];
        let j = jobs(&p.phases[1], &["f".into()], &outputs);
        let goals: Vec<&str> = j.iter().map(|j| j.task.goal.as_str()).collect();
        assert_eq!(goals, ["Check x", "Check y", "Check z", "Check plain text"]);
        assert!(j[0]
            .task
            .context
            .as_ref()
            .unwrap()
            .contains("comes from: a"));
    }

    #[test]
    fn the_last_agent_reads_every_result_within_bounds() {
        let p = parse(
            &json!({"phases": [{"name": "f", "goal": "g", "items": ["a"]}, {"goal": "Sum up"}]}),
            10,
        )
        .unwrap();
        let big = "x".repeat(16 * 1024);
        let outputs = vec![(0..40)
            .map(|i| out(&format!("item {i}"), &big, None))
            .collect::<Vec<_>>()];
        let j = jobs(&p.phases[1], &["f".into()], &outputs);
        assert_eq!(j.len(), 1);
        let ctx = j[0].task.context.as_ref().unwrap();
        assert!(ctx.len() <= MAX_CONTEXT_BYTES);
        assert!(
            ctx.contains("[item 0]") && ctx.contains("[item 39]"),
            "none is pushed out"
        );
    }
}
