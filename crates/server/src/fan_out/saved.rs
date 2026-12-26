//! What a run leaves in the database while it works, and how the next server takes it back.
//!
//! The run itself is saved when a phase opens and when its switches change; an agent, when it starts and when it
//! ends, with its result. Only `neo-server` saves ([`FanOutService::resume`] turns it on): the terminal, which may
//! share the same database, keeps its runs to itself.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use neo_store::{FanOutAgentRow, FanOutRow, SessionId};
use serde::{Deserialize, Serialize};

use super::plan::{Output, Plan};
use super::{
    AgentState, AgentStatus, FanOutService, PhaseState, Run, RunState, RunStatus, SubagentStatus,
};
use crate::governance::Governance;
use crate::log::Logger;

/// Restarts in a row without a single agent done: past it the run waits for a person. An agent that brings the
/// server down must not be started over for ever.
const MAX_RESTARTS: u32 = 3;
/// A run cut longer ago than this waits for a person: its work may no longer be wanted.
const MAX_AGE_MS: i64 = 24 * 3600 * 1000;

fn now_ms() -> i64 {
    (crate::clock::now_secs_f64() * 1000.0) as i64
}

#[derive(Serialize, Deserialize)]
struct SavedRun {
    plan: Plan,
    started_at: f64,
    /// Seconds of work when it was saved, and when that was (milliseconds).
    seconds: f64,
    saved_at: i64,
    confirmed: bool,
    paused: bool,
    stopped: bool,
    notes: Vec<String>,
    restarts: u32,
    restarted: bool,
    /// Its final status, once only the report is left to deliver.
    over: Option<RunStatus>,
}

#[derive(Serialize, Deserialize)]
struct SavedAgent {
    label: String,
    status: String,
    id: Option<String>,
    seconds: f64,
    tools: usize,
    input_tokens: u64,
    output_tokens: u64,
    why: Option<String>,
    output: Option<Output>,
}

fn saved_agent(a: &AgentState) -> SavedAgent {
    SavedAgent {
        label: a.label.clone(),
        status: a.status.as_str().to_owned(),
        id: a.id.clone(),
        seconds: a.seconds,
        tools: a.tools,
        input_tokens: a.input_tokens,
        output_tokens: a.output_tokens,
        why: a.why.clone(),
        output: a.output.clone(),
    }
}

fn agent_state(s: SavedAgent) -> AgentState {
    let status = match s.status.as_str() {
        "queued" => AgentStatus::Queued,
        "skipped" => AgentStatus::Skipped,
        other => match SubagentStatus::parse(other) {
            Some(SubagentStatus::Running) | None => AgentStatus::Queued,
            Some(ended) => AgentStatus::Ended(ended),
        },
    };
    AgentState {
        label: s.label,
        status,
        id: s.id,
        started: None,
        seconds: s.seconds,
        tools: s.tools,
        last_tool: None,
        input_tokens: s.input_tokens,
        output_tokens: s.output_tokens,
        why: s.why,
        output: s.output,
    }
}

/// The run of a row, and whether it had finished. `None`: written by a version that says it otherwise.
fn restore(row: &FanOutRow) -> Option<(Run, bool)> {
    let s: SavedRun = serde_json::from_str(&row.state).ok()?;
    let mut phases: Vec<PhaseState> = s
        .plan
        .phases
        .iter()
        .map(|p| PhaseState {
            name: p.name.clone(),
            agents: Vec::new(),
        })
        .collect();
    for a in &row.agents {
        let agents = &mut phases.get_mut(usize::try_from(a.phase).ok()?)?.agents;
        // In order and without a hole: their rank is their item's.
        if usize::try_from(a.idx).ok()? != agents.len() {
            return None;
        }
        let mut agent = agent_state(serde_json::from_str(&a.state).ok()?);
        if s.over.is_some() && agent.status == AgentStatus::Queued {
            agent.status = AgentStatus::Skipped;
        }
        agents.push(agent);
    }
    let worked = s.seconds + (row.updated_at - s.saved_at).max(0) as f64 / 1000.0;
    let run = Run {
        id: row.id.clone(),
        parent: row.session.0.clone(),
        started_at: s.started_at,
        started: Instant::now(),
        worked_before: worked,
        stop: Default::default(),
        paused: tokio::sync::watch::Sender::new(s.paused),
        saving: Default::default(),
        state: std::sync::Mutex::new(RunState {
            status: s.over.unwrap_or(RunStatus::Running),
            seconds: s.over.map(|_| s.seconds),
            phases,
            notes: s.notes,
            confirmed: s.confirmed,
            restarts: s.restarts,
            restarted: s.restarted,
            held: None,
        }),
        plan: s.plan,
    };
    if s.stopped {
        run.stop.cancel();
    }
    Some((run, s.over.is_some()))
}

