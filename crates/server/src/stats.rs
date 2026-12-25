//! Process statistics (`GET /api/system/stats`), the RSS watchdog and the
//! WebSocket connection gauge. Resource budget: spec section 9.
//!
//! RSS and open file descriptors come from `/proc` and are therefore
//! Linux-only (`None` elsewhere, e.g. on a macOS dev machine).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::header::HeaderMap;
use axum::Json;
use serde_json::{json, Value};

use crate::app::AppState;
use crate::routes_auth::{authenticate, ApiError};

/// Default resident-memory limit above which new turns are refused: 300 MiB
/// (the VPS has 1 GB; spec section 9).
pub const DEFAULT_RSS_LIMIT_BYTES: u64 = 300 * 1024 * 1024;
/// How long an RSS reading is reused by the watchdog.
pub const WATCHDOG_CACHE_TTL: Duration = Duration::from_secs(1);
/// Message of the refusal answered while the watchdog is tripped.
pub const OVERLOADED_MESSAGE: &str = "server overloaded";

/// Page size used when `sysconf` cannot tell (every Linux target we ship
/// to uses 4 KiB pages).
const FALLBACK_PAGE_SIZE: u64 = 4096;

/// Resident set size from the content of `/proc/self/statm` (second field,
/// in pages).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_statm(text: &str, page_size: u64) -> Option<u64> {
    let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    pages.checked_mul(page_size)
}

#[cfg(target_os = "linux")]
fn page_size() -> u64 {
    // SAFETY: `sysconf` has no preconditions; it only reads a system constant.
    let p = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(p)
        .ok()
        .filter(|p| *p > 0)
        .unwrap_or(FALLBACK_PAGE_SIZE)
}

/// Resident memory of this process in bytes: `/proc/self/statm` on Linux,
/// `None` elsewhere.
pub fn rss_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/statm").ok()?;
        parse_statm(&text, page_size())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = FALLBACK_PAGE_SIZE;
        None
    }
}

/// Number of entries of a directory.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn count_entries(dir: &Path) -> Option<u64> {
    let n = std::fs::read_dir(dir).ok()?.filter(|e| e.is_ok()).count();
    Some(n as u64)
}

/// Open file descriptors of this process: entries of `/proc/self/fd` on
/// Linux (minus the descriptor used to list them), `None` elsewhere.
pub fn open_fds() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        count_entries(Path::new("/proc/self/fd")).map(|n| n.saturating_sub(1))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Size of the database file plus its `-wal` file (a missing file counts 0).
pub fn db_bytes(db: &Path) -> u64 {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    size(db) + size(Path::new(&wal))
}

type RssReader = Arc<dyn Fn() -> Option<u64> + Send + Sync>;
/// Source of "now" for the cache age (injectable so tests need no sleeping).
type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct WatchdogInner {
    limit: u64,
    reader: RssReader,
    ttl: Duration,
    clock: Clock,
    /// Last reading and when it was taken.
    cache: Mutex<Option<(Instant, Option<u64>)>>,
}

/// Refuses new turns while the resident memory is above a limit. The
/// reading is cached for [`WATCHDOG_CACHE_TTL`], so checking is cheap.
/// Where the RSS is unavailable it never refuses. Cheap to clone.
#[derive(Clone)]
pub struct Watchdog {
    inner: Arc<WatchdogInner>,
}

impl Watchdog {
    /// Watchdog reading the real RSS ([`rss_bytes`]).
    pub fn new(rss_limit_bytes: u64) -> Watchdog {
        Watchdog::with_reader(rss_limit_bytes, Arc::new(rss_bytes))
    }

    /// Test seam: any RSS reader, with the standard 1 s cache.
    pub fn with_reader(rss_limit_bytes: u64, reader: RssReader) -> Watchdog {
        Watchdog::with_reader_ttl(rss_limit_bytes, reader, WATCHDOG_CACHE_TTL)
    }

    /// Test seam: reader and cache duration.
    pub fn with_reader_ttl(rss_limit_bytes: u64, reader: RssReader, ttl: Duration) -> Watchdog {
        Watchdog::with_reader_ttl_clock(rss_limit_bytes, reader, ttl, Arc::new(Instant::now))
    }

    /// Test seam: reader, cache duration and clock.
    pub(crate) fn with_reader_ttl_clock(
        rss_limit_bytes: u64,
        reader: RssReader,
        ttl: Duration,
        clock: Clock,
    ) -> Watchdog {
        Watchdog {
            inner: Arc::new(WatchdogInner {
                limit: rss_limit_bytes,
                reader,
                ttl,
                clock,
                cache: Mutex::new(None),
            }),
        }
    }

