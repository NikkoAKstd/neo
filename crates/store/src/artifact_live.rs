//! Living artifacts: where the figures of a page come from, and the last answer of each source.

use crate::sql::{params, OptionalExtension, Row};
use crate::{Result, Store};

/// The sources of an artifact and what they last said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtifactLive {
    pub artifact_id: String,
    /// JSON list of the sources; the server gives it its meaning.
    pub sources: String,
    pub every_s: i64,
    /// JSON objects, by name of source.
    pub data: String,
    pub errors: String,
    /// Seconds; 0: never.
    pub tried_at: i64,
    pub fresh_at: i64,
}

const COLS: &str = "artifact_id, sources, every_s, data, errors, tried_at, fresh_at";

fn row(r: &Row<'_>) -> crate::sql::Result<ArtifactLive> {
    Ok(ArtifactLive {
        artifact_id: r.get(0)?,
        sources: r.get(1)?,
        every_s: r.get(2)?,
        data: r.get(3)?,
        errors: r.get(4)?,
        tried_at: r.get(5)?,
        fresh_at: r.get(6)?,
    })
}

impl Store {
    pub async fn artifact_live(&self, id: &str) -> Result<Option<ArtifactLive>> {
        let id = id.to_owned();
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLS} FROM artifact_live WHERE artifact_id = ?1"),
                [&id],
                row,
            )
            .optional()?)
        })
        .await
    }

    /// Gives an artifact its sources; what the previous ones said is forgotten.
    pub async fn artifact_live_set(&self, id: &str, sources: &str, every_s: i64) -> Result<()> {
        let (id, sources) = (id.to_owned(), sources.to_owned());
        self.write(move |c| {
            c.execute("DELETE FROM artifact_live WHERE artifact_id = ?1", [&id])?;
            c.execute(
                "INSERT INTO artifact_live (artifact_id, sources, every_s) VALUES (?1, ?2, ?3)",
                params![id, sources, every_s],
            )?;
            Ok(())
        })
        .await
    }

    /// The page stays, with the figures it holds itself. `false`: it had no source.
    pub async fn artifact_live_stop(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.write(move |c| {
            Ok(c.execute("DELETE FROM artifact_live WHERE artifact_id = ?1", [&id])? > 0)
        })
        .await
    }

    /// Takes the turn to ask the sources, when the last try is still the one of `seen`: of two people (or two
    /// servers) looking at the same page, one asks. `false`: someone else does.
    pub async fn artifact_live_claim(&self, seen: &ArtifactLive, now: i64) -> Result<bool> {
        let (id, sources, tried) = (
            seen.artifact_id.clone(),
            seen.sources.clone(),
            seen.tried_at,
        );
        self.write(move |c| {
            Ok(c.execute(
                "UPDATE artifact_live SET tried_at = ?2 \
                 WHERE artifact_id = ?1 AND tried_at = ?3 AND sources = ?4",
                params![id, now, tried, sources],
            )? > 0)
        })
        .await
    }

    /// Keeps what the sources said, unless they were changed meanwhile.
    pub async fn artifact_live_keep(&self, l: &ArtifactLive) -> Result<()> {
        let l = l.clone();
        self.write(move |c| {
            c.execute(
                "UPDATE artifact_live SET data = ?2, errors = ?3, fresh_at = ?4 \
                 WHERE artifact_id = ?1 AND sources = ?5",
                params![l.artifact_id, l.data, l.errors, l.fresh_at, l.sources],
            )?;
            Ok(())
        })
        .await
    }
}
