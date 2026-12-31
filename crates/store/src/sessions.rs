//! Sessions and messages.

use crate::profile::DEFAULT_PROFILE;
use crate::sql::OptionalExtension;
use crate::sql::{params, Connection, ErrorCode, Row, TransactionBehavior};
use crate::{Result, Store, StoreError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum size, in bytes, of a message content (and of other free-form text).
pub const MAX_MESSAGE_BYTES: usize = 1_048_576;

/// Attempts at generating a collision-free session id.
const ID_ATTEMPTS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub String);

#[derive(Debug, Clone)]
pub struct NewSession {
    pub model: String,
    pub system_prompt: String,
    pub tools_json: String,
    /// MCP tools frozen at creation (JSON array); `[]` when none.
    pub mcp_tools_json: String,
    pub cwd: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionRecord {
    pub id: SessionId,
    pub title: Option<String>,
    pub model: String,
    pub system_prompt: String,
    pub tools_json: String,
    /// MCP tools frozen at creation (JSON array); `[]` when none.
    pub mcp_tools_json: String,
    pub cwd: Option<String>,
    /// Profile (« bot ») the session belongs to; `default` for sessions that predate profiles.
    pub profile: String,
    pub pinned: bool,
    pub archived: bool,
    pub unread: bool,
    /// Hidden from the session list.
    pub hidden: bool,
    /// Unix time, milliseconds.
    pub created_at: i64,
    /// Unix time, milliseconds; strictly increases on every change.
    pub updated_at: i64,
}

/// Characters kept of the first user message in a [`SessionSummary`].
pub const PREVIEW_CHARS: u32 = 100;

/// One row of the session list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: SessionId,
    pub title: Option<String>,
    pub model: String,
    /// First user message, at most [`PREVIEW_CHARS`] characters (empty if none).
    pub preview: String,
    /// Unix time, milliseconds.
    pub created_at: i64,
    /// Unix time, milliseconds.
    pub updated_at: i64,
    /// All messages, those with `display_kind = 'hidden'` included.
    pub message_count: i64,
    pub archived: bool,
    pub pinned: bool,
    pub unread: bool,
    pub hidden: bool,
    /// Origin of the session: `"desktop"` or `"cron"` (a scheduled run).
    pub source: String,
    pub profile: String,
    /// Working folder of the session, when it has one.
    pub cwd: Option<String>,
}

/// Hard cap on the rows of any page, whatever the caller asked for.
pub const MAX_PAGE_LIMIT: u32 = 500;

/// Default byte budget of a budgeted message page: the cumulative size of
/// `content` and `tool_calls_json` of the rows returned.
pub const PAGE_BYTE_BUDGET: usize = 8 * 1024 * 1024;

