//! HTTP tests of the native auth routes (in-process, no socket).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, Request, Response, StatusCode};
use axum::Router;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use http_body_util::BodyExt;
use neo_server::{router, AppState};
use neo_store::config::Config;
use neo_store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const LOGIN: &str = "alice@example.com";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-and-some-more-chars";
const REDIRECT: &str = "http://127.0.0.1:53682/callback";

struct Env {
    state: AppState,
    _dir: tempfile::TempDir,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = "http://127.0.0.1:9/v1".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build(store, Arc::new(cfg), dir.path());
    Env { state, _dir: dir }
}

fn app_from(env: &Env, peer: &str) -> Router {
    let peer: SocketAddr = peer.parse().unwrap();
    router(env.state.clone()).layer(MockConnectInfo(peer))
}

fn app(env: &Env) -> Router {
    app_from(env, "127.0.0.1:40000")
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn authorize_uri(redirect: &str, state: &str) -> String {
    format!(
        "/auth/native/authorize?code_challenge={}&code_challenge_method=S256&redirect_uri={}&state={}&provider=tailscale",
        challenge(VERIFIER),
        enc(redirect),
        enc(state)
    )
}

async fn send(app: &Router, req: Request<Body>) -> Response<Body> {
    app.clone().oneshot(req).await.unwrap()
}

async fn body_bytes(resp: Response<Body>) -> Vec<u8> {
    resp.into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

async fn json_body(resp: Response<Body>) -> Value {
    serde_json::from_slice(&body_bytes(resp).await).unwrap()
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

fn authorize_req(uri: &str, login: Option<&str>) -> Request<Body> {
    let mut b = Request::get(uri);
    if let Some(l) = login {
        b = b.header("Tailscale-User-Login", l);
    }
    b.body(Body::empty()).unwrap()
}

fn post_json(uri: &str, body: &Value) -> Request<Body> {
    Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn post_bearer(token: &str) -> Request<Body> {
    Request::post("/api/auth/ws-ticket")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

/// Recorded exchange `n` (0-based line) of auth_native.jsonl.
fn recorded(line: usize) -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/contract/recorded/auth_native.jsonl"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let v: Value = serde_json::from_str(&neo_testkit::with_our_names(
        text.lines().nth(line).unwrap(),
    ))
    .unwrap();
    v["http"].clone()
}

fn location(resp: &Response<Body>) -> String {
    resp.headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

fn query_param(url: &str, key: &str) -> String {
    let q = url.split_once('?').unwrap().1;
    let raw = q
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        .unwrap();
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .unwrap()
        .into_owned()
}

/// authorize -> code
async fn get_code(app: &Router) -> String {
    let resp = send(
        app,
        authorize_req(&authorize_uri(REDIRECT, "st4te"), Some(LOGIN)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    query_param(&location(&resp), "code")
}

async fn get_tokens(app: &Router) -> Value {
    let code = get_code(app).await;
    let resp = send(
        app,
        post_json(
            "/auth/native/token",
            &json!({"code": code, "code_verifier": VERIFIER}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    json_body(resp).await
}

#[tokio::test]
async fn providers_shape_matches_recording() {
    let e = env();
    let resp = send(&app(&e), get("/api/auth/providers")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let rec = recorded(0);
    assert_eq!(rec["status"], 200);
    neo_testkit::assert_same_shape(&json_body(resp).await, &rec["response"], &[]);
}

#[tokio::test]
async fn status_advertises_native_pkce() {
    let e = env();
    let resp = send(&app(&e), get("/api/status")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mut body = json_body(resp).await;
    assert_eq!(body["auth_flows"], json!(["native_pkce"]));
    assert_eq!(body["auth_required"], json!(true));
    // `tools` is our own addition (state of the tool daemon); everything
    // else keeps the recorded shape.
    assert_eq!(body["tools"]["state"], "disabled");
    body.as_object_mut().unwrap().remove("tools");
    neo_testkit::assert_same_shape(&body, &recorded(1)["response"], &[]);
}

#[tokio::test]
async fn full_native_flow_authorize_token_ticket() {
    let e = env();
    let app = app(&e);
    let uri = authorize_uri(REDIRECT, "st4te");
    let resp = send(&app, authorize_req(&uri, Some(LOGIN))).await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let loc = location(&resp);
    assert!(loc.starts_with(&format!("{REDIRECT}?code=")), "{loc}");
    assert_eq!(query_param(&loc, "state"), "st4te");
    assert!(body_bytes(resp).await.is_empty());
    let code = query_param(&loc, "code");

    let resp = send(
        &app,
        post_json(
            "/auth/native/token",
            &json!({"code": code, "code_verifier": VERIFIER}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let tokens = json_body(resp).await;
    let rec = recorded(4);
    neo_testkit::assert_same_shape(&tokens, &rec["response"], &[]);
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["user_id"], LOGIN);

    let resp = send(&app, post_bearer(tokens["access_token"].as_str().unwrap())).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let ticket = json_body(resp).await;
    neo_testkit::assert_same_shape(&ticket, &recorded(6)["response"], &[]);
    assert_eq!(ticket["ttl_seconds"], 30);

    // refresh shape (recorded line 6, index 5)
    let resp = send(
        &app,
        post_json(
            "/auth/native/refresh",
            &json!({"refresh_token": tokens["refresh_token"], "provider": "tailscale"}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    neo_testkit::assert_same_shape(&json_body(resp).await, &recorded(5)["response"], &[]);
}

#[tokio::test]
async fn authorize_without_tailscale_header_is_denied_not_redirected() {
    let e = env();
    let resp = send(
        &app(&e),
        authorize_req(&authorize_uri(REDIRECT, "st4te"), None),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn authorize_with_non_loopback_redirect_is_rejected() {
    let e = env();
    for bad in [
        "https://evil.example/callback",
        "http://evil.example:80/callback",
        "http://127.0.0.1.evil.example:80/cb",
        "http://127.0.0.1:53682",
        "javascript:alert(1)",
    ] {
        let resp = send(
            &app(&e),
            authorize_req(&authorize_uri(bad, "s"), Some(LOGIN)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad}");
        assert!(resp.headers().get(header::LOCATION).is_none(), "{bad}");
    }
    assert_eq!(e.state.auth.codes.len(), 0);
}

#[tokio::test]
async fn authorize_from_non_loopback_peer_is_denied() {
    let e = env();
    let a = app_from(&e, "100.64.0.7:40000");
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, "s"), Some(LOGIN)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn authorize_denies_login_not_in_allowlist() {
    let e = env();
    let resp = send(
        &app(&e),
        authorize_req(&authorize_uri(REDIRECT, "s"), Some("mallory@example.com")),
    )
    .await;
    // Denied with `access_denied` (never a code).
    assert_eq!(resp.status(), StatusCode::FOUND);
    assert!(!location(&resp).contains("code="));
}

#[tokio::test]
async fn authorize_denied_creates_no_state() {
    let e = env();
    let before = e.state.auth.codes.len();
    let uri = authorize_uri(REDIRECT, "s");
    let a = app(&e);
    for _ in 0..20 {
        send(&a, authorize_req(&uri, None)).await;
        send(&a, authorize_req(&uri, Some("mallory@example.com"))).await;
        send(
            &app_from(&e, "100.64.0.7:1"),
            authorize_req(&uri, Some(LOGIN)),
        )
        .await;
        let mut r = authorize_req(&uri, Some(LOGIN));
        r.headers_mut()
            .insert("Tailscale-Funnel-Request", "?1".parse().unwrap());
        send(&a, r).await;
    }
    assert_eq!(e.state.auth.codes.len(), before);
}

#[tokio::test]
async fn token_endpoint_wrong_verifier_burns_code() {
    let e = env();
    let a = app(&e);
    let code = get_code(&a).await;
    let wrong = "another-verifier-that-is-long-enough-to-be-valid-0123456789";
    let resp = send(
        &a,
        post_json(
            "/auth/native/token",
            &json!({"code": code, "code_verifier": wrong}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let resp = send(
        &a,
        post_json(
            "/auth/native/token",
            &json!({"code": code, "code_verifier": VERIFIER}),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ws_ticket_requires_valid_bearer() {
    let e = env();
    let a = app(&e);
    let tokens = get_tokens(&a).await;

    // missing
    let r = Request::post("/api/auth/ws-ticket")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&a, r).await.status(), StatusCode::UNAUTHORIZED);
    // malformed
    for h in ["Basic abc", "Bearer", "Bearer ", "bearer", "Token xyz"] {
        let r = Request::post("/api/auth/ws-ticket")
            .header(header::AUTHORIZATION, h)
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&a, r).await.status(), StatusCode::UNAUTHORIZED, "{h}");
    }
    // wrong
    assert_eq!(
        send(&a, post_bearer("not-a-token")).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let wrong = URL_SAFE_NO_PAD.encode([7u8; 32]);
    assert_eq!(
        send(&a, post_bearer(&wrong)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // expired: issued 13 h ago
    let old = neo_server_now() - 13 * 3600;
    let pair = e.state.auth.tokens.issue(LOGIN, old).await.unwrap();
    assert_eq!(
        send(&a, post_bearer(&pair.access)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // a refresh token is not a bearer
    assert_eq!(
        send(&a, post_bearer(tokens["refresh_token"].as_str().unwrap()))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    // the valid one works
    assert_eq!(
        send(&a, post_bearer(tokens["access_token"].as_str().unwrap()))
            .await
            .status(),
        StatusCode::OK
    );
}

fn neo_server_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn oversized_auth_body_is_rejected() {
    let e = env();
    let a = app(&e);
    let big = json!({"code": "x".repeat(5000), "code_verifier": "y"});
    let resp = send(&a, post_json("/auth/native/token", &big)).await;
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let big = json!({"refresh_token": "x".repeat(5000)});
    let resp = send(&a, post_json("/auth/native/refresh", &big)).await;
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    // oversized authorize query
    let long = format!("{}&junk={}", authorize_uri(REDIRECT, "s"), "a".repeat(3000));
    let resp = send(&a, authorize_req(&long, Some(LOGIN))).await;
    assert_eq!(resp.status(), StatusCode::URI_TOO_LONG);
    assert!(resp.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn refresh_rotation_and_reuse_over_http() {
    let e = env();
    let a = app(&e);
    let t1 = get_tokens(&a).await;
    let r1 = t1["refresh_token"].as_str().unwrap().to_owned();
    let refresh = |tok: String| post_json("/auth/native/refresh", &json!({"refresh_token": tok}));

    let resp = send(&a, refresh(r1.clone())).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let t2 = json_body(resp).await;
    assert_ne!(t2["refresh_token"], t1["refresh_token"]);
    assert_ne!(t2["access_token"], t1["access_token"]);
    let r2 = t2["refresh_token"].as_str().unwrap().to_owned();
    let a2 = t2["access_token"].as_str().unwrap().to_owned();
    assert_eq!(send(&a, post_bearer(&a2)).await.status(), StatusCode::OK);

    // replay of the rotated token: 401 and the family is revoked
    assert_eq!(
        send(&a, refresh(r1)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&a, refresh(r2)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&a, post_bearer(&a2)).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn redirect_params_are_percent_encoded() {
    let e = env();
    let a = app(&e);
    let state = "a&b#c d\"e<f>=%/?+";
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, state), Some(LOGIN)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let loc = location(&resp);
    let tail = &loc[REDIRECT.len()..];
    for c in ['#', ' ', '"', '<', '>'] {
        assert!(!tail.contains(c), "raw {c:?} in {loc}");
    }
    // `+`, `%` and `=` of the state are encoded too.
    for enc in ["%2B", "%25", "%3D"] {
        assert!(tail.contains(enc), "{enc} missing in {loc}");
    }
    assert_eq!(tail.matches('&').count(), 1, "{loc}");
    assert_eq!(tail.matches('?').count(), 1, "{loc}");
    assert_eq!(query_param(&loc, "state"), state);
    assert!(body_bytes(resp).await.is_empty());

    // non-ASCII state is refused (state is printable ASCII by design)
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, "caf\u{e9}"), Some(LOGIN)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn redirect_uri_with_existing_query_uses_ampersand() {
    let e = env();
    let a = app(&e);
    // The validator only forbids `?` in the authority: a query in the path
    // part is accepted and the `code` is appended with `&`.
    let resp = send(
        &a,
        authorize_req(
            &authorize_uri("http://127.0.0.1:53682/callback?x=1", "s"),
            Some(LOGIN),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let loc = location(&resp);
    assert!(
        loc.starts_with("http://127.0.0.1:53682/callback?x=1&code="),
        "{loc}"
    );
}

#[tokio::test]
async fn token_and_ticket_responses_are_no_store() {
    let e = env();
    let a = app(&e);
    let code = get_code(&a).await;
    let resp = send(
        &a,
        post_json(
            "/auth/native/token",
            &json!({"code": code, "code_verifier": VERIFIER}),
        ),
    )
    .await;
    let h = resp.headers().clone();
    let tokens = json_body(resp).await;
    assert_eq!(h[header::CACHE_CONTROL], "no-store");
    assert_eq!(h[header::PRAGMA], "no-cache");

    let resp = send(
        &a,
        post_json(
            "/auth/native/refresh",
            &json!({"refresh_token": tokens["refresh_token"]}),
        ),
    )
    .await;
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(resp.headers()[header::PRAGMA], "no-cache");

    let resp = send(&a, post_bearer(tokens["access_token"].as_str().unwrap())).await;
    // the first access token is still valid after refresh (only the refresh rotates)
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(resp.headers()[header::PRAGMA], "no-cache");

    // errors too
    let resp = send(&a, post_bearer("nope")).await;
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn error_bodies_do_not_echo_input() {
    let e = env();
    let a = app(&e);
    let marker = "ZZ-SECRET-MARKER-ZZ";
    let mut bodies = Vec::new();
    // authorize errors
    for (uri, login) in [
        // (a denied login with a VALID redirect/state is a 302 whose state is
        // echoed in `Location` only, covered by the access_denied tests)
        (
            authorize_uri(&format!("https://{marker}.test/cb"), marker),
            Some("mallory@example.com"),
        ),
        (authorize_uri(&format!("https://{marker}.test/cb"), "s"), Some(LOGIN)),
        (
            format!("/auth/native/authorize?code_challenge={marker}&code_challenge_method=S256&redirect_uri={}&state=s", enc(REDIRECT)),
            Some(LOGIN),
        ),
        (
            format!("/auth/native/authorize?code_challenge_method={marker}"),
            Some(LOGIN),
        ),
    ] {
        let resp = send(&a, authorize_req(&uri, login)).await;
        assert!(resp.status().is_client_error());
        bodies.push(body_bytes(resp).await);
    }
    let resp = send(
        &a,
        post_json(
            "/auth/native/token",
            &json!({"code": marker, "code_verifier": marker}),
        ),
    )
    .await;
    bodies.push(body_bytes(resp).await);
    let resp = send(
        &a,
        post_json("/auth/native/refresh", &json!({"refresh_token": marker})),
    )
    .await;
    bodies.push(body_bytes(resp).await);
    let resp = send(
        &a,
        Request::post("/auth/native/token")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!("{{\"code\": \"{marker}\"")))
            .unwrap(),
    )
    .await;
    bodies.push(body_bytes(resp).await);
    let resp = send(&a, post_bearer(marker)).await;
    bodies.push(body_bytes(resp).await);
    // 403: a missing identity header, the marker only in `state`.
    let resp = send(&a, authorize_req(&authorize_uri(REDIRECT, marker), None)).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let forbidden = body_bytes(resp).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&forbidden).unwrap(),
        json!({"detail": "forbidden"}),
        "exactly the fixed 403 body"
    );
    bodies.push(forbidden);

    for b in bodies {
        let text = String::from_utf8(b).unwrap();
        assert!(!text.contains(marker), "echoed input: {text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert!(v["detail"].is_string(), "{text}");
    }
}

// ---- allowlist enforced on every authenticated path ----

/// Same database, but with `logins` as the allowlist (models a restart after
/// editing `auth.allowed_logins`).
fn restarted_with(env: &Env, logins: &[&str]) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = "http://127.0.0.1:9/v1".into();
    cfg.auth.allowed_logins = logins.iter().map(|s| (*s).to_owned()).collect();
    let state = AppState::build(env.state.store.clone(), Arc::new(cfg), dir.path());
    Env { state, _dir: dir }
}

fn get_bearer(uri: &str, token: &str) -> Request<Body> {
    Request::get(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

fn refresh_req(refresh: &str) -> Request<Body> {
    post_json("/auth/native/refresh", &json!({ "refresh_token": refresh }))
}

#[tokio::test]
async fn removed_login_cannot_refresh() {
    let e = env();
    let tokens = get_tokens(&app(&e)).await;
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    let refresh = tokens["refresh_token"].as_str().unwrap().to_owned();

    let e2 = restarted_with(&e, &["bob@example.com"]);
    let a2 = app(&e2);
    let resp = send(&a2, refresh_req(&refresh)).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(resp).await, json!({"detail": "forbidden"}));

    // The family is revoked: the old access token is dead, even if the login
    // comes back, and the refresh token cannot be reused.
    let e3 = restarted_with(&e, &[LOGIN]);
    let a3 = app(&e3);
    let resp = send(&a3, post_bearer(&access)).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let resp = send(&a3, refresh_req(&refresh)).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn removed_login_cannot_get_ws_ticket() {
    let e = env();
    let access = get_tokens(&app(&e)).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let a2 = app(&restarted_with(&e, &["bob@example.com"]));
    let resp = send(&a2, post_bearer(&access)).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        resp.headers().get(header::WWW_AUTHENTICATE).unwrap(),
        "Bearer"
    );
    assert!(json_body(resp).await.get("ticket").is_none());
}

#[tokio::test]
async fn removed_login_cannot_read_system_stats() {
    let e = env();
    let access = get_tokens(&app(&e)).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let a2 = app(&restarted_with(&e, &[]));
    let resp = send(&a2, get_bearer("/api/system/stats", &access)).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        resp.headers().get(header::WWW_AUTHENTICATE).unwrap(),
        "Bearer"
    );
}

#[tokio::test]
async fn allowed_login_is_unaffected_by_the_checks() {
    let e = env();
    let a = app(&e);
    let tokens = get_tokens(&a).await;
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let resp = send(&a, refresh_req(refresh)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let new = json_body(resp).await;
    let access = new["access_token"].as_str().unwrap();
    assert_eq!(send(&a, post_bearer(access)).await.status(), StatusCode::OK);
    let resp = send(&a, get_bearer("/api/system/stats", access)).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn login_match_is_case_insensitive_everywhere() {
    let e = env();
    let e = restarted_with(&e, &["Alice@Example.COM"]);
    let a = app(&e);
    // The Tailscale header (LOGIN) differs in case from the allowlist entry.
    let tokens = get_tokens(&a).await;
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let resp = send(&a, refresh_req(refresh)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let access = json_body(resp).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        send(&a, post_bearer(&access)).await.status(),
        StatusCode::OK
    );
    let resp = send(&a, get_bearer("/api/system/stats", &access)).await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Tokens stored under one spelling stay valid after the allowlist entry
    // is re-spelled in another case.
    let plain = env();
    let tokens = get_tokens(&app(&plain)).await;
    let a2 = app(&restarted_with(&plain, &["ALICE@EXAMPLE.COM"]));
    let access = tokens["access_token"].as_str().unwrap();
    assert_eq!(
        send(&a2, post_bearer(access)).await.status(),
        StatusCode::OK
    );
    let resp = send(&a2, refresh_req(tokens["refresh_token"].as_str().unwrap())).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

// ---- duplicate params, streamed oversized body, token kinds, bearer scheme ----

#[tokio::test]
async fn duplicate_authorize_params_are_rejected_and_create_no_state() {
    let e = env();
    let a = app(&e);
    let base = authorize_uri(REDIRECT, "s");
    let dup_redirect = format!("{base}&redirect_uri={}", enc("http://127.0.0.1:1/other"));
    let dup_challenge = format!("{base}&code_challenge={}", challenge(VERIFIER));
    for uri in [dup_redirect, dup_challenge] {
        let resp = send(&a, authorize_req(&uri, Some(LOGIN))).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
        assert!(resp.headers().get(header::LOCATION).is_none());
        assert_eq!(e.state.auth.codes.len(), 0, "no pending/code created");
    }
}

#[tokio::test]
async fn oversized_streamed_body_without_content_length_is_rejected() {
    let e = env();
    let a = app(&e);
    // 8 chunks of 1 KiB: no Content-Length is known up front.
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> =
        (0..8).map(|_| Ok(vec![b'x'; 1024])).collect();
    let req = Request::post("/auth/native/token")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from_stream(futures::stream::iter(chunks)))
        .unwrap();
    assert!(req.headers().get(header::CONTENT_LENGTH).is_none());
    let resp = send(&a, req).await;
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn refresh_token_is_not_a_bearer_for_system_stats() {
    let e = env();
    let a = app(&e);
    let tokens = get_tokens(&a).await;
    let resp = send(
        &a,
        get_bearer(
            "/api/system/stats",
            tokens["refresh_token"].as_str().unwrap(),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let resp = send(
        &a,
        get_bearer(
            "/api/system/stats",
            tokens["access_token"].as_str().unwrap(),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn bearer_scheme_is_case_insensitive_with_exactly_one_space() {
    let e = env();
    let a = app(&e);
    let access = get_tokens(&a).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let status = |h: String| {
        let a = a.clone();
        async move {
            let r = Request::get("/api/system/stats")
                .header(header::AUTHORIZATION, h)
                .body(Body::empty())
                .unwrap();
            send(&a, r).await.status()
        }
    };
    for scheme in ["Bearer", "bearer", "BEARER", "bEaReR"] {
        assert_eq!(
            status(format!("{scheme} {access}")).await,
            StatusCode::OK,
            "{scheme}"
        );
    }
    for bad in [
        format!("Bearer  {access}"),
        format!("Bearer\t{access}"),
        format!("Bearer{access}"),
        format!("Bearerx {access}"),
        "Bearer ".to_owned(),
        "bearer".to_owned(),
    ] {
        assert_eq!(
            status(bad.clone()).await,
            StatusCode::UNAUTHORIZED,
            "{bad:?}"
        );
    }
}

// ---- CSPRNG failure fails closed (HTTP 500, fixed body, no partial state) ----

fn failing_rng(_: &mut [u8]) -> Result<(), neo_server::auth::AuthError> {
    Err(neo_server::auth::AuthError::Rng)
}

/// Same store, but with failing random sources on the chosen services.
fn with_failing_rng(env: &Env, codes: bool, tokens: bool) -> Env {
    use neo_server::app::AuthState;
    use neo_server::auth::{CodeStore, TokenService};
    let mut state = env.state.clone();
    let mut c = CodeStore::new();
    if codes {
        c = c.with_rng(failing_rng);
    }
    let mut t = TokenService::new(env.state.store.clone());
    if tokens {
        t = t.with_rng(failing_rng);
    }
    state.auth = Arc::new(AuthState {
        codes: c,
        tokens: t,
    });
    Env {
        state,
        _dir: tempfile::tempdir().unwrap(),
    }
}

async fn assert_internal(resp: Response<Body>) {
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(resp.headers().get(header::LOCATION).is_none());
    assert_eq!(json_body(resp).await, json!({"detail": "internal error"}));
}

#[tokio::test]
async fn rng_failure_answers_500_on_every_auth_route() {
    let good = env();
    let tokens = get_tokens(&app(&good)).await;
    let refresh = tokens["refresh_token"].as_str().unwrap().to_owned();
    let access = tokens["access_token"].as_str().unwrap().to_owned();

    // authorize: failing code store, nothing registered.
    let bad = with_failing_rng(&good, true, false);
    let resp = send(
        &app(&bad),
        authorize_req(&authorize_uri(REDIRECT, "s"), Some(LOGIN)),
    )
    .await;
    assert_internal(resp).await;
    assert_eq!(bad.state.auth.codes.len(), 0);

    // token: a valid code, but the token service cannot draw secrets.
    let bad = with_failing_rng(&good, false, true);
    let code = get_code(&app(&bad)).await;
    let body = json!({"code": code, "code_verifier": VERIFIER});
    assert_internal(send(&app(&bad), post_json("/auth/native/token", &body)).await).await;

    // refresh: 500, and the presented refresh token was not rotated.
    assert_internal(send(&app(&bad), refresh_req(&refresh)).await).await;
    let resp = send(&app(&good), refresh_req(&refresh)).await;
    assert_eq!(resp.status(), StatusCode::OK, "refresh token still valid");

    // ws-ticket: authenticated fine, ticket cannot be minted.
    assert_internal(send(&app(&bad), post_bearer(&access)).await).await;
}

// ---- Access_denied redirect and per-login cap ----

const MALLORY: &str = "mallory@example.com";

fn assert_no_store_headers(resp: &Response<Body>) {
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(resp.headers()["referrer-policy"], "no-referrer");
}

#[tokio::test]
async fn denied_login_with_valid_redirect_gets_access_denied_302() {
    let e = env();
    let resp = send(
        &app(&e),
        authorize_req(&authorize_uri(REDIRECT, "st4te"), Some(MALLORY)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    assert_no_store_headers(&resp);
    let loc = location(&resp);
    assert!(loc.starts_with(&format!("{REDIRECT}?")), "{loc}");
    assert_eq!(query_param(&loc, "error"), "access_denied");
    assert_eq!(query_param(&loc, "state"), "st4te");
    assert!(!loc.contains("code="), "{loc}");
    assert!(body_bytes(resp).await.is_empty());
}

#[tokio::test]
async fn access_denied_redirect_encodes_state_and_creates_no_state() {
    let e = env();
    let a = app(&e);
    let state = "a&b#c d\"e<f>=%";
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, state), Some(MALLORY)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    let loc = location(&resp);
    let q = loc.split_once('?').unwrap().1;
    assert_eq!(q.split('&').count(), 2, "state fully encoded: {loc}");
    assert!(!loc.contains('#') && !loc.contains(' ') && !loc.contains('"') && !loc.contains('<'));
    assert_eq!(query_param(&loc, "state"), state);
    // Non-ASCII state is refused by the validator: 400, no redirect.
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, "é"), Some(MALLORY)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
    // Existing query in the redirect: `&` join.
    let r = "http://127.0.0.1:53682/cb?x=1";
    let resp = send(&a, authorize_req(&authorize_uri(r, "s"), Some(MALLORY))).await;
    assert!(location(&resp).starts_with(&format!("{r}&error=access_denied&state=s")));
    assert_eq!(e.state.auth.codes.len(), 0);
}

#[tokio::test]
async fn missing_header_is_still_403_without_location() {
    let e = env();
    let resp = send(&app(&e), authorize_req(&authorize_uri(REDIRECT, "s"), None)).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get(header::LOCATION).is_none());
    assert_eq!(json_body(resp).await, json!({"detail": "forbidden"}));
}

#[tokio::test]
async fn non_loopback_peer_with_header_is_still_403() {
    let e = env();
    for peer in ["100.64.0.7:40000", "[2001:db8::1]:40000"] {
        let a = app_from(&e, peer);
        let resp = send(
            &a,
            authorize_req(&authorize_uri(REDIRECT, "s"), Some(MALLORY)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{peer}");
        assert!(resp.headers().get(header::LOCATION).is_none());
    }
    // Funnel too.
    let mut r = authorize_req(&authorize_uri(REDIRECT, "s"), Some(MALLORY));
    r.headers_mut()
        .insert("Tailscale-Funnel-Request", "?1".parse().unwrap());
    let resp = send(&app(&e), r).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn duplicate_header_is_still_403() {
    let e = env();
    let mut r = authorize_req(&authorize_uri(REDIRECT, "s"), Some(MALLORY));
    r.headers_mut()
        .append("Tailscale-User-Login", LOGIN.parse().unwrap());
    let resp = send(&app(&e), r).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get(header::LOCATION).is_none());
    // Comma list: also uniform 403.
    let r = authorize_req(&authorize_uri(REDIRECT, "s"), Some("mallory@example.com,x"));
    let resp = send(&app(&e), r).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn denied_login_with_invalid_redirect_is_400_not_a_redirect() {
    let e = env();
    for bad in [
        "https://127.0.0.1:53682/callback",
        "http://127.0.0.1.evil.test/",
        "http://127.0.0.1:53682@evil.test/cb",
        "http://user@127.0.0.1:53682/cb",
        "http://127.0.0.1:53682/cb#frag",
        "https://evil.example/callback",
    ] {
        let resp = send(
            &app(&e),
            authorize_req(&authorize_uri(bad, "s"), Some(MALLORY)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{bad}");
        assert!(resp.headers().get(header::LOCATION).is_none(), "{bad}");
    }
    assert_eq!(e.state.auth.codes.len(), 0);
}

#[tokio::test]
async fn denied_login_with_invalid_state_or_challenge_is_400() {
    let e = env();
    let a = app(&e);
    let long = "s".repeat(513);
    for st in ["", long.as_str(), "tab\there"] {
        let resp = send(
            &a,
            authorize_req(&authorize_uri(REDIRECT, st), Some(MALLORY)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{st:?}");
        assert!(resp.headers().get(header::LOCATION).is_none());
    }
    let bad_chal = authorize_uri(REDIRECT, "s").replace(&challenge(VERIFIER), "short");
    let resp = send(&a, authorize_req(&bad_chal, Some(MALLORY))).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
    let bad_method = authorize_uri(REDIRECT, "s").replace("S256", "plain");
    let resp = send(&a, authorize_req(&bad_method, Some(MALLORY))).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn allowed_login_flow_unchanged() {
    let e = env();
    let a = app(&e);
    let tokens = get_tokens(&a).await;
    let resp = send(&a, post_bearer(tokens["access_token"].as_str().unwrap())).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(json_body(resp).await["ticket"].is_string());
}

#[tokio::test]
async fn ninth_live_code_for_a_login_is_429_with_fixed_body_and_retry_after() {
    let e = env();
    let a = app(&e);
    for _ in 0..8 {
        get_code(&a).await;
    }
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, "st4te"), Some(LOGIN)),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(resp.headers()[header::RETRY_AFTER], "120");
    assert!(resp.headers().get(header::LOCATION).is_none());
    assert_eq!(
        json_body(resp).await,
        json!({"detail": "too many requests"})
    );
}

#[tokio::test]
async fn too_many_codes_leaves_no_pending_state_and_no_code() {
    let e = env();
    let a = app(&e);
    for _ in 0..8 {
        get_code(&a).await;
    }
    for _ in 0..20 {
        let resp = send(
            &a,
            authorize_req(&authorize_uri(REDIRECT, "s"), Some(LOGIN)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(e.state.auth.codes.len(), 8, "only the 8 live codes");
}

#[tokio::test]
async fn quota_is_per_login_and_case_insensitive_over_http() {
    let base = env();
    let e = restarted_with(&base, &[LOGIN, "bob@example.com"]);
    let a = app(&e);
    // Header spelling differs; the canonical allowlist spelling is stored.
    for i in 0..8 {
        let l = if i % 2 == 0 {
            LOGIN
        } else {
            "ALICE@example.com"
        };
        let resp = send(&a, authorize_req(&authorize_uri(REDIRECT, "s"), Some(l))).await;
        assert_eq!(resp.status(), StatusCode::FOUND);
    }
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, "s"), Some("Alice@Example.com")),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let resp = send(
        &a,
        authorize_req(&authorize_uri(REDIRECT, "s"), Some("bob@example.com")),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FOUND);
}

#[tokio::test]
async fn access_denied_does_not_consume_login_quota() {
    let e = env();
    let a = app(&e);
    for _ in 0..30 {
        let resp = send(
            &a,
            authorize_req(&authorize_uri(REDIRECT, "s"), Some(MALLORY)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::FOUND);
    }
    assert_eq!(e.state.auth.codes.len(), 0);
    for _ in 0..8 {
        get_code(&a).await;
    }
}

/// Routes that hermex calls while connecting: `/api/health` (public), `/api/auth/me` and
/// `/api/profiles/active` (signed in).
#[tokio::test]
async fn hermex_connection_routes() {
    let e = env();
    let app = app(&e);

    let resp = send(&app, get("/api/health")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let health = json_body(resp).await;
    assert_eq!(health["ok"], true);
    assert_eq!(health["auth_required"], true);
    assert!(health["version"].as_str().is_some_and(|v| !v.is_empty()));
    // The commit this binary was built from, to tell what runs on a host.
    let commit = health["commit"].as_str().unwrap_or_default();
    assert!(!commit.is_empty(), "{health}");
    assert!(
        commit == "unknown" || commit.chars().take(12).all(|c| c.is_ascii_hexdigit()),
        "{commit}"
    );

    for uri in ["/api/auth/me", "/api/profiles/active"] {
        let resp = send(&app, get(uri)).await;
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "{uri} without a token"
        );
    }

    let tokens = get_tokens(&app).await;
    let bearer = format!("Bearer {}", tokens["access_token"].as_str().unwrap());
    let signed = |uri: &str| {
        Request::get(uri)
            .header(header::AUTHORIZATION, bearer.clone())
            .body(Body::empty())
            .unwrap()
    };

    let me = json_body(send(&app, signed("/api/auth/me")).await).await;
    // Hermex checks that these two match the token response.
    assert_eq!(me["provider"], tokens["provider"]);
    assert_eq!(me["user_id"], tokens["user_id"]);
    assert_eq!(me["user_id"], LOGIN);

    let active = json_body(send(&app, signed("/api/profiles/active")).await).await;
    assert_eq!(active, json!({"active": "default", "current": "default"}));
}
