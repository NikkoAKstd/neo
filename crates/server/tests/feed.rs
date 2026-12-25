//! Journal de notifications : les événements du serveur sont listés par `/api/feed`, bornés et marqués lus.

mod support;

use axum::body::Body;
use axum::http::{header, Request};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn api(srv: &Srv, method: &str, uri: &str) -> Value {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn events_are_listed_newest_first_filtered_and_marked_seen() {
    let srv = start(vec![]).await;
    let s = &srv.state.store;
    s.feed_add(
        "cron.run_finished",
        "ok",
        "Tâche planifiée terminée : j1",
        &json!({"job_id": "j1"}),
    )
    .await
    .unwrap();
    s.feed_add(
        "kanban.task_done",
        "",
        "Tâche Kanban terminée : t1",
        &json!({"task_id": "t1"}),
    )
    .await
    .unwrap();
    let all = api(&srv, "GET", "/api/feed").await;
    let e = all["entries"].as_array().unwrap();
    assert_eq!(e.len(), 2);
    assert_eq!(e[0]["event"], "kanban.task_done");
    assert_eq!(all["unseen"], 2);
    let only = api(&srv, "GET", "/api/feed?event=cron.run_finished").await;
    assert_eq!(only["entries"].as_array().unwrap().len(), 1);
    let older = api(&srv, "GET", &format!("/api/feed?before={}", e[0]["id"])).await;
    assert_eq!(older["entries"].as_array().unwrap().len(), 1);
    api(&srv, "POST", "/api/feed/seen").await;
    assert_eq!(api(&srv, "GET", "/api/feed").await["unseen"], 0);
}

#[tokio::test]
async fn the_feed_keeps_only_the_latest_entries() {
    let srv = start(vec![]).await;
    for i in 0..(neo_store::FEED_KEEP + 5) {
        srv.state
            .store
            .feed_add("turn.failed", "", &format!("t{i}"), &json!({}))
            .await
            .unwrap();
    }
    let n = srv
        .state
        .store
        .feed_list(200, None, None)
        .await
        .unwrap()
        .len();
    assert_eq!(n, 200);
    let oldest = srv.state.store.feed_list(1, Some(6), None).await.unwrap();
    assert!(oldest.is_empty(), "the 5 oldest were pruned");
}
