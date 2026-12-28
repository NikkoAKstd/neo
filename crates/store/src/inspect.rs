//! What a SQLite database file holds, read without changing it: before a backup is trusted, before a
//! restored database takes the place of another one.

use std::path::Path;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::{Result, StoreError};

/// Lines kept of each kind of problem.
const LINES: usize = 20;

/// See [`inspect_database`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DatabaseReport {
    /// Version of its schema (0: not a database of neo).
    pub schema: u32,
    pub sessions: u64,
    pub messages: u64,
    /// What `PRAGMA integrity_check` found; empty when the file is sound.
    pub problems: Vec<String>,
    /// Rows that name a row which does not exist (`PRAGMA foreign_key_check`), by table.
    pub orphans: Vec<String>,
}

/// Takes the index of the search by meaning out of a copy of the database: it is large, and neo makes it again. Gives
/// the documents it held.
pub fn leave_out_index(copy: &Path) -> Result<u64> {
    let conn = Connection::open(copy)?;
    let n = conn.execute("DELETE FROM semantic_docs", [])?;
    if n > 0 {
        conn.execute_batch("VACUUM")?;
    }
    Ok(n as u64)
}

/// Reads a database file nobody has open: a snapshot, a restored copy. The file is not modified, and no
/// other file is created beside it.
pub fn inspect_database(path: &Path) -> Result<DatabaseReport> {
    let name = path
        .to_str()
        .ok_or_else(|| StoreError::InvalidContent("the database path is not UTF-8".into()))?;
    // `immutable`: without it SQLite wants its -shm file next to a database left in WAL mode.
    let uri = format!(
        "file:{}?immutable=1",
        name.replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23")
    );
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    let lines = |sql: &str, column: usize| -> rusqlite::Result<Vec<String>> {
        let mut q = conn.prepare(sql)?;
        let rows = q.query_map([], |r| r.get::<_, String>(column))?;
        rows.collect()
    };
    let mut report = DatabaseReport {
        schema: conn.pragma_query_value(None, "user_version", |r| r.get(0))?,
        ..DatabaseReport::default()
    };
    report.problems = lines(&format!("PRAGMA integrity_check({LINES})"), 0)?;
    report.problems.retain(|l| l != "ok");
    if !report.problems.is_empty() {
        // The counts of a damaged file mean nothing, and reading them may fail.
        return Ok(report);
    }
    report.orphans = lines(
        &format!(
            "SELECT \"table\" || ': ' || COUNT(*) || ' without ' || parent \
             FROM pragma_foreign_key_check GROUP BY \"table\", parent LIMIT {LINES}"
        ),
        0,
    )?;
    if report.schema > 0 {
        let count = |table: &str| -> rusqlite::Result<i64> {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        };
        report.sessions = count("sessions")?.unsigned_abs();
        report.messages = count("messages")?.unsigned_abs();
    }
    Ok(report)
}

/// Whether another process has this database open. Nothing of it is written, not even its header. A database that
/// cannot be read is not in use.
pub fn database_in_use(path: &Path) -> bool {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let waiting = Path::new(&wal).exists();
    let alone = || -> rusqlite::Result<bool> {
        let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // Closing copies what waits in the WAL into the file, and removes the WAL: only one that this opening
        // created may go.
        c.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, waiting)?;
        // Reading a WAL database in this mode needs to be alone on it.
        c.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        c.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(true))
    };
    match alone() {
        Ok(alone) => !alone,
        Err(rusqlite::Error::SqliteFailure(e, _)) => {
            matches!(e.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
        }
        Err(_) => false,
    }
}
