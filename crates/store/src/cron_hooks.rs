//! Inbound webhooks (migration 91): the address of a scheduled job and the deliveries it received.
//!
//! A job has at most one hook. Its secret is never stored: the server derives it from a key of the data
//! directory, the hook's id and its `generation`. A delivery waits (`taken_at` NULL) until a run of the
//! job takes it; its body is erased then, the run's conversation keeps it. A delivery is taken once.

use crate::sql::{params, OptionalExtension};

use crate::{Result, Store, StoreError};

/// Longest body kept for one delivery (the server cuts it before).
const MAX_BODY: usize = 256 * 1024;
/// Deliveries kept per job once taken (what the screen lists, and what recognises a repeated one).
const KEEP: i64 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronHook {
    pub id: String,
    pub job_id: String,
    pub generation: u32,
    /// Login of the person who opened the address.
    pub created_by: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDelivery {
    pub id: i64,
    pub event: String,
    pub body: String,
    pub received_at: i64,
    pub taken_at: Option<i64>,
}

/// What became of a delivery handed to the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookAccept {
    Queued,
    /// The same delivery id was already received.
    Repeated,
    /// Too many deliveries of this job are waiting.
    Full,
}

const COLS: &str = "id, job_id, generation, created_by, created_at";

fn hook_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<CronHook> {
    Ok(CronHook {
        id: r.get(0)?,
        job_id: r.get(1)?,
        generation: r.get::<_, i64>(2)?.max(0) as u32,
        created_by: r.get(3)?,
        created_at: r.get(4)?,
    })
}

fn delivery_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<HookDelivery> {
    Ok(HookDelivery {
        id: r.get(0)?,
        event: r.get(1)?,
        body: r.get(2)?,
        received_at: r.get(3)?,
        taken_at: r.get(4)?,
    })
}

impl Store {
    /// The hook whose public id is `id`.
    pub async fn cron_hook(&self, id: &str) -> Result<Option<CronHook>> {
        self.one_hook("id", id).await
    }

    /// The hook of a job.
    pub async fn cron_hook_of(&self, job_id: &str) -> Result<Option<CronHook>> {
        self.one_hook("job_id", job_id).await
    }

