//! Priority classes of the turn limiter (`TurnLimiter::acquire_with`): a
//! waiting interactive turn goes before a waiting cron run, FIFO within a
//! class, and no slot leaks when a waiter goes away.

use std::sync::Arc;

use neo_server::methods::{Priority, TurnLimiter};
use tokio_util::sync::CancellationToken;

use std::sync::Mutex as StdMutex;
use std::time::Duration;

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// Spawns a waiter that records `tag` in `order` once it holds a slot,
/// then keeps the slot until `release` fires.
fn waiter(
    lim: &TurnLimiter,
    prio: Priority,
    tag: &'static str,
    order: &Arc<StdMutex<Vec<&'static str>>>,
    release: &CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let (lim, order, release) = (lim.clone(), order.clone(), release.clone());
    tokio::spawn(async move {
        let p = lim.acquire_with(prio, &CancellationToken::new()).await;
        order.lock().unwrap().push(tag);
        release.cancelled().await;
        drop(p);
    })
}

#[tokio::test(start_paused = true)]
async fn a_waiting_interactive_turn_goes_before_a_waiting_background_one() {
    let lim = TurnLimiter::new(1);
    let held = lim.acquire(&CancellationToken::new()).await.unwrap();
    let order = Arc::new(StdMutex::new(Vec::new()));
    let r1 = CancellationToken::new();
    let r2 = CancellationToken::new();
    let r3 = CancellationToken::new();
    // The background waiter queues FIRST.
    let b = waiter(&lim, Priority::Background, "cron", &order, &r1);
    settle().await;
    let i1 = waiter(&lim, Priority::Interactive, "chat1", &order, &r2);
    settle().await;
    let i2 = waiter(&lim, Priority::Interactive, "chat2", &order, &r3);
    settle().await;
    assert!(order.lock().unwrap().is_empty());
    drop(held);
    settle().await;
    assert_eq!(*order.lock().unwrap(), ["chat1"]);
    r2.cancel();
    settle().await;
    assert_eq!(
        *order.lock().unwrap(),
        ["chat1", "chat2"],
        "FIFO in a class"
    );
    r3.cancel();
    settle().await;
    assert_eq!(*order.lock().unwrap(), ["chat1", "chat2", "cron"]);
    r1.cancel();
    for h in [b, i1, i2] {
        h.await.unwrap();
    }
    assert_eq!(lim.available(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancelled_or_dropped_waiters_leak_no_slot() {
    let lim = TurnLimiter::new(1);
    let held = lim.acquire(&CancellationToken::new()).await.unwrap();
    let cancel = CancellationToken::new();
    let (l, c) = (lim.clone(), cancel.clone());
    let w = tokio::spawn(async move { l.acquire_with(Priority::Background, &c).await.is_none() });
    // A waiter whose future is dropped (task aborted).
    let l2 = lim.clone();
    let gone = tokio::spawn(async move {
        let _p = l2.acquire(&CancellationToken::new()).await;
        tokio::time::sleep(Duration::from_secs(3600)).await;
    });
    settle().await;
    cancel.cancel();
    assert!(w.await.unwrap());
    gone.abort();
    let _ = gone.await;
    drop(held);
    settle().await;
    assert_eq!(lim.available(), 1);
    let p = lim
        .acquire_with(Priority::Background, &CancellationToken::new())
        .await;
    assert!(p.is_some());
    assert_eq!(lim.available(), 0);
    drop(p);
    assert_eq!(lim.available(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_free_slot_is_taken_at_once_by_either_class() {
    let lim = TurnLimiter::new(2);
    let a = lim
        .acquire_with(Priority::Background, &CancellationToken::new())
        .await;
    let b = lim.acquire(&CancellationToken::new()).await;
    assert!(a.is_some() && b.is_some());
    assert_eq!(lim.available(), 0);
    drop((a, b));
    assert_eq!(lim.available(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_turn_whose_card_was_answered_goes_before_everyone() {
    let lim = TurnLimiter::new(1);
    let held = lim.acquire(&CancellationToken::new()).await.unwrap();
    let order = Arc::new(StdMutex::new(Vec::new()));
    let mut waiters = Vec::new();
    for (class, name) in [
        (Priority::Background, "cron"),
        (Priority::Interactive, "chat"),
        (Priority::Resumed, "answered"),
    ] {
        let release = CancellationToken::new();
        waiters.push((waiter(&lim, class, name, &order, &release), release));
        settle().await;
    }
    drop(held);
    settle().await;
    assert_eq!(*order.lock().unwrap(), ["answered"]);
    for (h, release) in waiters.into_iter().rev() {
        release.cancel();
        h.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), ["answered", "chat", "cron"]);
    assert_eq!(lim.available(), 1);
}
