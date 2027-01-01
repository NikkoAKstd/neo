//! neo-store: SQLite persistence (WAL, small pool, embedded migrations).
//!
//! All `Store` methods are `async` and run their blocking SQLite work on
//! `spawn_blocking`. A pool of 2 connections serves reads; writes are
//! serialized by a single write lock so only one connection writes at a time.

mod agent_runs;
mod fold;
pub use agent_runs::{NewRun, RunRecord, RunStatus, StepRecord, StepStatus};
pub mod api_config;
mod api_keys;
mod approval_rules;
mod artifact_live;
mod auth;
pub mod budget_config;
mod chat;
pub mod chat_config;
mod code;
pub mod code_config;
mod code_issues;
mod code_reviews;
mod compaction;
mod copy_pg;
mod semantic;
pub mod semantic_config;
pub use copy_pg::CopyReport;
pub mod artifacts;
pub mod config;
pub mod config_edit;
pub mod config_web;
mod cron;
mod cron_hooks;
mod cron_options;
pub mod data_levels;
pub mod default_provider;
pub mod deployment_config;
mod extensions;
mod failures;
mod fan_out_runs;
pub use failures::{failures, on_failure};
mod feed;
pub mod folder;
mod governance;
pub mod ha;
pub mod hooks_config;
pub mod http_tools;
mod inspect;
pub mod interface_config;
mod uploads;
pub use inspect::{database_in_use, inspect_database, leave_out_index, DatabaseReport};
mod interviews;
mod kanban;
pub mod legacy;
mod maintenance;
mod migrations;
mod oracle;
pub mod plugins_config;
pub mod profile;
pub mod profile_policy;
pub mod profiles;
mod projects;
mod ratings;
mod repo;
pub mod rooms;
pub mod rooms_config;
mod scim;
mod search;
pub mod secrets;
pub mod secrets_folder;
pub mod service_config;
mod sessions;
mod settings;
pub mod shared_workspaces;
mod shares;
mod skill_lifecycle;
pub mod skills_config;
pub use skill_lifecycle::{SkillEvent, SkillRecord};
mod skills_state;
pub mod sql;
pub use sql::pg::check_identity as check_database_identity;
mod subagent_tasks;
mod todos;
mod workflow_runs;
pub use workflow_runs::WorkflowRow;
mod trace_segments;
pub use trace_segments::SegmentRow;
mod trace_spans;
pub use trace_spans::{SpanRow, TraceSummary};
mod upstream_import;
mod usage;

