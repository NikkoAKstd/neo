//! Lecture d'un `state.db` de hermes-agent (`~/.hermes/state.db`) pour en reprendre les
//! conversations. Lecture seule, jamais d'écriture dans la base d'origine ; ce qu'on en tire est la
//! conversation (titre, dossier, dates, messages actifs), jamais ce que la session pouvait faire : le
//! modèle, le prompt système et les outils viennent du profil d'ici, comme pour
//! `POST /api/sessions/import`.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::{ImportedMessage, NewMessage, Result, Role, StoreError};

/// Conversations lues au plus, et messages par conversation.
pub const MAX_UPSTREAM_SESSIONS: usize = 2_000;
pub const MAX_UPSTREAM_MESSAGES: usize = 10_000;

/// Une conversation d'un `state.db` d'upstream.
#[derive(Debug, Clone)]
pub struct UpstreamSession {
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    /// Millisecondes.
    pub created_at: Option<i64>,
    pub messages: Vec<ImportedMessage>,
}

fn id_is_valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// One session row of the upstream database: `(id, title, cwd, started_at)`.
type UpstreamRow = (String, Option<String>, Option<String>, Option<f64>);

fn ms(secs: Option<f64>) -> Option<i64> {
    secs.filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| (s * 1000.0) as i64)
}

