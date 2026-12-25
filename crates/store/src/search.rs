//! The other half of the search box: artifacts and tasks that hold every word of a query (conversations have
//! [`Store::search_messages`]). Same query language ([`search_expr`]), same marks in the excerpts.

use crate::compaction::{escape_like, search_expr, snippet, Clause};
use crate::sql::{params_from_iter, types::Value};
use crate::{is_media_kind, Result, Store};

/// Tasks read by one search, the most recently changed first.
const TASKS_SCANNED: i64 = 5000;
/// Most results of one kind.
const MAX_HITS: u32 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactHit {
    pub id: String,
    pub title: String,
    pub kind: String,
    /// Where the words are in its text; empty when only the title holds them.
    pub snippet: String,
    /// Unix time, milliseconds.
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskHit {
    pub id: String,
    pub board: String,
    pub title: String,
    pub status: String,
    pub snippet: String,
    /// Unix time, seconds.
    pub updated_at: i64,
}

/// The words to mark: those a result must hold.
fn marked(clauses: &[Clause]) -> Vec<String> {
    let wanted = clauses.iter().filter(|c| !c.negated);
    wanted.flat_map(|c| c.alts.clone()).collect()
}

/// The excerpt of `text` around the words, empty when it holds none of them.
fn excerpt(text: &str, words: &[String]) -> String {
    let s = snippet(text, words);
    if s.contains(">>>") {
        s
    } else {
        String::new()
    }
}

/// Whether `text` answers the query, and where: `None` when it does not.
pub fn search_text(query: &str, text: &str) -> Option<String> {
    let clauses = search_expr(query);
    holds(&clauses, text).then(|| snippet(text, &marked(&clauses)))
}

fn holds(clauses: &[Clause], text: &str) -> bool {
    let low = text.to_lowercase();
    let holds = |c: &Clause| c.alts.iter().any(|a| low.contains(a)) != c.negated;
    !clauses.is_empty() && clauses.iter().all(holds)
}

impl Store {
    /// Artifacts whose title or current text holds the words, the most recently changed first. The text of an
    /// image or a video is a reference to its file: only the title counts.
    pub async fn search_artifacts(
        &self,
        query: &str,
        profile: Option<&str>,
        owner: Option<&str>,
        limit: u32,
    ) -> Result<Vec<ArtifactHit>> {
        let clauses = search_expr(query);
        if clauses.is_empty() {
            return Ok(Vec::new());
        }
        let words = marked(&clauses);
        let text = |v: Option<&str>| v.map(str::to_owned);
        let mut args: Vec<Value> = vec![
            text(profile).into(),
            text(owner).into(),
            i64::from(limit.clamp(1, MAX_HITS)).into(),
        ];
        let mut sql = String::from(
            "SELECT a.id, a.title, a.kind, a.updated_at, v.content FROM artifacts a \
             JOIN artifact_versions v ON v.artifact_id = a.id AND v.version = a.version \
             WHERE (?1 IS NULL OR a.profile = ?1) \
             AND (?2 IS NULL OR a.owner IS NULL OR LOWER(a.owner) = LOWER(?2))",
        );
        for c in &clauses {
            let mut alts = Vec::new();
            for a in &c.alts {
                args.push(escape_like(a).into());
                let n = args.len();
                alts.push(format!(
                    "lower(a.title) LIKE ?{n} ESCAPE '\\' OR (a.kind NOT IN ('video', 'image') \
                     AND lower(v.content) LIKE ?{n} ESCAPE '\\')"
                ));
            }
            let not = if c.negated { "NOT " } else { "" };
            sql.push_str(&format!(" AND {not}({})", alts.join(" OR ")));
        }
        sql.push_str(" ORDER BY a.updated_at DESC, a.id LIMIT ?3");
        self.read(move |conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(args), |r| {
                let kind: String = r.get(2)?;
                let content: String = r.get(4)?;
                Ok(ArtifactHit {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    snippet: match is_media_kind(&kind) {
                        true => String::new(),
                        false => excerpt(&content, &words),
                    },
                    kind,
                    updated_at: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Tasks of the boards in use whose title, text or last summary holds the words; archived ones never match.
    pub async fn search_tasks(&self, query: &str, limit: u32) -> Result<Vec<TaskHit>> {
        let clauses = search_expr(query);
        if clauses.is_empty() {
            return Ok(Vec::new());
        }
        let words = marked(&clauses);
        let limit = limit.clamp(1, MAX_HITS) as usize;
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT t.id, t.board, t.title, t.status, t.updated_at, t.body, t.latest_summary \
                 FROM kanban_tasks t JOIN kanban_boards b ON b.slug = t.board \
                 WHERE b.archived = 0 AND t.status <> 'archived' \
                 ORDER BY t.updated_at DESC, t.id LIMIT ?1",
            )?;
            let mut rows = stmt.query([TASKS_SCANNED])?;
            let mut hits = Vec::new();
            while let Some(r) = rows.next()? {
                let title: String = r.get(2)?;
                let more: [Option<String>; 2] = [r.get(5)?, r.get(6)?];
                let more = more.into_iter().flatten().collect::<Vec<_>>().join("\n");
                if !holds(&clauses, &format!("{title}\n{more}")) {
                    continue;
                }
                hits.push(TaskHit {
                    id: r.get(0)?,
                    board: r.get(1)?,
                    title,
                    status: r.get(3)?,
                    snippet: excerpt(&more, &words),
                    updated_at: r.get(4)?,
                });
                if hits.len() == limit {
                    break;
                }
            }
            Ok(hits)
        })
        .await
    }
}
