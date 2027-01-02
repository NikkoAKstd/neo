//! The fan-out: one `fan_out` call spreads a job over many sub-agents, and only the final report comes
//! back to the conversation (see [`neo_core::fan_out`] for who may use it, `plan` for what it asks).
//!
//! A run is a list of phases played one after the other. A phase launches one agent per item, at most
//! `delegation.fan_out.concurrency` at once for the whole server; an agent is an ordinary child of the
//! [`SubagentRegistry`] (same tools, same cards on the parent session, same time limit). An agent that
//! fails counts as absent: the run goes on without it and says so.
//!
//! A run of the server outlives it (see `saved`): the next one takes it back, the agents that were at work
//! go on from their own history, and what was done is not paid twice. `session.interrupt` stops a run and
//! nothing is delivered; [`FanOutService::stop`] stops it and delivers what was done.

mod plan;
mod saved;

use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::StreamExt;
use neo_core::trace::{ActiveSpan, SpanKind, SpanStatus, TraceScope};
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::config::FanOutSettings;
use serde_json::{json, Value};
use tokio::sync::{watch, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::subagents::{
    cut, prefix, random_hex, ChildResult, DeliveryTicket, Group, SubagentRegistry, SubagentStatus,
    MAX_CONTEXT_BYTES, MAX_SUMMARY_BYTES,
};
use crate::tracing::{Why, STOPPING};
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

/// What an agent cut by a restart is told, after its own history.
const GO_ON: &str = "The server restarted while you were working: everything above is what you had \
already done. Go on from there and do not redo it. A call without a result may or may not have taken \
effect: check before doing it again. End with your final reply, in the format asked at the beginning.";
/// The same for an agent whose history is gone: it starts over.
const START_OVER: &str =
    "An earlier attempt at this task was cut by a restart of the server: part of \
it may already be done. Check before changing anything.";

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
    input_tokens: u64,
    output_tokens: u64,
    /// Why it did not complete.
    why: Option<String>,
    /// What it found, for the later phases and the report; dropped once the run is reported.
    output: Option<Output>,
}

struct PhaseState {
    name: String,
    agents: Vec<AgentState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    /// What the report must say besides the results (a limit reached, items left out).
    notes: Vec<String>,
    /// Its size was approved.
    confirmed: bool,
    /// Restarts of the server since an agent last finished.
    restarts: u32,
    /// The server restarted at least once during the run.
    restarted: bool,
    /// Why it came back paused, until a person resumes it.
    held: Option<String>,
}

impl RunState {
    /// Tokens read and written by the agents.
    fn tokens(&self) -> (u64, u64) {
        self.phases
            .iter()
            .flat_map(|p| p.agents.iter())
            .fold((0, 0), |(i, o), a| {
                (i + a.input_tokens, o + a.output_tokens)
            })
    }

    /// The results of each phase, in the order of its items; empty for one that did not run.
    fn outputs(&self) -> Vec<Vec<Output>> {
        self.phases
            .iter()
            .map(|p| p.agents.iter().filter_map(|a| a.output.clone()).collect())
            .collect()
    }
}

struct Run {
    id: String,
    parent: String,
    plan: Plan,
    started_at: f64,
    started: Instant,
    /// Seconds it had worked under the previous servers.
    worked_before: f64,
    /// `stop`: nothing new starts and the running agents end; what is done is still delivered.
    stop: CancellationToken,
    paused: watch::Sender<bool>,
    /// Held while the run is written to the database (see `saved`); `true` once it left it.
    saving: tokio::sync::Mutex<bool>,
    state: Mutex<RunState>,
}

