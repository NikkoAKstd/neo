//! `/api/tools/toolsets*`, compared with the recording of the Python server
//! (`tests/contract/recorded/toolsets.jsonl`).
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_testkit::assert_same_shape;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn recorded_rows() -> Vec<Value> {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/toolsets.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    v["http"]["response"].as_array().unwrap().clone()
}

struct Api {
    srv: Srv,
    token: String,
}

async fn api(tune: impl FnOnce(&mut neo_store::config::Config)) -> Api {
    let srv = start_with(vec![], tune).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    Api { srv, token }
}

impl Api {
    async fn bytes(&self, method: &str, uri: &str, token: Option<&str>) -> (StatusCode, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let req = req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"enabled": false}).to_string()))
            .unwrap();
        let resp = neo_server::router(self.srv.state.clone())
            .oneshot(req)
            .await
            .unwrap();
        let status = resp.status();
        (
            status,
            resp.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
    }

    async fn send(&self, method: &str, uri: &str) -> (StatusCode, Value) {
        let (s, b) = self.bytes(method, uri, Some(&self.token)).await;
        (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn every_route_requires_a_bearer() {
    let a = api(|_| {}).await;
    for (m, uri) in [
        ("GET", "/api/tools/toolsets"),
        ("PUT", "/api/tools/toolsets/web"),
        ("POST", "/api/tools/toolsets/web/setup"),
        ("GET", "/api/tools/toolsets/web/config"),
    ] {
        let (s, _) = a.bytes(m, uri, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
        let (s, _) = a.bytes(m, uri, Some("nope")).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
    }
}

#[tokio::test]
async fn the_list_has_the_eight_static_groups_in_the_recorded_shape() {
    let a = api(|_| {}).await;
    let (s, v) = a.send("GET", "/api/tools/toolsets?profile=default").await;
    assert_eq!(s, StatusCode::OK);
    let rows = v.as_array().expect("bare array");
    let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "web",
            "terminal",
            "file",
            "code_execution",
            "skills",
            "memory",
            "clarify",
            "delegation"
        ]
    );
    let rec = recorded_rows();
    for row in rows {
        let r = rec
            .iter()
            .find(|r| r["name"] == row["name"])
            .expect("recorded");
        assert_same_shape(row, r, &[]);
        assert_eq!(row["label"], r["label"], "{}", row["name"]);
        assert_eq!(row["platform"], "cli");
        assert_eq!(row["platform_label"], "CLI");
        assert_eq!(row["available"], row["enabled"]);
        let tools = row["tools"].as_array().unwrap();
        let mut sorted = tools.clone();
        sorted.sort_by_key(|t| t.as_str().unwrap().to_owned());
        assert_eq!(tools, &sorted);
    }
    let by = |n: &str| rows.iter().find(|r| r["name"] == n).unwrap();
    assert_eq!(by("terminal")["tools"], json!(["shell_exec"]));
    assert_eq!(
        by("file")["tools"],
        json!([
            "list_dir",
            "patch_file",
            "read_file",
            "search_files",
            "write_file"
        ])
    );
    assert_eq!(by("web")["tools"], json!(["web_fetch", "web_search"]));
    assert_eq!(by("skills")["tools"], json!(["skill_view", "skills_list"]));
    assert_eq!(by("memory")["tools"], json!(["memory"]));
    assert_eq!(
        by("delegation")["tools"],
        json!(["delegate_task", "explore", "fan_out", "workflow"])
    );
    assert_eq!(by("clarify")["tools"], json!(["clarify"]));
    assert_eq!(by("code_execution")["tools"], json!(["execute_code"]));
}

#[tokio::test]
async fn enabled_follows_the_configuration() {
    let a = api(|c| c.tools.enabled = true).await;
    let (_, v) = a.send("GET", "/api/tools/toolsets").await;
    for r in v.as_array().unwrap() {
        assert_eq!(r["enabled"], true, "{}", r["name"]);
        assert_eq!(r["configured"], true, "{}", r["name"]);
    }
    let a = api(|c| {
        c.tools.enabled = false;
        c.skills.enabled = false;
        c.memory.memory_enabled = false;
        c.memory.user_profile_enabled = false;
    })
    .await;
    let (_, v) = a.send("GET", "/api/tools/toolsets").await;
    for r in v.as_array().unwrap() {
        // The server searches and reads the web by itself.
        let web = r["name"] == "web";
        assert_eq!(r["enabled"], web, "{}", r["name"]);
        assert_eq!(r["available"], web, "{}", r["name"]);
    }
}

#[tokio::test]
async fn writes_are_refused_with_403_and_reads_of_sub_routes_are_404() {
    let a = api(|_| {}).await;
    for (m, uri) in [
        ("PUT", "/api/tools/toolsets/web"),
        ("PUT", "/api/tools/toolsets/no-such-toolset"),
        ("PUT", "/api/tools/toolsets/web/config"),
        ("POST", "/api/tools/toolsets/web/setup"),
        ("DELETE", "/api/tools/toolsets/web/x/y"),
        ("PATCH", "/api/tools/toolsets/web"),
    ] {
        let (s, v) = a.send(m, uri).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{m} {uri}");
        assert_eq!(
            v,
            json!({"detail": "toolsets are configured on the host (config.yaml)"})
        );
    }
    for uri in [
        "/api/tools/toolsets/web/config",
        "/api/tools/toolsets/web/anything/else",
        "/api/tools/toolsets/web",
    ] {
        let (s, b) = a.bytes("GET", uri, Some(&a.token)).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
        assert!(b.is_empty(), "{uri}");
    }
}

#[tokio::test]
async fn nothing_writes_the_configuration_file() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("config.yaml");
    std::fs::write(&cfg, "tools:\n  enabled: true\n").unwrap();
    let before = std::fs::read(&cfg).unwrap();
    let srv = start_in(dir, vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let a = Api { srv, token };
    a.send("GET", "/api/tools/toolsets").await;
    a.send("PUT", "/api/tools/toolsets/web").await;
    assert_eq!(std::fs::read(&cfg).unwrap(), before);
}
