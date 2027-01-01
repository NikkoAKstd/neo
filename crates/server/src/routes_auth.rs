//! Native OAuth2 (PKCE, RFC 8252 loopback) HTTP routes.
//!
//! Wire shapes: `tests/contract/recorded/auth_native.jsonl` lines 5-7
//! (token/refresh: JSON bodies, `{access_token, refresh_token, token_type,
//! expires_at, provider, user_id}`; ws-ticket: `{ticket, ttl_seconds}`).
//! The recorded Python server authenticates with a password form; here the
//! user is proven by the Tailscale identity, so `authorize` answers `302`
//! straight to the loopback redirect (no HTML ever carries the redirect or
//! the state).
//!
//! Errors are `{"detail": "<fixed message>"}`: never any caller input.

use std::net::SocketAddr;

use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Query, State};
use axum::http::header::{
    HeaderValue, AUTHORIZATION, CACHE_CONTROL, LOCATION, PRAGMA, RETRY_AFTER, WWW_AUTHENTICATE,
};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::{now_secs, AppState};
use crate::auth::codes::valid_client_state;
use crate::auth::identity::login_allowed;
use crate::auth::pkce::is_valid_challenge;
use crate::auth::{
    request_identity, validate_loopback_redirect, AuthError, Identity, TokenPair, LOCAL_LOGIN,
};
use crate::status::PROVIDER;

/// Maximum body of an auth request.
pub const MAX_BODY: usize = 4096;
/// Maximum query string of the authorize request.
pub const MAX_QUERY: usize = 2048;

/// Everything but RFC 3986 unreserved characters is percent-encoded.
const ENCODE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Error response with a fixed message.
pub struct ApiError {
    status: StatusCode,
    detail: &'static str,
    /// Attach `Retry-After` (set only by [`ApiError::too_many_requests`]).
    retry_after: bool,
}

impl ApiError {
    const fn new(status: StatusCode, detail: &'static str) -> Self {
        Self {
            status,
            detail,
            retry_after: false,
        }
    }

    /// 429 carrying `Retry-After` (codes live CODE_TTL_SECS, 120 s).
    const fn too_many_requests() -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            detail: "too many requests",
            retry_after: true,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, Json(json!({ "detail": self.detail }))).into_response();
        if self.retry_after {
            resp.headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from_static("120"));
        }
        if self.status == StatusCode::UNAUTHORIZED {
            resp.headers_mut()
                .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        resp
    }
}

fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden")
}

fn unauthorized() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "invalid or expired token")
}

/// Refusal of a WebSocket upgrade: missing, unknown, expired or reused ticket.
pub(crate) fn invalid_ticket() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "invalid or expired ticket")
}

fn internal() -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

fn bad_body(rej: JsonRejection) -> ApiError {
    match rej.status() {
        StatusCode::PAYLOAD_TOO_LARGE => {
            ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "request body too large")
        }
        StatusCode::UNSUPPORTED_MEDIA_TYPE => ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content type must be application/json",
        ),
        _ => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid request body"),
    }
}

#[derive(Deserialize)]
pub struct AuthorizeParams {
    code_challenge: String,
    code_challenge_method: String,
    redirect_uri: String,
    state: String,
    // `provider` is sent by the app and ignored (single provider).
}

