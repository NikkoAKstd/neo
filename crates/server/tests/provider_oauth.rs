//! A provider behind an identity provider (`providers.<name>.oauth`): the model catalog is read with the
//! access token the server fetched with its client credentials; a refused client is told without the
//! IdP's answer.

mod support;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::Value;
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// One server for the IdP (`/token`) and the provider (`/v1/models`); returns what each request carried.
async fn mock(token_status: u16) -> (String, Seen) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let seen = s2.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                let auth = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("authorization")
                        .then(|| v.trim().to_owned())
                });
                seen.lock().unwrap().push((path.clone(), auth));
                let (code, body) = if path == "/token" {
                    if token_status == 200 {
                        (
                            200,
                            r#"{"access_token":"idp-token","token_type":"Bearer","expires_in":3600}"#,
                        )
                    } else {
                        (
                            token_status,
                            r#"{"error":"invalid_client","error_description":"secret leaked-secret"}"#,
                        )
                    }
                } else {
                    (200, r#"{"data":[{"id":"gpt-4o"},{"id":"claude-sonnet"}]}"#)
                };
                let r = format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(r.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

async fn catalog(base: &str, with_secret: bool) -> (StatusCode, String, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    if with_secret {
        std::fs::write(
            dir.path().join(".env"),
            "LITELLM_CLIENT_SECRET=leaked-secret\n",
        )
        .unwrap();
    }
    let b = base.to_owned();
    let srv = start_in(dir, vec![], move |c| {
        c.providers.insert(
            "litellm".into(),
            neo_store::config::ProviderEntry {
                base_url: format!("{b}/v1"),
                oauth: Some(neo_store::config::ProviderOAuth {
                    token_url: format!("{b}/token"),
                    client_id: "neo".into(),
                    client_secret_env: "LITELLM_CLIENT_SECRET".into(),
                    scope: Some("litellm".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
    })
    .await;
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
                .uri("/api/model/catalog?provider=litellm")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    let ids = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v["models"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect();
    (status, body, ids)
}

#[tokio::test]
async fn the_catalog_is_read_with_the_token_from_the_identity_provider() {
    let (base, seen) = mock(200).await;
    let (status, body, ids) = catalog(&base, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(ids.contains(&"gpt-4o".to_owned()), "{body}");
    let seen = seen.lock().unwrap();
    let models = seen.iter().find(|(p, _)| p == "/v1/models").unwrap();
    assert_eq!(models.1.as_deref(), Some("Bearer idp-token"));
    assert!(seen
        .iter()
        .any(|(p, a)| p == "/token" && a.as_deref().is_some_and(|a| a.starts_with("Basic "))));
}

#[tokio::test]
async fn a_refused_client_or_a_missing_secret_is_reported_without_the_answer_or_the_secret() {
    let (base, seen) = mock(401).await;
    let (status, body, _) = catalog(&base, true).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        !body.contains("leaked-secret") && !body.contains("invalid_client"),
        "{body}"
    );
    assert!(
        !seen.lock().unwrap().iter().any(|(p, _)| p == "/v1/models"),
        "no call to the provider"
    );

    let (base, seen) = mock(200).await;
    let (status, _, _) = catalog(&base, false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        seen.lock().unwrap().is_empty(),
        "no request at all without a secret"
    );
}

async fn call(srv: &Srv, token: &str, method: &str, uri: &str, body: &str) -> (StatusCode, Value) {
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_provider_is_added_tested_listed_and_removed_from_the_app() {
    let (base, seen) = mock(200).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "GW_SECRET=s3\nPK=pk-1\n").unwrap();
    let srv = start_in(dir, vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let spec = format!(
        r#"{{"name":"gw","provider":{{"kind":"openai-compatible","base_url":"{base}/v1","headers":{{"x-portkey-api-key":"${{PK}}"}},"oauth":{{"token_url":"{base}/token","client_id":"h","client_secret_env":"GW_SECRET"}}}}}}"#
    );
    let (st, v) = call(&srv, &token, "POST", "/api/provider/save", &spec).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    // The running server has not reloaded, yet the test reads the file.
    let (st, v) = call(
        &srv,
        &token,
        "POST",
        "/api/provider/test",
        r#"{"name":"gw"}"#,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["models"], 2);
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|(p, a)| p == "/v1/models" && a.as_deref() == Some("Bearer idp-token")));
    let (_, v) = call(&srv, &token, "GET", "/api/provider/list", "").await;
    let gw = v["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "gw")
        .unwrap();
    assert_eq!(gw["auth"], "oauth:client_credentials");
    assert_eq!(gw["credentials_set"], true);
    assert!(!v.to_string().contains("s3"), "no secret in the list");
    // Refusals: reserved name, bad URL scheme.
    let (st, _) = call(
        &srv,
        &token,
        "POST",
        "/api/provider/save",
        r#"{"name":"default","provider":{"kind":"openai-compatible","base_url":"https://x"}}"#,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = call(
        &srv,
        &token,
        "POST",
        "/api/provider/save",
        r#"{"name":"bad","provider":{"kind":"openai-compatible","base_url":"ftp://x"}}"#,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = call(
        &srv,
        &token,
        "POST",
        "/api/provider/delete",
        r#"{"name":"gw"}"#,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = call(
        &srv,
        &token,
        "POST",
        "/api/provider/test",
        r#"{"name":"gw"}"#,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_provider_and_model_added_from_the_app_are_live_without_a_restart() {
    let (base, _) = mock(200).await;
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let spec = format!(
        r#"{{"name":"gw","provider":{{"kind":"openai-compatible","base_url":"{base}/v1"}}}}"#
    );
    let (st, v) = call(&srv, &token, "POST", "/api/provider/save", &spec).await;
    assert_eq!(
        (st, v["reloaded"].as_bool()),
        (StatusCode::OK, Some(true)),
        "{v}"
    );
    let (st, v) = call(
        &srv,
        &token,
        "POST",
        "/api/model/declare",
        r#"{"provider":"gw","model":"gpt-x"}"#,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["restart_required"], false);
    let (_, v) = call(&srv, &token, "GET", "/api/model/options", "").await;
    assert!(v.to_string().contains("gpt-x"), "{v}");
    let alias = v["providers"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["model_details"].as_array().cloned().unwrap_or_default())
        .find(|d| d["id"] == "gpt-x")
        .map(|d| d["alias"].as_str().unwrap().to_owned())
        .unwrap();
    let (st, v) = call(
        &srv,
        &token,
        "POST",
        "/api/model/delete",
        &format!(r#"{{"alias":"{alias}"}}"#),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, v) = call(&srv, &token, "GET", "/api/model/options", "").await;
    assert!(!v.to_string().contains("gpt-x"), "{v}");
}

/// A harness added from the app after the server started: the provider list judges its key on the
/// live config (not on the startup snapshot, which does not know it: "key missing" for ever).
#[tokio::test]
async fn a_harness_added_from_the_app_is_not_reported_as_missing_its_key() {
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let spec = r#"{"name":"claude","provider":{"kind":"engine-claude-code","command":"claude"}}"#;
    let (st, v) = call(&srv, &token, "POST", "/api/provider/save", spec).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (_, v) = call(&srv, &token, "GET", "/api/model/options", "").await;
    let p = v["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["slug"] == "claude")
        .unwrap_or_else(|| panic!("claude listed: {v}"));
    assert_eq!(p["authenticated"], true, "{p}");
}
