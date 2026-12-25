//! The fan-out: one `fan_out` call spreads a job over many sub-agents, and only the final report comes
//! back to the conversation (see [`neo_core::fan_out`] for who may use it, `plan` for what it asks).
//!
//! A run is a list of phases played one after the other. A phase launches one agent per item, at most
//! `delegation.fan_out.concurrency` at once for the whole server; an agent is an ordinary child of the
//! [`SubagentRegistry`] (same tools, same cards on the parent session, same time limit). An agent that
//! fails counts as absent: the run goes on without it and says so.
//!
//! The run lives in memory: a restart ends it (its tasks are then `interrupted`, readable with
//! `delegate_task`). `session.interrupt` stops it and nothing is delivered; [`FanOutService::stop`] stops
//! it and delivers what was done.

mod plan;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::StreamExt;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::FanOutSettings;
use serde_json::{json, Value};
use tokio::sync::{watch, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::subagents::{
    cut, prefix, random_hex, ChildResult, DeliveryTicket, Group, SubagentRegistry, SubagentStatus,
    MAX_SUMMARY_BYTES,
};
use plan::{Job, Output, Plan};

/// Runs remembered (all sessions), the oldest finished one leaves first.
const KEPT_RUNS: usize = 20;
/// Between two progress messages of a run.
const TICK: Duration = Duration::from_millis(500);
/// Longest report handed to the parent, in bytes.
const MAX_REPORT_BYTES: usize = 96 * 1024;

const DISPATCH_NOTE: &str =
    "The run is working in the background. Its single report re-enters the \
conversation as a new message when it is over. Results are delivered only after you END YOUR TURN: \
stop now with a one-line status, and do not redo the work yourself.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentStatus {
    Queued,
    Running,
    Ended(SubagentStatus),
    /// Never started: the run was stopped, or a limit was reached.
    Skipped,
}

impl AgentStatus {
    fn as_str(self) -> &'static str {
        match self {
            AgentStatus::Queued => "queued",
            AgentStatus::Running => "running",
            AgentStatus::Ended(s) => s.as_str(),
            AgentStatus::Skipped => "skipped",
        }
    }
}

struct AgentState {
    label: String,
    status: AgentStatus,
    id: Option<String>,
    started: Option<Instant>,
    seconds: f64,
    tools: usize,
    last_tool: Option<String>,
    tokens: u64,
    /// Why it did not complete.
    why: Option<String>,
}

struct PhaseState {
    name: String,
    agents: Vec<AgentState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunStatus {
    Running,
    Completed,
    Stopped,
    Failed,
}

struct RunState {
    status: RunStatus,
    seconds: Option<f64>,
    phases: Vec<PhaseState>,
    input_tokens: u64,
    output_tokens: u64,
    /// What the report must say besides the results (a limit reached, items left out).
    notes: Vec<String>,
}

struct Run {
    id: String,
    parent: String,
    title: String,
    started_at: f64,
    started: Instant,
    /// `stop`: nothing new starts and the running agents end; what is done is still delivered.
    stop: CancellationToken,
    paused: watch::Sender<bool>,
    state: Mutex<RunState>,
}

impl Run {
    fn state(&self) -> MutexGuard<'_, RunState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn over(&self) -> bool {
        self.state().status != RunStatus::Running
    }

    fn agent(&self, phase: usize, i: usize, f: impl FnOnce(&mut AgentState)) {
        if let Some(a) = self
            .state()
            .phases
            .get_mut(phase)
            .and_then(|p| p.agents.get_mut(i))
        {
            f(a);
        }
    }

