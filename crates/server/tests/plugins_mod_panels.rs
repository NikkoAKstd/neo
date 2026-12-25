//! Mods : un panneau n'est servi que pour un plugin ACTIF dont l'humain a accordé le
//! consentement ; une page hostile est refusée ; un hook proposé n'entre dans la configuration qu'après
//! un clic explicite, et le texte de la commande vient du manifeste.
#![cfg(unix)]

mod support;

use std::fs;
use std::path::Path;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::Value;
use support::*;
use tower::ServiceExt;

const MANIFEST: &str = "name: couts\nversion: 1.0.0\ndescription: Un mod\nmod:\n  panels:\n    - id: couts\n      title: Coûts\n      entry: panels/couts.html\n      data: [session, theme]\n  hooks:\n    - event: turn_end\n      command: echo fini\n";
const PAGE: &str = "<!doctype html><html><body><p id=x>ok</p><script>parent.postMessage({},'*')</script></body></html>";

fn plugin(data: &Path, page: &str) {
    let d = data.join("plugins").join("couts");
    fs::create_dir_all(d.join("panels")).unwrap();
    fs::write(d.join("plugin.yaml"), MANIFEST).unwrap();
    fs::write(d.join("panels/couts.html"), page).unwrap();
}

async fn call(srv: &Srv, method: Method, uri: &str) -> (StatusCode, Value) {
    let t = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {t}"))
        .body(Body::empty())
        .unwrap();
    let r = router(srv.state.clone()).oneshot(req).await.unwrap();
    let s = r.status();
    let b = r.into_body().collect().await.unwrap().to_bytes();
    (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

const PANEL: &str = "/api/dashboard/agent-plugins/couts/mod/panels/couts";
const CONSENT: &str = "/api/dashboard/agent-plugins/couts/mod/panels/consent";
const HOOK: &str = "/api/dashboard/agent-plugins/couts/mod/hooks/0";

#[tokio::test]
async fn a_panel_needs_an_active_plugin_and_consent() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), PAGE);
    let srv = start_in(dir, vec![], |c| c.plugins.enabled = vec!["couts".into()]).await;
    // Actif, mais pas consenti.
    assert_eq!(
        call(&srv, Method::GET, PANEL).await.0,
        StatusCode::FORBIDDEN
    );
    let (_, v) = call(&srv, Method::GET, "/api/dashboard/mods").await;
    assert_eq!(v["mods"][0]["panels_consented"], false);
    assert!(!v.to_string().contains("postMessage"));
    // Consentement.
    assert_eq!(call(&srv, Method::POST, CONSENT).await.0, StatusCode::OK);
    let (s, v) = call(&srv, Method::GET, PANEL).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["html"].as_str().unwrap().contains("postMessage"));
    assert_eq!(v["data"], serde_json::json!(["session", "theme"]));
    // Retrait.
    assert_eq!(call(&srv, Method::DELETE, CONSENT).await.0, StatusCode::OK);
    assert_eq!(
        call(&srv, Method::GET, PANEL).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &srv,
            Method::GET,
            "/api/dashboard/agent-plugins/couts/mod/panels/autre"
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn an_inactive_plugin_serves_no_panel() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), PAGE);
    let srv = start_in(dir, vec![], |_| {}).await;
    assert_eq!(call(&srv, Method::POST, CONSENT).await.0, StatusCode::OK);
    assert_eq!(
        call(&srv, Method::GET, PANEL).await.0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn a_hostile_panel_is_refused() {
    for page in [
        "<script src=\"https://evil.example/x.js\"></script>",
        "<iframe src=\"about:blank\"></iframe>",
        "<form action=\"https://evil.example\"></form>",
        "<style>@import url(https://evil.example/a.css);</style>",
        "<meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\">",
        "<img src=\"https://evil.example/p.png\">",
    ] {
        let dir = tempfile::tempdir().unwrap();
        plugin(dir.path(), page);
        let srv = start_in(dir, vec![], |c| c.plugins.enabled = vec!["couts".into()]).await;
        call(&srv, Method::POST, CONSENT).await;
        let (s, v) = call(&srv, Method::GET, PANEL).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{page}");
        assert!(!v.to_string().contains("evil.example"), "{page}");
    }
}

#[tokio::test]
async fn a_symlinked_panel_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), PAGE);
    let page = dir.path().join("plugins/couts/panels/couts.html");
    fs::remove_file(&page).unwrap();
    fs::write(dir.path().join("secret.html"), "<p>secret</p>").unwrap();
    std::os::unix::fs::symlink(dir.path().join("secret.html"), &page).unwrap();
    let srv = start_in(dir, vec![], |c| c.plugins.enabled = vec!["couts".into()]).await;
    call(&srv, Method::POST, CONSENT).await;
    let (s, v) = call(&srv, Method::GET, PANEL).await;
    // Refusé en amont (plugin non actif) ou à la lecture : jamais servi.
    assert!(
        s == StatusCode::FORBIDDEN || s == StatusCode::UNPROCESSABLE_ENTITY,
        "{s}"
    );
    assert!(!v.to_string().contains("secret"));
}

#[tokio::test]
async fn a_proposed_hook_is_added_only_by_a_click() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), PAGE);
    let srv = start_in(dir, vec![], |_| {}).await;
    let (_, v) = call(&srv, Method::GET, "/api/dashboard/agent-plugins/couts/mod").await;
    assert_eq!(v["hooks"][0]["command"], "echo fini");
    assert_eq!(v["hooks"][0]["approved"], false);
    let (s, v) = call(&srv, Method::POST, HOOK).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["restart_required"], true);
    let (_, v) = call(&srv, Method::GET, "/api/dashboard/agent-plugins/couts/mod").await;
    assert_eq!(v["hooks"][0]["approved"], true);
    assert_eq!(
        call(
            &srv,
            Method::POST,
            "/api/dashboard/agent-plugins/couts/mod/hooks/9"
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(call(&srv, Method::DELETE, HOOK).await.0, StatusCode::OK);
    let (_, v) = call(&srv, Method::GET, "/api/dashboard/agent-plugins/couts/mod").await;
    assert_eq!(v["hooks"][0]["approved"], false);
}

#[tokio::test]
async fn a_modified_plugin_loses_its_consents() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), PAGE);
    let page = dir.path().join("plugins/couts/panels/couts.html");
    let srv = start_in(dir, vec![], |c| c.plugins.enabled = vec!["couts".into()]).await;
    call(&srv, Method::POST, CONSENT).await;
    call(&srv, Method::POST, HOOK).await;
    fs::write(&page, "<p>autre</p>").unwrap();
    let (_, v) = call(&srv, Method::GET, "/api/dashboard/agent-plugins/couts/mod").await;
    assert_eq!(v["panels_consented"], false);
    assert_eq!(v["hooks"][0]["approved"], false);
}
