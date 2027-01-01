//! Context compaction and full-text search over messages.

use crate::fold::{fold, fold_char, root};
use crate::sessions::{message_from_row, now_ms, MessageRecord, MSG_COLS};
use crate::sql::{params, params_from_iter, TransactionBehavior};
use crate::{Result, SessionId, Store, StoreError};

/// Words of a search query that count (the rest is ignored).
pub const MAX_SEARCH_WORDS: usize = 5;
/// Rows a search may return, whatever the caller asked for.
pub const MAX_SEARCH_LIMIT: u32 = 100;
/// Candidate messages read before they are folded into one hit per session.
const SEARCH_SCAN: u32 = 2000;
/// Longest term kept (characters); a longer word or phrase is cut.
const MAX_TERM_CHARS: usize = 100;
/// Deepest page of a paginated search.
pub const MAX_SEARCH_OFFSET: u32 = 500;
/// Characters of context kept on each side of a match.
const SNIPPET_SIDE: usize = 48;

/// One conversation that holds the searched words.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub session_id: String,
    pub title: Option<String>,
    pub model: String,
    pub source: String,
    pub profile: String,
    pub archived: bool,
    pub role: String,
    /// The match, marked `>>>like this<<<`.
    pub snippet: String,
    /// Unix time, milliseconds.
    pub started_at: i64,
    pub last_active: i64,
    /// Global id of the message the snippet comes from (`session_search` scrolls around it).
    pub message_id: i64,
}

/// A search over messages (see [`Store::search_messages`]). Hidden sessions and hidden messages
/// (compression summaries) never match; neither do `system` and `tool` rows.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery<'a> {
    /// Words (every one must occur in the message) and `"quoted phrases"`; blank: no result.
    pub query: &'a str,
    /// `Some`: only sessions of this profile; `None`: every profile (REST only, never the agent).
    pub profile: Option<&'a str>,
    /// Sessions of these sources are left out.
    pub exclude_sources: &'a [String],
    /// Only sessions of these sources (empty: any).
    pub only_sources: &'a [String],
    /// Sessions left out (stored ids).
    pub exclude_sessions: &'a [String],
    /// `user` and / or `assistant`; empty: both. Anything else is ignored.
    pub roles: &'a [String],
    /// Session start (`created_at`) at or after this Unix time, milliseconds.
    pub started_after: Option<i64>,
    /// Session start strictly before this Unix time, milliseconds.
    pub started_before: Option<i64>,
    /// Oldest conversations first (default: most recently active first).
    pub oldest_first: bool,
    /// Conversations that match best first, the recent ones favoured; ignored with `oldest_first`.
    pub by_relevance: bool,
    /// Conversations skipped (at most [`MAX_SEARCH_OFFSET`]).
    pub offset: u32,
    pub limit: u32,
    /// Applied to the text of a message BEFORE its excerpt is cut and marked (`session_search` masks
    /// secrets there); `None`: the text as stored.
    pub redact: Option<fn(&str) -> String>,
    /// Mode `enterprise` (isolation) : seulement les sessions de ce login et celles sans propriétaire.
    pub owner: Option<&'a str>,
}

/// Chat messages (`user` and `assistant`, hidden ones left out) of one session, see
/// [`Store::chat_read`] and [`Store::chat_around`].
#[derive(Debug, Clone)]
pub struct ChatView {
    /// Chronological.
    pub rows: Vec<MessageRecord>,
    /// Chat messages of the session.
    pub total: i64,
    /// Chat messages before the first row returned.
    pub before: i64,
    /// Chat messages after the last row returned.
    pub after: i64,
}

const CHAT_ROWS: &str =
    "role IN ('user', 'assistant') AND (display_kind IS NULL OR display_kind <> 'hidden')";

/// One page of [`Store::search_messages`].
#[derive(Debug, Clone, PartialEq)]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    /// More conversations match beyond this page (within the part of the history that was scanned).
    pub has_more: bool,
}

