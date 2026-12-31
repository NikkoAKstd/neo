//! Which of the images sent to the server something still shows.

use std::collections::HashSet;

use crate::{Result, Store};

/// Every column a kept conversation, room, copy, artifact or task can name an image in.
const WHERE_SHOWN: &[(&str, &str)] = &[
    ("messages", "content"),
    ("messages", "tool_calls_json"),
    ("message_archive", "content"),
    ("message_archive", "tool_calls_json"),
    ("room_events", "payload_json"),
    ("session_shares", "body"),
    ("artifact_versions", "content"),
    ("subagent_history", "message"),
    ("kanban_tasks", "body"),
    ("kanban_tasks", "result"),
    ("kanban_comments", "body"),
    ("cron_jobs", "prompt"),
];

/// Start of the name the server gives an image.
const PREFIX: &str = "dashboard_";

/// The image names written in `text`.
fn names_in(text: &str, out: &mut HashSet<String>) {
    for (at, _) in text.match_indices(PREFIX) {
        let name: String = text[at..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .collect();
        out.insert(name.trim_end_matches('.').to_owned());
    }
}

impl Store {
    /// The names of the images something still shows. An error means « unknown »: remove nothing then.
    pub async fn shown_images(&self) -> Result<HashSet<String>> {
        self.read(|conn| {
            let mut out = HashSet::new();
            for (table, column) in WHERE_SHOWN {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {column} FROM {table} WHERE {column} LIKE '%{PREFIX}%'"
                ))?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    names_in(&row.get::<_, String>(0)?, &mut out);
                }
            }
            Ok(out)
        })
        .await
    }
}
