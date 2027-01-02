//! What people thought of the answers of the agents: good or bad, one rating per person and per answer.

use crate::sql::{params, OptionalExtension};
use crate::{Result, Store, StoreError};

/// Why an answer was bad.
pub const RATING_REASONS: [&str; 4] = ["wrong", "incomplete", "too_long", "not_asked"];
const MAX_COMMENT_CHARS: usize = 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rating {
    pub message_id: i64,
    pub good: bool,
    pub reason: Option<String>,
    pub comment: Option<String>,
}

/// The ratings of one agent with one model, everybody together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatingTotal {
    pub agent: String,
    pub model: String,
    pub count: i64,
    pub good: i64,
}

/// One rating as it is exported: nobody, no conversation, no comment, and the day only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatingRow {
    pub agent: String,
    pub model: String,
    pub good: bool,
    pub reason: Option<String>,
    /// Midnight UTC of the day it was given, in milliseconds.
    pub day: i64,
}

impl Store {
    /// Every rating, without who gave it, about what, or their words.
    pub async fn rating_rows(&self) -> Result<Vec<RatingRow>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT agent, model, good, reason, updated_at - updated_at % 86400000 FROM message_ratings \
                 ORDER BY 5, agent, model, good, reason",
            )?;
            let rows = stmt.query_map(params![], |r| {
                Ok(RatingRow {
                    agent: r.get(0)?,
                    model: r.get(1)?,
                    good: r.get::<_, i64>(2)? != 0,
                    reason: r.get(3)?,
                    day: r.get(4)?,
                })
            })?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// The last final answer of the conversation: the one a rating can be given to.
    pub async fn rating_last_answer(&self, session: &str) -> Result<Option<i64>> {
        let session = session.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT id FROM messages WHERE session_id = ?1 AND role = 'assistant' AND content <> '' \
                     AND (tool_calls_json IS NULL OR tool_calls_json IN ('', '[]')) ORDER BY id DESC LIMIT 1",
                    params![session],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await
    }

    /// Rates the answer `r.message_id` of the conversation `session` for `login`, in place of an earlier rating.
    /// Only a final answer is rated: a message of the agent that says something and calls no tool.
    pub async fn rating_set(&self, session: &str, login: &str, r: Rating) -> Result<()> {
        if r.reason
            .as_deref()
            .is_some_and(|x| !RATING_REASONS.contains(&x))
        {
            return Err(StoreError::InvalidContent("reason".into()));
        }
        let comment = r
            .comment
            .map(|c| c.trim().chars().take(MAX_COMMENT_CHARS).collect::<String>())
            .filter(|c| !c.is_empty());
        // A good answer has nothing to explain.
        let reason = r.reason.filter(|_| !r.good);
        let (session, login) = (session.to_owned(), login.to_owned());
        self.write(move |conn| {
            let found: Option<(String, String)> = conn
                .query_row(
                    "SELECT s.profile, s.model FROM messages m JOIN sessions s ON s.id = m.session_id \
                     WHERE m.id = ?1 AND m.session_id = ?2 AND m.role = 'assistant' AND m.content <> '' \
                     AND (m.tool_calls_json IS NULL OR m.tool_calls_json IN ('', '[]'))",
                    params![r.message_id, session],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((agent, model)) = found else {
                return Err(StoreError::NotFound(format!("answer {}", r.message_id)));
            };
            conn.execute(
                "INSERT INTO message_ratings (message_id, login, session_id, good, reason, comment, agent, model, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                 ON CONFLICT (message_id, login) DO UPDATE SET good = excluded.good, reason = excluded.reason, \
                 comment = excluded.comment, updated_at = excluded.updated_at",
                params![r.message_id, login, session, i64::from(r.good), reason, comment, agent, model, crate::sessions::now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn rating_remove(&self, session: &str, login: &str, message_id: i64) -> Result<()> {
        let (session, login) = (session.to_owned(), login.to_owned());
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM message_ratings WHERE message_id = ?1 AND login = ?2 AND session_id = ?3",
                params![message_id, login, session],
            )?;
            Ok(())
        })
        .await
    }

    /// What `login` rated in the conversation `session`.
    pub async fn ratings_of(&self, session: &str, login: &str) -> Result<Vec<Rating>> {
        let (session, login) = (session.to_owned(), login.to_owned());
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT message_id, good, reason, comment FROM message_ratings \
                 WHERE session_id = ?1 AND login = ?2 ORDER BY message_id",
            )?;
            let rows = stmt.query_map(params![session, login], |r| {
                Ok(Rating {
                    message_id: r.get(0)?,
                    good: r.get::<_, i64>(1)? != 0,
                    reason: r.get(2)?,
                    comment: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Counts per agent and model: no conversation, no person.
    pub async fn rating_totals(&self) -> Result<Vec<RatingTotal>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT agent, model, COUNT(*), CAST(SUM(good) AS BIGINT) FROM message_ratings \
                 GROUP BY agent, model ORDER BY agent, model",
            )?;
            let rows = stmt.query_map(params![], |r| {
                Ok(RatingTotal {
                    agent: r.get(0)?,
                    model: r.get(1)?,
                    count: r.get(2)?,
                    good: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }
}
