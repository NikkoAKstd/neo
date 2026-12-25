//! Le Studio par le vrai routeur : l'état de l'installation se lit avec un jeton ; les fichiers de
//! draw.io installé se servent SANS jeton (l'iframe `sandbox` ne peut pas en présenter) avec CORS ouvert.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::Value;
use support::*;
use tower::ServiceExt;

async fn call(
    srv: &Srv,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method("GET").uri(uri);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let resp = router(srv.state.clone())
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

#[tokio::test]
async fn the_state_needs_a_token_and_the_files_do_not() {
    let srv = start(vec![]).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;

    // L'état : refusé sans jeton, « pas installé » au départ.
    let (st, _, _) = call(&srv, "/api/studio", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _, body) = call(&srv, "/api/studio", Some(&token)).await;
    assert_eq!(st, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert!(v["drawio"]["installed"].is_null());
    assert_eq!(v["drawio"]["wanted"], neo_server::studio::DRAWIO_VERSION);
    let (st, _, _) = call(&srv, "/studio/drawio/index.html", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Une version en place (ce que l'installateur produit).
    let base = srv.state.config.data_dir.join("studio/drawio");
    std::fs::create_dir_all(base.join("1.0.0")).unwrap();
    std::fs::write(base.join("1.0.0/index.html"), "<html>draw.io</html>").unwrap();
    std::fs::write(base.join("current"), "1.0.0").unwrap();

    let (st, h, body) = call(&srv, "/studio/drawio/index.html", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h["access-control-allow-origin"], "*");
    assert!(h["content-security-policy"]
        .to_str()
        .unwrap()
        .contains("frame-ancestors 'self'"));
    assert_eq!(body, b"<html>draw.io</html>");
    let (_, _, body) = call(&srv, "/api/studio", Some(&token)).await;
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["drawio"]["installed"], "1.0.0");

    // Rien en dehors du dossier de draw.io, ni les fichiers de l'interface.
    for p in [
        "/studio/drawio/current",
        "/studio/drawio/../../neo.db",
        "/studio/other",
    ] {
        let (st, _, _) = call(&srv, p, None).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{p}");
    }
}
