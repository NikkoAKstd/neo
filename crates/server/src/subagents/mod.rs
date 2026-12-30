//! Sub-agents (recorded contract `docs/fr/contributing/contract/tier1.md`
//! « Sous-agents »): the registry of the children ([`SubagentRegistry`]),
//! the `delegate_task` tool ([`DelegateTaskTool`]) and the delivery of a
//! finished delegation to its parent ([`ParentDelivery`]).
//!
//! Recorded behaviour followed here: `delegate_task` ALWAYS runs its
//! children in the background. The call returns at once
//! `{status:"dispatched", mode:"background", count, delegation_id, goals,
//! note, subagent_ids}`, the parent turn goes on and ends; once every child
//! of the call is done, a NEW parent turn (no `prompt.submit`) starts whose
//! prompt is a hidden `user` message holding the children's results
//! (each capped), so the parent model reads them and answers.
//!
//! Not upstream: a finished child waits at most [`REPORT_AFTER`] for the
//! others, then its result goes first, in a turn of its own; and a result
//! the server could not deliver before it stopped is delivered by the next
//! one ([`SubagentRegistry::resume_reports`]).
//!
//! Choices of this server (not upstream): `session.interrupt` of the parent
//! also stops its children and then nothing is delivered.
//! `subagent.*` methods and events: see `methods/subagent.rs`.

pub mod agents;
pub mod explore;
mod journal;
mod registry;
pub mod structured;
pub mod worktree;

use std::sync::{Arc, Weak};
use std::time::Duration;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

pub(crate) use registry::{prefix, random_hex, Group, CHILD_TOOLSETS};
pub use registry::{
    ChildResult, Delegation, DelegationReport, DelegationSink, DeliveryTicket, EndedChild,
    SpawnError, SteerError, SubagentEvent, SubagentEventKind, SubagentId, SubagentInfo,
    SubagentRegistry, SubagentStatus, TailBuffer, TaskSpec, ToolTail, WorktreeInfo, Worktrees,
    CHILD_LLM_PERMITS, CHILD_SYSTEM_PROMPT, CHILD_TIMEOUT, MAX_CONTEXT_BYTES, MAX_GOAL_BYTES,
    MAX_SUMMARY_BYTES, OUTPUT_TAIL, RECENT_FINISHED, REPORT_AFTER, TAIL_LINES,
};

use crate::methods::SessionLayer;
use crate::tracing::Why;

/// Recorded `note` of a dispatch, adapted (no transcript files here).
const DISPATCH_NOTE: &str = "The subagents are running in parallel in the background; \
their results re-enter the conversation as a new message when they have all finished, or earlier for \
those a slower one would hold back. Results are delivered only after you END YOUR TURN: do anything that does not depend \
on them, then stop with a one-line status.";

/// `delegate_task {tasks:[{goal, context?}]}` (1 to `delegation.max_children`
/// tasks). Needs no approval: each child's own calls are approved.
pub struct DelegateTaskTool {
    registry: Arc<SubagentRegistry>,
}

impl DelegateTaskTool {
    pub fn new(registry: Arc<SubagentRegistry>) -> DelegateTaskTool {
        DelegateTaskTool { registry }
    }
}