    /// The run as the clients read it (`fan_out.update`, `fan_out.list`).
    fn snapshot(&self) -> Value {
        let s = self.state();
        let phases: Vec<Value> = s
            .phases
            .iter()
            .map(|p| {
                let agents: Vec<Value> = p
                    .agents
                    .iter()
                    .map(|a| {
                        let seconds = match (a.status, a.started) {
                            (AgentStatus::Running, Some(t)) => t.elapsed().as_secs_f64(),
                            _ => a.seconds,
                        };
                        json!({
                            "label": a.label,
                            "status": a.status.as_str(),
                            "subagent_id": a.id,
                            "seconds": seconds.round(),
                            "tool_count": a.tools,
                            "last_tool": a.last_tool,
                            "tokens": a.tokens,
                            "why": a.why,
                        })
                    })
                    .collect();
                json!({"name": p.name, "agents": agents})
            })
            .collect();
        json!({
            "run_id": self.id,
            "title": self.title,
            "status": match s.status {
                RunStatus::Running if *self.paused.borrow() => "paused",
                RunStatus::Running => "running",
                RunStatus::Completed => "completed",
                RunStatus::Stopped => "stopped",
                RunStatus::Failed => "failed",
            },
            "started_at": self.started_at,
            "seconds": s.seconds.unwrap_or_else(|| self.started.elapsed().as_secs_f64()).round(),
            "phases": phases,
            "input_tokens": s.input_tokens,
            "output_tokens": s.output_tokens,
            "notes": s.notes,
        })
    }
}

/// The runs of every session. See the module doc.
pub struct FanOutService {
    registry: Arc<SubagentRegistry>,
    settings: FanOutSettings,
    /// One permit per agent at work, and as many model calls at once.
    slots: Arc<Semaphore>,
    llm: Arc<Semaphore>,
    runs: Mutex<VecDeque<Arc<Run>>>,
}

impl FanOutService {
    pub fn new(registry: Arc<SubagentRegistry>, settings: FanOutSettings) -> FanOutService {
        FanOutService {
            slots: Arc::new(Semaphore::new(settings.concurrency)),
            llm: Arc::new(Semaphore::new(settings.concurrency)),
            registry,
            settings,
            runs: Mutex::default(),
        }
    }

    pub fn settings(&self) -> &FanOutSettings {
        &self.settings
    }

    fn runs(&self) -> MutexGuard<'_, VecDeque<Arc<Run>>> {
        self.runs.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn find(&self, parent: &str, id: &str) -> Option<Arc<Run>> {
        self.runs()
            .iter()
            .find(|r| r.parent == parent && r.id == id)
            .cloned()
    }

    /// The remembered runs of a session, newest first.
    pub fn list(&self, parent: &str) -> Vec<Value> {
        self.runs()
            .iter()
            .rev()
            .filter(|r| r.parent == parent)
            .map(|r| r.snapshot())
            .collect()
    }

    /// Is a run of this session at work?
    pub fn running(&self, parent: &str) -> bool {
        self.runs().iter().any(|r| r.parent == parent && !r.over())
    }

    /// Stops a run: the agents at work end, the others never start, what is done is delivered.
    pub fn stop(&self, parent: &str, id: &str) -> bool {
        match self.find(parent, id).filter(|r| !r.over()) {
            Some(r) => {
                r.stop.cancel();
                true
            }
            None => false,
        }
    }

    /// Pauses a run (the agents at work finish, no other starts), or resumes it.
    pub fn pause(&self, parent: &str, id: &str, on: bool) -> bool {
        match self.find(parent, id).filter(|r| !r.over()) {
            Some(r) => {
                r.paused.send_replace(on);
                self.publish(&r);
                true
            }
            None => false,
        }
    }

    fn publish(&self, run: &Run) {
        // What its agents are doing right now.
        let live = self.registry.list(&run.parent);
        {
            let mut s = run.state();
            for a in s.phases.iter_mut().flat_map(|p| p.agents.iter_mut()) {
                if a.status == AgentStatus::Running {
                    if let Some(i) = live.iter().find(|i| Some(&i.id.0) == a.id.as_ref()) {
                        a.tools = i.tool_count;
                        a.last_tool.clone_from(&i.last_tool);
                    }
                }
            }
        }
        if let Some(sink) = self.registry.sink() {
            sink.fan_out_update(&run.parent, &run.snapshot());
        }
    }

