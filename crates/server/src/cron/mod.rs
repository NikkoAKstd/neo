//! Scheduled jobs: schedule parsing and due-time computation
//! ([`schedule`]), the scheduler loop ([`scheduler`]) and the runs
//! ([`runner`]). The REST surface the app uses is `crate::rest::cron`.
//!
//! [`CronService`] is the one owner of the runs. Its loop
//! ([`CronService::run`], driven by `main` next to the HTTP server) does,
//! in order: startup recovery (runs left `running` / `waiting_approval` by a
//! dead process become `interrupted`, « interrompu par redémarrage »), the
//! retention purge (then once a day), and, only when `cron.enabled`, the
//! scheduling itself: it sleeps until the next due job (`sleep_until`, no
//! periodic tick), woken early by any job change ([`CronService::wake`]).
//! Manual runs (`POST …/trigger`) go through the same loop whether or not
//! the scheduler is enabled.
//!
//! Inbound webhooks ([`hooks`]) start runs too, whether or not the scheduler is
//! enabled: at each turn the loop runs the jobs that have deliveries waiting.
//!
//! Rules:
//! - one cron run at a time (the `lane`); other due jobs queue behind it;
//! - a job whose previous run is queued or live when it is due again gets a
//!   `skipped` run row (noted, not run); so does an occurrence missed by
//!   more than one hour ([`schedule::catch_up`]); a smaller delay runs once;
//! - the next occurrence is computed from the DUE time (an interval job does
//!   not drift), skipping occurrences already past;
//! - a run is an ordinary turn of a session `source = 'cron'` (see
//!   [`runner`]); its outcome is written once with `Store::finish_run`.

pub mod delivery;
pub mod hooks;

/// A job may work in the shared workspace `name` when its profile is the owner or a member of it (the role
/// decides what the run may do there: a `ro` member only reads). The error is the text a person is shown.
pub async fn check_workspace(
    store: &neo_store::Store,
    profile: &str,
    name: &str,
) -> Result<(), String> {
    let shared = store
        .get_shared(name)
        .await
        .map_err(|_| "the shared workspace could not be read".to_owned())?
        .ok_or_else(|| format!("the shared workspace `{name}` does not exist"))?;
    match store.shared_role(&shared, profile).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(format!(
            "the profile `{profile}` is not in the shared workspace `{name}`: invite it first"
        )),
        Err(_) => Err("the shared workspace could not be read".to_owned()),
    }
}
pub mod runner;
pub mod schedule;
pub mod scheduler;
pub mod scripts;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Utc;
use neo_store::config::CronSettings;
use neo_store::{CronJob, CronJobState, Store, StoreError};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio_util::sync::CancellationToken;

use crate::methods::SessionLayer;

/// Error of a run interrupted by a restart (the process died meanwhile).
pub const INTERRUPTED_BY_RESTART: &str = "interrupted by a server restart";
/// Error of a run interrupted by a clean shutdown.
pub const INTERRUPTED_BY_SHUTDOWN: &str = "interrupted by a server shutdown";
/// Error of a run interrupted by `session.interrupt`.
pub const INTERRUPTED_BY_USER: &str = "interrupted by a user";
/// Error of an occurrence skipped because the job's previous run was live.
pub const SKIPPED_STILL_RUNNING: &str = "skipped: the previous run is still in progress";
/// Error of an occurrence missed by more than the catch-up window.
pub const SKIPPED_MISSED: &str = "skipped: missed by more than 1 h (server down)";
/// How long `POST …/trigger` waits for its run before answering anyway
/// (under the app's 12 s request timeout, `DashboardTicketBridge.swift:1191`).
pub const TRIGGER_WAIT: Duration = Duration::from_secs(10);
/// Manual runs waiting to be picked up by the loop at once.
const REQUEST_QUEUE: usize = 16;

/// Why a manual run was not started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerError {
    NotFound,
    /// A run of this job is queued or live (REST 409).
    Busy,
    /// The loop is not running (shutting down).
    Unavailable,
    Storage,
}

/// See [`CronService::set_trigger_hook`].
pub type TriggerHook = Arc<dyn Fn() -> futures::future::BoxFuture<'static, ()> + Send + Sync>;

/// A manual run handed to the loop; `done` is dropped when it ends.
struct RunRequest {
    job_id: String,
    done: oneshot::Sender<()>,
}

pub struct CronService {
    pub(crate) store: Store,
    pub(crate) layer: Arc<SessionLayer>,
    enabled: bool,
    retention_days: AtomicU32,
    approval_timeout_ms: AtomicU64,
    trigger_wait_ms: AtomicU64,
    /// IANA zone given to new jobs.
    timezone: String,
    wake: Notify,
    pub(crate) shutdown: CancellationToken,
    /// Jobs with a run queued or live (in this process).
    busy: Mutex<HashSet<String>>,
    /// One cron run at a time.
    lane: tokio::sync::Mutex<()>,
    requests: mpsc::Sender<RunRequest>,
    requests_rx: Mutex<Option<mpsc::Receiver<RunRequest>>>,
    /// Calls of the inbound webhooks, per minute.
    pub(crate) hook_rates: hooks::Rates,
    running: AtomicBool,
    heartbeat: Mutex<Option<std::time::Instant>>,
    /// Loop iterations so far (test seam, see [`CronService::iterations`]).
    iterations: AtomicU64,
    /// Runs inside `trigger` once the job is claimed and resumed, before the
    /// run is handed to the loop (test seam).
    trigger_hook: Mutex<Option<TriggerHook>>,
    /// Data directory, shown as the recorded `neo_home`.
    pub home: String,
}

