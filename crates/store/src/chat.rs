//! Slack and Teams (tables `chat_*`, migration 106): who is who, which thread is which conversation, and what was
//! already received.

use crate::sessions::{now_ms, SessionId};
use crate::sql::{params, OptionalExtension, Row};
use crate::{Result, Store, StoreError};

/// Accounts linked to one login.
pub const MAX_CHAT_LINKS: i64 = 20;
/// How long a delivery is remembered: longer than any platform tries again.
const EVENTS_KEPT_MS: i64 = 3 * 86_400_000;

/// An account of a platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatAccount {
    pub platform: String,
    pub team: String,
    pub account: String,
    /// As the platform shows it: for a person to recognise, never to decide anything.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatLink {
    pub id: String,
    /// Lower case.
    pub login: String,
    pub who: ChatAccount,
    pub created_at: i64,
}

fn link(r: &Row<'_>) -> crate::sql::Result<ChatLink> {
    Ok(ChatLink {
        id: r.get(0)?,
        login: r.get(1)?,
        who: ChatAccount {
            platform: r.get(2)?,
            team: r.get(3)?,
            account: r.get(4)?,
            name: r.get(5)?,
        },
        created_at: r.get(6)?,
    })
}

const LINK: &str = "id, login, platform, team, account, name, created_at";

/// A thread of a platform.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChatThread {
    pub platform: String,
    pub team: String,
    pub channel: String,
    pub thread: String,
}

