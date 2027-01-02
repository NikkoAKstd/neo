//! Scheduled jobs and their runs (tables `cron_jobs` and `cron_runs`).
//!
//! The store only persists: the schedule is an opaque normalized string the
//! server parses, and every time is Unix milliseconds. A run is an ordinary
//! session marked `source = 'cron'`, created together with the run row.

use crate::sessions::now_ms;
use crate::sql::{params, Connection, OptionalExtension, Row};
use crate::{checkout, NewSession, Result, Store, StoreError};

/// Hard cap on the rows of [`Store::runs_for`].
pub const MAX_CRON_LIST_LIMIT: u32 = 500;

const MAX_TEXT_BYTES: usize = crate::MAX_MESSAGE_BYTES;
const ID_ATTEMPTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CronJobState {
    Scheduled,
    Paused,
    Completed,
}

impl CronJobState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Paused => "paused",
            Self::Completed => "completed",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        match s {
            "scheduled" => Ok(Self::Scheduled),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            other => Err(StoreError::Corrupt(format!("cron job state {other:?}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CronRunState {
    Running,
    WaitingApproval,
    Succeeded,
    Failed,
    Interrupted,
    Skipped,
}

impl CronRunState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::WaitingApproval => "waiting_approval",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Skipped => "skipped",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        match s {
            "running" => Ok(Self::Running),
            "waiting_approval" => Ok(Self::WaitingApproval),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "interrupted" => Ok(Self::Interrupted),
            "skipped" => Ok(Self::Skipped),
            other => Err(StoreError::Corrupt(format!("cron run state {other:?}"))),
        }
    }

    /// Whether the run still occupies its job.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Running | Self::WaitingApproval)
    }

    /// The upstream `last_status` a job reports after a run ending so.
    fn last_status(self) -> &'static str {
        match self {
            Self::Succeeded => "ok",
            other => other.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronJob {
    /// 12 lowercase hex characters.
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// Normalized schedule string (see the module docs).
    pub schedule: String,
    /// IANA time zone the schedule is evaluated in.
    pub timezone: String,
    pub deliver: String,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub base_url: Option<String>,
    pub enabled: bool,
    pub state: CronJobState,
    pub paused_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    /// `ok`, `failed`, `interrupted`, ...; absent until the first run ends.
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    /// `user` (REST, the app) or `agent` (the `cronjob_manage` tool of a session).
    pub created_by: String,
    /// Stored id of the agent session that created it (`agent` jobs only; the session may be gone).
    pub created_by_session: Option<String>,
    /// The conversation the job reports back to (`deliver` = `origin` or `new`); the session may
    /// be gone.
    pub origin_session: Option<String>,
    /// The profile its runs open in (`default` for every job created before profiles had jobs).
    pub profile: String,
    /// On whose behalf the runs work; `None`: a task of the team.
    pub owner: Option<String>,
    /// Who may read what the runs produce: [`RESULTS_OWNER`] or [`RESULTS_TEAM`].
    pub results: String,
    /// The login the job is being handed over to, until they accept.
    pub pending_owner: Option<String>,
}

/// What the `cronjob_manage` tool needs to judge a call: who asks, and the jobs.
#[derive(Debug, Clone)]
pub struct CronView {
    /// Profile and `source` of the calling session; `None`: the session is unknown.
    pub session: Option<(String, String)>,
    /// The model of the calling session (the alias it runs with).
    pub session_model: Option<String>,
    /// Every job, oldest first.
    pub jobs: Vec<CronJob>,
}

/// Who creates a job, and how (see [`Store::create_job_with`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobOrigin {
    /// Stored id of the creating agent session; `None`: created by a person (REST).
    pub agent_session: Option<String>,
    /// The conversation the job reports back to; `None`: none (REST jobs may give one).
    pub origin_session: Option<String>,
    /// The profile the job's runs open in; `None`: `default`. Checked by the caller (it exists).
    pub profile: Option<String>,
    /// Who the job works for; `None`: the team.
    pub owner: Option<String>,
    /// Who may read the results; `None`: the owner only when there is one, else the team.
    pub results: Option<String>,
    /// Born paused: `enabled = 0`, state `paused`, no `next_run_at`, in the same write that creates
    /// the row (no moment where it could be due).
    pub paused: bool,
}

#[derive(Debug, Clone)]
pub struct NewCronJob {
    pub name: String,
    pub prompt: String,
    pub schedule: String,
    pub timezone: String,
    pub deliver: String,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub base_url: Option<String>,
    pub next_run_at: Option<i64>,
}

/// Partial update (`PUT /api/cron/jobs/{id}`). `None` leaves a field alone;
/// for the optional columns `Some(None)` clears it.
#[derive(Debug, Clone, Default)]
pub struct CronJobPatch {
    pub name: Option<String>,
    pub prompt: Option<String>,
    pub schedule: Option<String>,
    pub timezone: Option<String>,
    pub deliver: Option<String>,
    pub model: Option<Option<String>>,
    pub provider: Option<Option<String>>,
    pub base_url: Option<Option<String>>,
    pub next_run_at: Option<Option<i64>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronRun {
    pub id: i64,
    pub job_id: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub state: CronRunState,
    /// The session holding the transcript; `None` once it was deleted.
    pub session_id: Option<String>,
    pub error: Option<String>,
}

/// Une exécution terminée, telle que la boîte de réception la montre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronInboxItem {
    pub run: CronRun,
    pub job_name: String,
    /// La dernière réponse de l'assistant (vide : aucune), tronquée.
    pub text: String,
    pub unread: bool,
}

/// Caractères de la réponse repris dans la boîte de réception.
const INBOX_TEXT_CHARS: i64 = 600;
/// Ce qui entre dans la boîte : une exécution finie, sautées exclues.
const INBOX_STATES: &str = "('succeeded', 'failed', 'interrupted')";

const JOB_COLS: &str = "id, name, prompt, schedule, timezone, deliver, model, provider, base_url, \
     enabled, state, paused_at, created_at, updated_at, next_run_at, last_run_at, last_status, \
     last_error, created_by, created_by_session, origin_session, profile, owner, results, pending_owner";

const RUN_COLS: &str = "id, job_id, started_at, finished_at, state, session_id, error";

fn text(what: &str, s: &str, required: bool) -> Result<()> {
    if required && s.trim().is_empty() {
        return Err(StoreError::InvalidContent(format!("{what} is empty")));
    }
    if s.len() > MAX_TEXT_BYTES {
        return Err(StoreError::TooLarge {
            size: s.len(),
            max: MAX_TEXT_BYTES,
        });
    }
    if s.contains('\0') {
        return Err(StoreError::InvalidContent(format!(
            "{what} contains a NUL character"
        )));
    }
    Ok(())
}

fn job_from_row(r: &Row<'_>) -> Result<CronJob> {
    let state: String = r.get("state")?;
    Ok(CronJob {
        id: r.get("id")?,
        name: r.get("name")?,
        prompt: r.get("prompt")?,
        schedule: r.get("schedule")?,
        timezone: r.get("timezone")?,
        deliver: r.get("deliver")?,
        model: r.get("model")?,
        provider: r.get("provider")?,
        base_url: r.get("base_url")?,
        enabled: r.get("enabled")?,
        state: CronJobState::parse(&state)?,
        paused_at: r.get("paused_at")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        next_run_at: r.get("next_run_at")?,
        last_run_at: r.get("last_run_at")?,
        last_status: r.get("last_status")?,
        last_error: r.get("last_error")?,
        created_by: r.get("created_by")?,
        created_by_session: r.get("created_by_session")?,
        origin_session: r.get("origin_session")?,
        profile: r.get("profile")?,
        owner: r.get("owner")?,
        results: r.get("results")?,
        pending_owner: r.get("pending_owner")?,
    })
}

fn run_from_row(r: &Row<'_>) -> Result<CronRun> {
    let state: String = r.get("state")?;
    Ok(CronRun {
        id: r.get("id")?,
        job_id: r.get("job_id")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
        state: CronRunState::parse(&state)?,
        session_id: r.get("session_id")?,
        error: r.get("error")?,
    })
}

fn load_job(conn: &Connection, id: &str) -> Result<CronJob> {
    let row = conn
        .query_row(
            &format!("SELECT {JOB_COLS} FROM cron_jobs WHERE id = ?1"),
            [id],
            |r| Ok(job_from_row(r)),
        )
        .optional()?;
    match row {
        Some(job) => job,
        None => Err(StoreError::NotFound(format!("cron job {id}"))),
    }
}

fn load_run(conn: &Connection, id: i64) -> Result<CronRun> {
    let row = conn
        .query_row(
            &format!("SELECT {RUN_COLS} FROM cron_runs WHERE id = ?1"),
            [id],
            |r| Ok(run_from_row(r)),
        )
        .optional()?;
    match row {
        Some(run) => run,
        None => Err(StoreError::NotFound(format!("cron run {id}"))),
    }
}

/// Touches a job row; `NotFound` when it does not exist.
fn expect_one(changed: usize, id: &str) -> Result<()> {
    if changed == 0 {
        Err(StoreError::NotFound(format!("cron job {id}")))
    } else {
        Ok(())
    }
}

fn is_unique_violation(e: &crate::sql::Error) -> bool {
    matches!(e, crate::sql::Error::SqliteFailure(f, _)
        if f.code == crate::sql::ErrorCode::ConstraintViolation)
}

impl Store {
    pub async fn create_job(&self, new: NewCronJob) -> Result<CronJob> {
        self.create_job_with(new, JobOrigin::default()).await
    }

    /// Like [`Store::create_job`], recording who creates the job and optionally born paused.
    pub async fn create_job_with(&self, new: NewCronJob, origin: JobOrigin) -> Result<CronJob> {
        if let Some(s) = &origin.agent_session {
            text("created_by_session", s, true)?;
        }
        if let Some(s) = &origin.origin_session {
            text("origin_session", s, true)?;
        }
        text("name", &new.name, true)?;
        text("prompt", &new.prompt, true)?;
        text("schedule", &new.schedule, true)?;
        text("timezone", &new.timezone, true)?;
        text("deliver", &new.deliver, false)?;
        for (what, v) in [
            ("model", &new.model),
            ("provider", &new.provider),
            ("base_url", &new.base_url),
        ] {
            if let Some(v) = v {
                text(what, v, false)?;
            }
        }
        self.write(move |conn| {
            let now = now_ms();
            let created_by = if origin.agent_session.is_some() {
                "agent"
            } else {
                "user"
            };
            // A job born paused has no due time: nothing can start it before it is resumed.
            let (enabled, state, paused_at, next_run_at) = if origin.paused {
                (false, "paused", Some(now), None)
            } else {
                (true, "scheduled", None, new.next_run_at)
            };
            for _ in 0..ID_ATTEMPTS {
                let id: String =
                    conn.query_row("SELECT lower(hex(randomblob(6)))", [], |r| r.get(0))?;
                let res = conn.execute(
                    "INSERT INTO cron_jobs (id, name, prompt, schedule, timezone, deliver, model, \
                       provider, base_url, created_at, updated_at, next_run_at, enabled, state, \
                       paused_at, created_by, created_by_session, origin_session, profile, owner, results) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
                    params![
                        id,
                        new.name,
                        new.prompt,
                        new.schedule,
                        new.timezone,
                        new.deliver,
                        new.model,
                        new.provider,
                        new.base_url,
                        now,
                        next_run_at,
                        enabled,
                        state,
                        paused_at,
                        created_by,
                        origin.agent_session,
                        origin.origin_session.clone().or_else(|| origin.agent_session.clone()),
                        origin.profile.as_deref().unwrap_or("default"),
                        origin.owner,
                        results_of(origin.owner.as_deref(), origin.results.as_deref())
                    ],
                );
                match res {
                    Ok(_) => return load_job(conn, &id),
                    Err(e) if is_unique_violation(&e) => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            Err(StoreError::Pool(
                "could not generate a unique job id".into(),
            ))
        })
        .await
    }

    /// [`CronView`], read on the calling thread. A short indexed read that the tool of an agent needs
    /// where nothing can be awaited: the approval card of a tool is built synchronously. Everywhere
    /// else, use the async reads.
    pub fn cron_view_blocking(&self, session: &str) -> Result<CronView> {
        let mut guard = checkout(&self.inner);
        let conn: &mut Connection = &mut guard;
        let who3 = conn
            .query_row(
                "SELECT profile, source, model FROM sessions WHERE id = ?1",
                [session],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let session_model = who3.as_ref().map(|w| w.2.clone());
        let who = who3.map(|w| (w.0, w.1));
        let mut stmt = conn.prepare(&format!(
            "SELECT {JOB_COLS} FROM cron_jobs ORDER BY created_at, rowid"
        ))?;
        let rows = stmt.query_map([], |r| Ok(job_from_row(r)))?;
        let jobs = rows.map(|r| r?).collect::<Result<Vec<_>>>()?;
        Ok(CronView {
            session: who,
            session_model,
            jobs,
        })
    }

    /// The `source` of a session (`desktop`, `cron`, `kanban`, ...). Unknown session: `NotFound`.
    pub async fn session_source(&self, id: &crate::SessionId) -> Result<String> {
        let id = id.0.clone();
        self.read(move |conn| {
            conn.query_row("SELECT source FROM sessions WHERE id = ?1", [&id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("session {id}")))
        })
        .await
    }

    /// All jobs, oldest first.
    pub async fn list_jobs(&self) -> Result<Vec<CronJob>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {JOB_COLS} FROM cron_jobs ORDER BY created_at, rowid"
            ))?;
            let rows = stmt.query_map([], |r| Ok(job_from_row(r)))?;
            rows.map(|r| r?).collect()
        })
        .await
    }

    pub async fn get_job(&self, id: &str) -> Result<CronJob> {
        let id = id.to_owned();
        self.read(move |conn| load_job(conn, &id)).await
    }

    /// Applies the set fields of `patch`; returns the refreshed job.
    pub async fn update_job(&self, id: &str, patch: CronJobPatch) -> Result<CronJob> {
        for (what, v, required) in [
            ("name", &patch.name, true),
            ("prompt", &patch.prompt, true),
            ("schedule", &patch.schedule, true),
            ("timezone", &patch.timezone, true),
            ("deliver", &patch.deliver, false),
        ] {
            if let Some(v) = v {
                text(what, v, required)?;
            }
        }
        for (what, v) in [
            ("model", &patch.model),
            ("provider", &patch.provider),
            ("base_url", &patch.base_url),
        ] {
            if let Some(Some(v)) = v {
                text(what, v, false)?;
            }
        }
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            load_job(&tx, &id)?;
            macro_rules! set {
                ($col:literal, $val:expr) => {
                    if let Some(v) = $val {
                        tx.execute(
                            concat!("UPDATE cron_jobs SET ", $col, " = ?1 WHERE id = ?2"),
                            params![v, id],
                        )?;
                    }
                };
            }
            set!("name", &patch.name);
            set!("prompt", &patch.prompt);
            set!("schedule", &patch.schedule);
            set!("timezone", &patch.timezone);
            set!("deliver", &patch.deliver);
            set!("model", &patch.model);
            set!("provider", &patch.provider);
            set!("base_url", &patch.base_url);
            set!("next_run_at", &patch.next_run_at);
            tx.execute(
                "UPDATE cron_jobs SET updated_at = ?1 WHERE id = ?2",
                params![now_ms(), id],
            )?;
            let job = load_job(&tx, &id)?;
            tx.commit()?;
            Ok(job)
        })
        .await
    }

    /// Deletes the job and (cascade) its runs; the run sessions stay.
    pub async fn delete_job(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.write(move |conn| {
            let n = conn.execute("DELETE FROM cron_jobs WHERE id = ?1", [&id])?;
            expect_one(n, &id)
        })
        .await
    }

    /// Pause (`enabled = false`: state `paused`, `paused_at = now`) or resume
    /// (`enabled = true`: state `scheduled`, `paused_at` cleared). The caller
    /// recomputes `next_run_at` with [`Store::set_next_run`] on resume.
    pub async fn set_enabled(&self, id: &str, enabled: bool, now: i64) -> Result<CronJob> {
        let id = id.to_owned();
        self.write(move |conn| {
            let (state, paused_at) = if enabled {
                ("scheduled", None)
            } else {
                ("paused", Some(now))
            };
            let n = conn.execute(
                "UPDATE cron_jobs SET enabled = ?1, state = ?2, paused_at = ?3, updated_at = ?4 \
                 WHERE id = ?5",
                params![enabled, state, paused_at, now_ms(), id],
            )?;
            expect_one(n, &id)?;
            load_job(conn, &id)
        })
        .await
    }

    /// Resumes a paused job in one write: state `scheduled`, `enabled`,
    /// `paused_at` cleared and `next_run_at` set, so no reader ever sees it
    /// enabled with the stale due time it had when it was paused.
    pub async fn resume_job(&self, id: &str, next_run_at: Option<i64>) -> Result<CronJob> {
        let id = id.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE cron_jobs SET enabled = 1, state = 'scheduled', paused_at = NULL, \
                   next_run_at = ?1, updated_at = ?2 WHERE id = ?3",
                params![next_run_at, now_ms(), id],
            )?;
            expect_one(n, &id)?;
            load_job(conn, &id)
        })
        .await
    }

    /// Marks a one-shot job as spent: state `completed`, no next run.
    pub async fn complete_job(&self, id: &str) -> Result<CronJob> {
        let id = id.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE cron_jobs SET state = 'completed', next_run_at = NULL, updated_at = ?1 \
                 WHERE id = ?2",
                params![now_ms(), id],
            )?;
            expect_one(n, &id)?;
            load_job(conn, &id)
        })
        .await
    }

    pub async fn set_next_run(&self, id: &str, next_run_at: Option<i64>) -> Result<()> {
        let id = id.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE cron_jobs SET next_run_at = ?1 WHERE id = ?2",
                params![next_run_at, id],
            )?;
            expect_one(n, &id)
        })
        .await
    }

    /// Starts a run: creates its session (`source = 'cron'`) and the run row
    /// in one transaction. A job with a live run (`running`,
    /// `waiting_approval`) refuses with [`StoreError::Conflict`].
    pub async fn begin_run(
        &self,
        job_id: &str,
        session: NewSession,
        started_at: i64,
    ) -> Result<CronRun> {
        let job_id = job_id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let job = load_job(&tx, &job_id)?;
            let live: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM cron_runs WHERE job_id = ?1 \
                   AND state IN ('running', 'waiting_approval'))",
                [&job_id],
                |r| r.get(0),
            )?;
            if live {
                return Err(StoreError::Conflict(format!(
                    "cron job {job_id} already has a live run"
                )));
            }
            // The run's session belongs to the job's profile.
            let rec = crate::sessions::insert_session_in(&tx, &session, &job.profile)?;
            // The run works for the owner of the job: budget, role, accounts and approvals follow.
            tx.execute(
                "UPDATE sessions SET source = 'cron', owner = ?2, team_read = ?3 WHERE id = ?1",
                params![
                    rec.id.0,
                    job.owner,
                    team_read(job.owner.as_deref(), &job.results)
                ],
            )?;
            tx.execute(
                "INSERT INTO cron_runs (job_id, started_at, state, session_id) \
                 VALUES (?1, ?2, 'running', ?3)",
                params![job_id, started_at, rec.id.0],
            )?;
            let id = tx.last_insert_rowid();
            let run = load_run(&tx, id)?;
            tx.commit()?;
            Ok(run)
        })
        .await
    }

    /// Moves a live run between `running` and `waiting_approval`.
    pub async fn set_run_state(&self, run_id: i64, state: CronRunState) -> Result<()> {
        if !state.is_live() {
            return Err(StoreError::InvalidContent(
                "use finish_run for a final state".into(),
            ));
        }
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE cron_runs SET state = ?1 WHERE id = ?2 AND finished_at IS NULL",
                params![state.as_str(), run_id],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("live cron run {run_id}")));
            }
            Ok(())
        })
        .await
    }

    /// Ends a run in a final state and records it on the job (`last_run_at`
    /// is the run's start, `last_status` is `ok` for a success, `last_error`
    /// the failure text or NULL). Only an unfinished run can be finished: an
    /// unknown run is `NotFound`, an already finished one `Conflict` (its
    /// outcome and the job's `last_*` stay as the first call left them).
    pub async fn finish_run(
        &self,
        run_id: i64,
        state: CronRunState,
        finished_at: i64,
        error: Option<String>,
    ) -> Result<CronRun> {
        if state.is_live() {
            return Err(StoreError::InvalidContent(
                "finish_run needs a final state".into(),
            ));
        }
        if let Some(e) = &error {
            text("error", e, false)?;
        }
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let n = tx.execute(
                "UPDATE cron_runs SET state = ?1, finished_at = ?2, error = ?3 \
                 WHERE id = ?4 AND finished_at IS NULL",
                params![state.as_str(), finished_at, error, run_id],
            )?;
            if n == 0 {
                // Nothing changed, so neither the run nor the job is touched.
                load_run(&tx, run_id)?;
                return Err(StoreError::Conflict(format!(
                    "cron run {run_id} is already finished"
                )));
            }
            let run = load_run(&tx, run_id)?;
            tx.execute(
                "UPDATE cron_jobs SET last_run_at = ?1, last_status = ?2, last_error = ?3, \
                   delivery_error = NULL, updated_at = ?4 WHERE id = ?5",
                params![
                    run.started_at,
                    state.last_status(),
                    run.error,
                    now_ms(),
                    run.job_id
                ],
            )?;
            tx.commit()?;
            Ok(run)
        })
        .await
    }

    /// Why the result of the last finished run of a task did not arrive; `None` when it did, or goes nowhere.
    pub async fn cron_delivery_error(&self, job_id: &str) -> Result<Option<String>> {
        let id = job_id.to_owned();
        self.read(move |conn| {
            let mut s = conn.prepare("SELECT delivery_error FROM cron_jobs WHERE id = ?1")?;
            let mut rows = s.query(params![id])?;
            Ok(match rows.next()? {
                Some(r) => r.get(0)?,
                None => None,
            })
        })
        .await
    }

    pub async fn set_cron_delivery_error(&self, job_id: &str, why: &str) -> Result<()> {
        let (id, why) = (job_id.to_owned(), why.chars().take(500).collect::<String>());
        self.write(move |conn| {
            conn.execute(
                "UPDATE cron_jobs SET delivery_error = ?1 WHERE id = ?2",
                params![why, id],
            )?;
            Ok(())
        })
        .await
    }

    /// Runs of a job, newest first (`limit` clamped to [`MAX_CRON_LIST_LIMIT`]).
    pub async fn runs_for(&self, job_id: &str, limit: u32) -> Result<Vec<CronRun>> {
        let job_id = job_id.to_owned();
        let limit = limit.min(MAX_CRON_LIST_LIMIT);
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {RUN_COLS} FROM cron_runs WHERE job_id = ?1 \
                 ORDER BY started_at DESC, id DESC LIMIT ?2"
            ))?;
            let rows = stmt.query_map(params![job_id, limit], |r| Ok(run_from_row(r)))?;
            rows.map(|r| r?).collect()
        })
        .await
    }

    /// The finished runs, newest first, each with what the assistant answered.
    pub async fn cron_inbox(&self, limit: u32) -> Result<Vec<CronInboxItem>> {
        let limit = limit.min(MAX_CRON_LIST_LIMIT);
        self.read(move |conn| {
            let cols: Vec<String> = RUN_COLS.split(", ").map(|c| format!("r.{c}")).collect();
            let mut stmt = conn.prepare(&format!(
                "SELECT {}, j.name, \
                 COALESCE((SELECT substr(m.content, 1, ?2) FROM messages m WHERE m.session_id = r.session_id \
                   AND m.role = 'assistant' AND m.content <> '' ORDER BY m.rank DESC LIMIT 1), ''), \
                 CASE WHEN r.seen_at IS NULL THEN 1 ELSE 0 END \
                 FROM cron_runs r JOIN cron_jobs j ON j.id = r.job_id \
                 WHERE r.state IN {INBOX_STATES} ORDER BY r.started_at DESC, r.id DESC LIMIT ?1",
                cols.join(", ")
            ))?;
            let rows = stmt.query_map(params![limit, INBOX_TEXT_CHARS], |r| {
                Ok((
                    run_from_row(r),
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, i64>(9)? != 0,
                ))
            })?;
            rows.map(|row| {
                let (run, job_name, text, unread) = row?;
                Ok(CronInboxItem {
                    run: run?,
                    job_name,
                    text,
                    unread,
                })
            })
            .collect()
        })
        .await
    }

    /// How many finished runs nobody has looked at.
    pub async fn cron_unread(&self) -> Result<i64> {
        self.read(|conn| {
            Ok(conn.query_row(
                &format!(
                    "SELECT COUNT(*) FROM cron_runs \
                     WHERE seen_at IS NULL AND state IN {INBOX_STATES}"
                ),
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
    }

    /// Marks one finished run as read, or all of them (`None`).
    pub async fn cron_mark_seen(&self, run_id: Option<i64>) -> Result<()> {
        self.write(move |conn| {
            let all = format!(
                "UPDATE cron_runs SET seen_at = ?1 WHERE seen_at IS NULL AND state IN {INBOX_STATES}"
            );
            match run_id {
                Some(id) => conn.execute(&format!("{all} AND id = ?2"), params![now_ms(), id])?,
                None => conn.execute(&all, params![now_ms()])?,
            };
            Ok(())
        })
        .await
    }

    /// Is this session the one a cron run opened? (The app reads a run through its session, under
    /// the profile it lists jobs with, not the profile of the job.)
    pub async fn is_cron_run_session(&self, session_id: &str) -> Result<bool> {
        let session_id = session_id.to_owned();
        self.read(move |conn| {
            let mut stmt = conn.prepare("SELECT 1 FROM cron_runs WHERE session_id = ?1 LIMIT 1")?;
            Ok(stmt.exists(params![session_id])?)
        })
        .await
    }

    /// Deletes finished runs that ended before `cutoff` (Unix ms); live runs
    /// are never touched. Returns the number deleted. Their sessions stay.
    pub async fn purge_runs_older_than(&self, cutoff: i64) -> Result<usize> {
        self.write(move |conn| {
            Ok(conn.execute(
                "DELETE FROM cron_runs WHERE finished_at IS NOT NULL AND finished_at < ?1",
                [cutoff],
            )?)
        })
        .await
    }

    /// Notes an occurrence that did not run (the job's previous run was
    /// still live, or the occurrence was missed by too much): a finished
    /// `skipped` row without a session, `reason` as its error. The job's
    /// `last_*` stay (a skip is not an outcome).
    pub async fn skip_run(&self, job_id: &str, at: i64, reason: &str) -> Result<CronRun> {
        text("reason", reason, false)?;
        let job_id = job_id.to_owned();
        let reason = reason.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            load_job(&tx, &job_id)?;
            tx.execute(
                "INSERT INTO cron_runs (job_id, started_at, finished_at, state, error) \
                 VALUES (?1, ?2, ?2, 'skipped', ?3)",
                params![job_id, at, reason],
            )?;
            let run = load_run(&tx, tx.last_insert_rowid())?;
            tx.commit()?;
            Ok(run)
        })
        .await
    }

    /// Startup recovery: every run still live (the process died) becomes
    /// `interrupted` with `reason` as its error, and its job reports it
    /// (`last_status` `interrupted`). Returns how many.
    pub async fn interrupt_unfinished_runs(&self, now: i64, reason: &str) -> Result<usize> {
        text("reason", reason, false)?;
        let reason = reason.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE cron_jobs SET last_run_at = r.started_at, last_status = 'interrupted', \
                   last_error = ?1, updated_at = ?2 \
                 FROM (SELECT job_id, MAX(started_at) AS started_at FROM cron_runs \
                       WHERE finished_at IS NULL GROUP BY job_id) AS r \
                 WHERE cron_jobs.id = r.job_id",
                params![reason, now_ms()],
            )?;
            let n = tx.execute(
                "UPDATE cron_runs SET state = 'interrupted', finished_at = ?1, error = ?2 \
                 WHERE finished_at IS NULL",
                params![now, reason],
            )?;
            tx.commit()?;
            Ok(n)
        })
        .await
    }
}