fn parse_tasks(args: &Value, max: usize) -> Result<Vec<TaskSpec>, String> {
    let list = args["tasks"]
        .as_array()
        .ok_or("`tasks` must be an array of {goal, context?}")?;
    if list.is_empty() || list.len() > max {
        return Err(SpawnError::Count { max }.to_string());
    }
    list.iter()
        .map(|t| {
            let goal = t["goal"]
                .as_str()
                .ok_or_else(|| SpawnError::InvalidGoal.to_string())?;
            if t.get("images").is_some_and(|v| !v.is_null()) {
                return Err(
                    "a task's `images` is not supported: subagents have no vision tool; \
                            call vision_analyze yourself and put what it says in `context`"
                        .into(),
                );
            }
            let context = match &t["context"] {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                _ => return Err("a task's `context` must be a string".into()),
            };
            let schema = match &t["output_schema"] {
                Value::Null => None,
                v @ Value::Object(_) => Some(v.clone()),
                _ => return Err("a task's `output_schema` must be a JSON schema object".into()),
            };
            let toolsets = match &t["toolsets"] {
                Value::Null => None,
                Value::Array(a) => {
                    let names: Vec<String> = a
                        .iter()
                        .map(|v| v.as_str().map(str::to_owned))
                        .collect::<Option<_>>()
                        .ok_or("a task's `toolsets` must be a list of names")?;
                    if let Some(bad) = names
                        .iter()
                        .find(|n| !registry::CHILD_TOOLSETS.iter().any(|(k, _)| k == n))
                    {
                        return Err(format!(
                            "unknown toolset `{}` for a subagent: use read, file, terminal, web or search",
                            bad.chars().take(30).collect::<String>()
                        ));
                    }
                    Some(names)
                }
                _ => return Err("a task's `toolsets` must be a list of names".into()),
            };
            let worktree = match t.get("worktree") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("a task's `worktree` must be a boolean".into()),
            };
            let agent = match t.get("agent") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_owned()),
                Some(_) => return Err("a task's `agent` must be the name of a defined agent".into()),
            };
            Ok(TaskSpec {
                agent,
                worktree,
                goal: goal.to_owned(),
                context,
                schema,
                toolsets,
            })
        })
        .collect()
}

#[async_trait::async_trait]
impl Tool for DelegateTaskTool {
    fn name(&self) -> &str {
        "delegate_task"
    }