impl FanOutService {
    /// Where this service saves its runs; `None` when it does not.
    fn saves(&self) -> Option<&neo_store::Store> {
        self.durable
            .load(Ordering::SeqCst)
            .then(|| self.registry.store())
            .flatten()
    }

    /// Saves the run without its agents. A write that fails only costs what a restart would have kept.
    pub(super) async fn save(&self, run: &Run) {
        let Some(store) = self.saves() else { return };
        // One at a time, each reading the run as it is then: the last write is the latest state.
        let gone = run.saving.lock().await;
        if *gone {
            return;
        }
        let saved = {
            let s = run.state();
            SavedRun {
                plan: run.plan.clone(),
                started_at: run.started_at,
                seconds: s.seconds.unwrap_or_else(|| run.elapsed()),
                saved_at: now_ms(),
                confirmed: s.confirmed,
                paused: *run.paused.borrow(),
                stopped: run.stop.is_cancelled(),
                notes: s.notes.clone(),
                restarts: s.restarts,
                restarted: s.restarted,
                over: (s.status != RunStatus::Running).then_some(s.status),
            }
        };
        if let Ok(state) = serde_json::to_string(&saved) {
            let _ = store
                .fan_out_save(&run.id, &SessionId(run.parent.clone()), state)
                .await;
        }
    }

    /// Saves agents of one phase, as they are now (`only`: one of them).
    pub(super) async fn save_agents(&self, run: &Run, phase: usize, only: Option<usize>) {
        let Some(store) = self.saves() else { return };
        let rows: Vec<FanOutAgentRow> = {
            let s = run.state();
            s.phases[phase]
                .agents
                .iter()
                .enumerate()
                .filter(|(i, _)| only.is_none_or(|o| o == *i))
                .filter_map(|(i, a)| {
                    Some(FanOutAgentRow {
                        phase: phase as i64,
                        idx: i as i64,
                        state: serde_json::to_string(&saved_agent(a)).ok()?,
                    })
                })
                .collect()
        };
        let _ = store.fan_out_save_agents(&run.id, rows).await;
    }

    /// The report of a run was delivered, or nobody waits for it.
    pub(crate) async fn forget(&self, id: &str) {
        let Some(store) = self.saves() else { return };
        let run = self.runs().iter().find(|r| r.id == id).cloned();
        let _turn = match &run {
            // A write still on its way must not bring it back.
            Some(run) => {
                let mut gone = run.saving.lock().await;
                *gone = true;
                Some(gone)
            }
            None => None,
        };
        let _ = store.fan_out_delete(id).await;
    }

    /// From now on the runs outlive the process; those a previous one left go on where they were. Once, when the
    /// server starts, and by the server only (see the module doc).
    pub async fn resume(self: &Arc<Self>, governance: &Governance, log: &Logger) {
        if self.durable.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(store) = self.registry.store() else {
            return;
        };
        let rows = match store.fan_out_unfinished().await {
            Ok(rows) => rows,
            Err(_) => {
                log.warn("fan-out: the unfinished runs could not be read, they were not resumed");
                return;
            }
        };
        for row in rows {
            let Some((run, over)) = restore(&row) else {
                log.warn(&format!(
                    "fan-out: run {} could not be read, dropped",
                    row.id
                ));
                self.forget(&row.id).await;
                continue;
            };
            let run = Arc::new(run);
            let owner_out = match store.session_owner(&row.session).await {
                Ok(Some(owner)) => !governance.may_enter(&owner).await,
                Ok(None) => false,
                Err(_) => true,
            };
            if over && owner_out {
                // Its report is a model call: kept until the account is open again.
                continue;
            }
            if !over {
                let old = now_ms() - row.updated_at > MAX_AGE_MS;
                let mut s = run.state();
                s.restarted = true;
                s.restarts += 1;
                let why = if owner_out {
                    Some("the account it belongs to is closed")
                } else if s.restarts > MAX_RESTARTS {
                    // Resumed by a person, it gets as many tries again.
                    s.restarts = 0;
                    Some("the server restarted several times without any agent finishing")
                } else if old {
                    Some("the server was stopped for more than a day")
                } else {
                    None
                };
                if let Some(why) = why {
                    s.held = Some(format!("Paused: {why}. Resume it to go on."));
                    drop(s);
                    run.paused.send_replace(true);
                }
            }
            log.info(&format!(
                "fan-out: run {} {}",
                run.id,
                match (over, *run.paused.borrow()) {
                    (true, _) => "is over, its report is delivered now",
                    (_, true) => "is back, paused",
                    _ => "goes on after the restart",
                }
            ));
            self.save(&run).await;
            if self.remember(run.clone()) {
                self.work(run);
            }
        }
    }
}
