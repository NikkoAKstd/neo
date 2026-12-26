//! Le verrou du serveur actif (haute disponibilité). Ne tourne que si `NEO_TEST_POSTGRES_URL` désigne un serveur.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_store::ha::Leadership;
use tokio::task::JoinHandle;

/// Un standby, une fois qu'il est dans la file.
async fn standby(url: &str) -> JoinHandle<Leadership> {
    let queued = Arc::new(AtomicBool::new(false));
    let (u, q) = (url.to_owned(), queued.clone());
    let task = tokio::spawn(async move {
        Leadership::acquire(&u, |_| q.store(true, Ordering::SeqCst))
            .await
            .unwrap()
    });
    while !queued.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // La demande du verrou part juste après.
    tokio::time::sleep(Duration::from_millis(300)).await;
    task
}

#[tokio::test(flavor = "multi_thread")]
async fn the_standby_that_waited_longest_takes_over_at_once() {
    let Ok(url) = std::env::var("NEO_TEST_POSTGRES_URL") else {
        return;
    };
    let active = Leadership::acquire(&url, |_| {}).await.unwrap();
    let first = standby(&url).await;
    let second = standby(&url).await;
    assert!(!first.is_finished() && !second.is_finished());

    let start = Instant::now();
    drop(active);
    let new = tokio::time::timeout(Duration::from_secs(5), first)
        .await
        .expect("the first standby takes over")
        .unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    assert!(!second.is_finished(), "only one server is active");

    drop(new);
    tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("then the second")
        .unwrap();
}