pub use api_keys::{ApiKey, NewApiKey, MAX_API_KEYS};
pub use approval_rules::{ApprovalHabit, ApprovalRule, MAX_APPROVAL_RULES};
pub use artifact_live::ArtifactLive;
pub use artifacts::{
    is_media_kind, valid_artifact_id, valid_folder_id, Artifact, ArtifactFolder, ArtifactPlacement,
    ArtifactQuery, ArtifactVersion, ArtifactVersionInfo, NewArtifact, WriteOpts, ARTIFACT_KINDS,
    ARTIFACT_MEDIA_KINDS, COALESCE_WINDOW_MS, EDITABLE_BY, MAX_ARTIFACT_BYTES,
    MAX_ARTIFACT_FOLDERS, MAX_PREVIEW_B64, NONE_FILTER,
};
pub use auth::{NewToken, RotatedTokens, Rotation, TokenKind, TokenRecord};
pub use chat::{ChatAccount, ChatLink, ChatThread, MAX_CHAT_LINKS};
pub use code::{
    CodeEnvironment, CodeSession, CodeState, CodeWatch, WatchState, MAX_ENVIRONMENTS,
    MAX_SETUP_BYTES,
};
pub use code_issues::{CodeIssue, IssueState, IssueWatch, MAX_ISSUE_WATCHES};
pub use code_reviews::{CodeReview, ReviewComment};
pub use compaction::{
    search_expr, search_terms, search_words, ArchivedMessage, ChatView, Clause, SearchHit,
    SearchPage, SearchQuery, ARCHIVE_MAX_BYTES, MAX_SEARCH_LIMIT, MAX_SEARCH_OFFSET,
    MAX_SEARCH_WORDS,
};
pub use cron::{
    CronInboxItem, CronJob, CronJobPatch, CronJobState, CronRun, CronRunState, CronView, JobOrigin,
    NewCronJob, MAX_CRON_LIST_LIMIT, RESULTS_OWNER, RESULTS_TEAM,
};
pub use extensions::{
    effective_enabled, effective_scoped, ExtKind, ScopedOverrides, MAX_EXTENSION_STATES,
};
pub use fan_out_runs::{FanOutAgentRow, FanOutRow};
pub use feed::{FeedEntry, FEED_KEEP};
pub use governance::{
    AuditCheck, AuditEntry, AuditQuery, Expiry, Holdings, NewAudit, UserRow, Work, AUDIT_GENESIS,
};
pub use interviews::Interview;
pub use kanban::{
    clean_labels, valid_slug as kanban_valid_slug, FailureVerdict, KanbanAttachment, KanbanBoard,
    KanbanBoardPatch, KanbanClaim, KanbanComment, KanbanDetail, KanbanDiagInput, KanbanEvent,
    KanbanMeta, KanbanRun, KanbanSettings, KanbanStats, KanbanTask, KanbanTaskEdit, NewKanbanBoard,
    NewKanbanChild, NewKanbanTask, StatusChange, DEFAULT_BOARD as KANBAN_DEFAULT_BOARD,
    STATUSES as KANBAN_STATUSES,
};
pub use oracle::{NewOracleWork, OracleSessionRow, OracleWork, MAX_ORACLE_REPORT, ORACLE_SOURCE};
pub use ratings::{Rating, RatingRow, RatingTotal, RATING_REASONS};
pub use scim::{
    new_scim_id, GroupMembersChange, ScimGroup, ScimUser, ScimUserFields, MAX_SCIM_GROUPS,
    MAX_SCIM_MEMBERS,
};
pub use search::{search_text, ArtifactHit, TaskHit};
pub use semantic::{SemanticDoc, SemanticFolder, SemanticTotals};
pub use upstream_import::{
    read_upstream_sessions, UpstreamSession, MAX_UPSTREAM_MESSAGES, MAX_UPSTREAM_SESSIONS,
};
/// Statuts d'une tâche (`KANBAN_STATUSES`), en tranche.
pub fn kanban_statuses() -> &'static [&'static str] {
    &KANBAN_STATUSES
}
pub use cron_hooks::{CronHook, HookAccept, HookDelivery};
pub use cron_options::{CronOptions, MAX_OPTION_ITEMS};
pub use migrations::{latest_version, MIGRATIONS};
pub use projects::{
    folder_contains, NewProject, Project, ProjectPatch, ProjectView, MAX_PROJECT_FOLDERS,
    MAX_PROJECT_SHARES, SHARE_ALL,
};
pub use sessions::{
    ArchivedFilter, ImportedMessage, MessageOrder, MessagePage, MessageRecord, NewMessage,
    NewSession, Role, SessionId, SessionOrder, SessionPage, SessionPatch, SessionQuery,
    SessionRecord, SessionSummary, SourceFilter, MAX_MESSAGE_BYTES, MAX_PAGE_LIMIT,
    MAX_TITLE_BYTES, PAGE_BYTE_BUDGET, PREVIEW_CHARS,
};
pub use settings::{deep_merge, MAX_SETTINGS_BYTES};
pub use shares::Share;
pub use skills_state::{
    CuratorRun, NewSkillProposal, SkillProposal, SkillUsageTotals, MAX_PROPOSALS_KEPT,
    MAX_USAGE_ROWS,
};
pub use subagent_tasks::{SubagentTaskRow, MAX_SUBAGENT_TASKS};
pub use todos::TodoList;
pub use usage::{ledger_usd, MonthUsage, SessionUsage, Spent, UsageCounts, UsageGroup};

