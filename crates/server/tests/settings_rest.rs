//! `/api/config`, `/api/config/schema`, `/api/env` et `/api/model/*` : ce que les pages de réglages
//! de hermes-conduit lisent et écrivent.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{Config, ModelEntry};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn tune(cfg: &mut Config) {
    for (name, id) in [("fast", "fast-id"), ("smart", "smart-id")] {
        cfg.models.insert(
            name.into(),
            ModelEntry {
                provider: "default".into(),
                model: id.into(),
                fallbacks: vec![],
                ..Default::default()
            },
        );
    }
}

async fn server() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    ProfileRegistry::new(dir.path())
        .create(
            NewProfile {
                name: "coder".into(),
                default_model: Some("smart".into()),
                ..Default::default()
            },
            &["smart".to_string()],
        )
        .unwrap();
    start_in(dir, vec![], tune).await
}

async fn send(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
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
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn config_is_a_per_profile_document_merged_on_write() {
    let srv = server().await;
    let (st, cfg) = send(&srv, "GET", "/api/config?include_defaults=false", None).await;
    assert_eq!(st, StatusCode::OK);
    // the app reads `model` as a bare string
    assert_eq!(cfg["model"], "fake-model");

    let put = |body: Value| send(&srv, "PUT", "/api/config", Some(body));
    let (st, r) = put(json!({"config": {"display": {"tool_progress": "off", "expand_tools": true}, "timezone": "Europe/Paris"}})).await;
    assert_eq!((st, &r["ok"]), (StatusCode::OK, &json!(true)));
    let (_, r) = put(json!({"config": {"display": {"expand_tools": null}, "agent": {"reasoning_effort": "high"}, "model": {"default": "hack"}}})).await;
    assert_eq!(r["ok"], true);

    let (_, cfg) = send(&srv, "GET", "/api/config", None).await;
    assert_eq!(cfg["display"], json!({"tool_progress": "off"}));
    assert_eq!(cfg["agent"]["reasoning_effort"], "high");
    assert_eq!(cfg["timezone"], "Europe/Paris");
    // `model` is derived: a write to it is ignored
    assert_eq!(cfg["model"], "fake-model");

    // another profile has its own document and its own model
    let (_, coder) = send(&srv, "GET", "/api/config?profile=coder", None).await;
    assert_eq!(coder["model"], "smart-id");
    assert!(coder.get("display").is_none());
    let (st, _) = send(
        &srv,
        "PUT",
        "/api/config?profile=coder",
        Some(json!({"config": {"timezone": "UTC"}})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, still) = send(&srv, "GET", "/api/config", None).await;
    assert_eq!(still["timezone"], "Europe/Paris");
}

#[tokio::test]
async fn config_refuses_bad_requests() {
    let srv = server().await;
    let (st, _) = send(&srv, "GET", "/api/config?profile=ghost", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send(&srv, "PUT", "/api/config", Some(json!({"config": "x"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send(&srv, "PUT", "/api/config", Some(json!([1]))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let big = "x".repeat(300 * 1024);
    let (st, _) = send(
        &srv,
        "PUT",
        "/api/config",
        Some(json!({"config": {"blob": big}})),
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn schema_is_empty_and_env_lists_keys_without_values() {
    let srv = server().await;
    let (_, schema) = send(&srv, "GET", "/api/config/schema", None).await;
    assert_eq!(schema["fields"], json!({}));

    let (st, env) = send(&srv, "GET", "/api/env", None).await;
    assert_eq!(st, StatusCode::OK);
    let rows = env.as_object().unwrap();
    assert!(!rows.is_empty());
    for (var, row) in rows {
        // The other declared secret variables (search, webhooks...) are listed too.
        assert!(
            ["provider", "tool"].contains(&row["category"].as_str().unwrap()),
            "{var}"
        );
        assert_eq!(row["is_password"], true);
        assert!(row["is_set"].is_boolean());
        if row["category"] == "provider" {
            assert!(row["provider"].is_string());
        }
    }
    // Writes go to the encrypted vault, and only for a variable `config.yaml` declares
    // (this used to answer 501 "keys live in the server environment").
    let (st, body) = send(
        &srv,
        "PUT",
        "/api/env",
        Some(json!({"key": "X", "value": "secret"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert!(body["detail"].as_str().unwrap().contains("not declared"));
    let (st, _) = send(&srv, "DELETE", "/api/env", Some(json!({"key": "X"}))).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn model_info_and_options_describe_the_declared_models() {
    let srv = server().await;
    let (_, info) = send(&srv, "GET", "/api/model/info", None).await;
    assert_eq!(info["model"], "fake-model");
    assert!(info["effective_context_length"].as_u64().unwrap() > 0);
    let (_, coder) = send(&srv, "GET", "/api/model/info?profile=coder", None).await;
    assert_eq!(coder["model"], "smart-id");

    let (_, opts) = send(&srv, "GET", "/api/model/options?explicit_only=true", None).await;
    let provs = opts["providers"].as_array().unwrap();
    let default = provs
        .iter()
        .find(|p| p["slug"] == "default")
        .expect("default provider");
    let models: Vec<&str> = default["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    assert!(
        models.contains(&"fast-id")
            && models.contains(&"smart-id")
            && models.contains(&"fake-model")
    );
    assert_eq!(default["is_current"], true);
    assert_eq!(opts["model"], "fake-model");
}

#[tokio::test]
async fn the_main_model_of_a_named_profile_can_be_set() {
    let srv = server().await;
    let (st, r) = send(
        &srv,
        "POST",
        "/api/model/set",
        Some(
            json!({"model": "fast-id", "provider": "default", "scope": "main", "profile": "coder"}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["confirm_required"], false);
    let (_, cfg) = send(&srv, "GET", "/api/config?profile=coder", None).await;
    assert_eq!(cfg["model"], "fast-id");

    let (st, _) = send(
        &srv,
        "POST",
        "/api/model/set",
        Some(json!({"model": "nope", "provider": "default", "scope": "main", "profile": "coder"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // the built-in profile's model lives in config.yaml: only a no-op is accepted
    let (st, _) = send(
        &srv,
        "POST",
        "/api/model/set",
        Some(json!({"model": "smart-id", "provider": "default", "scope": "main"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send(
        &srv,
        "POST",
        "/api/model/set",
        Some(json!({"model": "fake-model", "provider": "default", "scope": "main"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn helper_model_slots_are_saved_and_read_back() {
    let srv = server().await;
    let (_, aux) = send(&srv, "GET", "/api/model/auxiliary", None).await;
    let row = aux["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task"] == "voice_chat")
        .unwrap()
        .clone();
    assert_eq!(
        (row["provider"].as_str(), row["model"].as_str()),
        (Some("auto"), Some(""))
    );

    let (st, _) = send(
        &srv,
        "POST",
        "/api/model/set",
        Some(json!({
        "scope": "auxiliary", "task": "voice_chat", "provider": "default", "model": "fast-id",
        "reasoning_effort": "low", "profile": "default"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, aux) = send(&srv, "GET", "/api/model/auxiliary", None).await;
    let row = aux["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task"] == "voice_chat")
        .unwrap()
        .clone();
    assert_eq!(
        (
            row["provider"].as_str(),
            row["model"].as_str(),
            row["reasoning_effort"].as_str()
        ),
        (Some("default"), Some("fast-id"), Some("low"))
    );
    // a slot of one profile is not another's
    let (_, other) = send(&srv, "GET", "/api/model/auxiliary?profile=coder", None).await;
    let r2 = other["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task"] == "voice_chat")
        .unwrap();
    assert_eq!(r2["model"], "");
    let (st, _) = send(
        &srv,
        "POST",
        "/api/model/set",
        Some(json!({"scope": "auxiliary", "task": "Bad Task!", "model": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn restart_answers_then_stops_the_server_and_flags_the_restart() {
    let srv = server().await;
    assert!(!srv.state.shutdown.is_cancelled());
    assert!(!neo_server::app::restart_requested());
    let (st, v) = send(&srv, "POST", "/api/server/restart", None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["restarting"], true);
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        srv.state.shutdown.cancelled(),
    )
    .await
    .expect("the server stops");
    assert!(neo_server::app::restart_requested());
}

#[tokio::test]
async fn restart_needs_a_login() {
    let srv = server().await;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/server/restart")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(!srv.state.shutdown.is_cancelled());
}

#[tokio::test]
async fn model_options_flag_the_virtual_auto_alias() {
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], |cfg| {
        tune(cfg);
        cfg.routing.auto = Some(
            serde_json::from_value(json!({
                "router": "fast", "alias": "auto",
                "simple": "fast", "intermediate": "smart", "complex": "smart"
            }))
            .unwrap(),
        );
    })
    .await;
    let (_, opts) = send(&srv, "GET", "/api/model/options?explicit_only=true", None).await;
    let details: Vec<&Value> = opts["providers"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["model_details"].as_array().unwrap())
        .collect();
    let router_of = |alias: &str| {
        details
            .iter()
            .find(|d| d["alias"] == alias)
            .unwrap_or_else(|| panic!("no model {alias}"))["auto_router"]
            .clone()
    };
    assert_eq!(router_of("auto"), json!("fast"));
    assert_eq!(router_of("fast"), Value::Null);
}

#[tokio::test]
async fn what_the_interface_shows_follows_the_file_without_a_restart() {
    let srv = server().await;
    let (st, body) = send(&srv, "GET", "/api/interface", None).await;
    assert_eq!(
        (st, &body),
        (
            StatusCode::OK,
            &json!({"reasoning": "hidden", "share_days": 30, "ratings": true})
        )
    );

    let set = |v: &str| json!({"key": "interface.reasoning", "value": v});
    let (st, body) = send(&srv, "PUT", "/api/server-config", Some(set("shown"))).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["restart_required"], false);
    let (_, body) = send(&srv, "GET", "/api/interface", None).await;
    assert_eq!(body["reasoning"], "shown");
    let (st, _) = send(&srv, "PUT", "/api/server-config", Some(set("loud"))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let anonymous = Request::builder()
        .uri("/api/interface")
        .body(Body::empty())
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(anonymous).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_interface_names_the_pages_closed_to_a_person() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start_in(dir, vec![], |c| {
        tune(c);
        c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec![LOGIN.into()];
        c.enterprise.code_access = Some(vec!["somebody@example.com".into()]);
    })
    .await;
    let (_, body) = send(&srv, "GET", "/api/interface", None).await;
    assert_eq!(body["closed"], json!(["code"]), "{body}");
}

#[tokio::test]
async fn a_shorter_duration_says_how_much_it_deletes_before_it_is_saved() {
    let srv = server().await;
    let old = srv
        .state
        .store
        .create_session(neo_store::NewSession {
            model: "m".into(),
            system_prompt: "sys".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    srv.state
        .store
        .exec_for_tests("UPDATE sessions SET updated_at = 1000", &[])
        .unwrap();
    let days = |d: u32| json!({"key": "retention.sessions_days", "value": d});
    let (st, body) = send(&srv, "PUT", "/api/server-config", Some(days(30))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .contains("deletes 1 more conversation(s)"),
        "{body}"
    );
    let mut sure = days(30);
    sure["confirm"] = json!(true);
    let (st, body) = send(&srv, "PUT", "/api/server-config", Some(sure)).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    // A longer duration reaches nothing more: saved without a question.
    let (st, body) = send(&srv, "PUT", "/api/server-config", Some(days(60))).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(srv.state.store.get_session(&old.id).await.is_ok());
}

#[tokio::test]
async fn the_organisation_screen_counts_what_retention_deleted() {
    let srv = server().await;
    for count in [2, 3] {
        srv.state
            .store
            .audit_append(neo_store::NewAudit {
                actor: "system".into(),
                action: "retention.purge".into(),
                target: "sessions".into(),
                outcome: "ok".into(),
                detail: json!({"count": count}),
            })
            .await
            .unwrap();
    }
    let (st, d) = send(&srv, "GET", "/api/deployment", None).await;
    assert_eq!(st, StatusCode::OK, "{d}");
    assert_eq!(d["retention_deleted_month"], 5, "{d}");
}
