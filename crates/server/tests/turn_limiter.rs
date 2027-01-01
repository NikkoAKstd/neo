//! People take turns on the answer slots.

use neo_server::methods::{Priority, TurnLimiter, TurnPermit};
use tokio_util::sync::CancellationToken;

/// Puts `who` in the queue and says in `served` when its slot came.
async fn queue(
    lim: &TurnLimiter,
    priority: Priority,
    who: &'static str,
    served: &tokio::sync::mpsc::UnboundedSender<(&'static str, TurnPermit)>,
) {
    let (lim, served) = (lim.clone(), served.clone());
    tokio::spawn(async move {
        let go = CancellationToken::new();
        let permit = lim.acquire_for(priority, who, &go).await.unwrap();
        served.send((who, permit)).ok();
    });
    tokio::task::yield_now().await;
}

#[tokio::test]
async fn one_who_sends_twenty_messages_does_not_make_the_other_wait_for_them() {
    let (lim, go) = (TurnLimiter::new(2), CancellationToken::new());
    let (tx, mut served) = tokio::sync::mpsc::unbounded_channel();
    let first = lim.acquire_for(Priority::Interactive, "a", &go).await;
    let second = lim.acquire_for(Priority::Interactive, "a", &go).await;
    for _ in 0..18 {
        queue(&lim, Priority::Interactive, "a", &tx).await;
    }
    queue(&lim, Priority::Interactive, "b", &tx).await;
    drop(first);
    let (who, _b) = served.recv().await.unwrap();
    assert_eq!(who, "b", "the next free slot");
    // Alone again, `a` gets every slot back.
    drop(second);
    assert_eq!(served.recv().await.unwrap().0, "a");
}

#[tokio::test]
async fn the_class_still_comes_before_the_person() {
    let (lim, go) = (TurnLimiter::new(1), CancellationToken::new());
    let (tx, mut served) = tokio::sync::mpsc::unbounded_channel();
    let held = lim.acquire_for(Priority::Interactive, "a", &go).await;
    queue(&lim, Priority::Background, "b", &tx).await;
    queue(&lim, Priority::Interactive, "a", &tx).await;
    drop(held);
    assert_eq!(served.recv().await.unwrap().0, "a");
    assert_eq!(served.recv().await.unwrap().0, "b");
    assert_eq!(lim.available(), 1);
}
