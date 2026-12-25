//! Code sessions that review someone else's pull request: which one, and the comments not sent yet.

use serde::{Deserialize, Serialize};

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension, Row};
use crate::{Result, Store};

/// A comment on a line of the pull request, waiting for the person.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewComment {
    /// Unique in its review.
    pub id: u32,
    pub path: String,
    /// The path before the pull request, when it renamed the file.
    pub old_path: String,
    /// The line before and after; a line that did not change has both.
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// The line and those before it, each with its `+`, `-` or space.
    pub excerpt: Vec<String>,
    pub body: String,
}

impl ReviewComment {
    /// `src/a.rs:12`; the line as it was before when the pull request removes it.
    pub fn place(&self) -> String {
        let line = self.new.or(self.old).unwrap_or(0);
        format!("{}:{line}", self.path)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeReview {
    pub session_id: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    /// The commit read.
    pub head: String,
    pub summary: String,
    pub comments: Vec<ReviewComment>,
    /// When comments were last sent (ms); 0: never.
    pub sent_at: i64,
}

const COLS: &str = "session_id, number, title, author, head, summary, comments, sent_at";

fn review_row(r: &Row<'_>) -> crate::sql::Result<CodeReview> {
    Ok(CodeReview {
        session_id: r.get(0)?,
        number: r.get::<_, i64>(1)? as u64,
        title: r.get(2)?,
        author: r.get(3)?,
        head: r.get(4)?,
        summary: r.get(5)?,
        comments: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
        sent_at: r.get(7)?,
    })
}

impl Store {
    pub async fn code_review(&self, session_id: &str) -> Result<Option<CodeReview>> {
        let id = session_id.to_owned();
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLS} FROM code_reviews WHERE session_id = ?1"),
                [&id],
                review_row,
            )
            .optional()?)
        })
        .await
    }

    /// Creates the review of a session, or replaces it.
    pub async fn save_code_review(&self, r: &CodeReview) -> Result<()> {
        let r = r.clone();
        self.write(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO code_reviews ({COLS}, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                     ON CONFLICT (session_id) DO UPDATE SET number = excluded.number, \
                     title = excluded.title, author = excluded.author, head = excluded.head, \
                     summary = excluded.summary, comments = excluded.comments, \
                     sent_at = excluded.sent_at, updated_at = excluded.updated_at"
                ),
                params![
                    r.session_id,
                    r.number as i64,
                    r.title,
                    r.author,
                    r.head,
                    r.summary,
                    serde_json::to_string(&r.comments).unwrap_or_else(|_| "[]".into()),
                    r.sent_at,
                    now_ms()
                ],
            )?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_review_is_kept_until_its_session_goes() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("t.db")).unwrap();
        assert_eq!(s.code_review("s1").await.unwrap(), None);
        let mut r = CodeReview {
            session_id: "s1".into(),
            number: 12,
            head: "abc".into(),
            ..CodeReview::default()
        };
        s.save_code_review(&r).await.unwrap();
        r.comments.push(ReviewComment {
            id: 1,
            path: "src/a.rs".into(),
            new: Some(4),
            excerpt: vec!["+let a = 1;".into()],
            body: "Why 1?".into(),
            ..ReviewComment::default()
        });
        r.sent_at = 5;
        s.save_code_review(&r).await.unwrap();
        assert_eq!(s.code_review("s1").await.unwrap().as_ref(), Some(&r));
        assert_eq!(r.comments[0].place(), "src/a.rs:4");
        s.forget_code_session("s1").await.unwrap();
        assert_eq!(s.code_review("s1").await.unwrap(), None);
    }
}