    fn schema(&self) -> Value {
        let max = self.registry.max_children();
        let defined = self.registry.agents().agents;
        let agent_help = if defined.is_empty() {
            "Optional: a predefined agent. None is defined: ignore this field.".to_owned()
        } else {
            format!(
                "Optional: run THIS subagent as a predefined agent (its role, its tools, maybe its own model). Defined: {}",
                agents::catalog(&defined)
            )
        };
        json!({
            "name": "delegate_task",
            "description": format!(
                "Delegate 1 to {max} independent tasks to subagents that run in parallel in the \
                 background, each with an empty context and the file, shell and web tools. The \
                 call returns at once; the results arrive as a new message after you end your \
                 turn. Give each task a self-contained goal (and any context it needs)."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": max,
                        "items": {
                            "type": "object",
                            "properties": {
                                "goal": {"type": "string"},
                                "context": {"type": "string"},
                                "worktree": {
                                    "type": "boolean",
                                    "description": "Optional: give THIS subagent its own git worktree (a branch neo/<id> in the repository you work in), so parallel children do not step on each other's files. A human must have enabled it; each call asks for approval. A clean worktree is removed at the end; one with changes is kept and named in the result."
                                },
                                "agent": {
                                    "type": "string",
                                    "description": agent_help
                                },
                                "toolsets": {
                                    "type": "array",
                                    "items": {"type": "string", "enum": ["read", "file", "terminal", "web", "search"]},
                                    "description": "Optional: restrict THIS subagent to these toolsets (it only loses tools, never gains one). `read`: files, without writing."
                                },
                                "output_schema": {
                                    "type": "object",
                                    "description": "Optional simple JSON schema (type, properties, required, items, enum) the subagent's final reply must fit; the validated JSON comes back in `structured`."
                                }
                            },
                            "required": ["goal"]
                        }
                    },
                    "action": {
                        "type": "string",
                        "enum": ["spawn", "status", "list", "result", "wait", "steer", "stop", "continue", "agents"],
                        "description": "spawn (default): start tasks. status: the state of your recent tasks (optionally one `subagent_id` or `delegation_id`). result: the outcome of one task (`subagent_id`). wait: block up to `timeout_s` (1-30) for one task (`subagent_id`). agents: the predefined agents this session can name (`agent`). continue (`subagent_id`): an interrupted, failed or timed out task RESUMES from its own history (`message` optional; use this after a restart); a completed one starts a NEW subagent given its goal and result as context, with `message` as its goal."
                    },
                    "subagent_id": {"type": "string", "description": "Target of result, wait, steer and stop."},
                    "message": {"type": "string", "description": "steer: the course correction, added to the child's next tool result. continue: the follow-up goal (optional when resuming an unfinished task)."},
                    "delegation_id": {"type": "string"},
                    "timeout_s": {"type": "integer", "minimum": 1, "maximum": 30}
                },
                "required": []
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // A worktree writes a branch and a folder in a repository: that one asks.
        let n = args["tasks"]
            .as_array()
            .map_or(0, |l| l.iter().filter(|t| t["worktree"] == true).count());
        (n > 0).then(|| ApprovalSpec {
            command: format!("delegate_task: {n} subagent(s) with a git worktree"),
            description: "Each of these subagents works in its own git worktree: a new branch \
                          `neo/<id>` and a folder `.neo-worktrees/<id>` in the repository the \
                          session works in. Nothing is pushed; a worktree without changes is removed."
                .to_owned(),
            pattern_key: "delegate_task:worktree".to_owned(),
            allow_session: true,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        match args.get("action").and_then(Value::as_str) {
            None | Some("spawn") => {}
            Some("agents") => {
                let profile = self.registry.profile_of(&ctx.session_id).await.unwrap_or_default();
                let l = self.registry.agents_for(&profile);
                let rows: Vec<Value> = l
                    .agents
                    .iter()
                    .map(|a| {
                        json!({"name": a.name, "description": a.description,
                               "toolsets": a.toolsets, "model": a.model, "max_rounds": a.max_rounds})
                    })
                    .collect();
                return Ok(ToolOutput {
                    content: json!({"agents": rows}).to_string(),
                    truncated: false,
                });
            }
            Some(a @ ("status" | "list" | "result" | "wait")) => {
                return self
                    .query(&ctx, if a == "list" { "status" } else { a }, &args)
                    .await
            }
            Some("stop") => {
                let id = args
                    .get("subagent_id")
                    .and_then(Value::as_str)
                    .ok_or("`subagent_id` is required")?;
                return if self.registry.interrupt(&ctx.session_id, id) {
                    Ok(ToolOutput {
                        content: json!({"ok": true, "subagent_id": id, "note": "stop requested; the partial result is still delivered"}).to_string(),
                        truncated: false,
                    })
                } else {
                    Err("unknown or already finished subagent".into())
                };
            }
            Some("steer") => {
                let id = args
                    .get("subagent_id")
                    .and_then(Value::as_str)
                    .ok_or("`subagent_id` is required")?;
                let msg = args
                    .get("message")
                    .and_then(Value::as_str)
                    .ok_or("`message` is required")?;
                return match self.registry.steer(&ctx.session_id, id, msg.to_owned()) {
                    Ok(()) => Ok(ToolOutput {
                        content: json!({"ok": true, "subagent_id": id}).to_string(),
                        truncated: false,
                    }),
                    Err(e) => Err(e.to_string()),
                };
            }
            Some("continue") => {
                let id = args
                    .get("subagent_id")
                    .and_then(Value::as_str)
                    .ok_or("`subagent_id` is required")?;
                let message = args
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|m| !m.trim().is_empty());
                let Some(prev) = self.registry.task(&ctx.session_id, id).await else {
                    return Err("unknown subagent_id".into());
                };
                if prev.status == "running" {
                    return Err("that subagent is still running: wait for it, or steer it".into());
                }
                // An unfinished task resumes from its own history.
                if let Some((mut spec, prior)) = self.registry.resumable(id).await {
                    spec.goal = prev.goal.clone();
                    spec.schema = prev
                        .schema
                        .as_deref()
                        .and_then(|s| serde_json::from_str(s).ok());
                    let mut follow_up = format!(
                        "Your work was cut short (status {}). Continue where you stopped; do not \
                         redo what is already done.",
                        prev.status
                    );
                    if let Some(m) = message {
                        follow_up.push_str("\n\n");
                        follow_up.push_str(m);
                    }
                    let d = self
                        .registry
                        .spawn_resumed(&ctx.session_id, spec, id, prior, follow_up)
                        .await
                        .map_err(|e| e.to_string())?;
                    return Ok(continued(id, &d, true));
                }
                let goal = message.ok_or("`message` (the follow-up goal) is required")?;
                // A new child (its own id and session) that starts from what the finished one did:
                // its goal and its summary, as the context the new goal builds on.
                let context = format!(
                    "You continue the work of an earlier subagent ({id}), which ended with status {}.\n\
                     Its objective was:\n{}\n\nIts result was:\n{}",
                    prev.status,
                    cut(&prev.goal, MAX_DELIVERED_GOAL),
                    cut(&prev.summary, MAX_SUMMARY_BYTES)
                );
                let spec = TaskSpec {
                    worktree: false,
                    goal: goal.to_owned(),
                    context: Some(context),
                    schema: None,
                    toolsets: None,
                    agent: None,
                };
                let d = self
                    .registry
                    .spawn_delegation(&ctx.session_id, vec![spec])
                    .await
                    .map_err(|e| e.to_string())?;
                return Ok(continued(id, &d, false));
            }
            Some(_) => {
                return Err(
                    "`action` must be spawn, status, list, result, wait, steer, stop, continue or agents"
                        .into(),
                )
            }
        }
        let tasks = parse_tasks(&args, self.registry.max_children())?;
        let d = self
            .registry
            .spawn_delegation(&ctx.session_id, tasks)
            .await
            .map_err(|e| e.to_string())?;
        let result = json!({
            "status": "dispatched",
            "mode": "background",
            "count": d.subagent_ids.len(),
            "delegation_id": d.id,
            "goals": d.goals,
            "note": DISPATCH_NOTE,
            "subagent_ids": d.subagent_ids.iter().map(|i| i.0.clone()).collect::<Vec<_>>(),
        });
        Ok(ToolOutput {
            content: result.to_string(),
            truncated: false,
        })
    }
}

/// The answer of `continue`.
fn continued(id: &str, d: &Delegation, resumed: bool) -> ToolOutput {
    ToolOutput {
        content: json!({
            "status": "dispatched",
            "mode": "background",
            "continued": id,
            "resumed_from_history": resumed,
            "delegation_id": d.id,
            "subagent_ids": d.subagent_ids.iter().map(|i| i.0.clone()).collect::<Vec<_>>(),
            "note": DISPATCH_NOTE,
        })
        .to_string(),
        truncated: false,
    }
}

/// A task row as the model and the app read it. A task of another session does not exist.
pub fn task_json(r: &neo_store::SubagentTaskRow) -> Value {
    json!({
        "subagent_id": r.id,
        "delegation_id": r.delegation_id,
        "task_index": r.task_index,
        "goal": cut(&r.goal, MAX_DELIVERED_GOAL),
        "status": r.status,
        "tool_count": r.tool_count,
        "started_at": r.started_at,
        "ended_at": r.ended_at,
        "summary": if r.status == "running" { Value::Null } else { json!(r.summary) },
        "structured": r.structured.as_deref().and_then(|t| serde_json::from_str::<Value>(t).ok()),
        "structured_error": r.structured_error,
    })
}

impl DelegateTaskTool {
    async fn query(&self, ctx: &ToolCtx, action: &str, args: &Value) -> Result<ToolOutput, String> {
        let parent = ctx.session_id.as_str();
        let id = args.get("subagent_id").and_then(Value::as_str);
        let body = match action {
            "status" => {
                let rows = match id {
                    Some(i) => self.registry.task(parent, i).await.into_iter().collect(),
                    None => {
                        let d = args.get("delegation_id").and_then(Value::as_str);
                        self.registry.tasks(parent, d).await
                    }
                };
                json!({"tasks": rows.iter().map(task_json).collect::<Vec<_>>()})
            }
            _ => {
                let id = id.ok_or("`subagent_id` is required")?;
                let row = if action == "wait" {
                    let t = args
                        .get("timeout_s")
                        .and_then(Value::as_u64)
                        .unwrap_or(10)
                        .clamp(1, 30);
                    self.registry
                        .wait_task(parent, id, Duration::from_secs(t))
                        .await
                } else {
                    self.registry.task(parent, id).await
                };
                match row {
                    Some(r) => task_json(&r),
                    None => return Err("unknown subagent_id".into()),
                }
            }
        };
        Ok(ToolOutput {
            content: body.to_string(),
            truncated: false,
        })
    }
}

/// Longest goal shown in a delivered result, in bytes.
const MAX_DELIVERED_GOAL: usize = 512;
/// How long a delivery waits for its parent session to be idle.
pub const DELIVERY_WAIT: Duration = Duration::from_secs(30 * 60);

pub(crate) fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The prompt of the delivery turn: every child's status and summary
/// (summaries are capped at [`MAX_SUMMARY_BYTES`] each, so the whole stays
/// far below the store's 1 MiB per message).
pub fn render_report(report: &DelegationReport) -> String {
    let mut s = format!(
        "[Subagent results: delegation {}, {} task(s)]\n",
        report.delegation_id,
        report.results.len()
    );
    if report.before > 0 {
        s.push_str(&format!(
            "The results of {} other task(s) of this delegation came in an earlier message.\n",
            report.before
        ));
    }
    if report.running > 0 {
        s.push_str(&format!(
            "{} other task(s) of this delegation still run; their results come in a later message. Say \
             briefly what these ones bring, do not redo nor wait for the others, and end your turn.\n",
            report.running
        ));
    }
    for (i, r) in report.results.iter().enumerate() {
        s.push_str(&format!(
            "\n--- Task {} ({}), status: {} ---\nGoal: {}\nResult:\n{}\n",
            i + 1,
            r.id,
            r.status.as_str(),
            cut(&r.goal, MAX_DELIVERED_GOAL),
            r.summary
        ));
        if let Some(v) = &r.structured {
            s.push_str(&format!("Structured result (validated JSON):\n{v}\n"));
        } else if let Some(e) = &r.structured_error {
            s.push_str(&format!("Structured result: none ({e})\n"));
        }
    }
    s
}

/// Delivers a finished delegation to its parent: waits until the parent
/// session is idle, then starts a parent turn whose (hidden) prompt is
/// [`render_report`]. Holds the session layer weakly (the layer owns the
/// agent that owns the registry that owns this).
pub struct ParentDelivery {
    layer: Weak<SessionLayer>,
}

impl ParentDelivery {
    pub fn new(layer: Weak<SessionLayer>) -> ParentDelivery {
        ParentDelivery { layer }
    }
}

impl DelegationSink for ParentDelivery {
    fn child_model<'a>(
        &'a self,
        parent: &'a str,
        parent_model: &'a str,
    ) -> futures::future::BoxFuture<'a, String> {
        Box::pin(async move {
            let Some(layer) = self.layer.upgrade() else {
                return parent_model.to_owned();
            };
            layer
                .model_for_session_usage("delegation", parent, parent_model)
                .await
        })
    }

