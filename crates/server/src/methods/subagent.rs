//! `subagent.list|steer|interrupt|tail` and the `subagent.*` / `status.update`
//! events of the children. Shapes: `docs/fr/contributing/contract/tier1.md` « Sous-agents »
//! (replayed: `subagent_delegate.jsonl`, `subagent_control.jsonl`).
//!
//! Every method needs the `session_id` of a LIVE session (its runtime id; a
//! stored id is not live): else `4001`. A child is only reachable through the
//! session that owns it: another session's child answers exactly as an id
//! that does not exist (`rejected`, `found:false`, `available:false`), so the
//! methods reveal nothing about other sessions.
//!
//! Replayed events: `spawn_requested`, `start`, `thinking`, `tool`,
//! `progress`, `complete`, and the `status.update` « Subagent Task(s)
//! Completed/Interrupted ». Read in the upstream code, not replayed:
//! `subagent.text` (a child's reply delta), `files_read` / `files_written`
//! (not sent), `delegation.status` / `delegation.pause` / `subagent.roster`
//! (not implemented).

use std::sync::Arc;

use neo_protocol::{codes, RpcError};
use serde_json::{json, Map, Value};

use super::registry::SessionRef;
use super::{params_object, SessionLayer};
use crate::subagents::{
    DelegationReport, SteerError, SubagentEvent, SubagentEventKind, SubagentInfo, SubagentStatus,
};
use crate::ws::Ctx;

/// Recorded `4002`: a blank steering text (`subagent_control.jsonl:8`).
const TEXT_REQUIRED: i64 = 4002;
/// Largest `tail` text, in bytes (recorded: « ≤16 Kio »).
pub const MAX_TAIL_BYTES: usize = 16 * 1024;
/// Lines asked of a child's journal (it keeps at most this many).
const TAIL_LINES: usize = crate::subagents::TAIL_LINES;
/// Longest `goal` repeated in an event or a row, in bytes.
const MAX_EVENT_GOAL: usize = 2048;
/// Longest `text` of a thinking / reply fragment, in bytes.
const MAX_EVENT_TEXT: usize = 4096;
/// Longest echo of a steering text in the result, in bytes.
const MAX_ECHO: usize = 4096;
/// Longest goals list of the `status.update`, in characters.
const STATUS_GOALS_CHARS: usize = 200;

fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn not_owned() -> RpcError {
    RpcError::new(
        codes::SESSION_NOT_FOUND,
        "session not found or not owned by this transport",
    )
}

/// The live session `session_id` designates. Only a registered runtime id
/// counts (the recorded server answers `4001` to anything else).
pub(super) fn live_session(
    layer: &SessionLayer,
    p: &Map<String, Value>,
) -> Result<SessionRef, RpcError> {
    match p.get("session_id") {
        Some(Value::String(id)) => layer.registry.get_runtime(id).ok_or_else(not_owned),
        _ => Err(not_owned()),
    }
}

/// `subagent_id` (non-blank string) or `4000 "subagent_id required"`.
fn subagent_id(p: &Map<String, Value>) -> Result<String, RpcError> {
    match p.get("subagent_id") {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
        _ => Err(RpcError::new(
            codes::CONTRACT_REFUSAL,
            "subagent_id required",
        )),
    }
}

fn row(i: &SubagentInfo) -> Value {
    json!({
        "subagent_id": i.id.0,
        "parent_id": null,
        "depth": 0,
        "goal": cut(&i.goal, MAX_EVENT_GOAL),
        "delegation_id": i.delegation_id,
        "model": i.model,
        "started_at": i.started_at,
        "status": i.status.as_str(),
        "tool_count": i.tool_count,
        "last_tool": i.last_tool,
        "accepting_steer": i.status == SubagentStatus::Running,
        "child_session_id": child_session_id(&i.id.0),
    })
}

/// A child has no stored session here (its history is in memory): its
/// `subagent_id` stands for the recorded `child_session_id`.
fn child_session_id(subagent_id: &str) -> &str {
    subagent_id
}

