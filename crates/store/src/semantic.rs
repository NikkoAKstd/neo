//! The index of the search by meaning (tables `semantic_*`, migrations 107 and 109): the vectors of the documents, the folders
//! they are in, and whether it is paused.

use std::collections::HashSet;

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension, Row, ToSql};
use crate::{Result, Store};

/// Folders that nobody searched for this long leave the index.
const FOLDER_KEPT_MS: i64 = 30 * 86_400_000;
/// Identities in one request.
const BATCH: usize = 200;

/// The vectors of a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticDoc {
    pub identity: String,
    pub dims: usize,
    /// 8 bytes per passage.
    pub ids: Vec<u8>,
    /// `dims` signed bytes per passage.
    pub vectors: Vec<u8>,
    /// Its text bears a mention that keeps it out (`semantic.exclude_marked`): it has no vector.
    pub marked: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SemanticTotals {
    pub documents: u64,
    pub passages: u64,
    pub bytes: u64,
    /// Documents kept out for a mention in their text, not counted in `documents`.
    pub marked: u64,
}

const COLUMNS: &str = "identity, dims, ids, vectors, marked";

fn doc(r: &Row<'_>) -> crate::sql::Result<SemanticDoc> {
    Ok(SemanticDoc {
        identity: r.get(0)?,
        dims: r.get::<_, i64>(1)?.max(0) as usize,
        ids: r.get(2)?,
        vectors: r.get(3)?,
        marked: r.get::<_, i64>(4)? != 0,
    })
}

/// `?3, ?4, …` for `n` values after the first `before` ones.
fn marks(before: usize, n: usize) -> String {
    let all: Vec<String> = (1..=n).map(|i| format!("?{}", before + i)).collect();
    all.join(", ")
}

/// A folder of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticFolder {
    pub session: String,
    pub path: String,
    /// The folders of the host the session could read when it last searched here (JSON).
    pub grants: Option<String>,
}

impl Store {
    /// The mark of a new pass over the folders: above that of every former one, even within the same millisecond or
    /// after the clock went back.
    pub async fn semantic_pass(&self) -> Result<i64> {
        self.read(|conn| {
            let last: i64 = conn.query_row(
                "SELECT COALESCE(MAX(seen_at), 0) FROM semantic_docs",
                [],
                |r| r.get(0),
            )?;
            Ok(now_ms().max(last + 1))
        })
        .await
    }

    /// Which of these documents are done for `model` and `rules`; all are noted as still there in this `pass`.
    pub async fn semantic_known(
        &self,
        model: &str,
        rules: &str,
        identities: Vec<String>,
        pass: i64,
    ) -> Result<HashSet<String>> {
        let (model, rules) = (model.to_owned(), rules.to_owned());
        self.write(move |conn| {
            let mut known = HashSet::new();
            for some in identities.chunks(BATCH) {
                let marks = marks(2, some.len());
                let mut values: Vec<&dyn ToSql> = vec![&model, &rules];
                values.extend(some.iter().map(|s| s as &dyn ToSql));
                let mut st = conn.prepare(&format!(
                    "SELECT identity FROM semantic_docs \
                     WHERE model = ?1 AND rules = ?2 AND identity IN ({marks})"
                ))?;
                let rows = st.query_map(values.as_slice(), |r| r.get::<_, String>(0))?;
                for id in rows {
                    known.insert(id?);
                }
                drop(st);
                let marks = self::marks(1, some.len());
                values.remove(0);
                values[0] = &pass;
                conn.execute(
                    &format!("UPDATE semantic_docs SET seen_at = ?1 WHERE identity IN ({marks})"),
                    values.as_slice(),
                )?;
            }
            Ok(known)
        })
        .await
    }