impl Store {
    /// The link of an account.
    pub async fn chat_link_of(
        &self,
        platform: &str,
        team: &str,
        account: &str,
    ) -> Result<Option<ChatLink>> {
        let (p, t, a) = (platform.to_owned(), team.to_owned(), account.to_owned());
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {LINK} FROM chat_links WHERE platform = ?1 AND team = ?2 AND account = ?3"),
                    params![p, t, a],
                    link,
                )
                .optional()?)
        })
        .await
    }

    /// The accounts linked to `login`, and those that sent one of its codes and wait for its confirmation (their `id`
    /// is the one of the code).
    pub async fn chat_links(&self, login: &str) -> Result<(Vec<ChatLink>, Vec<ChatLink>)> {
        let login = login.to_lowercase();
        self.read(move |conn| {
            let all = |sql: &str, now: i64| -> Result<Vec<ChatLink>> {
                let mut stmt = conn.prepare(sql)?;
                let rows = stmt
                    .query_map(params![login, now], link)?
                    .collect::<crate::sql::Result<Vec<_>>>()?;
                Ok(rows)
            };
            let linked = all(
                &format!("SELECT {LINK} FROM chat_links WHERE login = ?1 AND created_at <= ?2 ORDER BY created_at, id"),
                i64::MAX,
            )?;
            let waiting = all(
                "SELECT id, login, platform, team, account, name, expires_at FROM chat_codes \
                 WHERE login = ?1 AND expires_at > ?2 AND account IS NOT NULL ORDER BY expires_at, id",
                now_ms(),
            )?;
            Ok((linked, waiting))
        })
        .await
    }

    /// Every linked account, of every login: a personal server has one person.
    pub async fn chat_links_all(&self) -> Result<Vec<ChatLink>> {
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {LINK} FROM chat_links ORDER BY created_at, id"
            ))?;
            let rows = stmt
                .query_map([], link)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Keeps the hash of a code made for `login`; the ones it had not used yet stop working.
    pub async fn chat_code_new(&self, login: &str, hash: &str, ttl_ms: i64) -> Result<()> {
        let (login, hash) = (login.to_lowercase(), hash.to_owned());
        self.write(move |conn| {
            let now = now_ms();
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM chat_codes WHERE expires_at <= ?1 OR (login = ?2 AND account IS NULL)",
                params![now, login],
            )?;
            tx.execute(
                "INSERT INTO chat_codes (id, hash, login, expires_at) VALUES (lower(hex(randomblob(8))), ?1, ?2, ?3)",
                params![hash, login, now + ttl_ms],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// `who` sent the code: `login` now has to confirm. A code is taken once. `None`: unknown, used or too old.
    pub async fn chat_code_claim(&self, hash: &str, who: &ChatAccount) -> Result<Option<String>> {
        let (hash, who) = (hash.to_owned(), who.clone());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let taken = tx.execute(
                "UPDATE chat_codes SET platform = ?2, team = ?3, account = ?4, name = ?5 \
                 WHERE hash = ?1 AND account IS NULL AND expires_at > ?6",
                params![
                    hash,
                    who.platform,
                    who.team,
                    who.account,
                    who.name,
                    now_ms()
                ],
            )?;
            if taken == 0 {
                return Ok(None);
            }
            let login = tx.query_row(
                "SELECT login FROM chat_codes WHERE hash = ?1",
                params![hash],
                |r| r.get(0),
            )?;
            tx.commit()?;
            Ok(Some(login))
        })
        .await
    }

    /// `login` confirms the account that sent its code. The account leaves the login it was linked to, if any.
    /// `None`: nothing waits under this id. `Conflict`: too many accounts.
    pub async fn chat_link_confirm(&self, login: &str, id: &str) -> Result<Option<ChatLink>> {
        let (login, id) = (login.to_lowercase(), id.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let now = now_ms();
            let waiting = tx
                .query_row(
                    "SELECT id, login, platform, team, account, name, expires_at FROM chat_codes \
                     WHERE id = ?1 AND login = ?2 AND expires_at > ?3 AND account IS NOT NULL",
                    params![id, login, now],
                    link,
                )
                .optional()?;
            let Some(mut l) = waiting else {
                return Ok(None);
            };
            tx.execute(
                "DELETE FROM chat_links WHERE platform = ?1 AND team = ?2 AND account = ?3",
                params![l.who.platform, l.who.team, l.who.account],
            )?;
            let n: i64 = tx.query_row(
                "SELECT COUNT(*) FROM chat_links WHERE login = ?1",
                params![login],
                |r| r.get(0),
            )?;
            if n >= MAX_CHAT_LINKS {
                return Err(StoreError::Conflict("too many accounts".into()));
            }
            l.created_at = now;
            tx.execute(
                "INSERT INTO chat_links (id, platform, team, account, name, login, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    l.id,
                    l.who.platform,
                    l.who.team,
                    l.who.account,
                    l.who.name,
                    l.login,
                    now
                ],
            )?;
            tx.execute("DELETE FROM chat_codes WHERE id = ?1", params![id])?;
            tx.commit()?;
            Ok(Some(l))
        })
        .await
    }

    /// Removes a link of `login`, or refuses an account that waits.
    pub async fn chat_link_remove(&self, login: &str, id: &str) -> Result<bool> {
        let (login, id) = (login.to_lowercase(), id.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let n = tx.execute(
                "DELETE FROM chat_links WHERE id = ?1 AND login = ?2",
                params![id, login],
            )? + tx.execute(
                "DELETE FROM chat_codes WHERE id = ?1 AND login = ?2",
                params![id, login],
            )?;
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }

    pub async fn chat_session(&self, t: &ChatThread) -> Result<Option<SessionId>> {
        let t = t.clone();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT session_id FROM chat_threads \
                     WHERE platform = ?1 AND team = ?2 AND channel = ?3 AND thread = ?4",
                    params![t.platform, t.team, t.channel, t.thread],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .map(SessionId))
        })
        .await
    }

    /// Makes the new session `id` the conversation of the thread, in place of the one it had.
    pub async fn chat_open_session(&self, id: &SessionId, t: &ChatThread) -> Result<()> {
        let (id, t) = (id.0.clone(), t.clone());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE sessions SET source = ?2 WHERE id = ?1",
                params![id, t.platform],
            )?;
            tx.execute(
                "INSERT INTO chat_threads (platform, team, channel, thread, session_id) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(platform, team, channel, thread) DO UPDATE SET session_id = excluded.session_id",
                params![t.platform, t.team, t.channel, t.thread, id],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The thread is no conversation any more: its next message opens one.
    pub async fn chat_forget_thread(&self, t: &ChatThread) -> Result<()> {
        let t = t.clone();
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM chat_threads WHERE platform = ?1 AND team = ?2 AND channel = ?3 AND thread = ?4",
                params![t.platform, t.team, t.channel, t.thread],
            )?;
            Ok(())
        })
        .await
    }

    /// Notes a delivery. `false`: it was already received.
    pub async fn chat_event(&self, platform: &str, event_id: &str, place: &str) -> Result<bool> {
        let (p, e, at) = (platform.to_owned(), event_id.to_owned(), place.to_owned());
        self.write(move |conn| {
            let now = now_ms();
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM chat_events WHERE received_at < ?1",
                params![now - EVENTS_KEPT_MS],
            )?;
            let n = tx.execute(
                "INSERT INTO chat_events (platform, event_id, place, received_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(platform, event_id) DO NOTHING",
                params![p, e, at, now],
            )?;
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }

    pub async fn chat_event_done(&self, platform: &str, event_id: &str) -> Result<()> {
        let (p, e) = (platform.to_owned(), event_id.to_owned());
        self.write(move |conn| {
            conn.execute(
                "UPDATE chat_events SET done = 1 WHERE platform = ?1 AND event_id = ?2",
                params![p, e],
            )?;
            Ok(())
        })
        .await
    }

    /// The places that wait for an answer a former process never gave, once each; they do not wait any more.
    pub async fn chat_events_cut(&self, platform: &str) -> Result<Vec<String>> {
        let p = platform.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let places = {
                let mut stmt = tx.prepare(
                    "SELECT DISTINCT place FROM chat_events WHERE platform = ?1 AND done = 0 ORDER BY place",
                )?;
                let rows = stmt
                    .query_map(params![p], |r| r.get::<_, String>(0))?
                    .collect::<crate::sql::Result<Vec<_>>>()?;
                rows
            };
            tx.execute(
                "UPDATE chat_events SET done = 1 WHERE platform = ?1 AND done = 0",
                params![p],
            )?;
            tx.commit()?;
            Ok(places)
        })
        .await
    }
}