pub(super) async fn list(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let Some(sub) = &layer.subagents else {
        return Ok(json!({"subagents": [], "delegations": []}));
    };
    let subagents: Vec<Value> = sub.list(&s.stored_id).iter().map(row).collect();
    let delegations: Vec<Value> = sub
        .ended(&s.stored_id)
        .iter()
        .map(|e| {
            json!({
                "delegation_id": e.delegation_id,
                "task_index": e.task_index,
                "status": e.status.as_str(),
                "goal": cut(&e.goal, MAX_EVENT_GOAL),
                "error": null,
                "dispatched_at": e.dispatched_at,
                "completed_at": e.completed_at,
            })
        })
        .collect();
    Ok(json!({"subagents": subagents, "delegations": delegations}))
}

pub(super) async fn steer(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = subagent_id(&p)?;
    let text = match p.get("text") {
        Some(Value::String(t)) if !t.trim().is_empty() => t.clone(),
        _ => return Err(RpcError::new(TEXT_REQUIRED, "text is required")),
    };
    let queued = match &layer.subagents {
        Some(sub) => match sub.steer(&s.stored_id, &id, text.clone()) {
            Ok(()) => true,
            Err(SteerError::Empty) => return Err(RpcError::new(TEXT_REQUIRED, "text is required")),
            Err(_) => false,
        },
        None => false,
    };
    Ok(json!({
        "status": if queued { "queued" } else { "rejected" },
        "subagent_id": cut(&id, MAX_ECHO),
        "text": cut(&text, MAX_ECHO),
    }))
}

pub(super) async fn interrupt(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = subagent_id(&p)?;
    let found = layer
        .subagents
        .as_ref()
        .is_some_and(|sub| sub.interrupt(&s.stored_id, &id));
    Ok(json!({"found": found, "subagent_id": cut(&id, MAX_ECHO)}))
}

/// The journal's lines as one text of at most `max` bytes: the END is kept
/// (the latest lines), cut on a line start when possible. `truncated` says
/// older text was dropped.
fn render_tail(lines: &[String], max: usize) -> (String, bool) {
    let mut text = lines.join("\n");
    if text.len() <= max {
        return (text, false);
    }
    let mut from = text.len() - max;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    // Start on a whole line when one begins inside the kept part.
    if let Some(nl) = text[from..].find('\n') {
        if !text[..from].ends_with('\n') {
            from += nl + 1;
        }
    }
    (text.split_off(from), true)
}

pub(super) async fn tail(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = subagent_id(&p)?;
    let lines = layer
        .subagents
        .as_ref()
        .and_then(|sub| sub.tail(&s.stored_id, &id, TAIL_LINES));
    Ok(match lines {
        Some(lines) => {
            let (text, truncated) = render_tail(&lines, MAX_TAIL_BYTES);
            json!({
                "subagent_id": cut(&id, MAX_ECHO),
                "available": true,
                "text": text,
                "truncated": truncated,
            })
        }
        None => json!({
            "subagent_id": cut(&id, MAX_ECHO),
            "available": false,
            "text": "",
            "truncated": false,
        }),
    })
}

// ------------------------------------------------------------ events