pub(crate) fn escape_like(w: &str) -> String {
    let mut out = String::with_capacity(w.len() + 2);
    out.push('%');
    for c in w.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// The words of a query: split on whitespace, lowercased, at most [`MAX_SEARCH_WORDS`].
pub fn search_words(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in q.split_whitespace() {
        let w = w.to_lowercase();
        if !out.contains(&w) {
            out.push(w);
        }
        if out.len() == MAX_SEARCH_WORDS {
            break;
        }
    }
    out
}

/// The terms of a query: words, and phrases between double quotes (a phrase is ONE term, its inner
/// whitespace collapsed). Lowercased, no duplicates, at most [`MAX_SEARCH_WORDS`], each at most
/// [`MAX_TERM_CHARS`] characters. An unbalanced quote is an ordinary character. Every character is
/// literal (`%`, `_`, `*`, `-`, quotes inside a word): nothing is interpreted as a query language.
pub fn search_terms(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let push = |t: &str, out: &mut Vec<String>| {
        let t: String = t
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
            .chars()
            .take(MAX_TERM_CHARS)
            .collect();
        if !t.is_empty() && !out.contains(&t) && out.len() < MAX_SEARCH_WORDS {
            out.push(t);
        }
    };
    let mut rest = q;
    while !rest.trim_start().is_empty() && out.len() < MAX_SEARCH_WORDS {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix('"') {
            if let Some(end) = after.find('"') {
                push(&after[..end], &mut out);
                rest = &after[end + 1..];
                continue;
            }
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        // A word glued to a quote (`foo"bar`) stays literal.
        push(&rest[..end], &mut out);
        rest = &rest[end..];
    }
    out
}

/// One AND-ed part of a query: the message must contain one of `alts` (`a OR b`), or none of them
/// when `negated` (`NOT a`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clause {
    pub alts: Vec<String>,
    pub negated: bool,
}

/// The query language, upstream's FTS5 without its quirks: terms (words, `"phrases"`, `prefix*`) are
/// AND-ed; an uppercase `OR` between two terms makes an alternative; an uppercase `NOT` before a
/// term excludes it. Everything else stays literal. Lowercased, no duplicate term, at most
/// [`MAX_SEARCH_WORDS`] terms, each at most [`MAX_TERM_CHARS`] characters. A query with no positive
/// term (only `NOT`) searches nothing: the result would be every conversation.
pub fn search_expr(q: &str) -> Vec<Clause> {
    // Raw tokens: (text, quoted).
    let mut toks: Vec<(String, bool)> = Vec::new();
    let mut rest = q;
    while !rest.trim_start().is_empty() && toks.len() < MAX_SEARCH_WORDS * 3 {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix('"') {
            if let Some(end) = after.find('"') {
                toks.push((after[..end].to_string(), true));
                rest = &after[end + 1..];
                continue;
            }
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        toks.push((rest[..end].to_string(), false));
        rest = &rest[end..];
    }
    let norm = |t: &str, quoted: bool| -> String {
        let t = if quoted { t } else { t.trim_end_matches('*') };
        t.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
            .chars()
            // A NUL can be in no message stored by PostgreSQL; it is dropped on both backends.
            .filter(|c| *c != '\0')
            .take(MAX_TERM_CHARS)
            .collect()
    };
    let mut clauses: Vec<Clause> = Vec::new();
    let mut count = 0usize;
    let mut i = 0usize;
    let (mut negate, mut join) = (false, false);
    while i < toks.len() && count < MAX_SEARCH_WORDS {
        let (t, quoted) = (&toks[i].0, toks[i].1);
        i += 1;
        if !quoted && t == "NOT" && i < toks.len() {
            negate = true;
            continue;
        }
        if !quoted && t == "OR" && !clauses.is_empty() && i < toks.len() {
            join = true;
            continue;
        }
        let term = norm(t, quoted);
        if term.is_empty() {
            continue;
        }
        let dup = clauses.iter().any(|c| c.alts.contains(&term));
        if dup {
            negate = false;
            join = false;
            continue;
        }
        count += 1;
        match (join, clauses.last_mut()) {
            (true, Some(last)) if !negate && !last.negated => last.alts.push(term),
            _ => clauses.push(Clause {
                alts: vec![term],
                negated: negate,
            }),
        }
        negate = false;
        join = false;
    }
    if clauses.iter().all(|c| c.negated) {
        clauses.clear();
    }
    clauses
}

/// `content` around the first word found, with every word occurrence in the window marked.
pub(crate) fn snippet(content: &str, words: &[String]) -> String {
    let flat: String = content.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    // Folded, as the words are: one character for one, so a place found here is the same in `chars`.
    let lower: Vec<char> = flat.chars().map(fold_char).collect();
    let find = |w: &str, from: usize| -> Option<usize> {
        let w: Vec<char> = w.chars().map(fold_char).collect();
        if w.is_empty() {
            return None;
        }
        (from..lower.len().saturating_sub(w.len() - 1)).find(|&i| lower[i..i + w.len()] == w[..])
    };
    let first = words.iter().filter_map(|w| find(w, 0)).min().unwrap_or(0);
    let start = first.saturating_sub(SNIPPET_SIDE);
    let end = (first + SNIPPET_SIDE * 2).min(chars.len());
    // Marked ranges inside the window, merged.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for w in words {
        let n = w.chars().count();
        let mut at = start;
        while let Some(i) = find(w, at) {
            if i >= end {
                break;
            }
            ranges.push((i, (i + n).min(end)));
            at = i + n.max(1);
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for r in ranges {
        match merged.last_mut() {
            Some(l) if r.0 <= l.1 => l.1 = l.1.max(r.1),
            _ => merged.push(r),
        }
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let mut pos = start;
    for (a, b) in merged {
        out.extend(&chars[pos..a]);
        out.push_str(">>>");
        out.extend(&chars[a..b]);
        out.push_str("<<<");
        pos = b;
    }
    out.extend(&chars[pos..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// Content bytes kept in the archive of one session (the oldest rows go first).
pub const ARCHIVE_MAX_BYTES: i64 = 8 * 1024 * 1024;

/// A row a compaction replaced by its summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedMessage {
    pub id: i64,
    pub rank: i64,
    pub role: String,
    pub content: String,
    pub created_at: i64,
    pub archived_at: i64,
}

impl Store {
    /// The archived rows of a session, oldest first; `query` keeps those whose text holds every word
    /// (case-insensitive substring, like the search). Returns the page and the total that matched.
    pub async fn archived_messages(
        &self,
        id: &SessionId,
        query: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<ArchivedMessage>, i64)> {
        let id = id.0.clone();
        let words: Vec<String> = query.map(search_words).unwrap_or_default();
        self.read(move |conn| {
            let mut conds = String::new();
            let mut args: Vec<crate::sql::types::Value> = vec![id.into()];
            for w in &words {
                args.push(escape_like(w).into());
                conds.push_str(&format!(
                    " AND lower(content) LIKE ?{} ESCAPE '\\'",
                    args.len()
                ));
            }
            let total: i64 = conn.query_row(
                &format!("SELECT COUNT(*) FROM message_archive WHERE session_id = ?1{conds}"),
                params_from_iter(args.iter()),
                |r| r.get(0),
            )?;
            args.push(i64::from(limit).into());
            args.push(i64::from(offset).into());
            let sql = format!(
                "SELECT id, rank, role, content, created_at, archived_at FROM message_archive \
                 WHERE session_id = ?1{conds} ORDER BY id ASC LIMIT ?{} OFFSET ?{}",
                args.len() - 1,
                args.len()
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params_from_iter(args.iter()), |r| {
                    Ok(ArchivedMessage {
                        id: r.get(0)?,
                        rank: r.get(1)?,
                        role: r.get(2)?,
                        content: r.get(3)?,
                        created_at: r.get(4)?,
                        archived_at: r.get(5)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok((rows, total))
        })
        .await
    }

    /// Replaces the messages up to and including `cutoff_rank` (system rows excepted) with one
    /// hidden `user` message holding `summary`, which the model still reads. Returns how many
    /// messages went. The session's `updated_at` moves forward.
    pub async fn compact_messages(
        &self,
        id: &SessionId,
        cutoff_rank: i64,
        summary: String,
    ) -> Result<i64> {
        if summary.trim().is_empty() {
            return Err(StoreError::InvalidContent("empty summary".into()));
        }
        if summary.len() > crate::MAX_MESSAGE_BYTES {
            return Err(StoreError::TooLarge {
                size: summary.len(),
                max: crate::MAX_MESSAGE_BYTES,
            });
        }
        let id = id.0.clone();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let first: Option<i64> = tx.query_row(
                "SELECT MIN(rank) FROM messages \
                 WHERE session_id = ?1 AND rank <= ?2 AND role <> 'system'",
                params![id, cutoff_rank],
                |r| r.get(0),
            )?;
            let Some(first) = first else {
                return Err(StoreError::NotFound(format!("messages of session {id}")));
            };
            let now = now_ms();
            // What the summary replaces is kept in the archive (bounded, see `ARCHIVE_MAX_BYTES`).
            tx.execute(
                "INSERT INTO message_archive \
                   (session_id, rank, role, content, tool_calls_json, tool_call_id, created_at, archived_at) \
                 SELECT session_id, rank, role, content, tool_calls_json, tool_call_id, created_at, ?3 \
                 FROM messages WHERE session_id = ?1 AND rank <= ?2 AND role <> 'system' \
                   AND NOT (role = 'user' AND coalesce(display_kind, '') = 'hidden')",
                params![id, cutoff_rank, now],
            )?;
            // The oldest archived rows go first when a session's archive is over its bound.
            tx.execute(
                "DELETE FROM message_archive WHERE session_id = ?1 AND id IN ( \
                   SELECT id FROM ( \
                     SELECT id, SUM(length(content)) OVER (ORDER BY id DESC) AS running \
                     FROM message_archive WHERE session_id = ?1) \
                   WHERE running > ?2)",
                params![id, ARCHIVE_MAX_BYTES],
            )?;
            let removed = tx.execute(
                "DELETE FROM messages WHERE session_id = ?1 AND rank <= ?2 AND role <> 'system'",
                params![id, cutoff_rank],
            )? as i64;
            tx.execute(
                "INSERT INTO messages (session_id, rank, role, content, interrupted, created_at, display_kind) \
                 VALUES (?1, ?2, 'user', ?3, 0, ?4, 'hidden')",
                params![id, first, summary, now],
            )?;
            tx.execute(
                "UPDATE sessions SET updated_at = MAX(?2, updated_at + 1) WHERE id = ?1",
                params![id, now],
            )?;
            tx.commit()?;
            Ok(removed)
        })
        .await
    }

    /// Deletes the rows of the session from `from_rank` on (system rows stay): what `session.undo`
    /// does to the last turn. The usage anchor is cleared (the history changed). Returns how many
    /// rows went; an unknown session is `NotFound`.
    pub async fn truncate_from_rank(&self, id: &SessionId, from_rank: i64) -> Result<i64> {
        let id = id.0.clone();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
                params![id],
                |r| r.get(0),
            )?;
            if !known {
                return Err(StoreError::NotFound(format!("session {id}")));
            }
            let removed = tx.execute(
                "DELETE FROM messages WHERE session_id = ?1 AND rank >= ?2 AND role <> 'system'",
                params![id, from_rank],
            )? as i64;
            tx.execute(
                "UPDATE session_usage SET anchor_rows = NULL WHERE session_id = ?1",
                params![id],
            )?;
            tx.execute(
                "UPDATE sessions SET updated_at = MAX(?2, updated_at + 1) WHERE id = ?1",
                params![id, now_ms()],
            )?;
            tx.commit()?;
            Ok(removed)
        })
        .await
    }

    /// Replaces the rows BEFORE index `keep_from` of the session's history (`load_messages` order)
    /// with one hidden summary message ([`Store::compact_messages`]) and counts the compression
    /// (the usage anchor is cleared: the history changed). Returns how many rows went.
    pub async fn compact_before(
        &self,
        id: &SessionId,
        keep_from: usize,
        summary: String,
    ) -> Result<i64> {
        let msgs = self.load_messages(id).await?;
        let Some(first_kept) = msgs.get(keep_from) else {
            return Err(StoreError::InvalidContent("nothing is kept".into()));
        };
        let removed = self
            .compact_messages(id, first_kept.rank - 1, summary)
            .await?;
        self.note_compression(id).await?;
        Ok(removed)
    }

    /// The model no longer reads these tool results (indices into the messages of the session, other
    /// rows are left alone); their text is kept for the person. The usage anchor is cleared (the
    /// next request is smaller). Returns how many changed.
    pub async fn prune_tool_results(&self, id: &SessionId, rows: &[usize]) -> Result<usize> {
        let msgs = self.load_messages(id).await?;
        let ids: Vec<i64> = rows
            .iter()
            .filter_map(|&i| msgs.get(i))
            .filter(|m| m.role == crate::Role::Tool && !m.pruned)
            .map(|m| m.id)
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let id = id.0.clone();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut changed = 0;
            for m in &ids {
                changed += tx.execute(
                    "UPDATE messages SET pruned = 1 WHERE id = ?1 AND session_id = ?2",
                    params![m, id],
                )?;
            }
            tx.execute(
                "UPDATE session_usage SET anchor_rows = NULL WHERE session_id = ?1",
                params![id],
            )?;
            tx.commit()?;
            Ok(changed)
        })
        .await
    }

    /// Conversations whose messages hold every word of `query`, most recently active first, one
    /// row per conversation. Hidden sessions and messages never match. `profile: None` searches
    /// every profile; `exclude_sources` leaves out sessions of those sources.
    pub async fn search_sessions(
        &self,
        query: &str,
        profile: Option<&str>,
        exclude_sources: &[String],
        limit: u32,
    ) -> Result<Vec<SearchHit>> {
        let page = self
            .search_messages(SearchQuery {
                query,
                profile,
                exclude_sources,
                limit,
                ..SearchQuery::default()
            })
            .await?;
        Ok(page.hits)
    }

    /// The first `head` and the last `tail` chat messages of a session (all of them when there are
    /// at most `head + tail`). Tool and system rows and hidden messages are not chat messages.
    /// `before` and `after` are 0 here; the caller counts the omitted middle as
    /// `total - rows.len()`.
    pub async fn chat_read(&self, id: &SessionId, head: u32, tail: u32) -> Result<ChatView> {
        let id = id.0.clone();
        let (head, tail) = (i64::from(head.min(200)), i64::from(tail.min(200)));
        self.read(move |conn| {
            let total: i64 = conn.query_row(
                &format!("SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND {CHAT_ROWS}"),
                [&id],
                |r| r.get(0),
            )?;
            let fetch = |order: &str, n: i64| -> Result<Vec<MessageRecord>> {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {MSG_COLS} FROM messages WHERE session_id = ?1 AND {CHAT_ROWS} \
                     ORDER BY rank {order} LIMIT ?2"
                ))?;
                let rows = stmt.query_map(params![id, n], message_from_row)?;
                Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
            };
            let rows = if total <= head + tail {
                fetch("ASC", total)?
            } else {
                let mut first = fetch("ASC", head)?;
                let mut last = fetch("DESC", tail)?;
                last.reverse();
                first.extend(last);
                first
            };
            Ok(ChatView {
                rows,
                total,
                before: 0,
                after: 0,
            })
        })
        .await
    }

    /// The chat messages around message `message_id` of the session: up to `window` before it, the
    /// message itself, up to `window` after it. `None` when the id is not a message of the session.
    pub async fn chat_around(
        &self,
        id: &SessionId,
        message_id: i64,
        window: u32,
    ) -> Result<Option<ChatView>> {
        let id = id.0.clone();
        let window = i64::from(window.clamp(1, 20));
        self.read(move |conn| {
            let anchor: Option<i64> = conn
                .query_row(
                    "SELECT rank FROM messages WHERE id = ?1 AND session_id = ?2 AND role <> 'system'",
                    params![message_id, id],
                    |r| r.get(0),
                )
                .ok();
            let Some(rank) = anchor else { return Ok(None) };
            let query = |cmp: &str, order: &str| -> Result<Vec<MessageRecord>> {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {MSG_COLS} FROM messages WHERE session_id = ?1 AND rank {cmp} ?2 \
                     AND {CHAT_ROWS} ORDER BY rank {order} LIMIT ?3"
                ))?;
                let rows = stmt.query_map(params![id, rank, window], message_from_row)?;
                Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
            };
            let mut before = query("<", "DESC")?;
            before.reverse();
            let after = query(">", "ASC")?;
            let mut rows = before;
            let mut anchor_row = conn.prepare(&format!(
                "SELECT {MSG_COLS} FROM messages WHERE id = ?1 AND {CHAT_ROWS}"
            ))?;
            if let Some(r) = anchor_row.query_map(params![message_id], message_from_row)?.next() {
                rows.push(r?);
            }
            rows.extend(after);
            let first = rows.first().map_or(rank, |r| r.rank);
            let last = rows.last().map_or(rank, |r| r.rank);
            let count = |cmp: &str, at: i64| -> Result<i64> {
                Ok(conn.query_row(
                    &format!(
                        "SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND rank {cmp} ?2 AND {CHAT_ROWS}"
                    ),
                    params![id, at],
                    |r| r.get(0),
                )?)
            };
            let total: i64 = conn.query_row(
                &format!("SELECT COUNT(*) FROM messages WHERE session_id = ?1 AND {CHAT_ROWS}"),
                [&id],
                |r| r.get(0),
            )?;
            Ok(Some(ChatView {
                before: count("<", first)?,
                after: count(">", last)?,
                total,
                rows,
            }))
        })
        .await
    }

    /// The general search: see [`SearchQuery`]. One hit per conversation (its most recent matching
    /// message, or the oldest with `oldest_first`), `limit` clamped to `1..=`[`MAX_SEARCH_LIMIT`].
    pub async fn search_messages(&self, q: SearchQuery<'_>) -> Result<SearchPage> {
        let clauses = search_expr(q.query);
        if clauses.is_empty() {
            return Ok(SearchPage {
                hits: Vec::new(),
                has_more: false,
            });
        }
        // Words are compared without accents; a plain word (not quoted, no `*`, not excluded) also without
        // its plural or common ending.
        let loose = |term: &str| {
            q.query
                .split_whitespace()
                .any(|t| !t.starts_with('"') && !t.ends_with('*') && t.to_lowercase() == term)
        };
        // Marked as typed too: a word whose `s` is its own (`préavis`) is then shown whole.
        let typed: Vec<String> = clauses
            .iter()
            .filter(|c| !c.negated)
            .flat_map(|c| c.alts.iter().map(|a| fold(a)))
            .collect();
        let clauses: Vec<Clause> = clauses
            .into_iter()
            .map(|c| Clause {
                alts: c
                    .alts
                    .iter()
                    .map(|a| {
                        let folded = fold(a);
                        if !c.negated && loose(a) {
                            root(&folded).to_owned()
                        } else {
                            folded
                        }
                    })
                    .collect(),
                negated: c.negated,
            })
            .collect();
        let words: Vec<String> = clauses
            .iter()
            .filter(|c| !c.negated)
            .flat_map(|c| c.alts.clone())
            .chain(typed.clone())
            .collect();
        let limit = q.limit.clamp(1, MAX_SEARCH_LIMIT) as usize;
        let offset = q.offset.min(MAX_SEARCH_OFFSET) as usize;
        let json = |v: &[String]| serde_json::to_string(v).unwrap_or_else(|_| "[]".into());
        let roles: Vec<String> = ["user", "assistant"]
            .into_iter()
            .filter(|r| q.roles.is_empty() || q.roles.iter().any(|x| x == r))
            .map(str::to_owned)
            .collect();
        let profile = q.profile.map(str::to_string);
        let (exclude, only, skip) = (
            json(q.exclude_sources),
            json(q.only_sources),
            json(q.exclude_sessions),
        );
        let (after, before, oldest) = (q.started_after, q.started_before, q.oldest_first);
        let relevance = q.by_relevance && !oldest;
        // The words as typed, in a row: a message that says them so says more.
        let phrase = (typed.len() > 1).then(|| typed.join(" "));
        let title_words: Vec<Vec<String>> = clauses
            .iter()
            .filter(|c| !c.negated)
            .map(|c| c.alts.clone())
            .collect();
        let redact = q.redact;
        let owner = q.owner.map(str::to_owned);
        let roles = json(&roles);
        self.read(move |conn| {
            // One `LIKE` per term; the fragment is built from the clauses only. A term may match the
            // message OR the title of its conversation (upstream also finds a chat by its title).
            let mut n = 9;
            let mut likes = String::new();
            let mut patterns: Vec<String> = Vec::new();
            // Index pre-filter (FTS5, trigram): a positive clause whose every alternative has three
            // characters or more must hit the index in the message, or the term must be in the
            // title. The `LIKE` below stays the exact test; this only narrows what it reads.
            let mut fts: Vec<(usize, String)> = Vec::new();
            // PostgreSQL has no FTS5: its trigram index (pg_trgm, on `neo_fold(content)`) serves the
            // `LIKE` itself, so the pre-filter is SQLite's only.
            let fts_index = !conn.is_postgres();
            for c in &clauses {
                if fts_index && !c.negated && c.alts.iter().all(|a| a.chars().count() >= 3) {
                    let expr = c
                        .alts
                        .iter()
                        .map(|a| format!("\"{}\"", a.replace('\"', "\"\"")))
                        .collect::<Vec<_>>()
                        .join(" OR ");
                    n += 1;
                    patterns.push(expr);
                    fts.push((n, String::new()));
                    let title: Vec<String> = c
                        .alts
                        .iter()
                        .map(|a| {
                            n += 1;
                            patterns.push(escape_like(a));
                            format!("coalesce(neo_fold(s.title), '') LIKE ?{n} ESCAPE '\\'")
                        })
                        .collect();
                    likes.push_str(&format!(
                        " AND (m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?{}) OR {})",
                        fts.last().map_or(0, |f| f.0),
                        title.join(" OR ")
                    ));
                }
            }
            for c in &clauses {
                let alts: Vec<String> = c
                    .alts
                    .iter()
                    .map(|a| {
                        n += 1;
                        patterns.push(escape_like(a));
                        format!(
                            "(neo_fold(m.content) LIKE ?{n} ESCAPE '\\' OR coalesce(neo_fold(s.title), '') LIKE ?{n} ESCAPE '\\')"
                        )
                    })
                    .collect();
                likes.push_str(&format!(
                    " AND {}({})",
                    if c.negated { "NOT " } else { "" },
                    alts.join(" OR ")
                ));
            }
            let order = if oldest {
                "s.created_at ASC, s.id, m.rank ASC"
            } else {
                "s.updated_at DESC, s.id, m.rank DESC"
            };
            let sql = format!(
                "SELECT s.id, s.title, s.model, s.source, s.profile, s.archived, s.created_at, \
                        s.updated_at, m.role, m.content, m.id \
                 FROM messages m JOIN sessions s ON s.id = m.session_id \
                 WHERE s.hidden = 0 \
                   AND m.role IN (SELECT value FROM json_each(?8)) \
                   AND (m.display_kind IS NULL OR m.display_kind <> 'hidden') \
                   AND (?1 IS NULL OR s.profile = ?1) \
                   AND s.source NOT IN (SELECT value FROM json_each(?2)) \
                   AND (json_array_length(?4) = 0 OR s.source IN (SELECT value FROM json_each(?4))) \
                   AND s.id NOT IN (SELECT value FROM json_each(?5)) \
                   AND (?6 IS NULL OR s.created_at >= ?6) \
                   AND (?7 IS NULL OR s.created_at < ?7) \
                   AND (?9 IS NULL OR s.owner IS NULL OR s.owner = ?9 COLLATE NOCASE){likes} \
                 ORDER BY {order} LIMIT ?3"
            );
            let mut args: Vec<crate::sql::types::Value> = vec![
                profile.into(),
                exclude.into(),
                i64::from(SEARCH_SCAN).into(),
                only.into(),
                skip.into(),
                after.into(),
                before.into(),
                roles.into(),
                owner.into(),
            ];
            args.extend(patterns.into_iter().map(Into::into));
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(args))?;
            // By relevance, every conversation found is weighed before the page is cut.
            let mut found: Vec<(u32, bool)> = Vec::new();
            let mut seen: Vec<String> = Vec::new();
            let mut hits: Vec<SearchHit> = Vec::new();
            let mut scanned = 0u32;
            let mut has_more = false;
            while let Some(r) = rows.next()? {
                scanned += 1;
                let sid: String = r.get(0)?;
                if seen.contains(&sid) {
                    if relevance {
                        if let Some(at) = seen.iter().position(|s| *s == sid) {
                            found[at].0 += 1;
                            if let Some(p) = phrase.as_deref().filter(|_| !found[at].1) {
                                found[at].1 = fold(&r.get::<_, String>(9)?).contains(p);
                            }
                        }
                    }
                    // Only the title matched so far: a message that holds a word says more than the last one.
                    let last = hits.last_mut().filter(|h: &&mut SearchHit| {
                        h.session_id == sid && !h.snippet.contains(">>>")
                    });
                    if let Some(h) = last {
                        let content: String = r.get(9)?;
                        let content = redact.map_or(content.clone(), |f| f(&content));
                        let better = snippet(&content, &words);
                        if better.contains(">>>") {
                            h.role = r.get(8)?;
                            h.snippet = better;
                            h.message_id = r.get(10)?;
                        }
                    }
                    continue;
                }
                if !relevance && seen.len() == offset + limit {
                    has_more = true;
                    break;
                }
                seen.push(sid.clone());
                if !relevance && seen.len() <= offset {
                    continue;
                }
                let content: String = r.get(9)?;
                if relevance {
                    let said = phrase.as_deref().is_some_and(|p| fold(&content).contains(p));
                    found.push((1, said));
                }
                let content = redact.map_or(content.clone(), |f| f(&content));
                hits.push(SearchHit {
                    session_id: sid,
                    title: r.get(1)?,
                    model: r.get(2)?,
                    source: r.get(3)?,
                    profile: r.get(4)?,
                    archived: r.get(5)?,
                    started_at: r.get(6)?,
                    last_active: r.get(7)?,
                    role: r.get(8)?,
                    snippet: snippet(&content, &words),
                    message_id: r.get(10)?,
                });
            }
            // The scan itself was cut: there may be more beyond it.
            if scanned >= SEARCH_SCAN {
                has_more = true;
            }
            if relevance {
                let mut weighed: Vec<(f64, SearchHit)> = hits
                    .into_iter()
                    .zip(found)
                    .enumerate()
                    .map(|(age, (h, (count, said)))| {
                        let title = fold(h.title.as_deref().unwrap_or_default());
                        (weight(age, &title, &title_words, count, said), h)
                    })
                    .collect();
                // Stable: equal weights stay most recent first.
                weighed.sort_by(|a, b| b.0.total_cmp(&a.0));
                has_more |= weighed.len() > offset + limit;
                hits = weighed
                    .into_iter()
                    .skip(offset)
                    .take(limit)
                    .map(|(_, h)| h)
                    .collect();
            }
            Ok(SearchPage { hits, has_more })
        })
        .await
    }
}