    /// Starts a run in the background; its report goes to `parent` when it is over.
    fn start(
        self: &Arc<Self>,
        parent: &str,
        plan: Plan,
        confirmed: bool,
    ) -> Result<String, String> {
        if self.registry.stopping() {
            return Err("subagents are unavailable right now".into());
        }
        let mut runs = self.runs();
        if runs.iter().any(|r| r.parent == parent && !r.over()) {
            return Err(
                "a run is already at work in this session: wait for its report, or stop it".into(),
            );
        }
        let run = Arc::new(Run {
            id: format!("fan_{}", random_hex(4)),
            parent: parent.to_owned(),
            title: plan.title.clone(),
            started_at: crate::clock::now_secs_f64(),
            started: Instant::now(),
            stop: CancellationToken::new(),
            paused: watch::Sender::new(false),
            state: Mutex::new(RunState {
                status: RunStatus::Running,
                seconds: None,
                phases: plan
                    .phases
                    .iter()
                    .map(|p| PhaseState {
                        name: p.name.clone(),
                        agents: Vec::new(),
                    })
                    .collect(),
                input_tokens: 0,
                output_tokens: 0,
                notes: Vec::new(),
            }),
        });
        if runs.len() >= KEPT_RUNS {
            if let Some(i) = runs.iter().position(|r| r.over()) {
                runs.remove(i);
            }
        }
        runs.push_back(run.clone());
        drop(runs);
        let ticket = self.registry.open_delivery(parent);
        let id = run.id.clone();
        let me = self.clone();
        tokio::spawn(async move {
            // An interrupt of the session stops the run too.
            let linked = {
                let (stop, cancel) = (run.stop.clone(), ticket.cancel.clone());
                tokio::spawn(async move {
                    cancel.cancelled().await;
                    stop.cancel();
                })
            };
            let ticker = {
                let (me, run) = (me.clone(), run.clone());
                tokio::spawn(async move {
                    loop {
                        me.publish(&run);
                        tokio::time::sleep(TICK).await;
                    }
                })
            };
            let outputs = me.play(&run, &plan, confirmed).await;
            ticker.abort();
            linked.abort();
            me.finish(&run, &plan, &outputs, ticket);
        });
        Ok(id)
    }

    /// Plays the phases in order; the results of each, in the order of its items.
    async fn play(
        self: &Arc<Self>,
        run: &Arc<Run>,
        plan: &Plan,
        mut confirmed: bool,
    ) -> Vec<Vec<Output>> {
        let names: Vec<String> = plan.phases.iter().map(|p| p.name.clone()).collect();
        let mut outputs: Vec<Vec<Output>> = Vec::with_capacity(plan.phases.len());
        let mut launched = 0usize;
        for (pi, phase) in plan.phases.iter().enumerate() {
            if run.stop.is_cancelled() {
                break;
            }
            let mut jobs = plan::jobs(phase, &names, &outputs);
            let room = self.settings.max_agents.saturating_sub(launched);
            if jobs.len() > room {
                run.state().notes.push(format!(
                    "Phase \"{}\": {} of its {} items were left out, a run launches at most {} agents.",
                    phase.name,
                    jobs.len() - room,
                    jobs.len(),
                    self.settings.max_agents
                ));
                jobs.truncate(room);
            }
            // A size nobody could announce at the call: asked now.
            if !confirmed && launched + jobs.len() > self.settings.confirm_above {
                let spec = large_run(&run.title, launched + jobs.len());
                if !self.registry.ask(&run.parent, &spec, &run.stop).await {
                    run.state().notes.push(format!(
                        "Phase \"{}\" ({} agents) was not approved: it did not run.",
                        phase.name,
                        jobs.len()
                    ));
                    break;
                }
                confirmed = true;
            }
            run.state().phases[pi].agents = jobs
                .iter()
                .map(|j| AgentState {
                    label: j.label.clone(),
                    status: AgentStatus::Queued,
                    id: None,
                    started: None,
                    seconds: 0.0,
                    tools: 0,
                    last_tool: None,
                    tokens: 0,
                    why: None,
                })
                .collect();
            let (first, count) = (launched, jobs.len());
            launched += count;
            let mut done: Vec<Option<Output>> = vec![None; count];
            let mut work = futures::stream::iter(jobs.into_iter().enumerate().map(|(i, job)| {
                let (me, run) = (self.clone(), run.clone());
                async move { (i, me.one(&run, pi, i, first + i, job).await) }
            }))
            .buffer_unordered(self.settings.concurrency);
            while let Some((i, out)) = work.next().await {
                done[i] = out;
            }
            outputs.push(done.into_iter().flatten().collect());
        }
        outputs
    }

