//! The loop of [`CronService`]: recovery, retention, due jobs, manual runs.
//! See the module docs of [`crate::cron`].

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use neo_store::{CronJob, CronJobState};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::schedule::{catch_up, parse_tz, CatchUp, Schedule, ScheduleError};
use super::{
    runner, BusyGuard, CronService, INTERRUPTED_BY_RESTART, SKIPPED_MISSED, SKIPPED_STILL_RUNNING,
};

/// The retention purge runs at startup, then this often.
const PURGE_PERIOD: Duration = Duration::from_secs(86_400);
/// After shutdown, how long the loop waits for its runs to record their end.
const DRAIN_GRACE: Duration = Duration::from_secs(8);
/// A storage error while scheduling is retried after this delay.
const RETRY: Duration = Duration::from_secs(60);
/// Before a run started by a webhook is tried again after a storage error.
const HOOK_RETRY: Duration = Duration::from_secs(5);
/// Occurrences stepped over one by one before jumping straight past `now`.
const MAX_STEPS: usize = 10_000;

fn ms(d: DateTime<Utc>) -> i64 {
    d.timestamp_millis()
}

fn at(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

/// The tokio instant of a wall-clock time (now if it is past).
fn instant_of(d: DateTime<Utc>) -> Instant {
    Instant::now() + (d - Utc::now()).to_std().unwrap_or(Duration::ZERO)
}

/// The first occurrence of `job` after `now`, stepping from `due` (the
/// occurrence being handled), so an interval job keeps its phase.
/// `Ok(None)`: a one-shot, spent.
pub fn following(
    job: &CronJob,
    due: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, ScheduleError> {
    let tz = parse_tz(&job.timezone)?;
    let sched = Schedule::parse(&job.schedule, &job.timezone, due)?;
    let mut next = match sched.next_after(tz, due) {
        Ok(n) => n,
        Err(ScheduleError::NoNextRun) if matches!(sched, Schedule::Once { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut steps = 0;
    while next <= now {
        steps += 1;
        next = if steps > MAX_STEPS {
            sched.next_after(tz, now)?
        } else {
            match sched.next_after(tz, next) {
                Ok(n) => n,
                Err(ScheduleError::NoNextRun) => return Ok(None),
                Err(e) => return Err(e),
            }
        };
    }
    Ok(Some(next))
}

/// Clears the "running" flag when the loop ends, on every path.
struct RunningFlag<'a>(&'a CronService);

impl Drop for RunningFlag<'_> {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::SeqCst);
    }
}

impl CronService {
    /// Drives the cron machinery until shutdown (once: a second call
    /// returns at once). Must run for manual runs to happen; schedules jobs
    /// only when `cron.enabled`.
    pub async fn run(self: Arc<Self>) {
        let Some(mut rx) = super::lock(&self.requests_rx).take() else {
            return;
        };
        self.running.store(true, Ordering::SeqCst);
        let _flag = RunningFlag(&self);
        let log = &self.layer.log;
        match self
            .store
            .interrupt_unfinished_runs(Utc::now().timestamp_millis(), INTERRUPTED_BY_RESTART)
            .await
        {
            Ok(0) => {}
            Ok(n) => log.info(&format!("cron: {n} unfinished run(s) marked interrupted")),
            Err(e) => log.warn(&format!("cron: startup recovery failed ({e})")),
        }
        self.purge().await;
        let mut next_purge = Instant::now() + PURGE_PERIOD;
        let mut set: JoinSet<()> = JoinSet::new();
        loop {
            self.beat();
            let next_due = if self.enabled {
                self.schedule_due(&mut set).await
            } else {
                None
            };
            self.start_hook_runs(&mut set).await;
            self.count_iteration();
            let wake_at = next_due.map_or(next_purge, |d| next_purge.min(d));
            tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => break,
                Some(req) = rx.recv() => {
                    self.spawn_run(&mut set, req.job_id, Some(req.done), false);
                }
                Some(_) = set.join_next(), if !set.is_empty() => {}
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep_until(wake_at) => {
                    if Instant::now() >= next_purge {
                        self.purge().await;
                        next_purge = Instant::now() + PURGE_PERIOD;
                    }
                }
            }
        }
        // Queued manual runs never start; running ones see the shutdown
        // (their turn is cancelled) and record their end.
        rx.close();
        let _ = tokio::time::timeout(DRAIN_GRACE, async {
            while set.join_next().await.is_some() {}
        })
        .await;
        set.shutdown().await;
    }

    /// Handles every due job; returns when the next one is due.
    async fn schedule_due(self: &Arc<Self>, set: &mut JoinSet<()>) -> Option<Instant> {
        // A restart waits: what is due stays due, and runs once after it.
        if self.layer.draining() {
            return Some(Instant::now() + Duration::from_secs(5));
        }
        let log = &self.layer.log;
        let now = Utc::now();
        let mut jobs = match self.store.list_jobs().await {
            Ok(j) => j,
            Err(e) => {
                log.warn(&format!("cron: cannot read the jobs ({e})"));
                return Some(Instant::now() + RETRY);
            }
        };
        jobs.retain(|j| j.enabled && j.state == CronJobState::Scheduled && j.next_run_at.is_some());
        jobs.sort_by_key(|j| j.next_run_at);
        let mut earliest: Option<DateTime<Utc>> = None;
        let mut keep = |d: DateTime<Utc>| {
            earliest = Some(earliest.map_or(d, |e| e.min(d)));
        };
        for job in jobs {
            let due = at(job.next_run_at.unwrap_or_default());
            if due > now {
                keep(due);
                continue;
            }
            // The next occurrence first: whatever happens to this one, the
            // job never fires twice for it.
            let moved = match following(&job, due, now) {
                Ok(Some(next)) => {
                    keep(next);
                    self.store.set_next_run(&job.id, Some(ms(next))).await
                }
                Ok(None) => self.store.complete_job(&job.id).await.map(|_| ()),
                Err(e) => {
                    log.warn(&format!(
                        "cron: job {} has an unusable schedule ({e})",
                        job.id
                    ));
                    self.store.set_next_run(&job.id, None).await
                }
            };
            if let Err(e) = moved {
                log.warn(&format!("cron: cannot reschedule job {} ({e})", job.id));
                return Some(Instant::now() + RETRY);
            }
            // A job's own `grace_minutes` replaces the default catch-up window.
            let grace = self
                .store
                .cron_options(&job.id)
                .await
                .ok()
                .and_then(|o| o.grace_minutes);
            let too_late = match grace {
                Some(g) => now - due >= chrono::Duration::minutes(i64::from(g)),
                None => catch_up(due, now) == CatchUp::Skip,
            };
            let skip = if self.is_busy(&job.id) {
                Some(SKIPPED_STILL_RUNNING)
            } else if too_late {
                Some(SKIPPED_MISSED)
            } else {
                None
            };
            match skip {
                Some(reason) => {
                    if let Err(e) = self.store.skip_run(&job.id, ms(now), reason).await {
                        log.warn(&format!("cron: cannot note a skipped run ({e})"));
                    }
                }
                None => {
                    if self.claim(&job.id) {
                        self.spawn_run(set, job.id.clone(), None, false);
                    }
                }
            }
        }
        earliest.map(instant_of)
    }

    /// Starts a run for each job that has webhook deliveries waiting. A job already queued or live is
    /// left alone: the loop comes back here when its run ends.
    async fn start_hook_runs(self: &Arc<Self>, set: &mut JoinSet<()>) {
        match self.store.jobs_with_hook_deliveries().await {
            Ok(jobs) => {
                for job in jobs {
                    if self.claim(&job) {
                        self.spawn_run(set, job, None, true);
                    }
                }
            }
            Err(e) => self
                .layer
                .log
                .warn(&format!("hooks: cannot read the deliveries ({e})")),
        }
    }

    /// Runs `job` (already marked busy) in the loop's task set: waits for
    /// the cron lane (one run at a time), then runs it with the webhook deliveries that wait for it.
    /// `hook`: the run exists only for them (none left: no run).
    fn spawn_run(
        self: &Arc<Self>,
        set: &mut JoinSet<()>,
        job: String,
        done: Option<oneshot::Sender<()>>,
        hook: bool,
    ) {
        let svc = self.clone();
        set.spawn(async move {
            let _busy = BusyGuard {
                svc: &svc,
                job: job.clone(),
            };
            let _lane = tokio::select! {
                biased;
                _ = svc.shutdown.cancelled() => return,
                g = svc.lane.lock() => g,
            };
            // Deleted while it waited: nothing to run.
            if let Ok(job) = svc.store.get_job(&job).await {
                let now = Utc::now().timestamp_millis();
                match svc
                    .store
                    .take_hook_deliveries(&job.id, super::hooks::PER_RUN, now)
                    .await
                {
                    Ok(batch) if hook && batch.is_empty() => {}
                    Ok(batch) => runner::run_job(&svc, &job, &batch).await,
                    Err(e) => {
                        svc.layer
                            .log
                            .warn(&format!("hooks: cannot take the deliveries ({e})"));
                        if hook {
                            // Still waiting: the loop would come back at once.
                            tokio::time::sleep(HOOK_RETRY).await;
                        } else {
                            runner::run_job(&svc, &job, &[]).await;
                        }
                    }
                }
            }
            drop(done);
        });
    }
}