use crate::sql::Connection;
use std::future::Future;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Number of pooled connections.
const POOL_SIZE: usize = 2;
/// Number of pooled connections to PostgreSQL (reads run in parallel there).
const PG_POOL_SIZE: usize = 4;
/// Page cache per connection: negative = KiB, so ~8 MiB.
const CACHE_SIZE_KIB: i64 = -8192;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("content too large: {size} bytes (max {max})")]
    TooLarge { size: usize, max: usize },
    #[error("invalid content: {0}")]
    InvalidContent(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("database schema version {found} is newer than supported version {supported}")]
    FromTheFuture { found: u32, supported: u32 },
    #[error(
        "the database must be upgraded and could not be copied first into {}: {why}. Nothing was \
         changed. Make room, or back it up yourself and start once with NEO_SKIP_UPGRADE_COPY=1",
        dir.display()
    )]
    UpgradeCopy { dir: PathBuf, why: String },
    #[error("corrupt data: {0}")]
    Corrupt(String),
    #[error("sqlite: {0}")]
    Sqlite(#[from] crate::sql::Error),
    #[error("connection pool: {0}")]
    Pool(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;

struct Connections {
    conns: Vec<Mutex<Connection>>,
    /// Held for the whole duration of a write; serializes writers.
    write: Mutex<()>,
}

neo_core::veiled! {
    /// Almost everything holds a store: what it is made of stays out of the proofs of `Send`.
    struct Inner(Connections);
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

/// `create_dir_all` that gives the directories it creates mode 0700 on unix
/// (the process umask can only narrow it). Existing directories are left as
/// they are.
pub fn create_private_dir_all(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(path)
}

/// Creates `path` empty with mode 0600 (unix) if it does not exist yet; an
/// existing file is left untouched (no truncation, no chmod). An empty file
/// is a valid, empty SQLite database.
fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path).map(drop)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A poisoned lock only means another thread panicked; the SQLite
    // connection itself is still consistent (transactions roll back).
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn configure(conn: &rusqlite::Connection) -> Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    // journal_mode returns a row, so it must be read back.
    let mode: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(StoreError::Pool(format!("could not enable WAL: {mode}")));
    }
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "cache_size", CACHE_SIZE_KIB)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    fold::register(conn)?;
    Ok(())
}

impl Store {
    /// Opens (creating if needed) the database, applies pragmas on every
    /// pooled connection and runs pending migrations.
    ///
    /// Permissions (unix): missing parent directories are created with mode
    /// 0700 and a missing database file with mode 0600, so outside systemd
    /// (whose unit sets its own umask) the data is not world-readable. SQLite
    /// derives the `-wal`/`-shm` permissions from the main file. Directories
    /// and files that already exist are NEVER chmod-ed: tightening an
    /// operator's existing layout silently would be surprising.
    pub fn open(path: &Path) -> Result<Store> {
        // Tests only: every store opened by the test suite goes to its own schema of this
        // PostgreSQL database, so the same tests check both backends.
        if let Ok(url) = std::env::var("NEO_TEST_POSTGRES_URL") {
            return Store::open_postgres_in(&url, Some(&test_schema(path)));
        }
        Store::open_sqlite(path)
    }

