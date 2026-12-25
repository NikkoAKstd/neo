//! Tokio runtime sized for the target VPS (2 vCPU, 1 GB RAM).

/// Async worker threads: one per vCPU.
pub const WORKER_THREADS: usize = 2;
/// Upper bound of the blocking pool (SQLite calls run there). Tokio's default
/// is 512 threads, each with its own stack: far too many for 1 GB of RAM.
/// The store has a small connection pool, so a few threads are plenty.
pub const MAX_BLOCKING_THREADS: usize = 8;

/// Builds a multi-thread runtime with the given sizes.
pub fn build_runtime_with(
    worker_threads: usize,
    max_blocking_threads: usize,
) -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .max_blocking_threads(max_blocking_threads)
        .enable_all()
        .thread_name("neo-rt")
        .build()
}

/// The production runtime: [`WORKER_THREADS`] workers and a blocking pool
/// capped at [`MAX_BLOCKING_THREADS`].
pub fn build_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    build_runtime_with(WORKER_THREADS, MAX_BLOCKING_THREADS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn runtime_has_two_workers_and_bounded_blocking_pool() {
        assert_eq!(WORKER_THREADS, 2);
        assert_eq!(MAX_BLOCKING_THREADS, 8);
        let rt = build_runtime().unwrap();
        assert_eq!(rt.handle().metrics().num_workers(), 2);

        // The blocking pool really is capped: 24 blocking jobs never run more
        // than MAX_BLOCKING_THREADS at once (and do reach that many).
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        rt.block_on(async {
            let mut jobs = Vec::new();
            for _ in 0..24 {
                let (running, peak) = (running.clone(), peak.clone());
                jobs.push(tokio::task::spawn_blocking(move || {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(80));
                    running.fetch_sub(1, Ordering::SeqCst);
                }));
            }
            for j in jobs {
                j.await.unwrap();
            }
        });
        assert_eq!(peak.load(Ordering::SeqCst), MAX_BLOCKING_THREADS);
    }
}