    /// One agent, from its turn in the queue to its result.
    async fn one(
        self: &Arc<Self>,
        run: &Arc<Run>,
        phase: usize,
        i: usize,
        index: usize,
        job: Job,
    ) -> Option<Output> {
        let skip = |why: &str| {
            run.agent(phase, i, |a| {
                a.status = AgentStatus::Skipped;
                a.why = Some(why.to_owned());
            });
        };
        let mut paused = run.paused.subscribe();
        let turn = async {
            loop {
                if paused.wait_for(|p| !p).await.is_err() {
                    return None;
                }
                let permit = self.slots.clone().acquire_owned().await.ok()?;
                // Paused while it waited: the slot goes to another run.
                if !*paused.borrow() {
                    return Some(permit);
                }
            }
        };
        let _permit = tokio::select! {
            biased;
            _ = run.stop.cancelled() => { skip("the run was stopped"); return None; }
            p = turn => p?,
        };
        if let Some(why) = self.registry.daily_exhausted(&run.parent).await {
            let mut s = run.state();
            if !s.notes.contains(&why) {
                s.notes.push(why);
            }
            drop(s);
            skip("the day's budget is used up");
            return None;
        }
        let group = Group {
            delegation_id: run.id.clone(),
            first_index: index,
            task_count: self.settings.max_agents.max(index + 1),
            fan_out: Some(self.llm.clone()),
        };
        let launched = self
            .registry
            .launch(&run.parent, vec![job.task], None, group)
            .await;
        let mut l = match launched {
            Ok(l) => l,
            Err(e) => {
                skip(&e.to_string());
                return None;
            }
        };
        let id = l.ids[0].0.clone();
        run.agent(phase, i, |a| {
            a.status = AgentStatus::Running;
            a.id = Some(id.clone());
            a.started = Some(Instant::now());
        });
        let mut handle = l.handles.remove(0);
        let result = tokio::select! {
            r = &mut handle => r,
            _ = run.stop.cancelled() => {
                self.registry.interrupt(&run.parent, &id);
                handle.await
            }
        };
        let r: ChildResult = match result {
            Ok(r) => r,
            Err(_) => {
                run.agent(phase, i, |a| {
                    a.status = AgentStatus::Ended(SubagentStatus::Error);
                    a.why = Some("the subagent stopped on an internal error".to_owned());
                });
                return None;
            }
        };
        let tokens = u64::from(r.input_tokens) + u64::from(r.output_tokens);
        run.agent(phase, i, |a| {
            a.status = AgentStatus::Ended(r.status);
            a.seconds = r.duration_seconds;
            a.tokens = tokens;
            a.why = match r.status {
                SubagentStatus::Completed => r.structured_error.clone(),
                _ => Some(prefix(&r.summary, 300).to_owned()),
            };
        });
        let mut s = run.state();
        s.input_tokens += u64::from(r.input_tokens);
        s.output_tokens += u64::from(r.output_tokens);
        drop(s);
        Output::of(&job.label, &r)
    }

    fn finish(&self, run: &Run, plan: &Plan, outputs: &[Vec<Output>], ticket: DeliveryTicket) {
        let some = outputs.iter().any(|o| !o.is_empty());
        {
            let mut s = run.state();
            for a in s.phases.iter_mut().flat_map(|p| p.agents.iter_mut()) {
                if matches!(a.status, AgentStatus::Queued | AgentStatus::Running) {
                    a.status = AgentStatus::Skipped;
                }
            }
            s.seconds = Some(run.started.elapsed().as_secs_f64());
            s.status = if run.stop.is_cancelled() {
                RunStatus::Stopped
            } else if some {
                RunStatus::Completed
            } else {
                RunStatus::Failed
            };
        }
        self.publish(run);
        let stopped = run.stop.is_cancelled();
        match self.registry.sink() {
            // Interrupted with its session, or stopped before any result: nothing to tell.
            Some(sink) if !ticket.cancel.is_cancelled() && (some || !stopped) => {
                sink.fan_out_finished(run.parent.clone(), report(run, plan, outputs), ticket);
            }
            _ => self.registry.delivery_done(&run.parent, &ticket),
        }
    }
}

