//! GitHub issues handed to the agent: the repositories looked at, and what became of each issue.

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension, Row};
use crate::{Result, Store, StoreError};

/// Repositories one installation looks at.
pub const MAX_ISSUE_WATCHES: usize = 50;

/// A repository whose labelled issues each open a code session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueWatch {
    pub id: String,
    /// `owner/name`; one watch per repository.
    pub repo: String,
    pub label: String,
    pub profile: String,
    /// Empty: the default branch of the repository.
    pub branch: String,
    /// Empty: the first environment of the profile.
    pub environment_id: String,
    /// Whose access to GitHub is used, and who owns the sessions.
    pub login: String,
    /// The agent pushes, opens the pull request and answers without a card.
    pub auto: bool,
    /// 0: no webhook address.
    pub generation: u32,
    /// Why the last look failed.
    pub error: String,
    pub checked_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueState {
    /// The label was put by someone who cannot write to the repository.
    Refused,
    /// Its session exists; its first turn has not started.
    Opened,
    Started,
    /// Its pull request is open, and followed.
    Pull,
}

impl IssueState {
    pub fn as_str(self) -> &'static str {
        match self {
            IssueState::Refused => "refused",
            IssueState::Opened => "opened",
            IssueState::Started => "started",
            IssueState::Pull => "pull",
        }
    }

    fn parse(s: &str) -> IssueState {
        match s {
            "opened" => IssueState::Opened,
            "started" => IssueState::Started,
            "pull" => IssueState::Pull,
            _ => IssueState::Refused,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeIssue {
    pub repo: String,
    pub number: u64,
    pub title: String,
    /// GitHub's id of the labelling that counted.
    pub event: u64,
    /// GitHub's `updated_at` when it was last read.
    pub seen: String,
    /// Who put the label.
    pub labeler: String,
    pub state: IssueState,
    pub session_id: Option<String>,
    /// When its session was opened (ms); 0: never.
    pub started_at: i64,
}

const WATCH: &str = "id, repo, label, profile, branch, environment_id, login, auto, generation, \
                     error, checked_at";
const ISSUE: &str = "repo, number, title, event, seen, labeler, state, session_id, started_at";

fn watch_row(r: &Row<'_>) -> crate::sql::Result<IssueWatch> {
    Ok(IssueWatch {
        id: r.get(0)?,
        repo: r.get(1)?,
        label: r.get(2)?,
        profile: r.get(3)?,
        branch: r.get(4)?,
        environment_id: r.get(5)?,
        login: r.get(6)?,
        auto: r.get::<_, i64>(7)? != 0,
        generation: r.get::<_, i64>(8)?.max(0) as u32,
        error: r.get(9)?,
        checked_at: r.get(10)?,
    })
}

fn issue_row(r: &Row<'_>) -> crate::sql::Result<CodeIssue> {
    Ok(CodeIssue {
        repo: r.get(0)?,
        number: r.get::<_, i64>(1)?.max(0) as u64,
        title: r.get(2)?,
        event: r.get::<_, i64>(3)?.max(0) as u64,
        seen: r.get(4)?,
        labeler: r.get(5)?,
        state: IssueState::parse(&r.get::<_, String>(6)?),
        session_id: r.get(7)?,
        started_at: r.get(8)?,
    })
}

impl Store {
    pub async fn issue_watches(&self) -> Result<Vec<IssueWatch>> {
        self.read(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {WATCH} FROM code_issue_watches ORDER BY repo"
            ))?;
            let rows = st.query_map([], watch_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    pub async fn issue_watch(&self, id: &str) -> Result<Option<IssueWatch>> {
        let id = id.to_owned();
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {WATCH} FROM code_issue_watches WHERE id = ?1"),
                [&id],
                watch_row,
            )
            .optional()?)
        })
        .await
    }

    /// Creates the watch of a repository, or changes the one it has (its id and its address stay).
    pub async fn save_issue_watch(&self, w: &IssueWatch) -> Result<IssueWatch> {
        let w = w.clone();
        self.write(move |c| {
            let known: i64 = c.query_row(
                "SELECT COUNT(*) FROM code_issue_watches WHERE repo <> ?1",
                [&w.repo],
                |r| r.get(0),
            )?;
            if known as usize >= MAX_ISSUE_WATCHES {
                return Err(StoreError::InvalidContent(format!(
                    "at most {MAX_ISSUE_WATCHES} repositories"
                )));
            }
            c.execute(
                "INSERT INTO code_issue_watches (id, repo, label, profile, branch, environment_id, \
                 login, auto, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                 ON CONFLICT (repo) DO UPDATE SET label = excluded.label, \
                 profile = excluded.profile, branch = excluded.branch, \
                 environment_id = excluded.environment_id, login = excluded.login, \
                 auto = excluded.auto, error = ''",
                params![
                    w.id,
                    w.repo,
                    w.label,
                    w.profile,
                    w.branch,
                    w.environment_id,
                    w.login,
                    i64::from(w.auto),
                    now_ms()
                ],
            )?;
            Ok(c.query_row(
                &format!("SELECT {WATCH} FROM code_issue_watches WHERE repo = ?1"),
                [&w.repo],
                watch_row,
            )?)
        })
        .await
    }

    pub async fn delete_issue_watch(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.write(move |c| {
            Ok(c.execute("DELETE FROM code_issue_watches WHERE id = ?1", [&id])? > 0)
        })
        .await
    }

    /// Opens (or renews) the webhook address of a watch, or closes it: its new generation. The
    /// generation of a closed address is never given again.
    pub async fn issue_watch_hook(&self, id: &str, open: bool) -> Result<Option<IssueWatch>> {
        let key = id.to_owned();
        self.write(move |c| {
            // A closed address keeps its number, negative: the next one is new.
            let sql = if open {
                "UPDATE code_issue_watches SET generation = ABS(generation) + 1 WHERE id = ?1"
            } else {
                "UPDATE code_issue_watches SET generation = -ABS(generation) WHERE id = ?1"
            };
            c.execute(sql, [&key])?;
            Ok(c.query_row(
                &format!("SELECT {WATCH} FROM code_issue_watches WHERE id = ?1"),
                [&key],
                watch_row,
            )
            .optional()?)
        })
        .await
    }

    /// The result of a look.
    pub async fn issue_watch_looked(&self, id: &str, error: &str) -> Result<()> {
        let (id, error) = (id.to_owned(), error.to_owned());
        self.write(move |c| {
            c.execute(
                "UPDATE code_issue_watches SET error = ?2, checked_at = ?3 WHERE id = ?1",
                params![id, error, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn code_issue(&self, repo: &str, number: u64) -> Result<Option<CodeIssue>> {
        let repo = repo.to_owned();
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {ISSUE} FROM code_issues WHERE repo = ?1 AND number = ?2"),
                params![repo, number as i64],
                issue_row,
            )
            .optional()?)
        })
        .await
    }

    /// The issue a session was opened for.
    pub async fn code_issue_of(&self, session_id: &str) -> Result<Option<CodeIssue>> {
        let id = session_id.to_owned();
        self.read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {ISSUE} FROM code_issues WHERE session_id = ?1"),
                [&id],
                issue_row,
            )
            .optional()?)
        })
        .await
    }

    /// The last issues of a repository, the most recently changed first.
    pub async fn code_issues(&self, repo: &str, max: usize) -> Result<Vec<CodeIssue>> {
        let repo = repo.to_owned();
        self.read(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {ISSUE} FROM code_issues WHERE repo = ?1 \
                 ORDER BY updated_at DESC, number DESC LIMIT ?2"
            ))?;
            let rows = st.query_map(params![repo, max as i64], issue_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Issues whose session has no pull request yet.
    pub async fn code_issues_going(&self) -> Result<Vec<CodeIssue>> {
        self.read(move |c| {
            let mut st = c.prepare(&format!(
                "SELECT {ISSUE} FROM code_issues WHERE state IN ('opened', 'started')"
            ))?;
            let rows = st.query_map([], issue_row)?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Sessions opened for an issue since `ms`.
    pub async fn code_issues_since(&self, ms: i64) -> Result<u32> {
        self.read(move |c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM code_issues WHERE started_at >= ?1",
                [ms],
                |r| r.get::<_, i64>(0),
            )? as u32)
        })
        .await
    }

    /// Records what became of an issue. `updated_at` only moves with the state, so that the list shows
    /// what happened last.
    pub async fn set_code_issue(&self, i: &CodeIssue) -> Result<()> {
        let i = i.clone();
        self.write(move |c| {
            c.execute(
                &format!(
                    "INSERT INTO code_issues ({ISSUE}, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
                     ON CONFLICT (repo, number) DO UPDATE SET title = excluded.title, \
                     event = excluded.event, seen = excluded.seen, labeler = excluded.labeler, \
                     state = excluded.state, session_id = excluded.session_id, \
                     started_at = excluded.started_at, \
                     updated_at = CASE WHEN code_issues.state = excluded.state \
                     AND code_issues.event = excluded.event \
                     THEN code_issues.updated_at ELSE excluded.updated_at END"
                ),
                params![
                    i.repo,
                    i.number as i64,
                    i.title,
                    i.event as i64,
                    i.seen,
                    i.labeler,
                    i.state.as_str(),
                    i.session_id,
                    i.started_at,
                    now_ms()
                ],
            )?;
            Ok(())
        })
        .await
    }
}