    /// [`Store::open`], always SQLite (even when the tests run on PostgreSQL).
    pub fn open_sqlite(path: &Path) -> Result<Store> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            create_private_dir_all(parent)?;
        }
        create_private_file(path)?;
        let lite = |p: &Path| -> Result<Connection> {
            let c = rusqlite::Connection::open(p)?;
            configure(&c)?;
            Ok(Connection::Lite(c))
        };
        let mut first = lite(path)?;
        migrations::copy_before_upgrade(&first, path)?;
        migrations::migrate(&mut first)?;
        let mut conns = vec![Mutex::new(first)];
        for _ in 1..POOL_SIZE {
            conns.push(Mutex::new(lite(path)?));
        }
        Ok(Store::from_conns(conns))
    }

    fn from_conns(conns: Vec<Mutex<Connection>>) -> Store {
        Store {
            inner: Arc::new(Inner::veil(Connections {
                conns,
                write: Mutex::new(()),
            })),
        }
    }

    /// Opens the PostgreSQL database at `url` (`postgres://user:pass@host/db?sslmode=require`),
    /// creating or upgrading its schema. Several servers may share it, but only one at a time may
    /// use it: the leader, see [`ha::Leadership`].
    pub fn open_postgres(url: &str) -> Result<Store> {
        Store::open_postgres_in(url, None)
    }

    /// Like [`Store::open_postgres`], in schema `schema` (created if missing): tests give each
    /// store its own.
    #[doc(hidden)]
    pub fn open_postgres_in(url: &str, schema: Option<&str>) -> Result<Store> {
        let mut target = sql::pg::PgTarget::parse(url).map_err(StoreError::Pool)?;
        if let Some(s) = schema {
            target.set_schema(s).map_err(StoreError::Pool)?;
        }
        let rt = sql::pg::PgRuntime::new()?;
        let open = || -> Result<Connection> {
            Ok(Connection::Pg(
                sql::pg::PgConn::open(&target, rt.clone()).map_err(StoreError::Pool)?,
            ))
        };
        let mut first = open()?;
        migrations::migrate(&mut first)?;
        let mut conns = vec![Mutex::new(first)];
        for _ in 1..PG_POOL_SIZE {
            conns.push(Mutex::new(open()?));
        }
        Ok(Store::from_conns(conns))
    }

    /// Runs one statement directly, outside the async API (tests that reach into the database).
    #[doc(hidden)]
    pub fn exec_for_tests(&self, sql: &str, params: &[&dyn sql::ToSql]) -> Result<usize> {
        let _w = lock(&self.inner.write);
        Ok(checkout(&self.inner).execute(sql, params)?)
    }

    /// Reads one integer directly, outside the async API (tests).
    #[doc(hidden)]
    pub fn query_i64_for_tests(&self, sql: &str, params: &[&dyn sql::ToSql]) -> Result<i64> {
        Ok(checkout(&self.inner).query_row(sql, params, |r| r.get(0))?)
    }

    /// Opens the database `config` names: PostgreSQL if `database.url_env` is set, else SQLite
    /// (`neo.db` in the data directory). `home` is where `.env` is read.
    pub fn open_configured(config: &config::Config, home: &Path, db_file: &str) -> Result<Store> {
        match config
            .database
            .postgres_url(home)
            .map_err(|e| StoreError::Pool(e.to_string()))?
        {
            Some(url) => Store::open_postgres(&url),
            None => Store::open(&config.data_dir.join(db_file)),
        }
    }

    /// Is the database PostgreSQL?
    pub fn is_postgres(&self) -> bool {
        lock(&self.inner.conns[0]).is_postgres()
    }

    /// Runs `f` on a pooled connection inside `spawn_blocking`.
    ///
    /// Not an `async fn`: `track_caller` then names the method that asked, for [`on_failure`].
    #[track_caller]
    pub(crate) fn read<T, F>(&self, f: F) -> impl Future<Output = Result<T>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let at = Location::caller();
        let inner = self.inner.clone();
        async move {
            let r = run_blocking(move || {
                let mut guard = checkout(&inner);
                f(&mut guard)
            })
            .await;
            failures::observed(at, r)
        }
    }

    /// Like [`Store::read`] but holding the single write lock.
    #[track_caller]
    pub(crate) fn write<T, F>(&self, f: F) -> impl Future<Output = Result<T>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let at = Location::caller();
        let inner = self.inner.clone();
        async move {
            let r = run_blocking(move || {
                let _w = lock(&inner.write);
                let mut guard = checkout(&inner);
                f(&mut guard)
            })
            .await;
            failures::observed(at, r)
        }
    }

    /// Reads a PRAGMA on every pooled connection (diagnostics and tests).
    #[doc(hidden)]
    pub async fn pragma_all(&self, name: &str) -> Result<Vec<String>> {
        let name = name.to_owned();
        let inner = self.inner.clone();
        run_blocking(move || {
            inner
                .conns
                .iter()
                .filter(|c| !lock(c).is_postgres())
                .map(|c| {
                    let conn = lock(c);
                    let v: crate::sql::types::Value =
                        conn.pragma_query_value(None, &name, |r| r.get(0))?;
                    Ok(match v {
                        crate::sql::types::Value::Text(s) => s,
                        crate::sql::types::Value::Integer(i) => i.to_string(),
                        other => format!("{other:?}"),
                    })
                })
                .collect()
        })
        .await
    }
}

/// The test schema of a database path: the same path reopens the same schema.
fn test_schema(path: &Path) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, path.to_string_lossy().as_bytes());
    let hex: String = d.as_ref()[..10]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("t{}_{hex}", std::process::id())
}

/// Is the test suite running against PostgreSQL (`NEO_TEST_POSTGRES_URL`)? Tests of SQLite
/// itself (its file, PRAGMAs, migrations of an old file) skip then.
#[doc(hidden)]
pub fn testing_on_postgres() -> bool {
    std::env::var_os("NEO_TEST_POSTGRES_URL").is_some()
}

fn checkout(inner: &Inner) -> MutexGuard<'_, Connection> {
    let free = inner.conns.iter().find_map(|c| c.try_lock().ok());
    // All busy: wait on the first. Waiters are woken as connections free up.
    let mut conn = free.unwrap_or_else(|| lock(&inner.conns[0]));
    conn.reopen_if_closed();
    conn
}

async fn run_blocking<T, F>(f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StoreError::Pool(format!("blocking task failed: {e}")))?
}
