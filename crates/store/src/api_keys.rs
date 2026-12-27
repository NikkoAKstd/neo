//! Keys of the OpenAI-compatible API (tables `api_keys` and `api_conversations`, migration 105). The caller hashes:
//! no key ever reaches this module.

use crate::sessions::{now_ms, SessionId};
use crate::sql::{params, OptionalExtension, Row};
use crate::{NewMessage, Result, Store, StoreError};

/// Keys of one login.
pub const MAX_API_KEYS: i64 = 50;
/// The last use is written at most this often: a busy program must not write at each call.
const USED_EVERY_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKey {
    pub id: String,
    /// Lower case.
    pub owner: String,
    pub name: String,
    /// Names of the agents it opens.
    pub agents: Vec<String>,
    pub wait_cards: bool,
    pub memory: bool,
    /// Milliseconds.
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub last_used_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct NewApiKey {
    pub owner: String,
    pub name: String,
    pub hash: String,
    pub agents: Vec<String>,
    pub wait_cards: bool,
    pub memory: bool,
    pub expires_at: Option<i64>,
}

const COLUMNS: &str =
    "id, owner, name, agents, wait_cards, memory, created_at, expires_at, last_used_at";

fn key(r: &Row<'_>) -> crate::sql::Result<ApiKey> {
    Ok(ApiKey {
        id: r.get(0)?,
        owner: r.get(1)?,
        name: r.get(2)?,
        // Unreadable: a key that opens nothing.
        agents: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
        wait_cards: r.get(4)?,
        memory: r.get(5)?,
        created_at: r.get(6)?,
        expires_at: r.get(7)?,
        last_used_at: r.get(8)?,
    })
}

impl Store {
    /// `Conflict` when the login already has [`MAX_API_KEYS`].
    pub async fn api_key_create(&self, new: NewApiKey) -> Result<ApiKey> {
        self.write(move |conn| {
            let owner = new.owner.to_lowercase();
            let tx = conn.transaction()?;
            let n: i64 = tx.query_row(
                "SELECT COUNT(*) FROM api_keys WHERE owner = ?1",
                params![owner],
                |r| r.get(0),
            )?;
            if n >= MAX_API_KEYS {
                return Err(StoreError::Conflict("too many keys".into()));
            }
            let id: String = tx.query_row("SELECT lower(hex(randomblob(8)))", [], |r| r.get(0))?;
            let agents = serde_json::to_string(&new.agents).unwrap_or_else(|_| "[]".into());
            tx.execute(
                "INSERT INTO api_keys (id, owner, name, hash, agents, wait_cards, memory, created_at, expires_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    id,
                    owner,
                    new.name,
                    new.hash,
                    agents,
                    new.wait_cards,
                    new.memory,
                    now_ms(),
                    new.expires_at
                ],
            )?;
            let made = tx.query_row(
                &format!("SELECT {COLUMNS} FROM api_keys WHERE id = ?1"),
                params![id],
                key,
            )?;
            tx.commit()?;
            Ok(made)
        })
        .await
    }

    /// The keys of a login, the latest first.
    pub async fn api_keys_of(&self, owner: &str) -> Result<Vec<ApiKey>> {
        let owner = owner.to_lowercase();
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM api_keys WHERE owner = ?1 ORDER BY created_at DESC, id"
            ))?;
            let rows = stmt
                .query_map(params![owner], key)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// The key whose SHA-256 is `hash`, unless it has expired.
    pub async fn api_key_by_hash(&self, hash: &str) -> Result<Option<ApiKey>> {
        let hash = hash.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!(
                        "SELECT {COLUMNS} FROM api_keys WHERE hash = ?1 AND (expires_at IS NULL OR expires_at > ?2)"
                    ),
                    params![hash, now_ms()],
                    key,
                )
                .optional()?)
        })
        .await
    }

    /// Remembers that `k` was used, at most once a minute.
    pub async fn api_key_used(&self, k: &ApiKey) -> Result<()> {
        let now = now_ms();
        if k.last_used_at.is_some_and(|t| now - t < USED_EVERY_MS) {
            return Ok(());
        }
        let id = k.id.clone();
        self.write(move |conn| {
            conn.execute(
                "UPDATE api_keys SET last_used_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            Ok(())
        })
        .await
    }

    /// Removes a key of `owner`: it is refused from the next call on. Its conversations stay.
    pub async fn api_key_delete(&self, owner: &str, id: &str) -> Result<Option<ApiKey>> {
        let (owner, id) = (owner.to_lowercase(), id.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let gone = tx
                .query_row(
                    &format!("SELECT {COLUMNS} FROM api_keys WHERE id = ?1 AND owner = ?2"),
                    params![id, owner],
                    key,
                )
                .optional()?;
            tx.execute(
                "DELETE FROM api_keys WHERE id = ?1 AND owner = ?2",
                params![id, owner],
            )?;
            tx.commit()?;
            Ok(gone)
        })
        .await
    }

    /// Takes a deleted agent out of every key: another one of the same name is not opened by them.
    pub async fn forget_profile_api_keys(&self, profile: &str) -> Result<()> {
        let profile = profile.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let all = {
                let mut stmt = tx.prepare("SELECT id, agents FROM api_keys")?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<crate::sql::Result<Vec<_>>>()?;
                rows
            };
            for (id, raw) in all {
                let mut agents: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
                let before = agents.len();
                agents.retain(|a| *a != profile);
                if agents.len() != before {
                    let raw = serde_json::to_string(&agents).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "UPDATE api_keys SET agents = ?2 WHERE id = ?1",
                        params![id, raw],
                    )?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The session of the conversation `name` of this key.
    pub async fn api_conversation(&self, key_id: &str, name: &str) -> Result<Option<SessionId>> {
        let (key_id, name) = (key_id.to_owned(), name.to_owned());
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT session_id FROM api_conversations WHERE key_id = ?1 AND name = ?2",
                    params![key_id, name],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .map(SessionId))
        })
        .await
    }

    /// Makes a new session one of the API: marked `source = 'api'`, filled with the history the caller sent, and
    /// kept under `name` when the caller named its conversation. `Conflict`: another call just opened that name.
    pub async fn api_open_session(
        &self,
        id: &SessionId,
        key_id: &str,
        name: Option<&str>,
        history: Vec<NewMessage>,
    ) -> Result<()> {
        let (id, key_id, name) = (id.0.clone(), key_id.to_owned(), name.map(str::to_owned));
        self.write(move |conn| {
            let now = now_ms();
            let tx = conn.transaction()?;
            tx.execute("UPDATE sessions SET source = 'api' WHERE id = ?1", params![id])?;
            if let Some(name) = name {
                let made = tx.execute(
                    "INSERT INTO api_conversations (key_id, name, session_id) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(key_id, name) DO NOTHING",
                    params![key_id, name, id],
                )?;
                if made == 0 {
                    return Err(StoreError::Conflict("conversation".into()));
                }
            }
            for (rank, m) in history.iter().enumerate() {
                tx.execute(
                    "INSERT INTO messages (session_id, rank, role, content, interrupted, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, rank as i64, m.role.as_str(), m.content, false, now],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }
}
