//! Journal de notifications (table `feed`) : les événements du serveur, du plus récent au plus ancien.

use crate::sql::params;
use serde::Serialize;

use crate::{Result, Store};

/// Nombre d'événements conservés.
pub const FEED_KEEP: i64 = 1000;

#[derive(Debug, Clone, Serialize)]
pub struct FeedEntry {
    pub id: i64,
    /// Secondes Unix.
    pub ts: i64,
    pub event: String,
    pub status: String,
    pub title: String,
    pub data: serde_json::Value,
    pub seen: bool,
}

impl Store {
    /// Ajoute un événement et ne garde que les [`FEED_KEEP`] plus récents. Renvoie son identifiant.
    pub async fn feed_add(
        &self,
        event: &str,
        status: &str,
        title: &str,
        data: &serde_json::Value,
    ) -> Result<i64> {
        let (event, status, title, data) = (
            event.to_owned(),
            status.to_owned(),
            title.chars().take(200).collect::<String>(),
            data.to_string(),
        );
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO feed (ts, event, status, title, data) VALUES (strftime('%s','now'), ?1, ?2, ?3, ?4)",
                params![event, status, title, data],
            )?;
            let id = conn.last_insert_rowid();
            conn.execute(
                "DELETE FROM feed WHERE id <= ?1 - ?2",
                params![id, FEED_KEEP],
            )?;
            Ok(id)
        })
        .await
    }

    /// Les `limit` (1..=200) plus récents, avant `before` (identifiant) ; `event` filtre par nom exact.
    pub async fn feed_list(
        &self,
        limit: u32,
        before: Option<i64>,
        event: Option<&str>,
    ) -> Result<Vec<FeedEntry>> {
        let limit = limit.clamp(1, 200) as i64;
        let event = event.map(str::to_owned);
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, ts, event, status, title, data, seen FROM feed \
                 WHERE (?1 IS NULL OR id < ?1) AND (?2 IS NULL OR event = ?2) \
                 ORDER BY id DESC LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(params![before, event, limit], |r| {
                    Ok(FeedEntry {
                        id: r.get(0)?,
                        ts: r.get(1)?,
                        event: r.get(2)?,
                        status: r.get(3)?,
                        title: r.get(4)?,
                        data: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                        seen: r.get::<_, i64>(6)? != 0,
                    })
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Marque tout comme lu ; renvoie le nombre d'événements concernés.
    pub async fn feed_mark_seen(&self) -> Result<usize> {
        self.write(|conn| Ok(conn.execute("UPDATE feed SET seen = 1 WHERE seen = 0", [])?))
            .await
    }

    /// Nombre d'événements non lus.
    pub async fn feed_unseen(&self) -> Result<i64> {
        self.read(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM feed WHERE seen = 0", [], |r| r.get(0))?)
        })
        .await
    }
}
