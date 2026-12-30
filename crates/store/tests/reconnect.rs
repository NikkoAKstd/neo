//! The connections PostgreSQL closed are opened again, unless another server may be active by now. Only runs when
//! `NEO_TEST_POSTGRES_URL` names a server.

use std::time::Duration;

use neo_store::ha::Leadership;
use neo_store::Store;

const APP: &str = "neo_reconnect_test";

#[tokio::test(flavor = "multi_thread")]
async fn closed_connections_are_opened_again_by_the_active_server_only() {
    let Ok(url) = std::env::var("NEO_TEST_POSTGRES_URL") else {
        return;
    };
    let (admin, conn) = tokio_postgres::connect(&url, tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    let cut = || async {
        let sql = "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE application_name = $1";
        let n: i64 = admin.query_one(sql, &[&APP]).await.unwrap().get(0);
        tokio::time::sleep(Duration::from_millis(300)).await;
        n
    };

    let active = Leadership::acquire(&url, |_| {}).await.unwrap();
    let sep = if url.contains('?') { '&' } else { '?' };
    let named = format!("{url}{sep}application_name={APP}");
    let store = tokio::task::spawn_blocking(move || {
        let schema = format!("reconnect_{}", std::process::id());
        Store::open_postgres_in(&named, Some(&schema)).unwrap()
    })
    .await
    .unwrap();
    let ask = || {
        let s = store.clone();
        async move {
            let one = move || s.query_i64_for_tests("SELECT 1", &[]);
            tokio::task::spawn_blocking(one).await.unwrap()
        }
    };

    assert_eq!(ask().await.unwrap(), 1);
    assert!(cut().await >= 2, "the whole pool was closed");
    // More at once than the pool has connections.
    let all: Vec<_> = (0..8).map(|_| tokio::spawn(ask())).collect();
    for r in all {
        assert_eq!(r.await.unwrap().unwrap(), 1);
    }

    // The lock is lost: another server may write, this one must not come back.
    drop(active);
    cut().await;
    let refused = ask().await.unwrap_err().to_string();
    assert!(refused.contains("closed"), "{refused}");

    let schema = format!("reconnect_{}", std::process::id());
    admin
        .batch_execute(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