/// How well a conversation answers a search: the words in its title, said in a row, in several messages, and
/// how recent it is (`age`: its place among those found, the most recent first).
fn weight(age: usize, title: &str, words: &[Vec<String>], messages: u32, said: bool) -> f64 {
    let in_title = words
        .iter()
        .filter(|alts| alts.iter().any(|a| title.contains(a.as_str())))
        .count();
    3.0 * in_title as f64 / words.len().max(1) as f64
        + if said { 2.0 } else { 0.0 }
        + 0.4 * f64::from(messages.min(5))
        + 1.5 / (1.0 + age as f64 / 5.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_and_a_phrase_outweigh_recency() {
        let words = vec![vec!["annual".to_owned()], vec!["budget".to_owned()]];
        let recent = weight(0, "lunch", &words, 1, false);
        assert!(weight(30, "annual budget", &words, 1, false) > recent);
        assert!(weight(30, "lunch", &words, 1, true) > recent);
        assert!(weight(0, "lunch", &words, 1, false) > weight(30, "lunch", &words, 1, false));
    }

    #[test]
    fn snippet_marks_every_word_in_the_window() {
        let s = snippet(
            "We talked about Recycling and glass bottles at length",
            &["recycling".into(), "glass".into()],
        );
        assert_eq!(
            s,
            "We talked about >>>Recycling<<< and >>>glass<<< bottles at length"
        );
    }

    #[test]
    fn snippet_is_cut_around_the_match() {
        let long = format!("{} needle {}", "a".repeat(200), "b".repeat(200));
        let s = snippet(&long, &["needle".into()]);
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.contains(">>>needle<<<"));
        assert!(s.chars().count() < 160);
    }

    #[test]
    fn like_patterns_are_escaped() {
        assert_eq!(escape_like("50%_x"), "%50\\%\\_x%");
        assert_eq!(search_words("  Foo  foo BAR "), vec!["foo", "bar"]);
    }
}