impl CronService {
    pub fn new(
        store: Store,
        layer: Arc<SessionLayer>,
        settings: &CronSettings,
        shutdown: CancellationToken,
        home: String,
    ) -> CronService {
        let (requests, rx) = mpsc::channel(REQUEST_QUEUE);
        CronService {
            store,
            layer,
            enabled: settings.enabled,
            retention_days: AtomicU32::new(settings.retention_days),
            approval_timeout_ms: AtomicU64::new(settings.approval_timeout_s.saturating_mul(1000)),
            trigger_wait_ms: AtomicU64::new(TRIGGER_WAIT.as_millis() as u64),
            timezone: local_timezone(),
            wake: Notify::new(),
            shutdown,
            busy: Mutex::new(HashSet::new()),
            lane: tokio::sync::Mutex::new(()),
            requests,
            requests_rx: Mutex::new(Some(rx)),
            hook_rates: hooks::Rates::default(),
            running: AtomicBool::new(false),
            heartbeat: Mutex::new(None),
            iterations: AtomicU64::new(0),
            trigger_hook: Mutex::new(None),
            home,
        }
    }

    /// Whether jobs run on their own (`cron.enabled`).
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The zone new jobs are evaluated in.
    pub fn timezone(&self) -> &str {
        &self.timezone
    }

    /// Recomputes the next wake-up (call after any job change).
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Hot reload of `cron.approval_timeout_s` and `cron.retention_days` (`enabled` needs a restart).
    pub fn apply_settings(&self, approval_timeout_s: u64, retention_days: u32) {
        self.set_approval_timeout(Duration::from_secs(approval_timeout_s));
        self.retention_days.store(retention_days, Ordering::SeqCst);
    }

