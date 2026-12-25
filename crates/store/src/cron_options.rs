//! Options of a scheduled job beyond the base table (`cron_job_options`, migration 55): `repeat`,
//! `workdir`, `skills`, `context_from`. A job without a row has none. The store only persists
//! (and bounds) them; the server validates and applies them.

use crate::sql::{params, OptionalExtension};

use crate::{Result, Store, StoreError};

/// Most skills and most source jobs one job may name.
pub const MAX_OPTION_ITEMS: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CronOptions {
    /// Runs allowed before the job completes (`None`: no limit).
    pub repeat_times: Option<u32>,
    /// Runs counted so far.
    pub repeat_done: u32,
    /// `@name[/sub]` of a declared host root the run works in.
    pub workdir: Option<String>,
    pub skills: Vec<String>,
    /// Ids of the jobs whose last output the run receives.
    pub context_from: Vec<String>,
    /// Toolsets the runs are restricted to (empty: the profile's usual tools).
    pub enabled_toolsets: Vec<String>,
    /// Each run is shown the job's own previous output.
    pub continuity: bool,
    /// Where a FAILURE notice goes instead of `deliver` (`local` sends none).
    pub failure_deliver: Option<String>,
    /// How many minutes late a missed occurrence may still run (default: the server's window).
    pub grace_minutes: Option<u32>,
    /// Why the job was paused (shown by `get`).
    pub paused_reason: Option<String>,
    /// Name of a script of the human-managed `cron-scripts` folder run before (or instead of) the
    /// agent.
    pub script: Option<String>,
    /// The run is the script alone (no model); its output is the reply.
    pub no_agent: bool,
    /// Name of a script run at each occurrence: an unchanged output skips the run.
    pub monitor: Option<String>,
    /// Hash of the monitor's last output.
    pub monitor_hash: Option<String>,
    /// Name of the shared workspace the run works in (the job's profile must be its owner or a member).
    pub workspace: Option<String>,
}

impl CronOptions {
    pub fn is_empty(&self) -> bool {
        self.repeat_times.is_none()
            && self.workdir.is_none()
            && self.skills.is_empty()
            && self.context_from.is_empty()
            && self.enabled_toolsets.is_empty()
            && !self.continuity
            && self.failure_deliver.is_none()
            && self.grace_minutes.is_none()
            && self.paused_reason.is_none()
            && self.script.is_none()
            && !self.no_agent
            && self.monitor.is_none()
            && self.monitor_hash.is_none()
            && self.workspace.is_none()
    }
}

const COLS: &str = "repeat_times, repeat_done, workdir, skills, context_from, enabled_toolsets, \
                    continuity, failure_deliver, grace_minutes, paused_reason, script, no_agent, monitor, \
                    monitor_hash, workspace";

fn from_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<CronOptions> {
    Ok(CronOptions {
        repeat_times: r.get::<_, Option<i64>>(0)?.map(|n| n.max(0) as u32),
        repeat_done: r.get::<_, i64>(1)?.max(0) as u32,
        workdir: r.get(2)?,
        skills: names(&r.get::<_, String>(3)?),
        context_from: names(&r.get::<_, String>(4)?),
        enabled_toolsets: names(&r.get::<_, String>(5)?),
        continuity: r.get::<_, i64>(6)? != 0,
        failure_deliver: r.get(7)?,
        grace_minutes: r.get::<_, Option<i64>>(8)?.map(|n| n.max(0) as u32),
        paused_reason: r.get(9)?,
        script: r.get(10)?,
        no_agent: r.get::<_, i64>(11)? != 0,
        monitor: r.get(12)?,
        monitor_hash: r.get(13)?,
        workspace: r.get(14)?,
    })
}

fn names(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(json).unwrap_or_default()
}

