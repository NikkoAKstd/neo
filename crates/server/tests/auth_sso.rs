//! Single sign-on mode (`auth.identity_header`): the identity comes from the header of an authenticating
//! proxy next to the server (oauth2-proxy), not from Tailscale. In-process, no socket.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, Response, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use neo_server::{router, AppState};
use neo_store::config::Config;
use neo_store::Store;
use serde_json::Value;
use tower::ServiceExt;

struct Env {
    state: AppState,
    _dir: tempfile::TempDir,
}

fn env(logins: &[&str], header: Option<&str>) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = "http://127.0.0.1:9/v1".into();
    cfg.auth.allowed_logins = logins.iter().map(|s| (*s).to_owned()).collect();
    cfg.auth.identity_header = header.map(str::to_owned);
    let state = AppState::build(store, Arc::new(cfg), dir.path());
    Env { state, _dir: dir }
}

fn app_from(env: &Env, peer: &str) -> Router {
    let peer: SocketAddr = peer.parse().unwrap();
    router(env.state.clone()).layer(MockConnectInfo(peer))
}

async fn session(app: &Router, headers: &[(&str, &str)]) -> Response<Body> {
    let mut b = Request::post("/auth/web/session").header("X-Neo-Web", "1");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    app.clone()
        .oneshot(b.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn json(resp: Response<Body>) -> Value {
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&b).unwrap_or(Value::Null)
}

const HDR: &str = "x-forwarded-email";

#[tokio::test]
async fn the_sso_header_is_the_identity_and_tailscale_is_ignored() {
    let e = env(&["alice@corp.example"], Some(HDR));
    let app = app_from(&e, "127.0.0.1:40000");
    let r = session(&app, &[("X-Forwarded-Email", "Alice@Corp.Example")]).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await["user_id"], "alice@corp.example");
    // The Tailscale header means nothing in this mode: it cannot be used to get in.
    let r = session(&app, &[("Tailscale-User-Login", "alice@corp.example")]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // Not on the list.
    let r = session(&app, &[("X-Forwarded-Email", "mallory@corp.example")]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // No header at all.
    assert_eq!(session(&app, &[]).await.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_sso_header_is_trusted_from_loopback_only_and_only_once() {
    let e = env(&["alice@corp.example"], Some(HDR));
    // A peer that is not the proxy next to the server.
    let remote = app_from(&e, "10.1.2.3:40000");
    let r = session(&remote, &[("X-Forwarded-Email", "alice@corp.example")]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let app = app_from(&e, "127.0.0.1:40000");
    let r = session(
        &app,
        &[
            ("X-Forwarded-Email", "alice@corp.example"),
            ("X-Forwarded-Email", "alice@corp.example"),
        ],
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = session(
        &app,
        &[(
            "X-Forwarded-Email",
            "alice@corp.example,mallory@corp.example",
        )],
    )
    .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_domain_wildcard_admits_the_whole_company_under_each_ones_own_identity() {
    let e = env(&["*@corp.example"], Some(HDR));
    let app = app_from(&e, "127.0.0.1:40000");
    for who in ["alice@corp.example", "bob.smith@corp.example"] {
        let r = session(&app, &[("X-Forwarded-Email", who)]).await;
        assert_eq!(r.status(), StatusCode::OK, "{who}");
        assert_eq!(json(r).await["user_id"], who);
    }
    for who in [
        "eve@evil.example",
        "eve@corp.example.evil.example",
        "eve@sub.corp.example",
    ] {
        let r = session(&app, &[("X-Forwarded-Email", who)]).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{who}");
    }
}

#[tokio::test]
async fn without_the_option_nothing_changes() {
    let e = env(&["alice@corp.example"], None);
    let app = app_from(&e, "127.0.0.1:40000");
    let r = session(&app, &[("X-Forwarded-Email", "alice@corp.example")]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = session(&app, &[("Tailscale-User-Login", "alice@corp.example")]).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_token_is_renewed_only_while_the_proxy_vouches_for_the_person() {
    let alice = "alice@corp.example";
    for (header, vouched, status) in [
        (Some(HDR), None, StatusCode::FORBIDDEN),
        (
            Some(HDR),
            Some("mallory@corp.example"),
            StatusCode::FORBIDDEN,
        ),
        (Some(HDR), Some(alice), StatusCode::OK),
        // Reached through Tailscale, the way in is itself the proof.
        (None, None, StatusCode::OK),
    ] {
        let e = env(&[alice], header);
        let app = app_from(&e, "127.0.0.1:40000");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let pair = e.state.auth.tokens.issue(alice, now).await.unwrap();
        let mut b =
            Request::post("/auth/native/refresh").header("content-type", "application/json");
        if let Some(who) = vouched {
            b = b.header(HDR, who);
        }
        let body = serde_json::json!({"refresh_token": pair.refresh}).to_string();
        let r = app
            .oneshot(b.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), status, "{header:?} {vouched:?}");
    }
}