/// The card of a run bigger than `delegation.fan_out.confirm_above`.
fn large_run(title: &str, agents: usize) -> ApprovalSpec {
    ApprovalSpec {
        command: format!("fan_out: {agents} subagents ({title})"),
        description: format!(
            "A large fan-out: {agents} subagents, each with its own model calls. Its cost grows with their \
             number. Each risky action of an agent still asks for its own approval."
        ),
        pattern_key: "fan_out:large".to_owned(),
        allow_session: true,
        allow_permanent: false,
        tainted_by: Vec::new(),
    }
}

/// The only thing the parent reads of a run. A run that ends on a single agent (the synthesis) reports
/// what that agent wrote; otherwise the results of the last phase that has some.
fn report(run: &Run, plan: &Plan, outputs: &[Vec<Output>]) -> String {
    let s = run.state();
    let agents = || s.phases.iter().flat_map(|p| p.agents.iter());
    let done = agents()
        .filter(|a| a.status == AgentStatus::Ended(SubagentStatus::Completed))
        .count();
    let mut out = format!(
        "[Fan-out report: \"{}\", run {}, {}. {} agent(s), {done} completed, in {} s, {} tokens.]\n",
        run.title,
        run.id,
        match s.status {
            RunStatus::Stopped => "stopped by the user before the end: partial results",
            RunStatus::Failed => "no agent completed",
            _ => "completed",
        },
        agents().count(),
        s.seconds.unwrap_or_default().round(),
        s.input_tokens + s.output_tokens,
    );
    for n in &s.notes {
        out.push_str(&format!("Note: {n}\n"));
    }
    for (p, st) in plan.phases.iter().zip(&s.phases) {
        let missing: Vec<&AgentState> = st
            .agents
            .iter()
            .filter(|a| a.status != AgentStatus::Ended(SubagentStatus::Completed))
            .collect();
        if missing.is_empty() {
            continue;
        }
        out.push_str(&format!("\nMissing from the phase \"{}\":\n", p.name));
        for a in missing.iter().take(20) {
            let why = a.why.as_deref().unwrap_or("");
            out.push_str(&format!(
                "- {} ({}) {}\n",
                a.label,
                a.status.as_str(),
                cut(why, 200)
            ));
        }
        if missing.len() > 20 {
            out.push_str(&format!("- and {} more\n", missing.len() - 20));
        }
    }
    if let Some(last) = outputs.iter().rposition(|o| !o.is_empty()) {
        let results = &outputs[last];
        out.push_str(&format!(
            "\nResults of the phase \"{}\":\n",
            plan.phases[last].name
        ));
        let room = (MAX_REPORT_BYTES - out.len().min(MAX_REPORT_BYTES / 2)) / results.len();
        let mut shortened = false;
        for o in results {
            let body = match &o.structured {
                Some(v) => v.to_string(),
                None => o.text.clone(),
            };
            let kept = cut(&body, room.min(MAX_SUMMARY_BYTES));
            shortened |= kept.len() < body.len();
            out.push_str(&format!("\n--- {} ---\n{kept}\n", o.label));
        }
        if shortened {
            out.push_str(
                "\nSome results were shortened: read one in full with `fan_out` action `status` (its \
                 `subagent_id`), then `delegate_task` action `result`.\n",
            );
        }
    }
    out
}

/// `fan_out {title, phases}`: see the module doc.
pub struct FanOutTool {
    service: Arc<FanOutService>,
}

impl FanOutTool {
    pub fn new(service: Arc<FanOutService>) -> FanOutTool {
        FanOutTool { service }
    }
}

fn json_out(v: Value) -> Result<ToolOutput, String> {
    Ok(ToolOutput {
        content: v.to_string(),
        truncated: false,
    })
}

#[async_trait::async_trait]
impl Tool for FanOutTool {
    fn name(&self) -> &str {
        neo_core::fan_out::TOOL
    }