impl Store {
    /// The options of a job (the default, empty, when it has none).
    pub async fn cron_options(&self, job_id: &str) -> Result<CronOptions> {
        let id = job_id.to_owned();
        self.read(move |conn| {
            let row = conn
                .query_row(
                    &format!("SELECT {COLS} FROM cron_job_options WHERE job_id = ?1"),
                    [&id],
                    from_row,
                )
                .optional()?;
            Ok(row.unwrap_or_default())
        })
        .await
    }

    /// [`Store::cron_options`] on the calling thread: the approval card of a tool is built where
    /// nothing can be awaited (see `cron_view_blocking`). Everywhere else, use the async read.
    pub fn cron_options_blocking(&self, job_id: &str) -> Result<CronOptions> {
        let mut guard = crate::checkout(&self.inner);
        let conn: &mut crate::sql::Connection = &mut guard;
        let row = conn
            .query_row(
                &format!("SELECT {COLS} FROM cron_job_options WHERE job_id = ?1"),
                [job_id],
                from_row,
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Replaces the options of a job (an empty set removes the row).
    pub async fn set_cron_options(&self, job_id: &str, o: CronOptions) -> Result<()> {
        if o.skills.len() > MAX_OPTION_ITEMS
            || o.context_from.len() > MAX_OPTION_ITEMS
            || o.enabled_toolsets.len() > 32
        {
            return Err(StoreError::InvalidContent(
                "too many skills or source jobs".into(),
            ));
        }
        let id = job_id.to_owned();
        self.write(move |conn| {
            if o.is_empty() {
                conn.execute("DELETE FROM cron_job_options WHERE job_id = ?1", [&id])?;
                return Ok(());
            }
            conn.execute(
                "INSERT INTO cron_job_options \
                   (job_id, repeat_times, repeat_done, workdir, skills, context_from, \
                    enabled_toolsets, continuity, failure_deliver, grace_minutes, paused_reason, \
                    script, no_agent, monitor, monitor_hash, workspace) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16) \
                 ON CONFLICT(job_id) DO UPDATE SET repeat_times = ?2, repeat_done = ?3, \
                   workdir = ?4, skills = ?5, context_from = ?6, enabled_toolsets = ?7, \
                   continuity = ?8, failure_deliver = ?9, grace_minutes = ?10, \
                   paused_reason = ?11, script = ?12, no_agent = ?13, monitor = ?14, \
                   monitor_hash = ?15, workspace = ?16",
                params![
                    id,
                    o.repeat_times.map(i64::from),
                    i64::from(o.repeat_done),
                    o.workdir,
                    serde_json::to_string(&o.skills).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&o.context_from).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&o.enabled_toolsets).unwrap_or_else(|_| "[]".into()),
                    i64::from(o.continuity),
                    o.failure_deliver,
                    o.grace_minutes.map(i64::from),
                    o.paused_reason,
                    o.script,
                    i64::from(o.no_agent),
                    o.monitor,
                    o.monitor_hash,
                    o.workspace,
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Remembers the hash of the monitor's last output (only that column).
    pub async fn cron_set_monitor_hash(&self, job_id: &str, hash: &str) -> Result<()> {
        let (id, h) = (job_id.to_owned(), hash.to_owned());
        self.write(move |conn| {
            conn.execute(
                "UPDATE cron_job_options SET monitor_hash = ?2 WHERE job_id = ?1",
                params![id, h],
            )?;
            Ok(())
        })
        .await
    }

    /// Counts one run of the job against its `repeat`; `true` when that was the last one allowed
    /// (the caller then completes the job). No `repeat`: nothing is counted, `false`.
    pub async fn cron_count_run(&self, job_id: &str) -> Result<bool> {
        let id = job_id.to_owned();
        self.write(move |conn| {
            let changed = conn.execute(
                "UPDATE cron_job_options SET repeat_done = repeat_done + 1 \
                 WHERE job_id = ?1 AND repeat_times IS NOT NULL",
                [&id],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            let (times, done): (i64, i64) = conn.query_row(
                "SELECT repeat_times, repeat_done FROM cron_job_options WHERE job_id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok(done >= times)
        })
        .await
    }
}
