//! `neo sessions runs|reconcile|resume|abandon`: the turns that were cut short, and going on with
//! them (see `docs/runs.md`). Same rules as on the server: nothing runs again by itself.

use std::sync::Arc;

use neo_server::log::Logger;
use neo_server::runs::{RunContext, Runs};
use neo_store::{RunRecord, RunStatus, SessionRecord, StepRecord, StepStatus, Store};
use tokio_util::sync::CancellationToken;

use crate::chat::{Chat, ChatOpts};
use crate::engine::Engine;
use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::{cli_err, CliError, Result};

/// Runs `neo sessions runs` shows.
const SHOWN: u32 = 10;

/// The journal of `store`, able to tell a turn of a `neo` process that is gone from one going on.
pub fn journal(store: &Store, data_dir: &std::path::Path) -> Arc<Runs> {
    let runs = Runs::new(store.clone(), Logger::stderr());
    runs.in_folder(data_dir);
    runs
}

fn waits(run: &RunRecord) -> bool {
    run.resumable
        && matches!(
            run.status,
            RunStatus::Interrupted | RunStatus::NeedsReconciliation
        )
}

async fn last(runs: &Runs, session: &str) -> Result<Option<(RunRecord, Vec<StepRecord>)>> {
    runs.recover_gone(Some(session)).await;
    Ok(runs.list(session, 1).await.map_err(cli_err)?.pop())
}

/// The line that tells a person who reopens a conversation that its last turn was cut off.
pub async fn notice(runs: &Runs, session: &str) -> Option<String> {
    let (run, _) = last(runs, session).await.ok()??;
    waits(&run).then(|| {
        format!(
            "The last turn of this conversation was cut off: `neo sessions runs {}` says what is \
             known of it.",
            short(session)
        )
    })
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn said(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Pending => "waiting",
        StepStatus::Dispatched => "running",
        StepStatus::Succeeded => "succeeded",
        StepStatus::Failed => "failed",
        StepStatus::NotRun => "not run",
        StepStatus::Interrupted => "cut short (only reads)",
        StepStatus::UnknownOutcome => "UNKNOWN OUTCOME",
        StepStatus::ReconciledDone => "you said: it happened",
        StepStatus::ReconciledNotDone => "you said: it did not happen",
    }
}

pub async fn list(runs: &Runs, session: &SessionRecord, out: &Sink) -> Result<u8> {
    let id = &session.id.0;
    runs.recover_gone(Some(id)).await;
    let all = runs.list(id, SHOWN).await.map_err(cli_err)?;
    if all.is_empty() {
        put(out, "no turn recorded for this conversation\n");
        return Ok(0);
    }
    // Oldest first: the last line read is the one that matters.
    for (run, steps) in all.iter().rev() {
        let model = serde_json::from_str::<RunContext>(&run.context)
            .unwrap_or_default()
            .model;
        put(
            out,
            &format!(
                "{}  {}  {}  {model}\n",
                short(&run.id),
                crate::util::fmt_ms(run.created_at),
                run.status.as_str().replace('_', " "),
            ),
        );
        for s in steps {
            let note = s
                .note
                .as_ref()
                .map_or(String::new(), |n| format!("  ({n})"));
            put(
                out,
                &format!("  {:>3}  {:<24} {}{note}\n", s.seq, s.tool, said(s.status)),
            );
        }
    }
    let Some((run, steps)) = all.first().filter(|(r, _)| waits(r)) else {
        return Ok(0);
    };
    let s = short(id);
    for step in steps
        .iter()
        .filter(|c| c.status == StepStatus::UnknownOutcome)
    {
        put(
            out,
            &format!(
                "\nCheck whether call {n} ({tool}) took effect, then:\n  neo sessions reconcile {s} {n} --done\n  neo sessions reconcile {s} {n} --not-done\n",
                n = step.seq,
                tool = step.tool,
            ),
        );
    }
    if run.status == RunStatus::Interrupted {
        put(
            out,
            &format!("\nGo on: neo sessions resume {s}\nGive up: neo sessions abandon {s}\n"),
        );
    }
    Ok(0)
}

async fn waiting(runs: &Runs, session: &str) -> Result<(RunRecord, Vec<StepRecord>)> {
    last(runs, session)
        .await?
        .ok_or_else(|| CliError("no turn recorded for this conversation".into()))
}