    fn reading(&self) -> Option<u64> {
        let w = &self.inner;
        let mut cache = w.cache.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, v)) = *cache {
            let now = (w.clock)();
            if now.saturating_duration_since(at) < w.ttl {
                return v;
            }
        }
        let v = (w.reader)();
        *cache = Some(((w.clock)(), v));
        v
    }

    /// Whether the resident memory is above the limit (`false` when unknown).
    pub fn over_limit(&self) -> bool {
        self.reading().is_some_and(|rss| rss > self.inner.limit)
    }
}

/// Gauge of open WebSocket connections.
#[derive(Clone, Default)]
pub struct ConnGauge {
    n: Arc<AtomicUsize>,
}

/// Decrements the gauge when dropped.
#[must_use = "the connection counts while the guard lives"]
pub struct ConnGuard {
    n: Arc<AtomicUsize>,
}

impl ConnGauge {
    pub fn enter(&self) -> ConnGuard {
        self.n.fetch_add(1, Ordering::SeqCst);
        ConnGuard { n: self.n.clone() }
    }

    pub fn count(&self) -> usize {
        self.n.load(Ordering::SeqCst)
    }
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.n.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `GET /api/system/stats` (Bearer access token required). Only counters:
/// nothing here can carry a secret.
pub async fn system_stats(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    authenticate(&app, &headers).await?;
    let db = app.db_path.clone();
    let (rss, fds, mut db_size) =
        tokio::task::spawn_blocking(move || (rss_bytes(), open_fds(), db_bytes(&db)))
            .await
            .unwrap_or((None, None, 0));
    if let Some(n) = app.store.database_bytes().await.ok().flatten() {
        db_size = n; // PostgreSQL: the size of the database, not of a local file.
    }
    // MCP servers alive (or retiring) and their calls in flight; 0 without MCP.
    let (mcp_live, mcp_in_flight) = app.mcp_service().map(|m| m.stats()).unwrap_or((0, 0));
    Ok(Json(json!({
        "rss_bytes": rss,
        "open_fds": fds,
        "db_bytes": db_size,
        "connections": app.connections.count(),
        "running_turns": app.sessions.registry.running_count(),
        "sessions_in_registry": app.sessions.registry.len(),
        "mcp_live": mcp_live,
        "mcp_in_flight": mcp_in_flight,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    fn statm_is_parsed_in_pages() {
        assert_eq!(
            parse_statm("1000 250 100 5 0 300 0\n", 4096),
            Some(250 * 4096)
        );
        assert_eq!(parse_statm("garbage", 4096), None);
        assert_eq!(parse_statm("1", 4096), None);
        assert_eq!(parse_statm("1 18446744073709551615", 4096), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rss_bytes_is_some_on_linux() {
        let rss = rss_bytes().expect("/proc/self/statm");
        assert!(rss > 0);
        assert!(open_fds().expect("/proc/self/fd") > 0);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn rss_and_fds_are_none_elsewhere() {
        assert_eq!(rss_bytes(), None);
        assert_eq!(open_fds(), None);
    }

    #[test]
    fn entries_are_counted() {
        let d = tempfile::tempdir().unwrap();
        for n in ["a", "b", "c"] {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        assert_eq!(count_entries(d.path()), Some(3));
        assert_eq!(count_entries(&d.path().join("missing")), None);
    }

    #[test]
    fn db_bytes_adds_the_wal_file() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("x.db");
        assert_eq!(db_bytes(&db), 0);
        std::fs::write(&db, [0u8; 100]).unwrap();
        std::fs::write(d.path().join("x.db-wal"), [0u8; 20]).unwrap();
        assert_eq!(db_bytes(&db), 120);
    }

    #[test]
    fn watchdog_reading_is_cached_for_one_second() {
        let reads = Arc::new(AtomicU64::new(0));
        let r = reads.clone();
        let reader: RssReader = Arc::new(move || {
            r.fetch_add(1, Ordering::SeqCst);
            Some(500)
        });
        // Fake clock: no real sleeping.
        let base = Instant::now();
        let offset_ms = Arc::new(AtomicU64::new(0));
        let o = offset_ms.clone();
        let clock: Clock = Arc::new(move || base + Duration::from_millis(o.load(Ordering::SeqCst)));
        let wd = Watchdog::with_reader_ttl_clock(100, reader, WATCHDOG_CACHE_TTL, clock);
        for _ in 0..50 {
            assert!(wd.over_limit());
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        offset_ms.store(999, Ordering::SeqCst);
        assert!(wd.over_limit());
        assert_eq!(reads.load(Ordering::SeqCst), 1, "still cached at 999 ms");
        offset_ms.store(1000, Ordering::SeqCst);
        assert!(wd.over_limit());
        assert_eq!(reads.load(Ordering::SeqCst), 2, "expired at 1 s");
    }

    #[test]
    fn watchdog_never_refuses_without_a_reading() {
        let wd = Watchdog::with_reader(0, Arc::new(|| None));
        assert!(!wd.over_limit());
    }
}