    fn child_event(&self, event: &SubagentEvent) {
        if let Some(layer) = self.layer.upgrade() {
            if let SubagentEventKind::Complete(r) = &event.kind {
                layer.notify_webhook(
                    "subagent.finished",
                    json!({"session_id": event.parent, "subagent_id": r.id.0,
                           "delegation_id": event.delegation_id, "status": r.status.as_str()}),
                    None,
                );
            }
            crate::methods::publish_child_event(&layer, event);
        }
    }

    fn fan_out_update(&self, parent: &str, run: &Value) {
        if let Some(layer) = self.layer.upgrade() {
            layer.local_send(|| LocalEvent::Run {
                parent: parent.to_owned(),
                run: run.clone(),
            });
            crate::methods::publish_fan_out(&layer, parent, run);
        }
    }

    fn workflow_finished(
        &self,
        parent: String,
        run: String,
        text: String,
        delivery: DeliveryTicket,
    ) {
        if let Some(layer) = self.layer.upgrade() {
            deliver(layer, parent, Owed::Workflow(run), text, delivery);
        }
    }

    fn fan_out_finished(
        &self,
        parent: String,
        run: String,
        text: String,
        delivery: DeliveryTicket,
    ) {
        if let Some(layer) = self.layer.upgrade() {
            deliver(layer, parent, Owed::Run(run), text, delivery);
        }
    }