    fn schema(&self) -> Value {
        let FanOutSettings {
            concurrency,
            max_agents,
            ..
        } = self.service.settings;
        json!({
            "name": neo_core::fan_out::TOOL,
            "description": format!(
                "Spread one job over many subagents (up to {max_agents}, {concurrency} at a time) in \
                 successive phases, in the background. Intermediate results stay out of this \
                 conversation: only one final report comes back, as a new message, after you end your \
                 turn. For the same step on many items, or for independent agents that check each \
                 other. Example: phase \"find\" with items [files] and an output_schema \
                 {{type:object, properties:{{bugs:{{type:array, items:{{type:string}}}}}}, required:[bugs]}}; phase \"verify\" with \
                 items_from \"find\" (one agent per bug found); phase \"report\" without items (one \
                 agent writes the synthesis)."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "A few words naming the job, shown to the user in their language."},
                    "phases": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": plan::MAX_PHASES,
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": {"type": "string", "description": "One or two words, shown to the user in their language."},
                                "goal": {"type": "string", "description": "What each agent of the phase must do, self-contained. `{item}` is replaced by its item."},
                                "items": {"type": "array", "items": {"type": "string"}, "description": "One agent per item. Group small items (several files per agent)."},
                                "items_from": {"type": "string", "description": "Name of an earlier phase: one agent per result of it, or per element when its output_schema is a list (or an object holding one list)."},
                                "results_from": {"type": "array", "items": {"type": "string"}, "description": "For a phase without items (a single agent): the earlier phases whose results it reads. Default: the phase just before."},
                                "context": {"type": "string", "description": "What every agent of the phase must know."},
                                "output_schema": {"type": "object", "description": "Optional simple JSON schema (type, properties, required, items, enum) each agent's reply must fit."},
                                "agent": {"type": "string", "description": "Optional: a predefined agent (see `delegate_task` action `agents`)."},
                                "toolsets": {"type": "array", "items": {"type": "string", "enum": ["file", "terminal", "web", "search"]}, "description": "Optional: only these toolsets."},
                                "worktree": {"type": "boolean", "description": "Optional: each agent works in its own git worktree (a human must have enabled it). Needed when agents may write to the same files."}
                            },
                            "required": ["goal"]
                        }
                    },
                    "action": {"type": "string", "enum": ["run", "status", "stop"], "description": "run (default). status: the runs of this session. stop: end the current run and get its partial report."}
                },
                "required": []
            }
        })
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let n = plan::announced(args);
        if n > self.service.settings.confirm_above {
            return Some(large_run(args["title"].as_str().unwrap_or("no title"), n));
        }
        let trees = args["phases"]
            .as_array()
            .is_some_and(|l| l.iter().any(|p| p["worktree"] == true));
        trees.then(|| ApprovalSpec {
            command: format!("fan_out: {n} subagent(s) or more, with git worktrees"),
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
        let parent = ctx.session_id.as_str();
        match args.get("action").and_then(Value::as_str) {
            None | Some("run") => {}
            Some("status") => return json_out(json!({"runs": self.service.list(parent)})),
            Some("stop") => {
                let id = self
                    .service
                    .runs()
                    .iter()
                    .find(|r| r.parent == parent && !r.over())
                    .map(|r| r.id.clone())
                    .ok_or("no run is at work in this session")?;
                self.service.stop(parent, &id);
                return json_out(json!({"ok": true, "run_id": id}));
            }
            Some(_) => return Err("`action` must be run, status or stop".into()),
        }
        let settings = &self.service.settings;
        let plan = plan::parse(&args, settings.max_agents)?;
        let announced = plan::announced(&args);
        let phases: Vec<&str> = plan.phases.iter().map(|p| p.name.as_str()).collect();
        let body = json!({
            "status": "dispatched",
            "mode": "background",
            "title": plan.title,
            "phases": phases,
            "agents_announced": announced,
            "note": DISPATCH_NOTE,
        });
        // The card of the call (above the limit) already covered the size.
        let id = self
            .service
            .start(parent, plan, announced > settings.confirm_above)?;
        let mut body = body;
        body["run_id"] = json!(id);
        json_out(body)
    }
}
