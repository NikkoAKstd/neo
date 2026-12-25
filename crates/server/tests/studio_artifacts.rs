//! Le Studio côté artefacts : écriture avec version de base (409), fusion des écritures du Studio,
//! aperçu PNG, et qui peut modifier (`editable_by`) en mode entreprise.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::deployment_config::DeploymentMode;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const DIAGRAM: &str = r#"<mxfile><diagram id="d" name="P"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/></root></mxGraphModel></diagram></mxfile>"#;
/// 1×1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

async fn api_as(
    srv: &Srv,
    login: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if body.is_some() {
        req = req.header(header::CONTENT_TYPE, "application/json");
    }
    let resp = router(srv.state.clone())
        .oneshot(
            req.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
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

async fn new_diagram(srv: &Srv, owner: Option<&str>) -> String {
    srv.state
        .store
        .artifact_create(neo_store::NewArtifact {
            profile: "default".into(),
            owner: owner.map(str::to_owned),
            title: "Schéma".into(),
            kind: "diagram".into(),
            content: DIAGRAM.into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn studio_writes_conflict_merge_and_carry_a_preview() {
    let srv = start(vec![]).await;
    let id = new_diagram(&srv, Some(LOGIN)).await;
    let put = |body: Value| {
        let (srv, id) = (&srv, id.clone());
        async move {
            api_as(
                srv,
                LOGIN,
                "PUT",
                &format!("/api/artifacts/{id}/content"),
                Some(body),
            )
            .await
        }
    };
    let v2 = DIAGRAM.replace("\"P\"", "\"Page 2\"");
    let (s, r) =
        put(json!({"content": v2, "base_version": 1, "studio": true, "preview": PNG})).await;
    assert_eq!(
        (s, r["artifact"]["version"].as_i64()),
        (StatusCode::OK, Some(2)),
        "{r}"
    );
    // The next studio write merges.
    let v3 = DIAGRAM.replace("\"P\"", "\"Page 3\"");
    let (s, r) = put(json!({"content": v3, "base_version": 2, "studio": true})).await;
    assert_eq!(
        (s, r["artifact"]["version"].as_i64()),
        (StatusCode::OK, Some(2))
    );
    // The agent wrote version 3 meanwhile: the studio's stale write is a 409 and nothing changes.
    srv.state
        .store
        .artifact_write(&id, DIAGRAM, "agent", "agent")
        .await
        .unwrap();
    let (s, r) = put(json!({"content": v3, "base_version": 2, "studio": true})).await;
    assert_eq!(s, StatusCode::CONFLICT, "{r}");
    // Invalid XML and a fake preview are refused.
    let (s, _) = put(json!({"content": "<svg/>"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = put(json!({"content": DIAGRAM, "preview": "aGVsbG8="})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // The preview of the current version: set, then read as a PNG.
    let (s, _) = api_as(
        &srv,
        LOGIN,
        "GET",
        &format!("/api/artifacts/{id}/preview"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = api_as(
        &srv,
        LOGIN,
        "PUT",
        &format!("/api/artifacts/{id}/preview"),
        Some(json!({"version": 3, "png": PNG})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = api_as(
        &srv,
        LOGIN,
        "PUT",
        &format!("/api/artifacts/{id}/preview"),
        Some(json!({"version": 2, "png": PNG})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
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
                .uri(format!("/api/artifacts/{id}/preview"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(bytes.starts_with(b"\x89PNG"));
}

#[tokio::test]
async fn in_enterprise_mode_only_the_owner_and_admins_edit_unless_it_is_opened() {
    const BOSS: &str = "boss@example.com";
    const BOB: &str = "bob@example.com";
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec![BOSS.into()];
        // Everybody sees everything here: what is tested is the right to WRITE.
        c.enterprise.session_isolation = false;
    })
    .await;
    let id = new_diagram(&srv, Some(LOGIN)).await;
    let write = |who: &'static str, text: &str| {
        let (srv, id, body) = (
            &srv,
            id.clone(),
            json!({"content": DIAGRAM.replace("\"P\"", text)}),
        );
        async move {
            api_as(
                srv,
                who,
                "PUT",
                &format!("/api/artifacts/{id}/content"),
                Some(body),
            )
            .await
            .0
        }
    };
    assert_eq!(write(BOB, "\"b1\"").await, StatusCode::FORBIDDEN);
    assert_eq!(write(LOGIN, "\"a1\"").await, StatusCode::OK);
    assert_eq!(write(BOSS, "\"c1\"").await, StatusCode::OK);
    // Bob cannot open it for himself; the owner can.
    let patch = |who: &'static str, v: &str| {
        let (srv, id) = (&srv, id.clone());
        let v = v.to_owned();
        async move {
            api_as(
                srv,
                who,
                "PATCH",
                &format!("/api/artifacts/{id}"),
                Some(json!({"editable_by": v})),
            )
            .await
        }
    };
    assert_eq!(patch(BOB, "anyone").await.0, StatusCode::FORBIDDEN);
    let (s, r) = patch(LOGIN, "anyone").await;
    assert_eq!(
        (s, r["artifact"]["editable_by"].as_str()),
        (StatusCode::OK, Some("anyone"))
    );
    assert_eq!(patch(LOGIN, "nobody").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(write(BOB, "\"b2\"").await, StatusCode::OK);
    // Closed again.
    assert_eq!(patch(LOGIN, "owner").await.0, StatusCode::OK);
    assert_eq!(write(BOB, "\"b3\"").await, StatusCode::FORBIDDEN);
}