    /// The vectors of `model` for these documents, read against `rules`.
    pub async fn semantic_docs(
        &self,
        model: &str,
        rules: &str,
        identities: Vec<String>,
    ) -> Result<Vec<SemanticDoc>> {
        let (model, rules) = (model.to_owned(), rules.to_owned());
        self.read(move |conn| {
            let marks = marks(2, identities.len());
            let mut values: Vec<&dyn ToSql> = vec![&model, &rules];
            values.extend(identities.iter().map(|s| s as &dyn ToSql));
            let mut st = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM semantic_docs \
                 WHERE model = ?1 AND rules = ?2 AND identity IN ({marks})"
            ))?;
            let rows = st.query_map(values.as_slice(), doc)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Of these documents, how many are indexed for `model` and `rules`, and how many are kept out for a mention.
    pub async fn semantic_count(
        &self,
        model: &str,
        rules: &str,
        identities: Vec<String>,
    ) -> Result<(u64, u64)> {
        let (model, rules) = (model.to_owned(), rules.to_owned());
        self.read(move |conn| {
            let (mut indexed, mut marked) = (0, 0);
            for some in identities.chunks(BATCH) {
                let marks = marks(2, some.len());
                let mut values: Vec<&dyn ToSql> = vec![&model, &rules];
                values.extend(some.iter().map(|s| s as &dyn ToSql));
                let (all, out) = conn.query_row(
                    &format!(
                        "SELECT COUNT(*), COUNT(CASE WHEN marked = 1 THEN 1 END) FROM semantic_docs \
                         WHERE model = ?1 AND rules = ?2 AND identity IN ({marks})"
                    ),
                    values.as_slice(),
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                )?;
                indexed += (all - out).max(0) as u64;
                marked += out.max(0) as u64;
            }
            Ok((indexed, marked))
        })
        .await
    }

    /// Drops what is kept for these places, and gives how many documents.
    pub async fn semantic_forget(&self, places: Vec<String>) -> Result<u64> {
        self.write(move |conn| {
            let mut n = 0;
            for place in &places {
                n += conn.execute("DELETE FROM semantic_docs WHERE place = ?1", params![place])?;
            }
            Ok(n as u64)
        })
        .await
    }

    /// What is kept for this place, even of a former version of the document or read against other rules.
    pub async fn semantic_at(&self, model: &str, place: &str) -> Result<Option<SemanticDoc>> {
        let (model, place) = (model.to_owned(), place.to_owned());
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {COLUMNS} FROM semantic_docs WHERE model = ?1 AND place = ?2"),
                    params![model, place],
                    doc,
                )
                .optional()?)
        })
        .await
    }

    /// Keeps the vectors of a document met in this `pass`, in the place of its former version.
    pub async fn semantic_put(
        &self,
        model: &str,
        rules: &str,
        place: &str,
        d: SemanticDoc,
        pass: i64,
    ) -> Result<()> {
        let (model, rules, place) = (model.to_owned(), rules.to_owned(), place.to_owned());
        self.write(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM semantic_docs WHERE place = ?1 OR identity = ?2",
                params![place, d.identity],
            )?;
            tx.execute(
                "INSERT INTO semantic_docs \
                 (identity, place, model, dims, ids, vectors, seen_at, rules, marked) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    d.identity,
                    place,
                    model,
                    d.dims as i64,
                    d.ids,
                    d.vectors,
                    pass,
                    rules,
                    i64::from(d.marked)
                ],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// A folder was searched.
    pub async fn semantic_folder_used(&self, f: SemanticFolder) -> Result<()> {
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO semantic_folders (session, path, grants, used_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(session, path) DO UPDATE SET grants = excluded.grants, used_at = excluded.used_at",
                params![f.session, f.path, f.grants, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    /// The folders of the index, last searched first; those nobody uses any more are forgotten.
    pub async fn semantic_folders(&self) -> Result<Vec<SemanticFolder>> {
        self.write(|conn| {
            conn.execute(
                "DELETE FROM semantic_folders WHERE used_at < ?1",
                params![now_ms() - FOLDER_KEPT_MS],
            )?;
            let mut st = conn.prepare(
                "SELECT session, path, grants FROM semantic_folders ORDER BY used_at DESC",
            )?;
            let rows = st.query_map([], |r| {
                Ok(SemanticFolder {
                    session: r.get(0)?,
                    path: r.get(1)?,
                    grants: r.get(2)?,
                })
            })?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    pub async fn semantic_folder_gone(&self, session: &str, path: &str) -> Result<()> {
        let (session, path) = (session.to_owned(), path.to_owned());
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM semantic_folders WHERE session = ?1 AND path = ?2",
                params![session, path],
            )?;
            Ok(())
        })
        .await
    }

    /// Drops the documents that this `pass` did not meet, and gives how many.
    pub async fn semantic_sweep(&self, pass: i64) -> Result<u64> {
        self.write(move |conn| {
            let n = conn.execute(
                "DELETE FROM semantic_docs WHERE seen_at < ?1",
                params![pass],
            )?;
            Ok(n as u64)
        })
        .await
    }

    pub async fn semantic_totals(&self, model: &str, rules: &str) -> Result<SemanticTotals> {
        let (model, rules) = (model.to_owned(), rules.to_owned());
        self.read(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(LENGTH(ids)), 0), COALESCE(SUM(LENGTH(vectors)), 0), \
                 COUNT(CASE WHEN marked = 1 THEN 1 END) FROM semantic_docs WHERE model = ?1 AND rules = ?2",
                params![model, rules],
                |r| {
                    let n = |i: usize| -> crate::sql::Result<u64> {
                        Ok(r.get::<_, i64>(i)?.max(0) as u64)
                    };
                    Ok(SemanticTotals {
                        documents: n(0)?.saturating_sub(n(3)?),
                        passages: n(1)? / 8,
                        bytes: n(1)? + n(2)?,
                        marked: n(3)?,
                    })
                },
            )?)
        })
        .await
    }

    /// The tokens counted today (UTC) under `model`, all profiles together.
    pub async fn ledger_tokens_today(&self, model: &str) -> Result<u64> {
        let model = model.to_owned();
        self.read(move |conn| {
            let n: i64 = conn.query_row(
                "SELECT COALESCE(SUM(input), 0) FROM usage_ledger WHERE day = date('now') AND model = ?1",
                params![model],
                |r| r.get(0),
            )?;
            Ok(n.max(0) as u64)
        })
        .await
    }

    /// The search by meaning is off, or its model changed: nothing of the former index (`keep`: the model that stays).
    pub async fn semantic_clear(&self, keep: Option<&str>) -> Result<u64> {
        let keep = keep.map(str::to_owned);
        self.write(move |conn| {
            if keep.is_none() {
                conn.execute("DELETE FROM semantic_folders", [])?;
            }
            let n = conn.execute(
                "DELETE FROM semantic_docs WHERE model <> ?1",
                params![keep.unwrap_or_default()],
            )?;
            Ok(n as u64)
        })
        .await
    }

    pub async fn semantic_paused(&self) -> Result<bool> {
        self.read(|conn| {
            let p = conn
                .query_row("SELECT paused FROM semantic_state WHERE id = 1", [], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()?;
            Ok(p == Some(1))
        })
        .await
    }

    pub async fn semantic_pause(&self, paused: bool) -> Result<()> {
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO semantic_state (id, paused) VALUES (1, ?1) \
                 ON CONFLICT(id) DO UPDATE SET paused = excluded.paused",
                params![i64::from(paused)],
            )?;
            Ok(())
        })
        .await
    }
}