    fn delegation_finished(&self, report: DelegationReport) {
        let Some(layer) = self.layer.upgrade() else {
            return;
        };
        // Right after the last child's `complete`, before the delivery turn
        // (recorded order: `subagent_delegate.jsonl:46-51`).
        crate::methods::publish_delegation_status(&layer, &report);
        let text = render_report(&report);
        let tasks = report.results.into_iter().map(|r| r.id.0).collect();
        deliver(
            layer,
            report.parent,
            Owed::Tasks(tasks),
            text,
            report.delivery,
        );
    }
}

/// Where a front-end that runs turns itself receives the events (see `SessionLayer::set_local`).
pub type LocalSink = Box<dyn Fn(LocalEvent) -> bool + Send + Sync>;

/// What a front-end that runs turns itself (the terminal, an editor) receives instead of the server's own turns.
#[derive(Debug, Clone)]
pub enum LocalEvent {
    /// The state of a fan-out run of `parent` (the payload of `fan_out.update`).
    Run { parent: String, run: Value },
    /// Results to hand to the model of `parent` as a hidden message.
    Report {
        parent: String,
        text: String,
        /// The durable id of the work reported (a sub-agent, a run), for the trace of the turn.
        of: Option<String>,
    },
}

/// What a restarted server would report again until the conversation has it.
enum Owed {
    /// The report of a workflow: nothing, its result stays with it.
    Workflow(String),
    /// A fan-out run.
    Run(String),
    /// The tasks of a delegation.
    Tasks(Vec<String>),
}

