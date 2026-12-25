//! The task list of a session (table `session_todos`, migration 57). The store keeps the JSON and
//! the revision; the rules of a list (validation, merge, order) live with the `todo_list` tool.

use crate::sql::{params, OptionalExtension};

use crate::{Result, Store};

/// The stored list: the items as JSON text and the revision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoList {
    pub items_json: String,
    pub revision: i64,
}

impl Store {
    /// The list of a session (empty when it has none).
    pub async fn todo_get(&self, session: &str) -> Result<TodoList> {
        let id = session.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT items, revision FROM session_todos WHERE session_id = ?1",
                    [&id],
                    |r| {
                        Ok(TodoList {
                            items_json: r.get(0)?,
                            revision: r.get(1)?,
                        })
                    },
                )
                .optional()?
                .unwrap_or(TodoList {
                    items_json: "[]".into(),
                    revision: 0,
                }))
        })
        .await
    }

    /// Replaces the list of a session. `bump`: the revision grows (the content changed).
    /// An unknown session is `NotFound` (the foreign key).
    pub async fn todo_set(&self, session: &str, items_json: &str, bump: bool) -> Result<i64> {
        let (id, items) = (session.to_owned(), items_json.to_owned());
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO session_todos (session_id, items, revision) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(session_id) DO UPDATE SET items = ?2, revision = revision + ?3",
                params![id, items, i64::from(bump)],
            )?;
            Ok(conn.query_row(
                "SELECT revision FROM session_todos WHERE session_id = ?1",
                [&id],
                |r| r.get(0),
            )?)
        })
        .await
    }
}