/// Only the owner (and an administrator) reads what the task produces.
pub const RESULTS_OWNER: &str = "owner";
/// The whole team reads it.
pub const RESULTS_TEAM: &str = "team";

/// The `results` a task gets: what was asked, else the owner only when it has one. A task of the team is always read
/// by the team.
pub(crate) fn results_of(owner: Option<&str>, asked: Option<&str>) -> &'static str {
    match (owner, asked) {
        (None, _) | (Some(_), Some(RESULTS_TEAM)) => RESULTS_TEAM,
        _ => RESULTS_OWNER,
    }
}

/// `sessions.team_read` of a conversation opened for a task.
pub(crate) fn team_read(owner: Option<&str>, results: &str) -> i64 {
    i64::from(owner.is_some() && results == RESULTS_TEAM)
}

impl Store {
    /// Who the job works for and who reads its results; ends any handover.
    pub async fn set_job_owner(
        &self,
        id: &str,
        owner: Option<String>,
        results: Option<String>,
    ) -> Result<CronJob> {
        let id = id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let job = load_job(&tx, &id)?;
            let results = results_of(owner.as_deref(), results.as_deref().or(Some(&job.results)));
            tx.execute(
                "UPDATE cron_jobs SET owner = ?2, results = ?3, pending_owner = NULL, updated_at = ?4 WHERE id = ?1",
                params![id, owner, results, now_ms()],
            )?;
            let job = load_job(&tx, &id)?;
            tx.commit()?;
            Ok(job)
        })
        .await
    }

    /// Offers the job to `to` (`None`: the offer is withdrawn or declined).
    pub async fn offer_job(&self, id: &str, to: Option<String>) -> Result<CronJob> {
        let id = id.to_owned();
        self.write(move |conn| {
            let n = conn.execute(
                "UPDATE cron_jobs SET pending_owner = ?2 WHERE id = ?1",
                params![id, to],
            )?;
            expect_one(n, &id)?;
            load_job(conn, &id)
        })
        .await
    }
}