/// `GET /auth/native/authorize`
pub async fn authorize(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, ApiError> {
    // 1. Identity first: nothing else is touched for an unauthenticated peer.
    // A well-formed loopback request from a login that is merely not on the
    // allowlist is told so (`access_denied`) once its redirect is validated;
    // every other identity failure is the uniform 403.
    let identity = request_identity(&headers, peer, &app.config.auth);
    if let Ok(l) = &identity {
        app.governance.note_login(l, &headers, "native").await;
    }
    let login = match &identity {
        Ok(l) => Some(l.clone()),
        Err(AuthError::LoginNotAllowed) => None,
        Err(_) => return Err(forbidden()),
    };

    // 2. Input validation.
    if uri.query().map_or(0, str::len) > MAX_QUERY {
        return Err(ApiError::new(StatusCode::URI_TOO_LONG, "query too long"));
    }
    let bad = || ApiError::new(StatusCode::BAD_REQUEST, "invalid authorize request");
    let Query(p) = Query::<AuthorizeParams>::try_from_uri(&uri).map_err(|_| bad())?;
    if p.code_challenge_method != "S256" {
        return Err(bad());
    }

    let Some(login) = login else {
        // Not allowlisted: never a code and never any state. Redirect only
        // to a fully validated loopback redirect with a valid state and
        // challenge (otherwise the existing 400, never an unvalidated URI).
        if !is_valid_challenge(&p.code_challenge) {
            return Err(bad());
        }
        validate_loopback_redirect(&p.redirect_uri)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid redirect_uri"))?;
        if !valid_client_state(&p.state) {
            return Err(bad());
        }
        let base = &p.redirect_uri;
        let sep = if base.contains('?') { '&' } else { '?' };
        let location = format!(
            "{base}{sep}error=access_denied&state={}",
            utf8_percent_encode(&p.state, ENCODE)
        );
        return redirect_response(&location);
    };

    // 3. Ephemeral authorization: registered and completed in this request.
    let now = now_secs();
    let reject = |e: AuthError| match e {
        AuthError::TooManyPending => {
            ApiError::new(StatusCode::TOO_MANY_REQUESTS, "too many authorizations")
        }
        AuthError::TooManyCodes => ApiError::too_many_requests(),
        AuthError::Capacity => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "authorization store at capacity",
        ),
        AuthError::InvalidRedirect => {
            ApiError::new(StatusCode::BAD_REQUEST, "invalid redirect_uri")
        }
        AuthError::Rng => internal(),
        _ => bad(),
    };
    let broker = app
        .auth
        .codes
        .register_pending(
            &p.code_challenge,
            &p.redirect_uri,
            &p.state,
            peer.ip().to_canonical(),
            now,
        )
        .map_err(reject)?;
    let code = app
        .auth
        .codes
        .complete(broker.as_str(), &login, now)
        .map_err(reject)?;

    // 4. 302 to the (validated, loopback) redirect; empty body.
    let base = code.redirect_uri();
    let sep = if base.contains('?') { '&' } else { '?' };
    let location = format!(
        "{base}{sep}code={}&state={}",
        utf8_percent_encode(code.as_str(), ENCODE),
        utf8_percent_encode(code.client_state(), ENCODE)
    );
    redirect_response(&location)
}

/// `302` to `location` (already validated and encoded); empty body.
fn redirect_response(location: &str) -> Result<Response, ApiError> {
    let location = HeaderValue::from_str(location).map_err(|_| internal())?;
    let mut resp = StatusCode::FOUND.into_response();
    let h = resp.headers_mut();
    h.insert(LOCATION, location);
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    Ok(resp)
}

#[derive(Deserialize)]
pub struct TokenRequest {
    code: String,
    code_verifier: String,
}

#[derive(Deserialize)]
pub struct RefreshRequest {
    refresh_token: String,
    // `provider` accepted and ignored.
}

fn token_json(p: TokenPair) -> Json<Value> {
    Json(json!({
        "access_token": p.access,
        "refresh_token": p.refresh,
        "token_type": "Bearer",
        "expires_at": p.expires_at,
        "provider": PROVIDER,
        "user_id": p.login,
    }))
}

/// `POST /auth/native/token`
async fn token(
    State(app): State<AppState>,
    body: Result<Json<TokenRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(req) = body.map_err(bad_body)?;
    let now = now_secs();
    let id = app
        .auth
        .codes
        .redeem(&req.code, &req.code_verifier, now)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid authorization code"))?;
    // The login may have been removed from the allowlist since authorize.
    if !login_allowed(&app.config.auth.allowed_logins, &id.login) {
        return Err(forbidden());
    }
    let pair = app
        .auth
        .tokens
        .issue(&id.login, now)
        .await
        .map_err(|_| internal())?;
    Ok(token_json(pair))
}

/// `POST /auth/native/refresh` (strict reuse detection). Behind a single sign-on
/// (`auth.identity_header`), the proxy must vouch for the person again: it can be made to let a request
/// through without a session (a route opened for `neo --server`), and someone removed from the directory
/// would otherwise renew for ever.
async fn refresh(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<RefreshRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    if app.config.auth.identity_header.is_some() {
        request_identity(&headers, peer, &app.config.auth).map_err(|_| forbidden())?;
    }
    let Json(req) = body.map_err(bad_body)?;
    match app
        .auth
        .tokens
        .refresh_checked(
            &req.refresh_token,
            now_secs(),
            &app.config.auth.allowed_logins,
        )
        .await
    {
        Ok(pair) => Ok(token_json(pair)),
        Err(AuthError::Storage | AuthError::Rng) => Err(internal()),
        Err(AuthError::LoginNotAllowed) => Err(forbidden()),
        Err(_) => Err(unauthorized()),
    }
}

pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(AUTHORIZATION)?.to_str().ok()?;
    // RFC 7235 §2.1: the scheme is case-insensitive; exactly one space
    // separates it from the (non-empty) token.
    let (scheme, tok) = v.split_at_checked("Bearer".len())?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    let tok = tok.strip_prefix(' ')?;
    (!tok.is_empty() && !tok.starts_with(' ')).then_some(tok)
}

/// Checks the `Authorization: Bearer <access token>` header.
pub(crate) async fn authenticate(
    app: &AppState,
    headers: &HeaderMap,
) -> Result<Identity, ApiError> {
    let tok = bearer(headers).ok_or_else(unauthorized)?;
    if app.auth.tokens.is_local(tok) {
        return Ok(Identity {
            login: LOCAL_LOGIN.to_owned(),
        });
    }
    let id = app
        .auth
        .tokens
        .verify_access(tok, now_secs())
        .await
        .map_err(|e| match e {
            AuthError::Storage | AuthError::Rng => internal(),
            _ => unauthorized(),
        })?;
    // The login may have been removed from the allowlist since issuance.
    if !login_allowed(&app.config.auth.allowed_logins, &id.login) {
        return Err(unauthorized());
    }
    // A disabled login (`/api/users`), or one over the per-login rate limit (`enterprise` mode).
    match app.governance.admit(&id.login).await {
        Ok(()) => Ok(id),
        Err(crate::governance::Denied::Disabled) => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this login is disabled",
        )),
        Err(crate::governance::Denied::RateLimited) => Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too many requests: try again in a minute",
        )),
        Err(crate::governance::Denied::NotProvisioned) => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this login is not provisioned by your identity provider",
        )),
        Err(crate::governance::Denied::Unavailable) => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "access could not be checked: try again",
        )),
    }
}

/// `POST /api/auth/ws-ticket`
async fn ws_ticket(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let id = authenticate(&app, &headers).await?;
    let now = now_secs();
    let ticket = app.auth.tokens.mint_ticket(&id, now).map_err(|e| match e {
        AuthError::Capacity => ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ticket store full"),
        _ => internal(),
    })?;
    Ok(Json(json!({
        "ticket": ticket.as_str(),
        "ttl_seconds": ticket.ttl_seconds(),
    })))
}

/// `POST /api/webapp/socket-ticket?socket=gateway&profile=` (hermex's chat with a bot): the same
/// ticket as `/api/auth/ws-ticket`, naming the profile the socket answers for when a request names
/// none. Only the `gateway` socket exists here; an unknown socket is 400, an unknown profile 404.
async fn socket_ticket(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Json<Value>, ApiError> {
    let id = authenticate(&app, &headers).await?;
    let query = |key: &str| {
        uri.query().and_then(|q| {
            q.split('&').find_map(|kv| {
                let (k, v) = kv.split_once('=')?;
                (k == key).then(|| {
                    percent_encoding::percent_decode_str(v)
                        .decode_utf8_lossy()
                        .into_owned()
                })
            })
        })
    };
    if query("socket").as_deref() != Some("gateway") {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "Unknown socket"));
    }
    let profile = match query("profile").filter(|p| !p.trim().is_empty()) {
        None => None,
        Some(name) => match app.sessions.profiles.get(&name) {
            Ok(p) => Some(p.name),
            Err(neo_store::profiles::RegistryError::NotFound(_)) => {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "Profile does not exist.",
                ))
            }
            Err(neo_store::profiles::RegistryError::Io(_)) => return Err(internal()),
            Err(_) => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "Invalid profile name.",
                ))
            }
        },
    };
    let ticket = app
        .auth
        .tokens
        .mint_ticket_for(&id, profile.as_deref(), now_secs())
        .map_err(|e| match e {
            AuthError::Capacity => {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ticket store full")
            }
            _ => internal(),
        })?;
    Ok(Json(json!({
        "ticket": ticket.as_str(),
        "ttl_seconds": ticket.ttl_seconds(),
    })))
}

