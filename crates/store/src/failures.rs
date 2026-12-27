//! The failures of the database, seen in one place.
//!
//! Many writes have no one to report to (a usage counter, a feed line, a state cleared after the
//! fact) and their callers drop the error. [`Store`](crate::Store) counts each failure and hands it
//! to the observer the program sets, so that a full disk or a damaged file never goes unseen.

use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use crate::{Result, StoreError};

type Observer = Box<dyn Fn(&'static Location<'static>, &StoreError) + Send + Sync>;

static OBSERVER: OnceLock<Observer> = OnceLock::new();
static FAILURES: AtomicU64 = AtomicU64::new(0);

/// Calls `f` for every failure of the database, with the store method it happened in. Set once, at
/// startup; a second observer is ignored.
pub fn on_failure(f: impl Fn(&'static Location<'static>, &StoreError) + Send + Sync + 'static) {
    let _ = OBSERVER.set(Box::new(f));
}

/// How many operations of the database have failed since the program started.
pub fn failures() -> u64 {
    FAILURES.load(Ordering::Relaxed)
}

/// The database itself failed; a refusal (conflict, not found, too large) is an answer.
fn is_failure(e: &StoreError) -> bool {
    use crate::sql::Error;
    match e {
        StoreError::Sqlite(Error::QueryReturnedNoRows) => false,
        StoreError::Sqlite(_)
        | StoreError::Pool(_)
        | StoreError::Io(_)
        | StoreError::Corrupt(_) => true,
        _ => false,
    }
}

pub(crate) fn observed<T>(at: &'static Location<'static>, r: Result<T>) -> Result<T> {
    if let Some(e) = r.as_ref().err().filter(|e| is_failure(e)) {
        FAILURES.fetch_add(1, Ordering::Relaxed);
        if let Some(f) = OBSERVER.get() {
            f(at, e);
        }
    }
    r
}