    /// How long a run's approval card waits (`cron.approval_timeout_s`; a
    /// test seam can shorten it).
    pub fn set_approval_timeout(&self, d: Duration) {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1);
        self.approval_timeout_ms.store(ms, Ordering::SeqCst);
    }

    pub fn approval_timeout(&self) -> Duration {
        Duration::from_millis(self.approval_timeout_ms.load(Ordering::SeqCst))
    }

    /// How long a manual run is waited for before `trigger` answers (a test
    /// seam; [`TRIGGER_WAIT`] by default).
    pub fn set_trigger_wait(&self, d: Duration) {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        self.trigger_wait_ms.store(ms, Ordering::SeqCst);
    }

    /// Runs `hook` inside every `trigger`, between the job's resume and the
    /// hand-over of its run (test seam: lets a test make the loop iterate
    /// exactly there).
    pub fn set_trigger_hook(&self, hook: TriggerHook) {
        *lock(&self.trigger_hook) = Some(hook);
    }

    async fn run_trigger_hook(&self) {
        let hook = lock(&self.trigger_hook).clone();
        if let Some(h) = hook {
            h().await;
        }
    }

    /// How many times the loop has looked at the jobs (test seam).
    pub fn iterations(&self) -> u64 {
        self.iterations.load(Ordering::SeqCst)
    }

    pub(crate) fn count_iteration(&self) {
        self.iterations.fetch_add(1, Ordering::SeqCst);
    }

    /// Whether the loop is being driven.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Seconds since the scheduler last woke up; `None` when it does not
    /// schedule (disabled, or not running).
    pub fn heartbeat_age_s(&self) -> Option<f64> {
        if !self.enabled || !self.is_running() {
            return None;
        }
        lock(&self.heartbeat).map(|t| t.elapsed().as_secs_f64())
    }

    fn beat(&self) {
        *lock(&self.heartbeat) = Some(std::time::Instant::now());
    }

    /// Whether a run of `job` is queued or live in this process.
    pub fn is_busy(&self, job: &str) -> bool {
        lock(&self.busy).contains(job)
    }

    /// Marks `job` busy; `false` when it already was.
    fn claim(&self, job: &str) -> bool {
        lock(&self.busy).insert(job.to_owned())
    }

    fn release(&self, job: &str) {
        lock(&self.busy).remove(job);
    }

    /// `POST /api/cron/jobs/{id}/trigger`: runs the job now (a paused job is
    /// resumed first, as recorded, with its next run computed from now; a
    /// completed one-shot runs once more and stays completed). Waits for the
    /// run to end, at most [`TRIGGER_WAIT`], then returns the job as it is
    /// (`last_run_at`/`last_status` set when the run ended in time).
    ///
    /// Order, so the scheduler loop can never race it: the job is CLAIMED
    /// first (a due-time check sees it busy and starts nothing), the loop's
    /// queue slot is reserved, and only then is a paused job resumed, in one
    /// store write that also moves its stale `next_run_at` to the future.
    /// Every refusal (busy, queue full, storage) happens before that write,
    /// so a refused trigger leaves the job exactly as it was.
    pub async fn trigger(&self, id: &str) -> Result<CronJob, TriggerError> {
        let storage = |e: StoreError| match e {
            StoreError::NotFound(_) => TriggerError::NotFound,
            _ => TriggerError::Storage,
        };
        let job = self.store.get_job(id).await.map_err(storage)?;
        if !self.is_running() || self.shutdown.is_cancelled() {
            return Err(TriggerError::Unavailable);
        }
        if !self.claim(id) {
            return Err(TriggerError::Busy);
        }
        let mut claim = Claim {
            svc: self,
            job: id,
            armed: true,
        };
        let slot = self
            .requests
            .try_reserve()
            .map_err(|_| TriggerError::Busy)?;
        if job.state == CronJobState::Paused {
            self.store
                .resume_job(id, next_from_now(&job))
                .await
                .map_err(storage)?;
        }
        self.run_trigger_hook().await;
        let (done, ended) = oneshot::channel();
        slot.send(RunRequest {
            job_id: id.to_owned(),
            done,
        });
        // The run task holds the busy mark from now on.
        claim.armed = false;
        let wait = Duration::from_millis(self.trigger_wait_ms.load(Ordering::SeqCst));
        let _ = tokio::time::timeout(wait, ended).await;
        self.wake();
        self.store.get_job(id).await.map_err(storage)
    }

    /// Stops the live run of a job (`neo cron cancel`, `cronjob_manage cancel`): its session is
    /// interrupted like `session.interrupt`, and the run is booked `interrupted`. `Ok(false)`: no
    /// run is live.
    pub async fn cancel(&self, id: &str) -> Result<bool, TriggerError> {
        let storage = |e: StoreError| match e {
            StoreError::NotFound(_) => TriggerError::NotFound,
            _ => TriggerError::Storage,
        };
        self.store.get_job(id).await.map_err(storage)?;
        let runs = self.store.runs_for(id, 5).await.map_err(storage)?;
        let Some(session) = runs
            .iter()
            .find(|r| r.finished_at.is_none())
            .and_then(|r| r.session_id.clone())
        else {
            return Ok(false);
        };
        Ok(self.layer.interrupt_stored(&session))
    }

    /// Deletes runs finished more than `cron.retention_days` ago.
    async fn purge(&self) {
        let cutoff = Utc::now().timestamp_millis()
            - i64::from(self.retention_days.load(Ordering::SeqCst)) * 86_400_000;
        if let Err(e) = self.store.purge_runs_older_than(cutoff).await {
            self.layer
                .log
                .warn(&format!("cron: retention purge failed ({e})"));
        }
        if let Err(e) = self.store.purge_hook_deliveries(cutoff).await {
            self.layer
                .log
                .warn(&format!("hooks: retention purge failed ({e})"));
        }
        // Same rhythm, once a day: the report of the month that ended.
        let (cfg, home) = (self.layer.mcfg(), std::path::Path::new(&self.home));
        if let Err(e) = crate::month_report::post_last_month(&self.store, &cfg, home).await {
            self.layer
                .log
                .warn(&format!("usage: the monthly report failed ({e})"));
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A claim taken by `trigger`, released when the trigger gives up before
/// handing the run over.
struct Claim<'a> {
    svc: &'a CronService,
    job: &'a str,
    armed: bool,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.svc.release(self.job);
        }
    }
}

/// The next run of `job` counted from now (resume, trigger of a paused
/// job); `None` when its schedule has none left.
pub fn next_from_now(job: &CronJob) -> Option<i64> {
    let tz = schedule::parse_tz(&job.timezone).ok()?;
    let now = Utc::now();
    schedule::Schedule::parse(&job.schedule, &job.timezone, now)
        .ok()?
        .next_after(tz, now)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// Releases a job's busy mark when its run task ends, however it ends.
struct BusyGuard<'a> {
    svc: &'a CronService,
    job: String,
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.svc.release(&self.job);
    }
}

/// The host's IANA time zone: `TZ`, `/etc/timezone`, the `/etc/localtime`
/// link, else `UTC`.
pub fn local_timezone() -> String {
    let valid = |t: &str| (!t.is_empty() && schedule::parse_tz(t).is_ok()).then(|| t.to_owned());
    if let Some(t) = std::env::var("TZ")
        .ok()
        .and_then(|t| valid(t.trim_start_matches(':')))
    {
        return t;
    }
    if let Some(t) = std::fs::read_to_string("/etc/timezone")
        .ok()
        .and_then(|s| valid(s.trim()))
    {
        return t;
    }
    if let Ok(p) = std::fs::read_link("/etc/localtime") {
        let s = p.to_string_lossy();
        if let Some(t) = s.find("zoneinfo/").and_then(|i| valid(&s[i + 9..])) {
            return t;
        }
    }
    "UTC".to_owned()
}
