//! Interviews: the questions of an agent to someone without an account, through a link. One link, one answer.

use crate::sql::{params, OptionalExtension, Row};
use crate::{Result, Store};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interview {
    pub id: String,
    pub session_id: String,
    /// Who the conversation belonged to when the link was made.
    pub login: String,
    pub title: String,
    /// Who the questions are for, as the agent calls them.
    pub who: String,
    pub intro: String,
    /// JSON: `[{question, choices, many}]`.
    pub questions: String,
    /// JSON: `[answer]`, in the order of the questions.
    pub answers: Option<String>,
    /// Seconds.
    pub created_at: i64,
    pub expires_at: i64,
    pub opened_at: Option<i64>,
    pub answered_at: Option<i64>,
    pub delivered_at: Option<i64>,
}

const COLS: &str = "id, session_id, login, title, who, intro, questions, answers, created_at, \
                    expires_at, opened_at, answered_at, delivered_at";

fn row(r: &Row<'_>) -> crate::sql::Result<Interview> {
    Ok(Interview {
        id: r.get(0)?,
        session_id: r.get(1)?,
        login: r.get(2)?,
        title: r.get(3)?,
        who: r.get(4)?,
        intro: r.get(5)?,
        questions: r.get(6)?,
        answers: r.get(7)?,
        created_at: r.get(8)?,
        expires_at: r.get(9)?,
        opened_at: r.get(10)?,
        answered_at: r.get(11)?,
        delivered_at: r.get(12)?,
    })
}

impl Store {
    pub async fn interview_create(&self, i: &Interview) -> Result<()> {
        let i = i.clone();
        self.write(move |c| {
            c.execute(
                "INSERT INTO interviews (id, session_id, login, title, who, intro, questions, created_at, expires_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    i.id,
                    i.session_id,
                    i.login,
                    i.title,
                    i.who,
                    i.intro,
                    i.questions,
                    i.created_at,
                    i.expires_at
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn interview(&self, id: &str) -> Result<Option<Interview>> {
        let id = id.to_owned();
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {COLS} FROM interviews WHERE id = ?1"),
                [&id],
                row,
            )
            .optional()?)
        })
        .await
    }

    /// The interviews of a conversation, the last made first.
    pub async fn interviews_of(&self, session_id: &str) -> Result<Vec<Interview>> {
        let id = session_id.to_owned();
        self.read(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {COLS} FROM interviews WHERE session_id = ?1 ORDER BY created_at DESC, id"
            ))?;
            let rows = q.query_map([id], row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Someone opened the link; only the first time is kept.
    pub async fn interview_opened(&self, id: &str, now: i64) -> Result<()> {
        let id = id.to_owned();
        self.write(move |c| {
            c.execute(
                "UPDATE interviews SET opened_at = ?2 WHERE id = ?1 AND opened_at IS NULL",
                params![id, now],
            )?;
            Ok(())
        })
        .await
    }

    /// Keeps the answers. `false`: the link is over, removed, or was already answered.
    pub async fn interview_answer(&self, id: &str, answers: &str, now: i64) -> Result<bool> {
        let (id, answers) = (id.to_owned(), answers.to_owned());
        self.write(move |c| {
            Ok(c.execute(
                "UPDATE interviews SET answers = ?2, answered_at = ?3 \
                 WHERE id = ?1 AND answers IS NULL AND expires_at > ?3",
                params![id, answers, now],
            )? > 0)
        })
        .await
    }

    /// Answers that no conversation has received yet, the oldest first.
    pub async fn interviews_to_deliver(&self) -> Result<Vec<Interview>> {
        self.read(move |c| {
            let mut q = c.prepare(&format!(
                "SELECT {COLS} FROM interviews \
                 WHERE answers IS NOT NULL AND delivered_at IS NULL ORDER BY answered_at, id"
            ))?;
            let rows = q.query_map([], row)?;
            Ok(rows.collect::<crate::sql::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Takes the answers to deliver them; `false`: already taken. [`Store::interview_give_back`] undoes it.
    pub async fn interview_take(&self, id: &str, now: i64) -> Result<bool> {
        let id = id.to_owned();
        self.write(move |c| {
            Ok(c.execute(
                "UPDATE interviews SET delivered_at = ?2 WHERE id = ?1 AND delivered_at IS NULL",
                params![id, now],
            )? > 0)
        })
        .await
    }

    pub async fn interview_give_back(&self, id: &str) -> Result<()> {
        let id = id.to_owned();
        self.write(move |c| {
            c.execute(
                "UPDATE interviews SET delivered_at = NULL WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
    }

    /// Removes a link of this conversation; `false`: it has no such link.
    pub async fn interview_delete(&self, session_id: &str, id: &str) -> Result<bool> {
        let (session, id) = (session_id.to_owned(), id.to_owned());
        self.write(move |c| {
            Ok(c.execute(
                "DELETE FROM interviews WHERE id = ?1 AND session_id = ?2",
                params![id, session],
            )? > 0)
        })
        .await
    }
}