impl Owed {
    /// The durable id of the work the report is about (the first of a delegation).
    fn work(&self) -> Option<String> {
        match self {
            Owed::Workflow(id) | Owed::Run(id) => Some(id.clone()),
            Owed::Tasks(tasks) => tasks.first().cloned(),
        }
    }
}

/// Starts the parent turn that reads `text`, once the session is idle.
fn deliver(
    layer: Arc<SessionLayer>,
    parent: String,
    owed: Owed,
    text: String,
    ticket: DeliveryTicket,
) {
    let done = |layer: &SessionLayer, parent: &str| {
        if let Some(sub) = &layer.subagents {
            sub.delivery_done(parent, &ticket);
        }
    };
    if layer.local_send(|| LocalEvent::Report {
        parent: parent.clone(),
        text: text.clone(),
        of: owed.work(),
    }) {
        return done(&layer, &parent);
    }
    let cancel = ticket.cancel.clone();
    let why = Why {
        cause: "report",
        follows: owed.work(),
        ..Why::default()
    };
    tokio::spawn(async move {
        let settled = crate::methods::deliver_to_parent(
            layer.clone(),
            parent.clone(),
            text,
            why,
            DELIVERY_WAIT,
            cancel,
        )
        .await;
        match owed {
            Owed::Run(run) if settled => {
                if let Some(runs) = layer.fan_out() {
                    runs.forget(&run).await;
                }
            }
            Owed::Tasks(tasks) if settled => {
                if let Some(sub) = &layer.subagents {
                    sub.reported(tasks).await;
                }
            }
            _ => {}
        }
        if let Some(sub) = &layer.subagents {
            sub.delivery_done(&parent, &ticket);
        }
    });
}
