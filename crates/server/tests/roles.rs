//! `auth.readers` / `auth.operators`: what each role may do over REST, and what `/api/auth/me` says.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::Value;
use support::*;
use tower::ServiceExt;

async fn status(srv: &Srv, token: &str, method: &str, uri: &str) -> (StatusCode, Value) {
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = resp.status();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

async fn as_role(readers: &[&str], operators: &[&str]) -> (Srv, String) {
    let (r, o): (Vec<String>, Vec<String>) = (
        readers.iter().map(|s| s.to_string()).collect(),
        operators.iter().map(|s| s.to_string()).collect(),
    );
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], move |c| {
        c.auth.readers = r;
        c.auth.operators = o;
    })
    .await;
    let t = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    (srv, t)
}

#[tokio::test]
async fn an_administrator_by_default() {
    let (srv, t) = as_role(&[], &[]).await;
    let (st, v) = status(&srv, &t, "GET", "/api/auth/me").await;
    assert_eq!((st, v["role"].as_str()), (StatusCode::OK, Some("admin")));
    let (st, _) = status(&srv, &t, "GET", "/api/env").await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn an_operator_cannot_touch_secrets_providers_or_restart() {
    let (srv, t) = as_role(&[], &["*@example.com"]).await;
    let (_, v) = status(&srv, &t, "GET", "/api/auth/me").await;
    assert_eq!(v["role"], "operator");
    for (m, p) in [
        ("GET", "/api/env"),
        ("PUT", "/api/env"),
        ("POST", "/api/provider/save"),
        ("POST", "/api/server/restart"),
        ("POST", "/api/model/declare"),
    ] {
        let (st, _) = status(&srv, &t, m, p).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{m} {p}");
    }
    let (st, _) = status(&srv, &t, "GET", "/api/sessions").await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn a_reader_only_reads_and_the_strictest_role_wins() {
    let (srv, t) = as_role(&[LOGIN], &[LOGIN]).await;
    let (_, v) = status(&srv, &t, "GET", "/api/auth/me").await;
    assert_eq!(v["role"], "reader");
    let (st, _) = status(&srv, &t, "GET", "/api/sessions").await;
    assert_eq!(st, StatusCode::OK);
    for (m, p) in [("POST", "/api/cron/jobs"), ("POST", "/api/sessions/import")] {
        let (st, _) = status(&srv, &t, m, p).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{m} {p}");
    }
    // Getting a socket ticket stays possible: the socket itself refuses what a reader may not do.
    let (st, _) = status(&srv, &t, "POST", "/api/auth/ws-ticket").await;
    assert_eq!(st, StatusCode::OK);
}

async fn put(srv: &Srv, token: &str, body: &str) -> (StatusCode, Value) {
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/server-config")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = resp.status();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_guided_editor_changes_one_key_for_an_administrator_only() {
    let (srv, t) = as_role(&[], &[]).await;
    let (st, v) = status(&srv, &t, "GET", "/api/server-config").await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        v["settings"]["auth.allowed_logins"]["value"].is_array(),
        "{v}"
    );
    assert!(v["settings"].get("providers.default").is_none());
    // The floor protects against the agent, not against the administrator.
    let (st, v) = put(
        &srv,
        &t,
        r#"{"key":"auth.operators","value":["bob@example.com"]}"#,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["restart_required"], true);
    let text =
        std::fs::read_to_string(srv.state.db_path.parent().unwrap().join("config.yaml")).unwrap();
    assert!(text.contains("bob@example.com"), "{text}");
    // Written but not yet running: the server still holds what it loaded at start.
    let (_, v) = status(&srv, &t, "GET", "/api/server-config").await;
    let ops = &v["settings"]["auth.operators"];
    assert_eq!(ops["pending"], true, "{ops}");
    assert_eq!(ops["running"], serde_json::json!([]), "{ops}");
    assert_eq!(
        ops["value"],
        serde_json::json!(["bob@example.com"]),
        "{ops}"
    );
    // A key nobody touched is not pending.
    assert_eq!(v["settings"]["budget.turn_usd"]["pending"], false, "{v}");
    // Unknown key and a value the loader refuses: nothing written, told as a 400.
    let (st, _) = put(&srv, &t, r#"{"key":"nope.nothing","value":1}"#).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = put(
        &srv,
        &t,
        r#"{"key":"auth.identity_header","value":"Cookie"}"#,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (srv, t) = as_role(&[], &["*@example.com"]).await;
    let (st, _) = status(&srv, &t, "GET", "/api/server-config").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = put(&srv, &t, r#"{"key":"auth.operators","value":[]}"#).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}
