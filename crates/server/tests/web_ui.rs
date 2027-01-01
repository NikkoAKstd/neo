//! The browser UI: `POST /auth/web/session` and the static files (in-process, no socket).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, Request, Response, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use neo_server::{router, AppState};
use neo_store::config::Config;
use neo_store::Store;
use serde_json::Value;
use tower::ServiceExt;

const LOGIN: &str = "alice@example.com";

struct Env {
    state: AppState,
    dir: tempfile::TempDir,
}

fn env() -> Env {
    env_with(|_| {})
}

fn env_with(tune: impl FnOnce(&mut Config)) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = "http://127.0.0.1:9/v1".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    tune(&mut cfg);
    let state = AppState::build(store, Arc::new(cfg), dir.path());
    Env { state, dir }
}

fn app_from(env: &Env, peer: &str) -> Router {
    let peer: SocketAddr = peer.parse().unwrap();
    router(env.state.clone()).layer(MockConnectInfo(peer))
}

async fn send(app: &Router, req: Request<Body>) -> Response<Body> {
    app.clone().oneshot(req).await.unwrap()
}

async fn text(resp: Response<Body>) -> String {
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(b.to_vec()).unwrap()
}

fn session_req(headers: &[(&str, &str)]) -> Request<Body> {
    let mut b = Request::post("/auth/web/session");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(Body::empty()).unwrap()
}

const GOOD: [(&str, &str); 2] = [("Tailscale-User-Login", LOGIN), ("X-Neo-Web", "1")];

#[tokio::test]
async fn web_session_gives_a_token_that_the_api_accepts() {
    let e = env();
    let app = app_from(&e, "127.0.0.1:40000");
    let resp = send(&app, session_req(&GOOD)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    let v: Value = serde_json::from_str(&text(resp).await).unwrap();
    assert_eq!(v["user_id"], LOGIN);
    assert!(
        v.get("refresh_token").is_none(),
        "no refresh token for a page"
    );
    let token = v["access_token"].as_str().unwrap();

    let me = send(
        &app,
        Request::get("/api/auth/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(me.status(), StatusCode::OK);
    let ticket = send(
        &app,
        Request::post("/api/auth/ws-ticket")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(ticket.status(), StatusCode::OK);
}

/// The page says what to do: which login to add, or that no proxy vouched for anyone.
#[tokio::test]
async fn web_session_says_why_a_visitor_is_refused() {
    let e = env();
    let app = app_from(&e, "127.0.0.1:40000");
    let r = send(
        &app,
        session_req(&[
            ("Tailscale-User-Login", "someone@example.org"),
            ("X-Neo-Web", "1"),
        ]),
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    let v: Value = serde_json::from_str(&text(r).await).unwrap();
    assert_eq!(v["detail"], "login not allowed");
    assert_eq!(v["login"], "someone@example.org");
    let r = send(&app, session_req(&[("X-Neo-Web", "1")])).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let v: Value = serde_json::from_str(&text(r).await).unwrap();
    assert_eq!(v, serde_json::json!({"detail": "missing identity"}));
}

#[tokio::test]
async fn a_refused_visitor_is_told_whom_to_ask() {
    let e = env_with(|c| c.auth.contact = Some(" it@example.org ".into()));
    let app = app_from(&e, "127.0.0.1:40000");
    let r = send(
        &app,
        session_req(&[
            ("Tailscale-User-Login", "someone@example.org"),
            ("X-Neo-Web", "1"),
        ]),
    )
    .await;
    let v: Value = serde_json::from_str(&text(r).await).unwrap();
    assert_eq!(v["contact"], "it@example.org");
}

#[tokio::test]
async fn web_session_refuses_what_a_cross_site_page_could_send() {
    let e = env();
    let app = app_from(&e, "127.0.0.1:40000");
    // No custom header: a cross-site form post.
    let r = send(&app, session_req(&[("Tailscale-User-Login", LOGIN)])).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // The browser says it is cross-site.
    for site in ["cross-site", "same-site", "none"] {
        let r = send(
            &app,
            session_req(&[
                ("Tailscale-User-Login", LOGIN),
                ("X-Neo-Web", "1"),
                ("Sec-Fetch-Site", site),
            ]),
        )
        .await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{site}");
    }
    // Same-origin is fine.
    let r = send(
        &app,
        session_req(&[
            ("Tailscale-User-Login", LOGIN),
            ("X-Neo-Web", "1"),
            ("Sec-Fetch-Site", "same-origin"),
        ]),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn web_session_needs_an_allowed_tailscale_identity_from_loopback() {
    let e = env();
    let app = app_from(&e, "127.0.0.1:40000");
    let none = send(&app, session_req(&[("X-Neo-Web", "1")])).await;
    assert_eq!(none.status(), StatusCode::FORBIDDEN);
    let other = send(
        &app,
        session_req(&[
            ("Tailscale-User-Login", "mallory@example.com"),
            ("X-Neo-Web", "1"),
        ]),
    )
    .await;
    assert_eq!(other.status(), StatusCode::FORBIDDEN);
    let funnel = send(
        &app,
        session_req(&[
            ("Tailscale-User-Login", LOGIN),
            ("X-Neo-Web", "1"),
            ("Tailscale-Funnel-Request", "?1"),
        ]),
    )
    .await;
    assert_eq!(funnel.status(), StatusCode::FORBIDDEN);
    let remote = app_from(&e, "203.0.113.9:40000");
    let r = send(&remote, session_req(&GOOD)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn pages_are_served_with_security_headers_and_the_api_keeps_its_404() {
    let e = env();
    let web = e.dir.path().join("web");
    std::fs::create_dir_all(web.join("chat")).unwrap();
    std::fs::write(web.join("index.html"), "<h1>neo</h1>").unwrap();
    std::fs::write(web.join("chat/index.html"), "<h1>chat</h1>").unwrap();
    let app = app_from(&e, "127.0.0.1:40000");

    let home = send(&app, Request::get("/").body(Body::empty()).unwrap()).await;
    assert_eq!(home.status(), StatusCode::OK);
    assert_eq!(
        home.headers()[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    let csp = home.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(csp.contains("frame-ancestors 'none'") && csp.contains("connect-src 'self'"));
    assert_eq!(home.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(text(home).await, "<h1>neo</h1>");

    let chat = send(&app, Request::get("/chat").body(Body::empty()).unwrap()).await;
    assert_eq!(text(chat).await, "<h1>chat</h1>");

    let head = send(&app, Request::head("/").body(Body::empty()).unwrap()).await;
    assert_eq!(head.status(), StatusCode::OK);
    assert!(text(head).await.is_empty());

    // The API is not shadowed by the UI.
    let api = send(
        &app,
        Request::get("/api/nothing-here")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(api.status(), StatusCode::NOT_FOUND);
    assert_eq!(text(api).await, r#"{"detail":"Not Found"}"#);
    let post = send(&app, Request::post("/chat").body(Body::empty()).unwrap()).await;
    assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
    let miss = send(
        &app,
        Request::get("/no/such/page").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(miss.status(), StatusCode::NOT_FOUND);
    let dotdot = send(
        &app,
        Request::get("/%2e%2e/neo.db").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(dotdot.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_an_installed_ui_every_unknown_path_is_the_json_404() {
    let e = env();
    let app = app_from(&e, "127.0.0.1:40000");
    let r = send(&app, Request::get("/").body(Body::empty()).unwrap()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(text(r).await, r#"{"detail":"Not Found"}"#);
}
