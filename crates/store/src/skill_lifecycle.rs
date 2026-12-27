//! Trust lifecycle of agent-written skills (tables `skill_lifecycle`, `skill_lifecycle_events`),
//! written by `neo_server::skill_lifecycle`. No skill text is stored.

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension};
use crate::{Result, Store};

/// Events of one skill read at most, the newest first.
const MAX_EVENTS_READ: i64 = 200;

/// The current version of a skill.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SkillRecord {
    pub name: String,
    pub state: String,
    pub hash: String,
    pub version: i64,
    pub creator: String,
    pub profile: String,
    pub source_session: Option<String>,
    pub source_run: Option<String>,
    pub model: Option<String>,
    /// JSON array.
    pub checks: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One line of the history of a skill.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SkillEvent {
    pub name: String,
    pub version: i64,
    pub hash: String,
    pub body_digest: String,
    pub from_state: Option<String>,
    pub to_state: String,
    pub actor: String,
    pub reason: String,
    /// JSON object.
    pub details: String,
    /// Set by the store.
    pub at: i64,
}

const RECORD_COLS: &str = "name, state, hash, version, creator, profile, source_session, \
                           source_run, model, checks, created_at, updated_at";
const EVENT_COLS: &str = "name, version, hash, body_digest, from_state, to_state, actor, reason, \
                          details, at";

fn record(r: &crate::sql::Row<'_>) -> crate::sql::Result<SkillRecord> {
    Ok(SkillRecord {
        name: r.get(0)?,
        state: r.get(1)?,
        hash: r.get(2)?,
        version: r.get(3)?,
        creator: r.get(4)?,
        profile: r.get(5)?,
        source_session: r.get(6)?,
        source_run: r.get(7)?,
        model: r.get(8)?,
        checks: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

fn event(r: &crate::sql::Row<'_>) -> crate::sql::Result<SkillEvent> {
    Ok(SkillEvent {
        name: r.get(0)?,
        version: r.get(1)?,
        hash: r.get(2)?,
        body_digest: r.get(3)?,
        from_state: r.get(4)?,
        to_state: r.get(5)?,
        actor: r.get(6)?,
        reason: r.get(7)?,
        details: r.get(8)?,
        at: r.get(9)?,
    })
}

impl Store {
    pub async fn lifecycle_get(&self, name: &str) -> Result<Option<SkillRecord>> {
        let name = name.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {RECORD_COLS} FROM skill_lifecycle WHERE name = ?1"),
                    [name],
                    record,
                )
                .optional()?)
        })
        .await
    }

    pub async fn lifecycle_list(&self) -> Result<Vec<SkillRecord>> {
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {RECORD_COLS} FROM skill_lifecycle ORDER BY name"
            ))?;
            let rows = st.query_map([], record)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Writes the current version of a skill and its history line, in one transaction. `expected`
    /// is the `(hash, state)` the decision was made on (`None`: no record yet); `false` when it
    /// is no longer there, and nothing is written. The creation date of a record is kept.
    pub async fn lifecycle_put(
        &self,
        rec: SkillRecord,
        ev: SkillEvent,
        expected: Option<(String, String)>,
    ) -> Result<bool> {
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let current: Option<(String, String)> = tx
                .query_row(
                    "SELECT hash, state FROM skill_lifecycle WHERE name = ?1",
                    [&rec.name],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if current != expected {
                return Ok(false);
            }
            let now = now_ms();
            tx.execute(
                "INSERT INTO skill_lifecycle (name, state, hash, version, creator, profile, \
                 source_session, source_run, model, checks, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11) \
                 ON CONFLICT (name) DO UPDATE SET state = excluded.state, hash = excluded.hash, \
                 version = excluded.version, creator = excluded.creator, \
                 profile = excluded.profile, source_session = excluded.source_session, \
                 source_run = excluded.source_run, model = excluded.model, \
                 checks = excluded.checks, updated_at = excluded.updated_at",
                params![
                    rec.name,
                    rec.state,
                    rec.hash,
                    rec.version,
                    rec.creator,
                    rec.profile,
                    rec.source_session,
                    rec.source_run,
                    rec.model,
                    rec.checks,
                    now
                ],
            )?;
            tx.execute(
                &format!(
                    "INSERT INTO skill_lifecycle_events ({EVENT_COLS}) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
                ),
                params![
                    ev.name,
                    ev.version,
                    ev.hash,
                    ev.body_digest,
                    ev.from_state,
                    ev.to_state,
                    ev.actor,
                    ev.reason,
                    ev.details,
                    now
                ],
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// Forgets the current version of a skill (it was deleted); its history stays.
    pub async fn lifecycle_remove(&self, name: &str) -> Result<()> {
        let name = name.to_owned();
        self.write(move |conn| {
            conn.execute("DELETE FROM skill_lifecycle WHERE name = ?1", [name])?;
            Ok(())
        })
        .await
    }

    /// History of a skill, newest first.
    pub async fn lifecycle_history(&self, name: &str) -> Result<Vec<SkillEvent>> {
        let name = name.to_owned();
        self.read(move |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {EVENT_COLS} FROM skill_lifecycle_events WHERE name = ?1 \
                 ORDER BY id DESC LIMIT ?2"
            ))?;
            let rows = st.query_map(params![name, MAX_EVENTS_READ], event)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Whether a version with these instructions was revoked, under any name.
    pub async fn lifecycle_body_revoked(&self, body_digest: &str) -> Result<bool> {
        let digest = body_digest.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM skill_lifecycle_events \
                     WHERE body_digest = ?1 AND to_state = 'revoked' LIMIT 1",
                    [digest],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
        .await
    }
}