/// Wire event (`type`, payload) of a child event.
pub fn event_payload(ev: &SubagentEvent) -> (&'static str, Value) {
    let goal = cut(&ev.goal, MAX_EVENT_GOAL);
    let mut p = json!({
        "goal": goal,
        "task_count": ev.task_count,
        "task_index": ev.task_index,
        "subagent_id": ev.subagent_id.0,
        "child_session_id": child_session_id(&ev.subagent_id.0),
        "depth": 0,
        "model": ev.model,
        "tool_count": ev.tool_count,
        "toolsets": ev.toolsets,
    });
    // `delegation_id` from `start` on (absent from `spawn_requested`).
    if !matches!(ev.kind, SubagentEventKind::SpawnRequested) {
        p["delegation_id"] = json!(ev.delegation_id);
    }
    let kind = match &ev.kind {
        SubagentEventKind::SpawnRequested => {
            p["text"] = json!(goal);
            "subagent.spawn_requested"
        }
        SubagentEventKind::Start => {
            p["text"] = json!(goal);
            "subagent.start"
        }
        SubagentEventKind::Thinking(t) => {
            p["text"] = json!(cut(t, MAX_EVENT_TEXT));
            "subagent.thinking"
        }
        SubagentEventKind::Text(t) => {
            p["text"] = json!(cut(t, MAX_EVENT_TEXT));
            "subagent.text"
        }
        SubagentEventKind::Tool { name, preview } => {
            p["tool_name"] = json!(name);
            p["tool_preview"] = json!(preview);
            p["text"] = json!(preview);
            "subagent.tool"
        }
        SubagentEventKind::Progress(line) => {
            p["text"] = json!(cut(line, MAX_EVENT_TEXT));
            "subagent.progress"
        }
        SubagentEventKind::Complete(r) => {
            let tail: Vec<Value> = r
                .output_tail
                .iter()
                .map(|t| json!({"tool": t.tool, "preview": t.preview, "is_error": t.is_error}))
                .collect();
            p["status"] = json!(r.status.as_str());
            p["summary"] = json!(r.summary);
            p["text"] = json!(r.summary);
            p["duration_seconds"] = json!((r.duration_seconds * 100.0).round() / 100.0);
            p["input_tokens"] = json!(r.input_tokens);
            p["output_tokens"] = json!(r.output_tokens);
            p["reasoning_tokens"] = json!(0);
            p["api_calls"] = json!(r.api_calls);
            p["output_tail"] = json!(tail);
            "subagent.complete"
        }
    };
    (kind, p)
}

/// The `status.update` text of a finished delegation (recorded: « Subagent
/// Tasks Completed: <goals> (2 tasks) », singular without the count, and
/// « Interrupted » when every task was).
pub fn status_text(report: &DelegationReport) -> String {
    let n = report.results.len();
    let all_interrupted = n > 0
        && report
            .results
            .iter()
            .all(|r| r.status == SubagentStatus::Interrupted);
    let verb = if all_interrupted {
        "Interrupted"
    } else {
        "Completed"
    };
    let goals = report
        .results
        .iter()
        .map(|r| r.goal.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    let goals = if goals.chars().count() > STATUS_GOALS_CHARS {
        let head: String = goals.chars().take(STATUS_GOALS_CHARS - 3).collect();
        format!("{head}...")
    } else {
        goals
    };
    if n > 1 {
        format!("Subagent Tasks {verb}: {goals} ({n} tasks)")
    } else {
        format!("Subagent Task {verb}: {goals}")
    }
}

/// Sends a child event to its parent session's sinks, stamped with the
/// session's `seq`. The session is the one registered NOW under the stored
/// id (held while children run, so it keeps the runtime id clients know);
/// none registered: the event is dropped.
pub fn publish_child_event(layer: &SessionLayer, ev: &SubagentEvent) {
    if let Some(s) = layer.registry.session_by_stored(&ev.parent) {
        let (kind, payload) = event_payload(ev);
        s.broadcast(kind, payload);
    }
}

/// The `status.update` of a finished delegation.
pub fn publish_delegation_status(layer: &SessionLayer, report: &DelegationReport) {
    if let Some(s) = layer.registry.session_by_stored(&report.parent) {
        s.broadcast(
            "status.update",
            json!({"kind": "process", "text": status_text(report)}),
        );
    }
}

/// `subagent.result {session_id, subagent_id}` -> `{found, task}` : the durable row of a task of
/// THIS session (any state, also after a server restart). Another session's task is `found:false`.
pub(super) async fn result(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = subagent_id(&p)?;
    let Some(sub) = &layer.subagents else {
        return Ok(json!({"found": false}));
    };
    Ok(match sub.task(&s.stored_id, &id).await {
        Some(r) => json!({"found": true, "task": crate::subagents::task_json(&r)}),
        None => json!({"found": false}),
    })
}

/// `subagent.wait {session_id, subagent_id, timeout_s?}` : like `result`, after waiting at most
/// `timeout_s` (1..=30, 10 by default) for the task to end.
pub(super) async fn wait(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = subagent_id(&p)?;
    let t = p
        .get("timeout_s")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 30);
    let Some(sub) = &layer.subagents else {
        return Ok(json!({"found": false}));
    };
    Ok(
        match sub
            .wait_task(&s.stored_id, &id, std::time::Duration::from_secs(t))
            .await
        {
            Some(r) => json!({"found": true, "task": crate::subagents::task_json(&r)}),
            None => json!({"found": false}),
        },
    )
}