pub async fn reconcile(
    runs: &Runs,
    session: &SessionRecord,
    step: i64,
    happened: bool,
    note: Option<String>,
    out: &Sink,
) -> Result<u8> {
    let id = &session.id.0;
    let (run, _) = waiting(runs, id).await?;
    let status = runs
        .reconcile(id, &run.id, step, happened, note)
        .await
        .map_err(cli_err)?;
    put(
        out,
        &match status {
            RunStatus::NeedsReconciliation => "noted; other calls are still unknown\n".to_owned(),
            _ => format!("noted; go on with: neo sessions resume {}\n", short(id)),
        },
    );
    Ok(0)
}

pub async fn abandon(runs: &Runs, session: &SessionRecord, out: &Sink) -> Result<u8> {
    let id = &session.id.0;
    let (run, _) = waiting(runs, id).await?;
    runs.abandon(id, &run.id).await.map_err(cli_err)?;
    put(out, "given up: nothing will be resumed\n");
    Ok(0)
}

/// Goes on with the turn that was cut off, in front of the person.
pub async fn resume(
    engine: Arc<Engine>,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
    opts: ChatOpts,
    session: SessionRecord,
) -> Result<u8> {
    let id = session.id.0.clone();
    let layer = engine.state.sessions.clone();
    let runs = layer
        .runs
        .get()
        .cloned()
        .ok_or_else(|| CliError("turns are not recorded here".into()))?;
    let (run, _) = waiting(&runs, &id).await?;
    let claim = runs.claim_resume(&id, &run.id).await.map_err(cli_err)?;
    let mut chat = Chat::resume(engine, term, out, err, opts, session);
    // A turn that was in plan mode goes on in it, never with more.
    if claim.plan_mode {
        chat.set_plan(true);
    }
    chat.listen();
    let cancel = CancellationToken::new();
    let watcher = tokio::spawn(crate::chat::watch_ctrl_c(cancel.clone()));
    let end = chat.resume_turn(&claim.prompt, cancel).await;
    watcher.abort();
    Ok(end?.exit_code())
}

/// `neo sessions workflows`: the graphs of a conversation and the state of their tasks.
pub async fn workflows(
    store: &Store,
    runs: &Runs,
    session: &SessionRecord,
    out: &Sink,
) -> Result<u8> {
    let all = neo_server::workflow::listed(store, &runs.owners(), &session.id).await;
    if all.is_empty() {
        put(out, "no workflow in this conversation\n");
        return Ok(0);
    }
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    for run in all.iter().rev() {
        put(
            out,
            &format!(
                "{}  {}  {}\n",
                text(&run["run_id"]),
                text(&run["status"]),
                text(&run["title"])
            ),
        );
        for t in run["tasks"].as_array().into_iter().flatten() {
            let after: Vec<String> = t["needs"]
                .as_array()
                .into_iter()
                .flatten()
                .map(&text)
                .collect();
            let after = if after.is_empty() {
                String::new()
            } else {
                format!("  (after {})", after.join(", "))
            };
            let why = t["error"]
                .as_str()
                .map_or(String::new(), |e| format!("  {e}"));
            put(
                out,
                &format!(
                    "  {:<20} {}{}{after}{why}\n",
                    text(&t["id"]),
                    text(&t["status"]),
                    if t["verified"] == true {
                        ", checked"
                    } else {
                        ""
                    },
                ),
            );
        }
    }
    if let Some(last) = all
        .first()
        .filter(|r| r["status"] != "completed" && r["status"] != "running")
    {
        put(
            out,
            &format!(
                "\nGo on: neo sessions resume {} --workflow {}\n",
                short(&session.id.0),
                text(&last["run_id"])
            ),
        );
    }
    Ok(0)
}

/// Resumes a workflow in this terminal and follows it to its report.
pub async fn resume_workflow(
    engine: Arc<Engine>,
    term: Arc<dyn Terminal>,
    out: Sink,
    err: Sink,
    opts: ChatOpts,
    session: SessionRecord,
    run: &str,
) -> Result<u8> {
    let layer = engine.state.sessions.clone();
    let service = layer.workflows().ok_or_else(|| {
        CliError("workflows are off (delegation.workflow.enabled, with the tools on)".into())
    })?;
    let id = session.id.0.clone();
    let mut chat = Chat::resume(engine, term, out, err, opts, session);
    chat.listen();
    service.resume(&id, run, None).await.map_err(CliError)?;
    let cancel = CancellationToken::new();
    let watcher = tokio::spawn(crate::chat::watch_ctrl_c(cancel.clone()));
    let end = chat.follow_reports(cancel).await;
    watcher.abort();
    Ok(end?.exit_code())
}
