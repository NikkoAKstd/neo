//! Full backups: the archive (`create`), its format (`tar`), and the scheduled copies sent away
//! from the server (`run`, `storage`, `crypto`).

mod create;
pub mod crypto;
mod run;
mod storage;
mod tar;

pub use create::*;
pub use run::*;
pub use storage::{Object, Storage};
pub use tar::{truncated, Contents, DatabaseCard, Entry, Manifest};

/// Why a backup or a restore cannot be done, said to a person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

pub type Result<T> = std::result::Result<T, Error>;

fn err<E: std::fmt::Display>(e: E) -> Error {
    Error(e.to_string())
}

/// How a line of a check is to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

/// Where the lines of a check go, as they come.
pub type Say<'a> = dyn FnMut(Level, &str) + Send + 'a;

/// `YYYY-MM-DD HH:MM`, UTC.
pub fn fmt_ms_utc(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