    async fn one_hook(&self, column: &'static str, value: &str) -> Result<Option<CronHook>> {
        let v = value.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {COLS} FROM cron_hooks WHERE {column} = ?1"),
                    [&v],
                    hook_row,
                )
                .optional()?)
        })
        .await
    }

    /// Every hook (the list of jobs says which ones have an address).
    pub async fn cron_hooks(&self) -> Result<Vec<CronHook>> {
        self.read(|conn| {
            let mut st = conn.prepare(&format!("SELECT {COLS} FROM cron_hooks"))?;
            let rows = st.query_map([], hook_row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Opens an address for a job under the public id `id`, or renews the secret of the one it has
    /// (same address, next generation).
    pub async fn open_cron_hook(
        &self,
        job_id: &str,
        id: &str,
        created_by: &str,
        now: i64,
    ) -> Result<CronHook> {
        let (job, id, by) = (job_id.to_owned(), id.to_owned(), created_by.to_owned());
        self.write(move |conn| {
            let known: Option<i64> = conn
                .query_row("SELECT 1 FROM cron_jobs WHERE id = ?1", [&job], |r| {
                    r.get(0)
                })
                .optional()?;
            if known.is_none() {
                return Err(StoreError::NotFound(job));
            }
            conn.execute(
                "INSERT INTO cron_hooks (id, job_id, generation, created_by, created_at) \
                 VALUES (?1, ?2, 1, ?3, ?4) \
                 ON CONFLICT(job_id) DO UPDATE SET generation = cron_hooks.generation + 1",
                params![id, job, by, now],
            )?;
            Ok(conn.query_row(
                &format!("SELECT {COLS} FROM cron_hooks WHERE job_id = ?1"),
                [&job],
                hook_row,
            )?)
        })
        .await
    }

    /// Closes the address of a job and forgets what is still waiting; `false`: it had none.
    pub async fn close_cron_hook(&self, job_id: &str) -> Result<bool> {
        let job = job_id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let n = tx.execute("DELETE FROM cron_hooks WHERE job_id = ?1", [&job])?;
            tx.execute("DELETE FROM cron_hook_deliveries WHERE job_id = ?1", [&job])?;
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }

    /// Keeps a delivery until a run takes it. `delivery`: the sender's id of this delivery, if any; at
    /// most `max_waiting` deliveries of a job wait.
    pub async fn queue_hook_delivery(
        &self,
        job_id: &str,
        delivery: Option<&str>,
        event: &str,
        body: &str,
        max_waiting: usize,
        now: i64,
    ) -> Result<HookAccept> {
        if body.len() > MAX_BODY {
            return Err(StoreError::TooLarge {
                size: body.len(),
                max: MAX_BODY,
            });
        }
        if body.contains('\0') {
            return Err(StoreError::InvalidContent(
                "the body contains a NUL character".into(),
            ));
        }
        let (job, key) = (job_id.to_owned(), delivery.map(str::to_owned));
        let (event, body) = (event.to_owned(), body.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            if let Some(k) = &key {
                let seen: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM cron_hook_deliveries WHERE job_id = ?1 AND delivery = ?2",
                        params![job, k],
                        |r| r.get(0),
                    )
                    .optional()?;
                if seen.is_some() {
                    return Ok(HookAccept::Repeated);
                }
            }
            let waiting: i64 = tx.query_row(
                "SELECT COUNT(*) FROM cron_hook_deliveries WHERE job_id = ?1 AND taken_at IS NULL",
                [&job],
                |r| r.get(0),
            )?;
            if waiting >= i64::try_from(max_waiting).unwrap_or(i64::MAX) {
                return Ok(HookAccept::Full);
            }
            tx.execute(
                "INSERT INTO cron_hook_deliveries (job_id, delivery, event, body, received_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![job, key, event, body, now],
            )?;
            tx.execute(
                "DELETE FROM cron_hook_deliveries WHERE job_id = ?1 AND taken_at IS NOT NULL \
                   AND id NOT IN (SELECT id FROM cron_hook_deliveries WHERE job_id = ?1 \
                                  ORDER BY id DESC LIMIT ?2)",
                params![job, KEEP],
            )?;
            tx.commit()?;
            Ok(HookAccept::Queued)
        })
        .await
    }

    /// The jobs that may run (enabled, not completed) and have a delivery waiting.
    pub async fn jobs_with_hook_deliveries(&self) -> Result<Vec<String>> {
        self.read(|conn| {
            let mut st = conn.prepare(
                "SELECT DISTINCT d.job_id FROM cron_hook_deliveries d \
                 JOIN cron_jobs j ON j.id = d.job_id \
                 WHERE d.taken_at IS NULL AND j.enabled <> 0 AND j.state = 'scheduled'",
            )?;
            let rows = st.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Takes the oldest waiting deliveries of a job, at most `max`, and erases their bodies here.
    pub async fn take_hook_deliveries(
        &self,
        job_id: &str,
        max: usize,
        now: i64,
    ) -> Result<Vec<HookDelivery>> {
        let job = job_id.to_owned();
        let max = i64::try_from(max).unwrap_or(i64::MAX);
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let taken = {
                let mut st = tx.prepare(
                    "SELECT id, event, body, received_at, taken_at FROM cron_hook_deliveries \
                     WHERE job_id = ?1 AND taken_at IS NULL ORDER BY id LIMIT ?2",
                )?;
                let rows = st.query_map(params![job, max], delivery_row)?;
                rows.collect::<crate::sql::Result<Vec<_>>>()?
            };
            for d in &taken {
                tx.execute(
                    "UPDATE cron_hook_deliveries SET taken_at = ?1, body = '' WHERE id = ?2",
                    params![now, d.id],
                )?;
            }
            tx.commit()?;
            Ok(taken)
        })
        .await
    }

    /// The latest deliveries of a job, newest first (a taken one has no body any more).
    pub async fn hook_deliveries(&self, job_id: &str, limit: usize) -> Result<Vec<HookDelivery>> {
        let job = job_id.to_owned();
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT id, event, body, received_at, taken_at FROM cron_hook_deliveries \
                 WHERE job_id = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let rows = st.query_map(params![job, limit], delivery_row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Forgets the deliveries received before `cutoff` that a run has taken.
    pub async fn purge_hook_deliveries(&self, cutoff: i64) -> Result<usize> {
        self.write(move |conn| {
            Ok(conn.execute(
                "DELETE FROM cron_hook_deliveries WHERE taken_at IS NOT NULL AND received_at < ?1",
                [cutoff],
            )?)
        })
        .await
    }
}
