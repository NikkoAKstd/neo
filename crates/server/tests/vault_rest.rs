//! `PUT/DELETE/GET /api/env` sur le coffre de secrets.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::Engine;
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::Config;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const VALUE: &str = "sk-live-Zr4kWq8mNp2xAb3dE5gH7jK9";

fn with_vault_key(cfg: &mut Config) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.key");
    fs::write(
        &path,
        base64::engine::general_purpose::STANDARD.encode([42u8; 32]),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    cfg.vault.key_file = path.to_string_lossy().into_owned();
    // The key lives outside the data directory for the whole test.
    std::mem::forget(dir);
}

async fn server(keyed: bool, llm_var: &str) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let var = llm_var.to_owned();
    start_in(dir, vec![], move |c| {
        c.llm.api_key_env = var;
        if keyed {
            with_vault_key(c);
        }
    })
    .await
}

async fn send(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, String) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn json_of(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_declared_secret_is_saved_listed_used_and_removed_without_ever_being_returned() {
    let var = "BSEC_REST_LLM_KEY_A";
    let srv = server(true, var).await;
    let home = srv.state.secrets.home.clone();

    let (st, body) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(json_of(&body)[var]["is_set"], false);
    assert!(json_of(&body)[var]["source"].is_null());

    let (st, put) = send(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": var, "value": VALUE, "profile": "default"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{put}");
    let put = json_of(&put);
    assert_eq!(
        (put["ok"].clone(), put["source"].clone()),
        (json!(true), json!("vault"))
    );
    // A provider key is read at each request: no restart.
    assert_eq!(put["restart_required"], false);

    let (_, list) = send(&srv, "GET", "/api/env", None).await;
    let row = &json_of(&list)[var];
    assert_eq!(
        (row["is_set"].clone(), row["source"].clone()),
        (json!(true), json!("vault"))
    );
    assert!(
        !list.contains(VALUE) && !list.contains("Zr4kWq8m"),
        "{list}"
    );

    // The running server resolves it now (the LLM client reads the key at each request).
    assert_eq!(
        srv.state
            .config
            .provider_api_key(&home, "default")
            .as_deref(),
        Some(VALUE)
    );
    assert_eq!(srv.state.secrets.resolve(var).as_deref(), Some(VALUE));

    // At rest: encrypted, 0600, not under the data dir with its key.
    let raw = fs::read(srv.state.config.data_dir.join("vault.enc")).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("Zr4kWq8m"));
    assert_eq!(
        fs::metadata(srv.state.config.data_dir.join("vault.enc"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // Masked wherever it could appear from now on.
    assert!(!srv
        .state
        .secrets
        .redact(&format!("echo {VALUE}"))
        .contains("Zr4kWq8m"));

    let (st, del) = send(&srv, "DELETE", "/api/env", Some(json!({"key": var}))).await;
    assert_eq!(st, StatusCode::OK, "{del}");
    assert_eq!(json_of(&del)["removed"], true);
    assert_eq!(json_of(&del)["still_set"], false);
    assert_eq!(srv.state.config.provider_api_key(&home, "default"), None);
    let (_, list) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(json_of(&list)[var]["is_set"], false);
    // Removing again is not an error.
    let (st, del) = send(&srv, "DELETE", "/api/env", Some(json!({"key": var}))).await;
    assert_eq!(
        (st, json_of(&del)["removed"].clone()),
        (StatusCode::OK, json!(false))
    );
}

#[tokio::test]
async fn only_declared_and_non_reserved_names_with_sane_values_are_accepted() {
    let var = "BSEC_REST_LLM_KEY_B";
    let srv = server(true, var).await;
    let put =
        |k: Value, v: Value| send(&srv, "PUT", "/api/env", Some(json!({"key": k, "value": v})));

    for k in [
        "ARBITRARY_NAME",
        "HOME",
        "LD_PRELOAD",
        "NEO_VAULT_KEY",
        "BITBUCKET_TOKEN",
    ] {
        let (st, body) = put(json!(k), json!("some-value-123")).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{k}: {body}");
        assert!(!body.contains("some-value-123"));
    }
    for k in ["", "1BAD", "a b", "A=B", "A\nB"] {
        let (st, _) = put(json!(k), json!("some-value-123")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{k:?}");
    }
    let (st, _) = put(json!(5), json!("x")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    for v in [
        json!(""),
        json!("   "),
        json!(7),
        json!("••••abcd"),
        json!("[REDACTED]"),
        json!("a".repeat(9000)),
        json!("nul\u{0}byte"),
    ] {
        let (st, body) = put(json!(var), v.clone()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}: {body}");
        assert!(!body.contains("aaaaaaaa"));
    }
    assert_eq!(srv.state.secrets.resolve(var), None);
    // The value is trimmed (the app trims too).
    let (st, _) = put(json!(var), json!("  trimmed-value-1234\n")).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        srv.state.secrets.resolve(var).as_deref(),
        Some("trimmed-value-1234")
    );
    // Malformed bodies.
    let (st, _) = send(&srv, "PUT", "/api/env", Some(json!([1, 2]))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // An unknown profile is refused.
    let (st, _) = send(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": var, "value": "v-123456", "profile": "ghost"})),
    )
    .await;
    assert!(st.is_client_error());
}

#[tokio::test]
async fn without_a_vault_key_writes_are_refused_with_a_clear_message() {
    let var = "BSEC_REST_LLM_KEY_C";
    // Make sure no environment key is configured in this process.
    std::env::remove_var("NEO_VAULT_KEY");
    let srv = server(false, var).await;
    let (st, body) = send(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": var, "value": VALUE})),
    )
    .await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        body.contains("unavailable") && body.contains("vault.key_file"),
        "{body}"
    );
    assert!(!body.contains(VALUE));
    // Reads still work and say nothing is set.
    let (st, list) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(json_of(&list)[var]["is_set"], false);
    assert!(!srv.state.config.data_dir.join("vault.enc").exists());
}

#[tokio::test]
async fn the_environment_wins_and_the_listing_says_so() {
    let var = "BSEC_REST_LLM_KEY_D";
    std::env::set_var(var, "from-the-environment-123");
    let srv = server(true, var).await;
    let (_, list) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(json_of(&list)[var]["source"], "env");
    assert!(!list.contains("from-the-environment"));
    let (st, put) = send(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": var, "value": VALUE})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(json_of(&put)["shadowed_by_env"], true);
    assert_eq!(
        srv.state.secrets.resolve(var).as_deref(),
        Some("from-the-environment-123")
    );
    let (_, del) = send(&srv, "DELETE", "/api/env", Some(json!({"key": var}))).await;
    assert_eq!(json_of(&del)["still_set"], true);
    std::env::remove_var(var);
}

#[tokio::test]
async fn a_search_key_asks_for_a_restart_and_a_credential_reference_is_declared() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start_in(dir, vec![], |c| {
        with_vault_key(c);
        c.web.search.api_key_env = "BSEC_REST_SEARCH_KEY".into();
        c.tools.credentials.insert(
            "gh".into(),
            neo_store::config::CliEntry {
                program: "gh".into(),
                env: [("GH_TOKEN".to_string(), "${BSEC_REST_GH_TOKEN}".to_string())].into(),
                allow: vec![vec!["pr".into()]],
                ..Default::default()
            },
        );
    })
    .await;
    let (_, put) = send(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": "BSEC_REST_SEARCH_KEY", "value": "tvly-0123456789abcdef"})),
    )
    .await;
    assert_eq!(json_of(&put)["restart_required"], true);
    let (st, put) = send(&srv, "PUT", "/api/env", Some(json!({"key": "BSEC_REST_GH_TOKEN", "value": "ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5"}))).await;
    assert_eq!(st, StatusCode::OK, "{put}");
    assert_eq!(json_of(&put)["restart_required"], false);
    // The credentialed command resolves the reference from the vault at its next call.
    let env = srv
        .state
        .config
        .cli_env(&srv.state.secrets.home, "gh")
        .unwrap();
    assert_eq!(env["GH_TOKEN"], "ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5");
}

#[tokio::test]
async fn the_second_name_of_the_github_token_is_listed_only_once_it_is_set() {
    let srv = server(true, "BSEC_REST_GH_LLM").await;
    std::env::remove_var("GH_TOKEN");
    let (_, list) = send(&srv, "GET", "/api/env", None).await;
    let list = json_of(&list);
    assert!(list.get("GITHUB_TOKEN").is_some());
    assert!(list.get("GH_TOKEN").is_none(), "{list}");
    let body = json!({"key": "GH_TOKEN", "value": "ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5"});
    let (st, put) = send(&srv, "PUT", "/api/env", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{put}");
    let (_, list) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(json_of(&list)["GH_TOKEN"]["is_set"], true);
}

#[tokio::test]
async fn the_routes_need_authentication() {
    let srv = server(true, "BSEC_REST_LLM_KEY_E").await;
    for m in ["GET", "PUT", "DELETE"] {
        let resp = router(srv.state.clone())
            .oneshot(
                Request::builder()
                    .method(m)
                    .uri("/api/env")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({"key": "BSEC_REST_LLM_KEY_E", "value": "v-1234567"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{m}");
    }
    assert_eq!(srv.state.secrets.resolve("BSEC_REST_LLM_KEY_E"), None);
}

#[tokio::test]
async fn the_ranking_key_can_be_stored_without_touching_the_config() {
    let var = "ARTIFICIAL_ANALYSIS_API_KEY";
    let srv = server(true, "BSEC_REST_LLM_KEY_AA").await;
    let (_, list) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(json_of(&list)[var]["is_set"], false, "{list}");
    let (st, put) = send(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": var, "value": VALUE})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{put}");
    assert_eq!(json_of(&put)["restart_required"], false);
    let (_, list) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(json_of(&list)[var]["source"], "vault");
    assert!(!list.contains(VALUE));
}
