//! Marketplaces de plugins (routes `/api/dashboard/marketplaces*`) : authentification, sources
//! intégrées et personnalisées (jamais « vérifiées »), validation des adresses, installation fermée par
//! défaut. Aucun accès réseau (les catalogues eux-mêmes sont couverts par les tests du module).
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

struct Rest {
    app: axum::Router,
    token: String,
}

impl Rest {
    async fn send(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        auth: bool,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if auth {
            req = req.header(header::AUTHORIZATION, format!("Bearer {}", self.token));
        }
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let r = self
            .app
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let s = r.status();
        let b = r.into_body().collect().await.unwrap().to_bytes();
        (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }
}

async fn rest() -> (Srv, Rest) {
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let r = Rest {
        app: router(srv.state.clone()),
        token,
    };
    (srv, r)
}

#[tokio::test]
async fn every_route_needs_a_token() {
    let (_srv, r) = rest().await;
    for (m, u) in [
        ("GET", "/api/dashboard/marketplaces"),
        ("POST", "/api/dashboard/marketplaces"),
        ("DELETE", "/api/dashboard/marketplaces/mine"),
        ("GET", "/api/dashboard/marketplaces/hermes/plugins"),
        ("POST", "/api/dashboard/marketplaces/hermes/install"),
    ] {
        assert_eq!(
            r.send(m, u, None, false).await.0,
            StatusCode::UNAUTHORIZED,
            "{m} {u}"
        );
    }
}

#[tokio::test]
async fn built_in_and_custom_sources() {
    let (srv, r) = rest().await;
    let (s, v) = r
        .send("GET", "/api/dashboard/marketplaces", None, true)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["install_enabled"], false);
    let ids: Vec<&str> = v["marketplaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["hermes", "claude-code"]);

    // Une source ajoutée n'est jamais vérifiée ; son id vient du nom affiché.
    let add =
        json!({"label": "Ma Source", "format": "claude", "url": "https://example.com/m.json"});
    let (s, m) = r
        .send(
            "POST",
            "/api/dashboard/marketplaces",
            Some(add.clone()),
            true,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{m}");
    assert_eq!(
        (
            m["id"].as_str(),
            m["verified"].as_bool(),
            m["builtin"].as_bool()
        ),
        (Some("ma-source"), Some(false), Some(false))
    );
    assert_eq!(
        r.send("POST", "/api/dashboard/marketplaces", Some(add), true)
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert!(srv._dir.path().join("plugins/marketplaces.json").is_file());

    // Adresses refusées : http, identifiants, hôte interne, ni dépôt ni adresse, nom réservé.
    for bad in [
        json!({"label": "x", "url": "http://example.com/m.json"}),
        json!({"label": "x", "url": "https://u:p@example.com/m.json"}),
        json!({"label": "x", "url": "https://127.0.0.1/m.json"}),
        json!({"label": "x"}),
        json!({"label": "Hermes", "repo": "a/b"}),
        json!({"label": "x", "repo": "not a repo"}),
        json!({"label": "x", "format": "zip", "repo": "a/b"}),
    ] {
        let (s, _) = r
            .send(
                "POST",
                "/api/dashboard/marketplaces",
                Some(bad.clone()),
                true,
            )
            .await;
        assert!(
            s == StatusCode::BAD_REQUEST || s == StatusCode::CONFLICT,
            "{bad} -> {s}"
        );
    }

    // Les sources intégrées ne se retirent pas ; la nôtre, si.
    assert_eq!(
        r.send("DELETE", "/api/dashboard/marketplaces/neo", None, true)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        r.send(
            "DELETE",
            "/api/dashboard/marketplaces/ma-source",
            None,
            true
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, v) = r
        .send("GET", "/api/dashboard/marketplaces", None, true)
        .await;
    assert_eq!(v["marketplaces"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn unknown_marketplace_and_closed_install() {
    let (srv, r) = rest().await;
    let (s, _) = r
        .send(
            "GET",
            "/api/dashboard/marketplaces/nope/plugins",
            None,
            true,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Installation fermée par défaut : 403, et rien n'est écrit dans le stock de plugins.
    let (s, v) = r
        .send(
            "POST",
            "/api/dashboard/marketplaces/hermes/install",
            Some(json!({"name": "spotify"})),
            true,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert!(v["detail"]
        .as_str()
        .unwrap()
        .contains("plugins.install.enabled"));
    let n = std::fs::read_dir(srv._dir.path().join("plugins"))
        .map_or(0, |d| d.flatten().filter(|e| e.path().is_dir()).count());
    assert_eq!(n, 0);
}