/// Maximum size, in bytes, of a session title set through a patch: 100
/// characters of up to 4 bytes each (the REST layer limits the characters).
pub const MAX_TITLE_BYTES: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchivedFilter {
    Exclude,
    Only,
    Include,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOrder {
    /// `updated_at` descending.
    Recent,
    /// `created_at` descending.
    Created,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageOrder {
    /// Ordinary paging from the first message.
    Oldest,
    /// Paging from the end; rows are still returned chronologically.
    Latest,
}

/// Filters of [`Store::session_page`]. Sessions whose `hidden` flag is set
/// never appear.
#[derive(Debug, Clone, Copy)]
pub struct SessionQuery {
    pub limit: u32,
    pub offset: u32,
    /// Minimum number of messages (hidden ones included).
    pub min_messages: u32,
    pub archived: ArchivedFilter,
    pub order: SessionOrder,
}

/// Which `source`s a page lists: `include` empty means every source;
/// `exclude` always wins.
#[derive(Debug, Clone, Default)]
pub struct SourceFilter {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// Mode `enterprise` (isolation) : seulement les sessions de ce login et celles sans propriétaire
    /// (créées par le serveur : tâches planifiées, Kanban, Oracle).
    pub owner: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionPage {
    pub rows: Vec<SessionSummary>,
    /// Sessions matching the filters, ignoring limit/offset.
    pub total: i64,
}

#[derive(Debug, Clone)]
pub struct MessagePage {
    pub rows: Vec<MessageRecord>,
    /// All messages of the session.
    pub total: i64,
}

/// Partial update of a session; at least one field must be set.
#[derive(Debug, Clone, Default)]
pub struct SessionPatch {
    /// `None` leaves the title alone; `Some(None)` clears it (NULL).
    pub title: Option<Option<String>>,
    pub archived: Option<bool>,
    pub pinned: Option<bool>,
    pub unread: Option<bool>,
    pub hidden: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "system" => Role::System,
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "tool" => Role::Tool,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct NewMessage {
    pub role: Role,
    pub content: String,
    pub tool_calls_json: Option<String>,
    /// Id of the tool call a `tool` message answers.
    pub tool_call_id: Option<String>,
    pub interrupted: bool,
    pub display_kind: Option<String>,
}

/// A message to import: what [`NewMessage`] holds, and when it was written (ms, `None` = the
/// session's start).
#[derive(Debug, Clone)]
pub struct ImportedMessage {
    pub msg: NewMessage,
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct MessageRecord {
    /// Global id (increasing across all sessions).
    pub id: i64,
    pub rank: i64,
    pub role: Role,
    pub content: String,
    pub tool_calls_json: Option<String>,
    pub tool_call_id: Option<String>,
    pub interrupted: bool,
    pub display_kind: Option<String>,
    /// Unix time, milliseconds.
    pub created_at: i64,
    /// A tool result the model no longer reads (see [`MessageRecord::model_content`]).
    pub pruned: bool,
}

impl MessageRecord {
    /// What the model reads of this message; `content` is what a person sees.
    pub fn model_content(&self) -> std::borrow::Cow<'_, str> {
        if self.pruned {
            neo_core::context::pruned_text(&self.content).into()
        } else {
            self.content.as_str().into()
        }
    }
}

fn check_text(what: &str, s: &str) -> Result<()> {
    if s.len() > MAX_MESSAGE_BYTES {
        return Err(StoreError::TooLarge {
            size: s.len(),
            max: MAX_MESSAGE_BYTES,
        });
    }
    if s.contains('\0') {
        return Err(StoreError::InvalidContent(format!(
            "{what} contains a NUL character"
        )));
    }
    Ok(())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// `YYYYMMDD_HHMMSS` (UTC) for a Unix time in milliseconds.
fn format_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}_{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn session_from_row(r: &Row<'_>) -> crate::sql::Result<SessionRecord> {
    Ok(SessionRecord {
        id: SessionId(r.get("id")?),
        title: r.get("title")?,
        model: r.get("model")?,
        system_prompt: r.get("system_prompt")?,
        tools_json: r.get("tools_json")?,
        mcp_tools_json: r.get("mcp_tools_json")?,
        cwd: r.get("cwd")?,
        profile: r.get("profile")?,
        pinned: r.get("pinned")?,
        archived: r.get("archived")?,
        unread: r.get("unread")?,
        hidden: r.get("hidden")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub(crate) fn message_from_row(r: &Row<'_>) -> crate::sql::Result<MessageRecord> {
    let role: String = r.get("role")?;
    let role = Role::parse(&role).ok_or_else(|| {
        crate::sql::Error::FromSqlConversionFailure(
            0,
            crate::sql::types::Type::Text,
            format!("unknown role {role:?}").into(),
        )
    })?;
    Ok(MessageRecord {
        id: r.get("id")?,
        rank: r.get("rank")?,
        role,
        content: r.get("content")?,
        tool_calls_json: r.get("tool_calls_json")?,
        tool_call_id: r.get("tool_call_id")?,
        interrupted: r.get("interrupted")?,
        display_kind: r.get("display_kind")?,
        created_at: r.get("created_at")?,
        pruned: r.get("pruned")?,
    })
}

pub(crate) const MSG_COLS: &str =
    "id, rank, role, content, tool_calls_json, tool_call_id, interrupted, display_kind, created_at, pruned";

const SESSION_COLS: &str =
    "id, title, model, system_prompt, tools_json, mcp_tools_json, cwd, profile, pinned, archived, unread, hidden, \
     created_at, updated_at";

/// Only `None`, "hidden" and, on an assistant message, [`neo_core::DISPLAY_CUT`] are ever stored: a
/// peer-controlled string must not reach the column.
fn check_display_kind(m: &NewMessage) -> Result<()> {
    match m.display_kind.as_deref() {
        None | Some("hidden") => Ok(()),
        Some(neo_core::DISPLAY_CUT) if m.role == Role::Assistant => Ok(()),
        Some(_) => Err(StoreError::InvalidContent(
            "display_kind must be absent, \"hidden\" or, for an assistant message, \"cut\"".into(),
        )),
    }
}

/// SQL condition on a `messages m` row: not marked hidden.
const NOT_HIDDEN_MSG: &str = "(m.display_kind IS NULL OR m.display_kind <> 'hidden')";

/// Scalar subquery: message count of the session row `s`, hidden messages
/// included (as the Python server counts them; only the preview skips them).
/// Source filter of the COUNT query (`?3` include, `?4` exclude, JSON arrays).
const SOURCE_OK: &str = "(?3 = '[]' OR source IN (SELECT value FROM json_each(?3))) \
     AND source NOT IN (SELECT value FROM json_each(?4))";
/// Same for the page query (`?6`, `?7`).
const SOURCE_OK_6: &str = "(?6 = '[]' OR source IN (SELECT value FROM json_each(?6))) \
     AND source NOT IN (SELECT value FROM json_each(?7))";
const MESSAGE_COUNT: &str = "(SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id)";

fn message_page(
    conn: &mut Connection,
    id: &str,
    limit: u32,
    offset: u32,
    order: MessageOrder,
    budget: Option<usize>,
) -> Result<MessagePage> {
    let tx = conn.transaction()?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
        params![id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(StoreError::NotFound(format!("session {id}")));
    }
    let total: i64 = tx.query_row(
        "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
        params![id],
        |r| r.get(0),
    )?;
    // Fixed fragment chosen from an enum, never from user input.
    let dir = match order {
        MessageOrder::Oldest => "ASC",
        MessageOrder::Latest => "DESC",
    };
    let mut rows = match budget {
        None => {
            let mut stmt = tx.prepare(&format!(
                "SELECT {MSG_COLS} FROM messages WHERE session_id = ?1 \
                 ORDER BY rank {dir} LIMIT ?2 OFFSET ?3"
            ))?;
            let mapped = stmt.query_map(params![id, limit, offset], message_from_row)?;
            mapped.collect::<crate::sql::Result<Vec<_>>>()?
        }
        Some(budget) => {
            // Sizes only are computed over the window, walking from the end
            // that is dropped last (`dir`); rows are kept while the running
            // total fits, the first one always. Contents of dropped rows are
            // never loaded.
            let mut stmt = tx.prepare(&format!(
                "WITH w AS (SELECT rank, octet_length(content) \
                              + COALESCE(octet_length(tool_calls_json), 0) AS own \
                            FROM messages WHERE session_id = ?1 \
                            ORDER BY rank {dir} LIMIT ?2 OFFSET ?3), \
                 c AS (SELECT rank, \
                         SUM(own) OVER (ORDER BY rank {dir} ROWS UNBOUNDED PRECEDING) AS cum, \
                         ROW_NUMBER() OVER (ORDER BY rank {dir}) AS n FROM w) \
                 SELECT {MSG_COLS} FROM messages WHERE session_id = ?1 \
                   AND rank IN (SELECT rank FROM c WHERE cum <= ?4 OR n = 1) \
                 ORDER BY rank {dir}"
            ))?;
            let budget = i64::try_from(budget).unwrap_or(i64::MAX);
            let mapped = stmt.query_map(params![id, limit, offset, budget], message_from_row)?;
            mapped.collect::<crate::sql::Result<Vec<_>>>()?
        }
    };
    tx.commit()?;
    if order == MessageOrder::Latest {
        rows.reverse();
    }
    Ok(MessagePage { rows, total })
}

pub(crate) fn insert_session(conn: &Connection, s: &NewSession) -> Result<SessionRecord> {
    insert_session_in(conn, s, DEFAULT_PROFILE)
}

pub(crate) fn insert_session_in(
    conn: &Connection,
    s: &NewSession,
    profile: &str,
) -> Result<SessionRecord> {
    for _ in 0..ID_ATTEMPTS {
        let now = now_ms();
        let suffix: String =
            conn.query_row("SELECT lower(hex(randomblob(3)))", [], |r| r.get(0))?;
        let id = format!("{}_{suffix}", format_utc(now));
        let res = conn.execute(
            "INSERT INTO sessions (id, model, system_prompt, tools_json, mcp_tools_json, cwd, profile, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?8, ?7, ?7)",
            params![id, s.model, s.system_prompt, s.tools_json, s.mcp_tools_json, s.cwd, now, profile],
        );
        match res {
            Ok(_) => {
                return Ok(SessionRecord {
                    id: SessionId(id),
                    title: None,
                    model: s.model.clone(),
                    system_prompt: s.system_prompt.clone(),
                    tools_json: s.tools_json.clone(),
                    mcp_tools_json: s.mcp_tools_json.clone(),
                    cwd: s.cwd.clone(),
                    profile: profile.to_string(),
                    pinned: false,
                    archived: false,
                    unread: false,
                    hidden: false,
                    created_at: now,
                    updated_at: now,
                });
            }
            Err(crate::sql::Error::SqliteFailure(e, _))
                if e.code == ErrorCode::ConstraintViolation =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(StoreError::Pool(
        "could not generate a unique session id".into(),
    ))
}

impl Store {
    /// Creates a session; the id is generated here as
    /// `YYYYMMDD_HHMMSS_<6 lowercase hex>` (UTC).
    pub async fn create_session(&self, new: NewSession) -> Result<SessionRecord> {
        check_text("model", &new.model)?;
        check_text("system_prompt", &new.system_prompt)?;
        check_text("tools_json", &new.tools_json)?;
        check_text("mcp_tools_json", &new.mcp_tools_json)?;
        if let Some(cwd) = &new.cwd {
            check_text("cwd", cwd)?;
        }
        self.write(move |conn| insert_session(conn, &new)).await
    }

    /// [`Store::create_session`] in a profile. The name must be a valid profile
    /// id (`profile::validate_profile_name`); whether the profile exists on
    /// disk is the caller's business.
    pub async fn create_session_in_profile(
        &self,
        new: NewSession,
        profile: &str,
    ) -> Result<SessionRecord> {
        crate::profile::validate_profile_name(profile)
            .map_err(|e| StoreError::InvalidContent(e.to_string()))?;
        check_text("model", &new.model)?;
        check_text("system_prompt", &new.system_prompt)?;
        check_text("tools_json", &new.tools_json)?;
        check_text("mcp_tools_json", &new.mcp_tools_json)?;
        if let Some(cwd) = &new.cwd {
            check_text("cwd", cwd)?;
        }
        let profile = profile.to_string();
        self.write(move |conn| insert_session_in(conn, &new, &profile))
            .await
    }

    /// Creates a session under an id chosen by the caller, with its messages, in one transaction
    /// (`POST /api/sessions/import`). `Ok(None)` when the id already exists (nothing is written).
    /// The messages keep their order and their times; `created_at` (ms) dates the session.
    pub async fn import_session(
        &self,
        id: &str,
        new: NewSession,
        profile: &str,
        title: Option<String>,
        created_at: Option<i64>,
        messages: Vec<ImportedMessage>,
    ) -> Result<Option<SessionRecord>> {
        crate::profile::validate_profile_name(profile)
            .map_err(|e| StoreError::InvalidContent(e.to_string()))?;
        check_text("model", &new.model)?;
        check_text("system_prompt", &new.system_prompt)?;
        check_text("tools_json", &new.tools_json)?;
        check_text("mcp_tools_json", &new.mcp_tools_json)?;
        if let Some(cwd) = &new.cwd {
            check_text("cwd", cwd)?;
        }
        if let Some(t) = &title {
            if t.len() > MAX_TITLE_BYTES {
                return Err(StoreError::InvalidContent("title too long".into()));
            }
            check_text("title", t)?;
        }
        for m in &messages {
            check_text("message content", &m.msg.content)?;
            if let Some(tc) = &m.msg.tool_calls_json {
                check_text("tool_calls_json", tc)?;
            }
            if let Some(t) = &m.msg.tool_call_id {
                check_text("tool_call_id", t)?;
            }
            check_display_kind(&m.msg)?;
        }
        let (id, profile) = (id.to_owned(), profile.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let exists = tx
                .query_row("SELECT 1 FROM sessions WHERE id = ?1", params![id], |_| Ok(()))
                .is_ok();
            if exists {
                return Ok(None);
            }
            let now = now_ms();
            let created = created_at.filter(|c| *c > 0 && *c <= now).unwrap_or(now);
            let last = messages
                .iter()
                .filter_map(|m| m.created_at)
                .max()
                .filter(|t| *t >= created && *t <= now)
                .unwrap_or(created);
            tx.execute(
                "INSERT INTO sessions (id, model, system_prompt, tools_json, mcp_tools_json, cwd, profile, title, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id, new.model, new.system_prompt, new.tools_json, new.mcp_tools_json, new.cwd,
                    profile, title, created, last
                ],
            )?;
            for (rank, m) in messages.iter().enumerate() {
                let at = m.created_at.filter(|t| *t > 0 && *t <= now).unwrap_or(created);
                tx.execute(
                    "INSERT INTO messages (session_id, rank, role, content, tool_calls_json, interrupted, created_at, display_kind, tool_call_id) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        id,
                        rank as i64,
                        m.msg.role.as_str(),
                        m.msg.content,
                        m.msg.tool_calls_json,
                        m.msg.interrupted,
                        at,
                        m.msg.display_kind,
                        m.msg.tool_call_id
                    ],
                )?;
            }
            tx.commit()?;
            Ok(Some(SessionRecord {
                id: SessionId(id),
                title,
                model: new.model,
                system_prompt: new.system_prompt,
                tools_json: new.tools_json,
                mcp_tools_json: new.mcp_tools_json,
                cwd: new.cwd,
                profile,
                pinned: false,
                archived: false,
                unread: false,
                hidden: false,
                created_at: created,
                updated_at: last,
            }))
        })
        .await
    }

    /// Number of sessions per profile, hidden ones and cron runs excluded
    /// (what the lists show). Profiles without a session are absent.
    pub async fn profile_session_counts(&self) -> Result<Vec<(String, i64)>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT profile, COUNT(*) FROM sessions WHERE hidden = 0 AND source <> 'cron' \
                 GROUP BY profile ORDER BY profile",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Ids of every session of a profile, whatever their state (hidden, archived and cron runs included).
    pub async fn session_ids_of_profile(&self, profile: &str) -> Result<Vec<String>> {
        let profile = profile.to_string();
        self.read(move |conn| {
            let mut st = conn.prepare("SELECT id FROM sessions WHERE profile = ?1 ORDER BY id")?;
            let rows = st.query_map(params![profile], |r| r.get(0))?;
            Ok(rows.collect::<crate::sql::Result<Vec<String>>>()?)
        })
        .await
    }

    /// Number of sessions of a profile, whatever their state (hidden and archived included).
    pub async fn count_profile_sessions(&self, profile: &str) -> Result<i64> {
        let profile = profile.to_string();
        self.read(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM sessions WHERE profile = ?1",
                params![profile],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// Appends a message at the next rank and bumps the session's `updated_at`.
    pub async fn append_message(&self, id: &SessionId, msg: NewMessage) -> Result<MessageRecord> {
        check_text("message content", &msg.content)?;
        if let Some(tc) = &msg.tool_calls_json {
            check_text("tool_calls_json", tc)?;
        }
        if let Some(t) = &msg.tool_call_id {
            check_text("tool_call_id", t)?;
        }
        check_display_kind(&msg)?;
        let id = id.0.clone();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now = now_ms();
            let touched = tx.execute(
                "UPDATE sessions SET updated_at = MAX(?2, updated_at + 1) WHERE id = ?1",
                params![id, now],
            )?;
            if touched == 0 {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            let rank: i64 = tx.query_row(
                "SELECT COALESCE(MAX(rank) + 1, 0) FROM messages WHERE session_id = ?1",
                params![id],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO messages (session_id, rank, role, content, tool_calls_json, interrupted, created_at, display_kind, tool_call_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    id,
                    rank,
                    msg.role.as_str(),
                    msg.content,
                    msg.tool_calls_json,
                    msg.interrupted,
                    now,
                    msg.display_kind,
                    msg.tool_call_id
                ],
            )?;
            let gid = tx.last_insert_rowid();
            tx.commit()?;
            Ok(MessageRecord {
                id: gid,
                rank,
                role: msg.role,
                content: msg.content,
                tool_calls_json: msg.tool_calls_json,
                tool_call_id: msg.tool_call_id,
                interrupted: msg.interrupted,
                display_kind: msg.display_kind,
                created_at: now,
                pruned: false,
            })
        })
        .await
    }

    /// All messages of a session in rank order (empty if the session is
    /// unknown or has none).
    pub async fn load_messages(&self, id: &SessionId) -> Result<Vec<MessageRecord>> {
        let id = id.0.clone();
        self.read(move |conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {MSG_COLS} FROM messages WHERE session_id = ?1 ORDER BY rank"
            ))?;
            let rows = stmt.query_map(params![id], message_from_row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// One session by id; `StoreError::NotFound` if it does not exist.
    pub async fn get_session(&self, id: &SessionId) -> Result<SessionRecord> {
        let id = id.0.clone();
        self.read(move |conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {SESSION_COLS} FROM sessions WHERE id = ?1"
            ))?;
            let mut rows = stmt.query_map(params![id], session_from_row)?;
            match rows.next() {
                Some(r) => Ok(r?),
                None => Err(StoreError::NotFound(format!("session {id}"))),
            }
        })
        .await
    }

    /// Sessions ordered by `updated_at` descending (most recent first).
    pub async fn list_sessions(&self, limit: u32, offset: u32) -> Result<Vec<SessionRecord>> {
        self.read(move |conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {SESSION_COLS} FROM sessions \
                 ORDER BY updated_at DESC, id DESC LIMIT ?1 OFFSET ?2"
            ))?;
            let rows = stmt.query_map(params![limit, offset], session_from_row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// One page of session summaries, `updated_at` descending, all archived
    /// states, hidden sessions excluded. Thin wrapper over
    /// [`Store::session_page`].
    pub async fn session_summaries(&self, limit: u32, offset: u32) -> Result<Vec<SessionSummary>> {
        Ok(self
            .session_page(SessionQuery {
                limit,
                offset,
                min_messages: 0,
                archived: ArchivedFilter::Include,
                order: SessionOrder::Recent,
            })
            .await?
            .rows)
    }

    /// The sessions whose title is exactly `title`, most recently updated first, at most `limit`.
    /// Hidden sessions only with `include_hidden`; `profile` restricts to one profile (`None`: all).
    /// Archived sessions are included (a titled chat does not stop existing when archived).
    pub async fn sessions_titled(
        &self,
        profile: Option<&str>,
        title: &str,
        include_hidden: bool,
        limit: u32,
    ) -> Result<Vec<SessionSummary>> {
        let (profile, title) = (profile.map(str::to_owned), title.to_owned());
        let limit = limit.clamp(1, MAX_PAGE_LIMIT);
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT s.id, s.title, s.model, s.created_at, s.updated_at, s.archived, s.pinned, \
                   s.unread, s.hidden, s.source, s.profile, s.cwd, \
                   COALESCE((SELECT substr(m.content, 1, ?5) FROM messages m \
                             WHERE m.session_id = s.id AND m.role = 'user' AND {NOT_HIDDEN_MSG} \
                             ORDER BY m.rank LIMIT 1), '') AS preview, \
                   {MESSAGE_COUNT} AS n \
                 FROM sessions s \
                 WHERE s.title = ?1 AND (?2 IS NULL OR s.profile = ?2) AND (?3 = 1 OR s.hidden = 0) \
                 ORDER BY s.updated_at DESC, s.id DESC LIMIT ?4"
            ))?;
            let rows = stmt
                .query_map(
                    params![title, profile, include_hidden, limit, PREVIEW_CHARS],
                    |r| {
                        Ok(SessionSummary {
                            id: SessionId(r.get("id")?),
                            title: r.get("title")?,
                            model: r.get("model")?,
                            preview: r.get("preview")?,
                            created_at: r.get("created_at")?,
                            updated_at: r.get("updated_at")?,
                            message_count: r.get("n")?,
                            archived: r.get("archived")?,
                            pinned: r.get("pinned")?,
                            unread: r.get("unread")?,
                            hidden: r.get("hidden")?,
                            source: r.get("source")?,
                            profile: r.get("profile")?,
                            cwd: r.get("cwd")?,
                        })
                    },
                )?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Filtered, ordered page of session summaries. Sessions with the
    /// `hidden` flag are never listed. The preview ignores
    /// messages whose `display_kind` is `'hidden'`; the message count (and
    /// `min_messages`) include them. `limit` is clamped to [`MAX_PAGE_LIMIT`]. Rows and
    /// `total` come from one read transaction (consistent snapshot).
    pub async fn session_page(&self, q: SessionQuery) -> Result<SessionPage> {
        self.session_page_filtered(q, &SourceFilter::default())
            .await
    }

    /// [`Store::session_page`] restricted to the sessions whose `source`
    /// passes `sources`.
    pub async fn session_page_filtered(
        &self,
        q: SessionQuery,
        sources: &SourceFilter,
    ) -> Result<SessionPage> {
        self.session_page_for_profile(q, sources, None).await
    }

    /// [`Store::session_page_filtered`] restricted to one profile (`None`: every profile).
    pub async fn session_page_for_profile(
        &self,
        q: SessionQuery,
        sources: &SourceFilter,
        profile: Option<&str>,
    ) -> Result<SessionPage> {
        let profile = profile.map(str::to_string);
        let owner = sources.owner.clone();
        // Bound as JSON arrays (never spliced into the SQL).
        let include = serde_json::to_string(&sources.include).unwrap_or_else(|_| "[]".into());
        let exclude = serde_json::to_string(&sources.exclude).unwrap_or_else(|_| "[]".into());
        let limit = q.limit.min(MAX_PAGE_LIMIT);
        let archived: i64 = match q.archived {
            ArchivedFilter::Exclude => 0,
            ArchivedFilter::Only => 1,
            ArchivedFilter::Include => 2,
        };
        // Fixed fragment chosen from an enum, never from user input.
        let order = match q.order {
            SessionOrder::Recent => "updated_at DESC, id DESC",
            SessionOrder::Created => "created_at DESC, id DESC",
        };
        self.read(move |conn| {
            let tx = conn.transaction()?;
            let total: i64 = tx.query_row(
                &format!(
                    "SELECT COUNT(*) FROM (SELECT {MESSAGE_COUNT} AS n, s.archived, s.hidden, \
                       s.source, s.profile, s.owner, s.team_read FROM sessions s) \
                     WHERE hidden = 0 AND (?1 = 2 OR archived = ?1) AND n >= ?2 AND {SOURCE_OK} \
                       AND (?5 IS NULL OR profile = ?5) \
                       AND (?6 IS NULL OR owner IS NULL OR team_read = 1 OR owner = ?6 COLLATE NOCASE)"
                ),
                params![archived, q.min_messages, include, exclude, profile, owner],
                |r| r.get(0),
            )?;
            let rows = {
                let mut stmt = tx.prepare(&format!(
                    "SELECT * FROM ( \
                       SELECT s.id, s.title, s.model, s.created_at, s.updated_at, s.archived, s.pinned, \
                         s.unread, s.hidden, s.source, s.profile, s.cwd, s.owner, s.team_read, \
                         COALESCE((SELECT substr(m.content, 1, ?3) FROM messages m \
                                   WHERE m.session_id = s.id AND m.role = 'user' \
                                     AND {NOT_HIDDEN_MSG} \
                                   ORDER BY m.rank LIMIT 1), '') AS preview, \
                         {MESSAGE_COUNT} AS n \
                       FROM sessions s) \
                     WHERE hidden = 0 AND (?4 = 2 OR archived = ?4) AND n >= ?5 AND {SOURCE_OK_6} \
                       AND (?8 IS NULL OR profile = ?8) \
                       AND (?9 IS NULL OR owner IS NULL OR team_read = 1 OR owner = ?9 COLLATE NOCASE) \
                     ORDER BY {order} LIMIT ?1 OFFSET ?2"
                ))?;
                let mapped = stmt.query_map(
                    params![
                        limit,
                        q.offset,
                        PREVIEW_CHARS,
                        archived,
                        q.min_messages,
                        include,
                        exclude,
                        profile,
                        owner
                    ],
                    |r| {
                        Ok(SessionSummary {
                            id: SessionId(r.get("id")?),
                            title: r.get("title")?,
                            model: r.get("model")?,
                            preview: r.get("preview")?,
                            created_at: r.get("created_at")?,
                            updated_at: r.get("updated_at")?,
                            message_count: r.get("n")?,
                            archived: r.get("archived")?,
                            pinned: r.get("pinned")?,
                            unread: r.get("unread")?,
                            hidden: r.get("hidden")?,
                            source: r.get("source")?,
                            profile: r.get("profile")?,
                            cwd: r.get("cwd")?,
                        })
                    },
                )?;
                mapped.collect::<crate::sql::Result<Vec<_>>>()?
            };
            tx.commit()?;
            Ok(SessionPage { rows, total })
        })
        .await
    }

    /// One page of a session's messages, always returned in chronological
    /// order. `Oldest` skips `offset` messages from the start; `Latest` skips
    /// `offset` from the end and takes the `limit` before them. `limit` is
    /// clamped to [`MAX_PAGE_LIMIT`]. Unknown session: `NotFound`.
    pub async fn messages_page(
        &self,
        id: &SessionId,
        limit: u32,
        offset: u32,
        order: MessageOrder,
    ) -> Result<MessagePage> {
        let id = id.0.clone();
        let limit = limit.min(MAX_PAGE_LIMIT);
        self.read(move |conn| message_page(conn, &id, limit, offset, order, None))
            .await
    }

    /// Like [`Store::messages_page`], but keeps rows only while the running
    /// size of their `content` and `tool_calls_json` stays within
    /// `byte_budget` bytes, ALWAYS keeping at least one row. `Latest` drops the
    /// oldest rows of the window, `Oldest` the newest. `total` is unaffected.
    /// The dropped rows are never loaded.
    pub async fn messages_page_budgeted(
        &self,
        id: &SessionId,
        limit: u32,
        offset: u32,
        order: MessageOrder,
        byte_budget: usize,
    ) -> Result<MessagePage> {
        let id = id.0.clone();
        let limit = limit.min(MAX_PAGE_LIMIT);
        self.read(move |conn| message_page(conn, &id, limit, offset, order, Some(byte_budget)))
            .await
    }

    /// The last `n` messages (chronological; `n` clamped to
    /// [`MAX_PAGE_LIMIT`]) and how many older ones were left out.
    pub async fn last_messages(&self, id: &SessionId, n: u32) -> Result<(Vec<MessageRecord>, i64)> {
        let id = id.0.clone();
        let n = n.min(MAX_PAGE_LIMIT);
        self.read(move |conn| {
            let p = message_page(conn, &id, n, 0, MessageOrder::Latest, None)?;
            let omitted = p.total - p.rows.len() as i64;
            Ok((p.rows, omitted))
        })
        .await
    }

    /// Applies a partial update and returns the session. `updated_at` is
    /// bumped only when the title changes, so flags never reorder the recent
    /// list. Title: at most [`MAX_TITLE_BYTES`] bytes, no NUL; `Some(None)` clears it. An empty patch
    /// is `InvalidContent`; unknown id is `NotFound`.
    pub async fn update_session_flags(
        &self,
        id: &SessionId,
        p: SessionPatch,
    ) -> Result<SessionRecord> {
        if p.title.is_none()
            && p.archived.is_none()
            && p.pinned.is_none()
            && p.unread.is_none()
            && p.hidden.is_none()
        {
            return Err(StoreError::InvalidContent("empty session patch".into()));
        }
        if let Some(Some(t)) = &p.title {
            if t.len() > MAX_TITLE_BYTES {
                return Err(StoreError::InvalidContent(format!(
                    "title longer than {MAX_TITLE_BYTES} bytes"
                )));
            }
            check_text("title", t)?;
        }
        let id = id.0.clone();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let touched = tx.execute(
                "UPDATE sessions SET \
                   updated_at = CASE WHEN ?8 AND title IS NOT ?2 \
                                     THEN MAX(?7, updated_at + 1) ELSE updated_at END, \
                   title = CASE WHEN ?8 THEN ?2 ELSE title END, \
                   archived = COALESCE(?3, archived), \
                   pinned = COALESCE(?4, pinned), \
                   unread = COALESCE(?5, unread), \
                   hidden = COALESCE(?6, hidden) \
                 WHERE id = ?1",
                params![
                    id,
                    p.title.clone().flatten(),
                    p.archived,
                    p.pinned,
                    p.unread,
                    p.hidden,
                    now_ms(),
                    p.title.is_some()
                ],
            )?;
            if touched == 0 {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            let rec = tx.query_row(
                &format!("SELECT {SESSION_COLS} FROM sessions WHERE id = ?1"),
                params![id],
                session_from_row,
            )?;
            tx.commit()?;
            Ok(rec)
        })
        .await
    }

    /// Deletes a session and its messages (messages first) in one
    /// transaction. Unknown id: `NotFound`.
    pub async fn delete_session(&self, id: &SessionId) -> Result<()> {
        let id = id.0.clone();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("DELETE FROM messages WHERE session_id = ?1", params![id])?;
            tx.execute(crate::subagent_tasks::DROP_HISTORY_OF_PARENT, params![id])?;
            let n = tx.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
            if n == 0 {
                // Dropping the transaction rolls it back.
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Copies a session into a new one (same profile, model, prompt, tools and folder) with the
    /// messages up to and including the one whose global id is `through_message_id` (all of them
    /// when `None`). The copy gets `title` and is a normal, visible session. Unknown parent, or a
    /// message that is not the parent's: `NotFound`.
    pub async fn branch_session(
        &self,
        parent: &SessionId,
        through_message_id: Option<i64>,
        title: Option<String>,
    ) -> Result<SessionRecord> {
        if let Some(t) = &title {
            if t.len() > MAX_TITLE_BYTES {
                return Err(StoreError::InvalidContent("title too long".into()));
            }
            check_text("title", t)?;
        }
        let parent = parent.0.clone();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let src = tx
                .query_row(
                    &format!("SELECT {SESSION_COLS} FROM sessions WHERE id = ?1"),
                    params![parent],
                    session_from_row,
                )
                .map_err(|e| match e {
                    crate::sql::Error::QueryReturnedNoRows => {
                        StoreError::NotFound(format!("session {parent}"))
                    }
                    other => other.into(),
                })?;
            let cutoff: Option<i64> = match through_message_id {
                None => None,
                Some(mid) => Some(
                    tx.query_row(
                        "SELECT rank FROM messages WHERE id = ?1 AND session_id = ?2",
                        params![mid, parent],
                        |r| r.get(0),
                    )
                    .map_err(|e| match e {
                        crate::sql::Error::QueryReturnedNoRows => {
                            StoreError::NotFound(format!("message {mid}"))
                        }
                        other => other.into(),
                    })?,
                ),
            };
            let rec = insert_session_in(
                &tx,
                &NewSession {
                    model: src.model.clone(),
                    system_prompt: src.system_prompt.clone(),
                    tools_json: src.tools_json.clone(),
                    mcp_tools_json: src.mcp_tools_json.clone(),
                    cwd: src.cwd.clone(),
                },
                &src.profile,
            )?;
            // The copy keeps the permission policy its parent was frozen with.
            tx.execute(
                "UPDATE sessions SET policy_json = (SELECT policy_json FROM sessions WHERE id = ?2) \
                 WHERE id = ?1",
                params![rec.id.0, parent],
            )?;
            // It belongs to the same person (a session without an owner can be opened by everyone), and works
            // in the same shared workspace, unless the caller gives it a copy of the files.
            tx.execute(
                "UPDATE sessions SET owner = (SELECT owner FROM sessions WHERE id = ?2) WHERE id = ?1",
                params![rec.id.0, parent],
            )?;
            tx.execute(
                "INSERT INTO session_workspace (session_id, workspace) \
                 SELECT ?1, workspace FROM session_workspace WHERE session_id = ?2",
                params![rec.id.0, parent],
            )?;
            tx.execute(
                "INSERT INTO messages (session_id, rank, role, content, tool_calls_json, \
                   tool_call_id, interrupted, display_kind, created_at, pruned) \
                 SELECT ?1, rank, role, content, tool_calls_json, tool_call_id, interrupted, \
                        display_kind, created_at, pruned \
                 FROM messages WHERE session_id = ?2 AND (?3 IS NULL OR rank <= ?3)",
                params![rec.id.0, parent, cutoff],
            )?;
            if let Some(t) = &title {
                tx.execute(
                    "UPDATE sessions SET title = ?2 WHERE id = ?1",
                    params![rec.id.0, t],
                )?;
            }
            tx.commit()?;
            Ok(SessionRecord { title, ..rec })
        })
        .await
    }

    /// Number of messages of a session (0 if it is unknown or empty).
    pub async fn message_count(&self, id: &SessionId) -> Result<i64> {
        let id = id.0.clone();
        self.read(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
                params![id],
                |r| r.get(0),
            )?)
        })
        .await
    }

    /// Sets the session title (also bumps `updated_at`).
    pub async fn set_title(&self, id: &SessionId, title: &str) -> Result<()> {
        check_text("title", title)?;
        let (id, title) = (id.0.clone(), title.to_owned());
        self.write(move |conn| {
            let touched = conn.execute(
                "UPDATE sessions SET title = ?2, updated_at = MAX(?3, updated_at + 1) WHERE id = ?1",
                params![id, title, now_ms()],
            )?;
            if touched == 0 {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            Ok(())
        })
        .await
    }

    /// Freezes the effective permission policy of a session (JSON of
    /// `neo_core::profile_policy::EffectivePolicy`). Written once, at creation; a later call
    /// replaces it (the server never does). Unknown id is `NotFound`.
    pub async fn set_session_policy(&self, id: &SessionId, policy_json: &str) -> Result<()> {
        if policy_json.len() > 64 * 1024 {
            return Err(StoreError::InvalidContent("policy is too large".into()));
        }
        let (id, json) = (id.0.clone(), policy_json.to_owned());
        self.write(move |conn| {
            let touched = conn.execute(
                "UPDATE sessions SET policy_json = ?2 WHERE id = ?1",
                params![id, json],
            )?;
            if touched == 0 {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            Ok(())
        })
        .await
    }

    /// The policy frozen with the session, `None` when it has none.
    pub async fn session_policy(&self, id: &SessionId) -> Result<Option<String>> {
        let id = id.0.clone();
        self.read(move |conn| {
            conn.query_row(
                "SELECT policy_json FROM sessions WHERE id = ?1",
                params![id],
                |r| r.get::<_, Option<String>>(0),
            )
            .map_err(|e| match e {
                crate::sql::Error::QueryReturnedNoRows => {
                    StoreError::NotFound(format!("session {id}"))
                }
                other => other.into(),
            })
        })
        .await
    }

    /// Changes the model of a session; the next turn uses it. `updated_at`
    /// is left alone. An empty name or one holding a control character is
    /// `InvalidContent`; unknown id is `NotFound`.
    pub async fn set_session_model(&self, id: &SessionId, model: &str) -> Result<()> {
        check_text("model", model)?;
        if model.trim().is_empty() || model.chars().any(char::is_control) {
            return Err(StoreError::InvalidContent("invalid model name".into()));
        }
        let (id, model) = (id.0.clone(), model.to_owned());
        self.write(move |conn| {
            let touched = conn.execute(
                "UPDATE sessions SET model = ?2 WHERE id = ?1",
                params![id, model],
            )?;
            if touched == 0 {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            // Another model counts the prompt differently: the last request no longer anchors.
            conn.execute(
                "UPDATE session_usage SET anchor_rows = NULL WHERE session_id = ?1",
                params![id],
            )?;
            Ok(())
        })
        .await
    }

    /// Whether the session is in the fast mode.
    pub async fn session_fast(&self, id: &SessionId) -> Result<bool> {
        let id = id.0.clone();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM session_fast WHERE session_id = ?1",
                    params![id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
        .await
    }

    /// Turns the fast mode of a session on or off.
    pub async fn set_session_fast(&self, id: &SessionId, on: bool) -> Result<()> {
        let id = id.0.clone();
        self.write(move |conn| {
            if on {
                let touched = conn.execute(
                    "INSERT OR IGNORE INTO session_fast (session_id) SELECT id FROM sessions WHERE id = ?1",
                    params![id],
                )?;
                let exists: bool = conn
                    .query_row("SELECT 1 FROM sessions WHERE id = ?1", params![id], |_| Ok(true))
                    .optional()?
                    .unwrap_or(false);
                if touched == 0 && !exists {
                    return Err(StoreError::NotFound(format!("session {id}")));
                }
            } else {
                conn.execute("DELETE FROM session_fast WHERE session_id = ?1", params![id])?;
            }
            Ok(())
        })
        .await
    }

    /// Whether the session asks for its plan to be validated before the agent runs it.
    pub async fn session_plan_review(&self, id: &SessionId) -> Result<bool> {
        let id = id.0.clone();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM session_plan_review WHERE session_id = ?1",
                    params![id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
        .await
    }

    /// Turns the plan validation of a session on or off (an unknown session is `NotFound`).
    pub async fn set_session_plan_review(&self, id: &SessionId, on: bool) -> Result<()> {
        let id = id.0.clone();
        self.write(move |conn| {
            let exists: bool = conn
                .query_row("SELECT 1 FROM sessions WHERE id = ?1", params![id], |_| {
                    Ok(true)
                })
                .optional()?
                .unwrap_or(false);
            if !exists {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            if on {
                conn.execute(
                    "INSERT OR IGNORE INTO session_plan_review (session_id) VALUES (?1)",
                    params![id],
                )?;
            } else {
                conn.execute(
                    "DELETE FROM session_plan_review WHERE session_id = ?1",
                    params![id],
                )?;
            }
            Ok(())
        })
        .await
    }

    /// Whether the session is in fan-out mode (`neo_core::fan_out`).
    pub async fn session_fan_out(&self, id: &SessionId) -> Result<bool> {
        let id = id.0.clone();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM session_fan_out WHERE session_id = ?1",
                    params![id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        })
        .await
    }

    /// Turns the fan-out mode of a session on or off (an unknown session is `NotFound`).
    pub async fn set_session_fan_out(&self, id: &SessionId, on: bool) -> Result<()> {
        let id = id.0.clone();
        self.write(move |conn| {
            let exists: bool = conn
                .query_row("SELECT 1 FROM sessions WHERE id = ?1", params![id], |_| {
                    Ok(true)
                })
                .optional()?
                .unwrap_or(false);
            if !exists {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            if on {
                conn.execute(
                    "INSERT OR IGNORE INTO session_fan_out (session_id) VALUES (?1)",
                    params![id],
                )?;
            } else {
                conn.execute(
                    "DELETE FROM session_fan_out WHERE session_id = ?1",
                    params![id],
                )?;
            }
            Ok(())
        })
        .await
    }

    /// The reasoning effort chosen for a session (`None`: the provider's default).
    pub async fn session_reasoning_effort(&self, id: &SessionId) -> Result<Option<String>> {
        let id = id.0.clone();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT effort FROM session_effort WHERE session_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?)
        })
        .await
    }

    /// Sets (or, with `None`, clears) the reasoning effort of a session. The caller validates the
    /// value.
    pub async fn set_session_reasoning_effort(
        &self,
        id: &SessionId,
        effort: Option<&str>,
    ) -> Result<()> {
        let (id, effort) = (id.0.clone(), effort.map(str::to_owned));
        self.write(move |conn| {
            match effort {
                Some(e) => {
                    let touched = conn.execute(
                        "INSERT INTO session_effort (session_id, effort) \
                         SELECT id, ?2 FROM sessions WHERE id = ?1 \
                         ON CONFLICT(session_id) DO UPDATE SET effort = excluded.effort",
                        params![id, e],
                    )?;
                    if touched == 0 {
                        return Err(StoreError::NotFound(format!("session {id}")));
                    }
                }
                None => {
                    conn.execute(
                        "DELETE FROM session_effort WHERE session_id = ?1",
                        params![id],
                    )?;
                }
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::format_utc;

    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(format_utc(0), "19700101_000000");
        // 2026-11-11 16:43:54 UTC
        assert_eq!(format_utc(1_794_415_434_000), "20261111_164354");
        // leap day
        assert_eq!(format_utc(1_709_210_096_000), "20240229_123456");
    }
}