impl Run {
    fn state(&self) -> MutexGuard<'_, RunState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Seconds since it started, without those when no server was up.
    fn elapsed(&self) -> f64 {
        self.worked_before + self.started.elapsed().as_secs_f64()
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
                            "tokens": a.input_tokens + a.output_tokens,
                            "why": a.why,
                        })
                    })
                    .collect();
                json!({"name": p.name, "agents": agents})
            })
            .collect();
        let (input_tokens, output_tokens) = s.tokens();
        let notes: Vec<&String> = s.notes.iter().chain(&s.held).collect();
        json!({
            "run_id": self.id,
            "title": self.plan.title,
            "status": match s.status {
                RunStatus::Running if *self.paused.borrow() => "paused",
                RunStatus::Running => "running",
                RunStatus::Completed => "completed",
                RunStatus::Stopped => "stopped",
                RunStatus::Failed => "failed",
            },
            "started_at": self.started_at,
            "seconds": s.seconds.unwrap_or_else(|| self.elapsed()).round(),
            "phases": phases,
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "notes": notes,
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
    /// The runs are saved, for the next server to go on (see `saved`).
    durable: AtomicBool,
}

impl FanOutService {
    pub fn new(registry: Arc<SubagentRegistry>, settings: FanOutSettings) -> FanOutService {
        FanOutService {
            slots: Arc::new(Semaphore::new(settings.concurrency)),
            llm: Arc::new(Semaphore::new(settings.concurrency)),
            registry,
            settings,
            runs: Mutex::default(),
            durable: AtomicBool::new(false),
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

    /// The sessions that have a run at work.
    pub fn parents_at_work(&self) -> Vec<String> {
        self.runs()
            .iter()
            .filter(|r| !r.over())
            .map(|r| r.parent.clone())
            .collect()
    }

    /// Pauses every run of a session, saying why.
    pub fn hold(self: &Arc<Self>, parent: &str, why: &str) {
        let runs: Vec<Arc<Run>> = self
            .runs()
            .iter()
            .filter(|r| r.parent == parent && !r.over())
            .cloned()
            .collect();
        for r in runs {
            r.state().held = Some(why.to_owned());
            r.paused.send_replace(true);
            self.publish(&r);
            self.save_soon(r);
        }
    }

    /// Stops a run: the agents at work end, the others never start, what is done is delivered.
    pub fn stop(self: &Arc<Self>, parent: &str, id: &str) -> bool {
        match self.find(parent, id).filter(|r| !r.over()) {
            Some(r) => {
                r.stop.cancel();
                self.save_soon(r);
                true
            }
            None => false,
        }
    }

    /// Pauses a run (the agents at work finish, no other starts), or resumes it.
    pub fn pause(self: &Arc<Self>, parent: &str, id: &str, on: bool) -> bool {
        match self.find(parent, id).filter(|r| !r.over()) {
            Some(r) => {
                r.state().held = None;
                r.paused.send_replace(on);
                self.publish(&r);
                self.save_soon(r);
                true
            }
            None => false,
        }
    }

    fn save_soon(self: &Arc<Self>, run: Arc<Run>) {
        let me = self.clone();
        tokio::spawn(async move {
            // Over meanwhile: `finish` has the last word.
            if !run.over() {
                me.save(&run).await;
            }
        });
    }

    /// The server is stopping, and not the run: the next one takes it from here. What ends now ends
    /// because of that, and is not written down.
    fn cut(&self, run: &Run) -> bool {
        self.registry.stopping() && !run.stop.is_cancelled()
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
        let run = Arc::new(Run {
            id: format!("fan_{}", random_hex(4)),
            parent: parent.to_owned(),
            started_at: crate::clock::now_secs_f64(),
            started: Instant::now(),
            worked_before: 0.0,
            stop: CancellationToken::new(),
            paused: watch::Sender::new(false),
            saving: tokio::sync::Mutex::default(),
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
                notes: Vec::new(),
                confirmed,
                restarts: 0,
                restarted: false,
                held: None,
            }),
            plan,
        });
        let id = run.id.clone();
        if !self.remember(run.clone()) {
            return Err(
                "a run is already at work in this session: wait for its report, or stop it".into(),
            );
        }
        self.work(run);
        Ok(id)
    }

    /// Adds a run to the list. `false`: its session already has one at work.
    fn remember(&self, run: Arc<Run>) -> bool {
        let mut runs = self.runs();
        if runs.iter().any(|r| r.parent == run.parent && !r.over()) {
            return false;
        }
        if runs.len() >= KEPT_RUNS {
            if let Some(i) = runs.iter().position(|r| r.over()) {
                runs.remove(i);
            }
        }
        runs.push_back(run);
        true
    }

    /// Works on a run in the background until its report is on its way.
    fn work(self: &Arc<Self>, run: Arc<Run>) {
        let ticket = self.registry.open_delivery(&run.parent);
        let me = self.clone();
        // Its agents are traced under it, and it under the call that started it.
        let under = neo_core::trace::current();
        tokio::spawn(async move {
            // Taken back with only its report left to deliver.
            if run.over() {
                if !me.report(&run, ticket) {
                    me.forget(&run.id).await;
                }
                return;
            }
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
            me.save(&run).await;
            let mut span = me.span(&run, under).await;
            let trace = span.as_ref().map(ActiveSpan::scope);
            neo_core::trace::within(trace, me.play(&run)).await;
            ticker.abort();
            linked.abort();
            if me.cut(&run) {
                if let Some(s) = &mut span {
                    s.set("neo.outcome", STOPPING);
                }
                return me.registry.delivery_done(&run.parent, &ticket);
            }
            me.finish(&run, ticket, span).await;
        });
    }

    /// The span of a run that starts or goes on after a restart.
    async fn span(&self, run: &Run, under: Option<TraceScope>) -> Option<ActiveSpan> {
        let restarted = run.state().restarted;
        let why = match restarted {
            true => Why::after("resume", &run.id).since((run.started_at * 1000.0) as i64),
            false => Why::of("delegate"),
        };
        let (kind, name) = (SpanKind::FanOut, neo_core::fan_out::NAME);
        self.registry
            .tracing()?
            .begin_work(kind, name, &run.parent, &run.id, &why, under)
            .await
    }

    /// Plays the phases in order. A phase already open when the run was taken back keeps its agents: only
    /// those that had not ended work.
    async fn play(self: &Arc<Self>, run: &Arc<Run>) {
        let plan = &run.plan;
        let names: Vec<String> = plan.phases.iter().map(|p| p.name.clone()).collect();
        let mut launched = 0usize;
        for (pi, phase) in plan.phases.iter().enumerate() {
            if run.stop.is_cancelled() || self.cut(run) {
                break;
            }
            let outputs = run.state().outputs();
            let mut jobs = plan::jobs(phase, &names, &outputs);
            let open = run.state().phases[pi].agents.len();
            if open > 0 {
                jobs.truncate(open);
            } else if !self.open_phase(run, pi, &mut jobs, launched).await {
                break;
            }
            let (first, count) = (launched, jobs.len());
            launched += count;
            let todo: Vec<(usize, Job)> = {
                let s = run.state();
                jobs.into_iter()
                    .enumerate()
                    .filter(|(i, _)| s.phases[pi].agents[*i].status == AgentStatus::Queued)
                    .collect()
            };
            let mut work = futures::stream::iter(todo.into_iter().map(|(i, job)| {
                let (me, run) = (self.clone(), run.clone());
                async move {
                    me.one(&run, pi, i, first + i, job).await;
                    if !me.cut(&run) {
                        me.save_agents(&run, pi, Some(i)).await;
                    }
                }
            }))
            .buffer_unordered(self.settings.concurrency);
            while work.next().await.is_some() {}
        }
    }

    /// Lists the agents of a phase that starts, within the limits. `false`: its size was refused.
    async fn open_phase(&self, run: &Run, pi: usize, jobs: &mut Vec<Job>, launched: usize) -> bool {
        let name = &run.plan.phases[pi].name;
        let room = self.settings.max_agents.saturating_sub(launched);
        let mut left_out = None;
        if jobs.len() > room {
            left_out = Some(format!(
                "Phase \"{name}\": {} of its {} items were left out, a run launches at most {} agents.",
                jobs.len() - room,
                jobs.len(),
                self.settings.max_agents
            ));
            jobs.truncate(room);
        }
        // A size nobody could announce at the call: asked now.
        let confirmed = run.state().confirmed;
        if !confirmed && launched + jobs.len() > self.settings.confirm_above {
            let spec = large_run(&run.plan.title, launched + jobs.len());
            let agreed = self.registry.ask(&run.parent, &spec, &run.stop).await;
            // The card left with the server: the next one asks again.
            if self.cut(run) {
                return false;
            }
            let mut s = run.state();
            if !agreed {
                s.notes.extend(left_out);
                s.notes.push(format!(
                    "Phase \"{name}\" ({} agents) was not approved: it did not run.",
                    jobs.len()
                ));
                return false;
            }
            s.confirmed = true;
        }
        {
            let mut s = run.state();
            s.notes.extend(left_out);
            s.phases[pi].agents = jobs
                .iter()
                .map(|j| AgentState {
                    label: j.label.clone(),
                    status: AgentStatus::Queued,
                    id: None,
                    started: None,
                    seconds: 0.0,
                    tools: 0,
                    last_tool: None,
                    input_tokens: 0,
                    output_tokens: 0,
                    why: None,
                    output: None,
                })
                .collect();
        }
        // The agents first: a phase known without them would be opened, and announced, twice.
        self.save_agents(run, pi, None).await;
        self.save(run).await;
        true
    }

    /// One agent, from its turn in the queue to its result.
    async fn one(
        self: &Arc<Self>,
        run: &Arc<Run>,
        phase: usize,
        i: usize,
        index: usize,
        mut job: Job,
    ) {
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
            _ = run.stop.cancelled() => return skip("the run was stopped"),
            p = turn => match p {
                Some(p) => p,
                None => return,
            },
        };
        // Its id before the restart: it had started.
        let earlier = run.state().phases[phase].agents[i].id.clone();
        let follows = earlier.clone();
        let mut resume = None;
        if let Some(id) = earlier {
            if self.already_done(run, phase, i, &id, &job).await {
                return;
            }
            // The worktree of an agent does not come back: its history would name a folder that is gone.
            if !job.task.worktree {
                resume = self
                    .registry
                    .resumable(&id)
                    .await
                    .map(|(_, prior)| prior)
                    // Cut before its first answer: nothing to go on from.
                    .filter(|prior| prior.iter().any(|m| m.role == "assistant"))
                    .map(|prior| (prior, GO_ON.to_owned()));
            }
            if resume.is_none() {
                let context = job.task.context.take().unwrap_or_default();
                let context = format!("{START_OVER}\n\n{context}");
                job.task.context = Some(cut(context.trim_end(), MAX_CONTEXT_BYTES).to_owned());
            }
        }
        if let Some(why) = self.registry.daily_exhausted(&run.parent).await {
            let mut s = run.state();
            if !s.notes.contains(&why) {
                s.notes.push(why);
            }
            drop(s);
            return skip("the day's budget is used up");
        }
        let group = Group {
            delegation_id: run.id.clone(),
            first_index: index,
            task_count: self.settings.max_agents.max(index + 1),
            fan_out: Some(self.llm.clone()),
            max_rounds: None,
            timeout: None,
            budget: None,
            follows,
        };
        let launched = self
            .registry
            .launch(&run.parent, vec![job.task], resume, group)
            .await;
        let mut l = match launched {
            Ok(l) => l,
            Err(e) => return skip(&e.to_string()),
        };
        let id = l.ids[0].0.clone();
        run.agent(phase, i, |a| {
            a.status = AgentStatus::Running;
            a.id = Some(id.clone());
            a.started = Some(Instant::now());
        });
        self.save_agents(run, phase, Some(i)).await;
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
                return run.agent(phase, i, |a| {
                    a.status = AgentStatus::Ended(SubagentStatus::Error);
                    a.why = Some("the subagent stopped on an internal error".to_owned());
                });
            }
        };
        let done = r.status == SubagentStatus::Completed;
        // What it spent counts, even when the next server takes it back.
        run.agent(phase, i, |a| {
            a.seconds += r.duration_seconds;
            a.input_tokens += u64::from(r.input_tokens);
            a.output_tokens += u64::from(r.output_tokens);
            if done || !self.cut(run) {
                a.status = AgentStatus::Ended(r.status);
                a.why = match r.status {
                    SubagentStatus::Completed => r.structured_error.clone(),
                    _ => Some(prefix(&r.summary, 300).to_owned()),
                };
                a.output = Output::of(&job.label, &r);
            }
        });
        if self.cut(run) {
            return self.save_agents(run, phase, Some(i)).await;
        }
        let moved = done && std::mem::take(&mut run.state().restarts) > 0;
        if moved {
            self.save(run).await;
        }
    }

    /// The agent had completed when the server went down, before its run could write it: its result is in
    /// its own task.
    async fn already_done(&self, run: &Run, phase: usize, i: usize, id: &str, job: &Job) -> bool {
        let Some(t) = self
            .registry
            .task(&run.parent, id)
            .await
            .filter(|t| t.status == SubagentStatus::Completed.as_str())
        else {
            return false;
        };
        run.agent(phase, i, |a| {
            a.status = AgentStatus::Ended(SubagentStatus::Completed);
            a.tools = usize::try_from(t.tool_count).unwrap_or_default();
            a.why = t.structured_error;
            a.output = Some(Output {
                label: job.label.clone(),
                text: t.summary,
                structured: t.structured.and_then(|s| serde_json::from_str(&s).ok()),
            });
        });
        true
    }

    async fn finish(&self, run: &Run, ticket: DeliveryTicket, span: Option<ActiveSpan>) {
        {
            let mut s = run.state();
            let some = s.outputs().iter().any(|o| !o.is_empty());
            for a in s.phases.iter_mut().flat_map(|p| p.agents.iter_mut()) {
                if matches!(a.status, AgentStatus::Queued | AgentStatus::Running) {
                    a.status = AgentStatus::Skipped;
                }
            }
            s.seconds = Some(run.elapsed());
            s.held = None;
            s.status = if run.stop.is_cancelled() {
                RunStatus::Stopped
            } else if some {
                RunStatus::Completed
            } else {
                RunStatus::Failed
            };
        }
        if let Some(mut span) = span {
            let (outcome, status) = match run.state().status {
                RunStatus::Completed => ("completed", SpanStatus::Ok),
                RunStatus::Stopped => ("stopped", SpanStatus::Cancelled),
                _ => ("failed", SpanStatus::Error),
            };
            span.set("neo.outcome", outcome);
            span.end(status);
        }
        self.publish(run);
        self.save(run).await;
        if !self.report(run, ticket) {
            self.forget(&run.id).await;
        }
    }

    /// Hands the report of a finished run to its session. `false`: nobody waits for one.
    fn report(&self, run: &Run, ticket: DeliveryTicket) -> bool {
        let mut s = run.state();
        let outputs = s.outputs();
        let text = report(run, &s, &outputs);
        for a in s.phases.iter_mut().flat_map(|p| p.agents.iter_mut()) {
            a.output = None;
        }
        let stopped = s.status == RunStatus::Stopped;
        drop(s);
        let some = outputs.iter().any(|o| !o.is_empty());
        match self.registry.sink() {
            // Interrupted with its session, or stopped before any result: nothing to tell.
            Some(sink) if !ticket.cancel.is_cancelled() && (some || !stopped) => {
                sink.fan_out_finished(run.parent.clone(), run.id.clone(), text, ticket);
                true
            }
            _ => {
                self.registry.delivery_done(&run.parent, &ticket);
                false
            }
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
fn report(run: &Run, s: &RunState, outputs: &[Vec<Output>]) -> String {
    let plan = &run.plan;
    let (input_tokens, output_tokens) = s.tokens();
    let agents = || s.phases.iter().flat_map(|p| p.agents.iter());
    let done = agents()
        .filter(|a| a.status == AgentStatus::Ended(SubagentStatus::Completed))
        .count();
    let mut out = format!(
        "[Fan-out report: \"{}\", run {}, {}. {} agent(s), {done} completed, in {} s, {} tokens.]\n",
        plan.title,
        run.id,
        match s.status {
            RunStatus::Stopped => "stopped by the user before the end: partial results",
            RunStatus::Failed => "no agent completed",
            _ => "completed",
        },
        agents().count(),
        s.seconds.unwrap_or_default().round(),
        input_tokens + output_tokens,
    );
    if s.restarted {
        out.push_str(
            "Note: the server restarted during this run. The agents it cut went on from their own history.\n",
        );
    }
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
    store: neo_store::Store,
    config: Arc<neo_store::config::Config>,
}

impl FanOutTool {
    pub fn new(
        service: Arc<FanOutService>,
        store: neo_store::Store,
        config: Arc<neo_store::config::Config>,
    ) -> FanOutTool {
        FanOutTool {
            service,
            store,
            config,
        }
    }

    /// Refuses a start for the owner of a conversation who may not (`enterprise.workflow_access`).
    async fn may_start(&self, session: &str) -> Result<(), String> {
        let owner = self
            .store
            .session_owner(&neo_store::SessionId(session.to_owned()))
            .await
            .map_err(|e| e.to_string())?;
        if crate::governance::may_orchestrate(&self.store, &self.config, owner.as_deref()).await {
            Ok(())
        } else {
            Err(crate::governance::WORKFLOWS_CLOSED.into())
        }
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
        self.may_start(parent).await?;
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