/// Les conversations de `db` (les cachées et les vides sont laissées de côté), les plus anciennes
/// d'abord. `skipped` compte celles dont l'identifiant n'est pas admis ici.
pub fn read_upstream_sessions(db: &Path) -> Result<(Vec<UpstreamSession>, usize)> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| StoreError::InvalidContent(format!("cannot open {}: {e}", db.display())))?;
    let mut stmt = conn.prepare(
        "SELECT id, title, cwd, started_at FROM sessions \
         WHERE coalesce(hidden, 0) = 0 AND coalesce(message_count, 0) > 0 \
         ORDER BY started_at ASC LIMIT ?1",
    )?;
    let rows: Vec<UpstreamRow> = stmt
        .query_map([MAX_UPSTREAM_SESSIONS as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for (id, title, cwd, started) in rows {
        if !id_is_valid(&id) {
            skipped += 1;
            continue;
        }
        let mut m = conn.prepare(
            "SELECT role, content, tool_calls, tool_call_id, timestamp, display_kind FROM messages \
             WHERE session_id = ?1 AND coalesce(active, 1) = 1 AND coalesce(compacted, 0) = 0 \
             ORDER BY id ASC LIMIT ?2",
        )?;
        let msgs = m
            .query_map(rusqlite::params![id, MAX_UPSTREAM_MESSAGES as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<f64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut messages = Vec::with_capacity(msgs.len());
        for (role, content, calls, call_id, ts, kind) in msgs {
            let Some(role) = Role::parse(&role) else {
                continue;
            };
            // `tool_calls` is a JSON list as text; an empty or malformed one is no call.
            let tool_calls_json = calls.filter(|c| {
                serde_json::from_str::<serde_json::Value>(c)
                    .ok()
                    .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            });
            messages.push(ImportedMessage {
                msg: NewMessage {
                    role,
                    content: content.unwrap_or_default(),
                    tool_calls_json,
                    tool_call_id: call_id.filter(|s| !s.is_empty()),
                    interrupted: false,
                    display_kind: (kind.as_deref() == Some("hidden")).then(|| "hidden".to_owned()),
                },
                created_at: ms(ts),
            });
        }
        let messages = consistent_tool_calls(messages);
        if messages.is_empty() {
            continue;
        }
        out.push(UpstreamSession {
            id,
            title: title.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()),
            cwd: cwd.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty()),
            created_at: ms(started),
            messages,
        });
    }
    Ok((out, skipped))
}

/// A transcript whose tool calls and tool results do not pair up is refused by strict providers when
/// the conversation goes on: an assistant message keeps its `tool_calls` only if every call has its
/// result later, and a tool message stays only if an earlier call asked for it.
fn consistent_tool_calls(mut msgs: Vec<ImportedMessage>) -> Vec<ImportedMessage> {
    use std::collections::HashSet;
    let call_ids = |m: &ImportedMessage| -> Vec<String> {
        m.msg
            .tool_calls_json
            .as_deref()
            .and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok())
            .and_then(|v| {
                v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|c| c.get("id").and_then(|i| i.as_str()).map(str::to_owned))
                        .collect()
                })
            })
            .unwrap_or_default()
    };
    let answered: HashSet<String> = msgs
        .iter()
        .filter(|m| m.msg.role == Role::Tool)
        .filter_map(|m| m.msg.tool_call_id.clone())
        .collect();
    let mut asked: HashSet<String> = HashSet::new();
    for m in &mut msgs {
        if m.msg.role == Role::Assistant && m.msg.tool_calls_json.is_some() {
            let ids = call_ids(m);
            if ids.is_empty() || !ids.iter().all(|i| answered.contains(i)) {
                m.msg.tool_calls_json = None;
            } else {
                asked.extend(ids);
            }
        }
    }
    msgs.retain(|m| {
        m.msg.role != Role::Tool
            || m.msg
                .tool_call_id
                .as_ref()
                .is_some_and(|i| asked.contains(i))
    });
    msgs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream_db(dir: &Path) -> std::path::PathBuf {
        let p = dir.join("state.db");
        let c = Connection::open(&p).unwrap();
        c.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, started_at REAL, \
                message_count INTEGER, hidden INTEGER DEFAULT 0);
             CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, role TEXT, \
                content TEXT, tool_calls TEXT, tool_call_id TEXT, timestamp REAL, display_kind TEXT, \
                active INTEGER DEFAULT 1, compacted INTEGER DEFAULT 0);
             INSERT INTO sessions VALUES ('s1', ' Plan ', '/home/u/p', 1700000000.5, 4, 0);
             INSERT INTO sessions VALUES ('hid', 'x', NULL, 1.0, 1, 1);
             INSERT INTO sessions VALUES ('bad id', 'x', NULL, 1.0, 1, 0);
             INSERT INTO messages (session_id, role, content, timestamp) VALUES ('s1','user','hello',1700000001.0);
             INSERT INTO messages (session_id, role, content, tool_calls, timestamp) VALUES ('s1','assistant','', '[{\"id\":\"c1\",\"type\":\"function\"},{\"id\":\"c2\"}]', 1700000002.0);
             INSERT INTO messages (session_id, role, content, tool_call_id, timestamp) VALUES ('s1','tool','out1','c1',1700000003.0);
             INSERT INTO messages (session_id, role, content, timestamp, compacted) VALUES ('s1','user','old',1700000000.1, 1);
             INSERT INTO messages (session_id, role, content, tool_call_id, timestamp) VALUES ('s1','tool','orphan','zz',1700000004.0);
             INSERT INTO messages (session_id, role, content, timestamp) VALUES ('hid','user','secret',1.0);",
        )
        .unwrap();
        p
    }

    #[test]
    fn conversations_are_read_with_their_active_messages_and_consistent_tool_calls() {
        let d = tempfile::tempdir().unwrap();
        let (sessions, skipped) = read_upstream_sessions(&upstream_db(d.path())).unwrap();
        assert_eq!(skipped, 1, "the id with a space");
        assert_eq!(sessions.len(), 1);
        let s = &sessions[0];
        assert_eq!((s.id.as_str(), s.title.as_deref()), ("s1", Some("Plan")));
        assert_eq!(s.created_at, Some(1_700_000_000_500));
        // c2 has no result: the assistant keeps no calls, and the tool rows without a call go.
        let roles: Vec<_> = s.messages.iter().map(|m| m.msg.role).collect();
        assert_eq!(roles, [Role::User, Role::Assistant]);
        assert!(s.messages[1].msg.tool_calls_json.is_none());
    }
}