/// `subagent.tasks {session_id, delegation_id?}` -> `{tasks}` : the recent tasks of this session.
pub(super) async fn tasks(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let Some(sub) = &layer.subagents else {
        return Ok(json!({"tasks": []}));
    };
    let d = p.get("delegation_id").and_then(Value::as_str);
    let rows = sub.tasks(&s.stored_id, d).await;
    Ok(json!({"tasks": rows.iter().map(crate::subagents::task_json).collect::<Vec<_>>()}))
}

/// Text of the steps of one answer, in bytes: what is left comes with the next call.
const MAX_STEPS_BYTES: usize = 512 * 1024;
/// Longest text of a step, and longest string of its arguments, in characters.
const MAX_STEP_CHARS: usize = 20_000;

/// `subagent.steps {session_id, subagent_id, from?, epoch?}` -> `{found, task, epoch, from, total, steps}`: what a
/// task of THIS session wrote and called, with the arguments and the output of each call, while it works and
/// once it is over. `from` (with the `epoch` of an earlier answer) asks only for what follows; an epoch that
/// changed starts again at 0. `found:false` for another session's task.
pub(super) async fn steps(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = live_session(&layer, &p)?;
    let id = subagent_id(&p)?;
    let Some(sub) = &layer.subagents else {
        return Ok(json!({"found": false}));
    };
    // The task first: when it is over, its steps are all there.
    let Some(task) = sub.task(&s.stored_id, &id).await else {
        return Ok(json!({"found": false}));
    };
    let all = sub.steps(&s.stored_id, &id).await.unwrap_or_default();
    let same = p.get("epoch").and_then(Value::as_str) == Some(all.epoch.as_str());
    let from = p
        .get("from")
        .and_then(Value::as_u64)
        .filter(|_| same)
        .map_or(0, |n| (n as usize).min(all.steps.len()));
    let total = all.steps.len();
    let (mut steps, mut size) = (Vec::new(), 0);
    for step in all.steps.into_iter().skip(from) {
        let step = shown_step(step);
        size += step.to_string().len();
        steps.push(step);
        if size > MAX_STEPS_BYTES {
            break;
        }
    }
    Ok(json!({
        "found": true,
        "task": crate::subagents::task_json(&task),
        "epoch": all.epoch,
        "from": from,
        "total": total,
        "steps": steps,
    }))
}

/// A step as the app shows it: bounded, its output in the form of the conversation's own tool calls.
fn shown_step(mut step: Value) -> Value {
    fn bound(v: &mut Value) {
        match v {
            Value::String(s) => {
                if let Some((i, _)) = s.char_indices().nth(MAX_STEP_CHARS) {
                    s.truncate(i);
                    s.push('…');
                }
            }
            Value::Array(a) => a.iter_mut().for_each(bound),
            Value::Object(o) => o.values_mut().for_each(bound),
            _ => {}
        }
    }
    if let Some(content) = step.as_object_mut().and_then(|o| o.remove("content")) {
        step["result"] = super::events::stored_tool_result(
            step["name"].as_str().unwrap_or_default(),
            content.as_str().unwrap_or_default(),
            MAX_STEP_CHARS,
        );
    }
    if step["kind"] == "tool" {
        step["context"] = json!(super::events::tool_context(&step["args"]));
    }
    bound(&mut step);
    step
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_is_cut_to_the_bound_on_a_line_start() {
        let lines: Vec<String> = (0..100)
            .map(|i| format!("line {i:03} {}", "x".repeat(40)))
            .collect();
        let (t, cut) = render_tail(&lines, 1000);
        assert!(cut && t.len() <= 1000, "{}", t.len());
        assert!(t.starts_with("line "), "{t}");
        assert!(t.ends_with(&format!("line 099 {}", "x".repeat(40))));
        let (t, cut) = render_tail(&lines[..2], 1000);
        assert!(!cut && t.lines().count() == 2);
        // Multi-byte text is cut on a character boundary.
        let wide = vec!["é".repeat(100)];
        let (t, cut) = render_tail(&wide, 51);
        assert!(cut && t.len() <= 51 && t.chars().all(|c| c == 'é'));
    }
}