/// `GET /api/auth/me`: the verified session, shaped like upstream's (`user_id`, `email`,
/// `display_name`, `org_id`, `provider`, `expires_at`). Hermex compares `provider` and `user_id`
/// with the token response to check that the sign-in is the one it stored.
async fn me(State(app): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let id = authenticate(&app, &headers).await?;
    Ok(Json(json!({
        "user_id": id.login,
        "email": "",
        "display_name": id.login,
        "org_id": "",
        "provider": PROVIDER,
        "expires_at": 0,
        "role": app.governance.role(&id.login).await.as_str(),
        "deployment": app.governance.describe(),
    })))
}

/// `POST /auth/web/session`: the browser UI (served by this server, same origin) gets an access
/// token for the tailnet user `tailscale serve` vouches for, with no redirect dance (the PKCE flow
/// of the native app needs a loopback redirect, which a page on the tailnet name cannot use).
///
/// Why a cross-site page cannot use it: the request must carry `X-Neo-Web: 1`, a header outside
/// the CORS-safelist, so a browser sends a preflight first, and this server never answers one with
/// `Access-Control-Allow-*`; and when the browser says what the request is (`Sec-Fetch-Site`), it
/// must be `same-origin`. The reply carries no refresh token: the page asks again when the access
/// token nears its end, and the identity is re-checked each time.
async fn web_session(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if headers.get("x-neo-web").and_then(|v| v.to_str().ok()) != Some("1") {
        return Err(forbidden());
    }
    if let Some(site) = headers.get("sec-fetch-site") {
        if site.as_bytes() != b"same-origin" {
            return Err(forbidden());
        }
    }
    let login = match request_identity(&headers, peer, &app.config.auth) {
        Ok(l) => l,
        // The page tells the person which of the two it is, and what to add to the configuration: the login is
        // their own, vouched for by the proxy in front of this server.
        Err(AuthError::LoginNotAllowed) => {
            let name = app.config.auth.identity_header.as_deref();
            let login = headers
                .get(name.unwrap_or(crate::auth::identity::LOGIN_HEADER))
                .and_then(|v| v.to_str().ok());
            let mut body = json!({"detail": "login not allowed", "login": login});
            // With a contact, or on a company server, the person is told whom to ask, not what to edit.
            let contact = app.config.auth.contact.as_deref().map(str::trim);
            if let Some(contact) = contact.filter(|c| !c.is_empty()) {
                body["contact"] = contact.into();
            }
            if app.config.deployment.mode.is_enterprise() {
                body["managed"] = true.into();
            }
            return Ok((StatusCode::FORBIDDEN, Json(body)).into_response());
        }
        Err(AuthError::MissingIdentity) => {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "missing identity"))
        }
        Err(_) => return Err(forbidden()),
    };
    app.governance.note_login(&login, &headers, "web").await;
    match app.governance.admit(&login).await {
        Err(crate::governance::Denied::Disabled) => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "this login is disabled",
            ))
        }
        Err(crate::governance::Denied::NotProvisioned) => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "this login is not provisioned by your identity provider",
            ))
        }
        _ => {}
    }
    let now = now_secs();
    let pair = app
        .auth
        .tokens
        .issue(&login, now)
        .await
        .map_err(|_| internal())?;
    Ok(Json(json!({
        "access_token": pair.access,
        "token_type": "Bearer",
        "expires_at": pair.expires_at,
        "provider": PROVIDER,
        "user_id": pair.login,
    }))
    .into_response())
}

async fn no_store(mut resp: Response) -> Response {
    let h = resp.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

/// Routes carrying secrets in their responses: 4 KiB body cap, `no-store`.
pub fn token_routes() -> Router<AppState> {
    Router::new()
        .route("/auth/native/token", post(token))
        .route("/auth/native/refresh", post(refresh))
        .route("/auth/web/session", post(web_session))
        .route("/api/auth/ws-ticket", post(ws_ticket))
        .route("/api/webapp/socket-ticket", post(socket_ticket))
        .route("/api/auth/me", get(me))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(map_response(no_store))
}
