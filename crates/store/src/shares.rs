//! Read-only links to a conversation: a frozen copy, masked before it is written here, with an end date.

use crate::sql::{params, OptionalExtension, Row};
use crate::{Result, Store};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Share {
    pub id: String,
    pub session_id: String,
    pub title: String,
    /// JSON: `[{role, text, at}]`.
    pub body: String,
    pub messages: u32,
    /// Who made it.
    pub login: String,
    /// Seconds.
    pub created_at: i64,
    pub expires_at: i64,
    /// How many times it was opened.
    pub views: i64,
}

const COLS: &str = "id, session_id, title, body, messages, login, created_at, expires_at, views";

fn share_row(r: &Row<'_>) -> crate::sql::Result<Share> {
    Ok(Share {
        id: r.get(0)?,
        session_id: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        messages: r.get::<_, i64>(4)? as u32,
        login: r.get(5)?,
        created_at: r.get(6)?,
        expires_at: r.get(7)?,
        views: r.get(8)?,
    })
}

impl Store {
    pub async fn create_share(&self, s: &Share) -> Result<()> {
        let s = s.clone();
        self.write(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO session_shares ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
                ),
                params![
                    s.id,
                    s.session_id,
                    s.title,
                    s.body,
                    i64::from(s.messages),
                    s.login,
                    s.created_at,
                    s.expires_at,
                    s.views
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// The links of a session that still work, the last made first, without their text.
    pub async fn shares_of(&self, session_id: &str, now: i64) -> Result<Vec<Share>> {
        let id = session_id.to_owned();
        self.read(move |c| {
            let mut q = c.prepare(
                "SELECT id, session_id, title, '', messages, login, created_at, expires_at, views \
                 FROM session_shares WHERE session_id = ?1 AND expires_at > ?2 \
                 ORDER BY created_at DESC, id",
            )?;
            let rows = q.query_map(params![id, now], share_row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Opens a link, and counts it; `None` when it is over or was removed.
    pub async fn open_share(&self, id: &str, now: i64) -> Result<Option<Share>> {
        let id = id.to_owned();
        self.write(move |c| {
            let n = c.execute(
                "UPDATE session_shares SET views = views + 1 WHERE id = ?1 AND expires_at > ?2",
                params![id, now],
            )?;
            if n == 0 {
                return Ok(None);
            }
            Ok(c.query_row(
                &format!("SELECT {COLS} FROM session_shares WHERE id = ?1"),
                [&id],
                share_row,
            )
            .optional()?)
        })
        .await
    }

    /// Removes every link a person made, and every link to one of their conversations: how many.
    pub async fn close_shares_of(&self, login: &str) -> Result<usize> {
        let login = login.to_owned();
        self.write(move |c| {
            Ok(c.execute(
                "DELETE FROM session_shares WHERE login = ?1 COLLATE NOCASE \
                 OR session_id IN (SELECT id FROM sessions WHERE owner = ?1 COLLATE NOCASE)",
                params![login],
            )?)
        })
        .await
    }

    /// Removes a link of this session; `false`: it has no such link.
    pub async fn delete_share(&self, session_id: &str, id: &str) -> Result<bool> {
        let (session, id) = (session_id.to_owned(), id.to_owned());
        self.write(move |c| {
            let n = c.execute(
                "DELETE FROM session_shares WHERE id = ?1 AND session_id = ?2",
                params![id, session],
            )?;
            Ok(n > 0)
        })
        .await
    }
}
