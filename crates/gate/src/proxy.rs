//! Hands a signed-in request to the server, with the identity the gate vouches for.

use crate::app::{group, login, Gate};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, Version};
use axum::response::{IntoResponse, Redirect, Response};
use futures::StreamExt;
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::{TokioExecutor, TokioIo};
use std::net::SocketAddr;
use std::time::Duration;

/// The headers config.yaml tells the server to believe (deploy/compose/config.seed.yaml).
const USER: &str = "x-forwarded-user";
const GROUPS: &str = "x-forwarded-groups";
/// Everything that ever says who someone is: never taken from the browser.
const IDENTITY: [&str; 7] = [
    USER,
    GROUPS,
    "x-forwarded-email",
    "x-forwarded-preferred-username",
    "x-forwarded-access-token",
    "tailscale-user-login",
    "tailscale-funnel-request",
];
const HOP: [&str; 7] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "te",
    "trailer",
    "upgrade",
];
/// How often a long answer or a WebSocket asks whether its session is still open.
const RECHECK: Duration = Duration::from_secs(5);

pub(crate) struct Proxy {
    client: Client<HttpConnector, Body>,
    upstream: SocketAddr,
}

impl Proxy {
    pub(crate) fn new(upstream: SocketAddr) -> Proxy {
        let mut http = HttpConnector::new();
        http.set_connect_timeout(Some(Duration::from_secs(5)));
        http.set_nodelay(true);
        Proxy {
            client: Client::builder(TokioExecutor::new())
                .pool_idle_timeout(Duration::from_secs(30))
                .build(http),
            upstream,
        }
    }
}

fn strip(headers: &mut HeaderMap, cookie: &str) {
    // What `Connection` names is for this hop only (RFC 9110 §7.6.1).
    let named: Vec<String> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().to_ascii_lowercase())
        .collect();
    let gone: Vec<HeaderName> = headers
        .keys()
        .filter(|k| {
            // `_` counts as `-`: no other spelling of these names goes through.
            let plain = k.as_str().replace('_', "-");
            IDENTITY.contains(&plain.as_str())
                || HOP.contains(&plain.as_str())
                || named.iter().any(|n| n == k.as_str())
        })
        .cloned()
        .collect();
    for k in gone {
        headers.remove(k);
    }
    // The session cookie stays here: the server, and whatever it logs, has no use for it.
    let rest: Vec<String> = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.split('=').next() != Some(cookie))
        .map(str::to_owned)
        .collect();
    headers.remove(header::COOKIE);
    if let Ok(v) = HeaderValue::from_str(&rest.join("; ")) {
        if !v.is_empty() {
            headers.insert(header::COOKIE, v);
        }
    }
}

/// A page someone opens goes to the sign-in page and comes back; anything else gets a plain 401.
fn sign_in(req: &Request) -> Response {
    let page = req.method() == http::Method::GET
        && req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("text/html"));
    if !page {
        return (StatusCode::UNAUTHORIZED, "sign in first\n").into_response();
    }
    let back = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let back: String = back
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    Redirect::to(&format!("/_gate/?next={back}")).into_response()
}

pub(crate) async fn forward(State(gate): State<Gate>, mut req: Request) -> Response {
    let session = match gate.session(req.headers()) {
        Ok(Some(s)) => s,
        Ok(None) => return sign_in(&req),
        Err(e) => {
            eprintln!("neo-gate: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let websocket = req
        .headers()
        .get(header::UPGRADE)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let from_browser = websocket.then(|| hyper::upgrade::on(&mut req));

    let path = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let Ok(uri) = format!("http://{}{path}", gate.proxy.upstream).parse::<Uri>() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    *req.uri_mut() = uri;
    *req.version_mut() = Version::HTTP_11;
    let h = req.headers_mut();
    strip(h, gate.cookie());
    if websocket {
        h.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    let Ok(user) = HeaderValue::from_str(&login(&session.person)) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    h.insert(USER, user);
    h.insert(GROUPS, HeaderValue::from_static(group(&session.person)));

    let mut res = match gate.proxy.client.request(req).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("neo-gate: the server does not answer: {e}");
            return (StatusCode::BAD_GATEWAY, "neo is starting, or stopped\n").into_response();
        }
    };
    // Someone signed out, or removed, does not keep listening on what was already open.
    let closed = {
        let gate = gate.clone();
        async move {
            loop {
                tokio::time::sleep(RECHECK).await;
                if !gate.store.alive(&session.hash) {
                    return;
                }
            }
        }
    };
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        let Some(from_browser) = from_browser else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let from_server = hyper::upgrade::on(&mut res);
        tokio::spawn(async move {
            let (Ok(a), Ok(b)) = tokio::join!(from_browser, from_server) else {
                return;
            };
            let (mut a, mut b) = (TokioIo::new(a), TokioIo::new(b));
            tokio::select! {
                _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}
                () = closed => {}
            }
        });
        return res.map(|_| Body::empty()).into_response();
    }
    for k in HOP {
        res.headers_mut().remove(k);
    }
    res.map(|b| Body::from_stream(Body::new(b).into_data_stream().take_until(Box::pin(closed))))
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_the_browser_says_about_who_it_is_goes_through() {
        let mut h = HeaderMap::new();
        for (k, v) in [
            ("X-Forwarded-User", "boss@neo.local"),
            ("x_forwarded_groups", "admins"),
            ("Tailscale-User-Login", "boss"),
            ("X-Forwarded-Email", "boss"),
            ("Connection", "close, X-Secret-Hop"),
            ("X-Secret-Hop", "1"),
            ("Authorization", "Bearer kept"),
            ("X-Forwarded-Proto", "https"),
            ("Cookie", "a=1; gate=secret; b=2"),
        ] {
            h.append(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_static(v),
            );
        }
        strip(&mut h, "gate");
        let mut left: Vec<_> = h
            .iter()
            .map(|(k, v)| (k.as_str(), v.to_str().unwrap()))
            .collect();
        left.sort_unstable();
        assert_eq!(
            left,
            [
                ("authorization", "Bearer kept"),
                ("cookie", "a=1; b=2"),
                ("x-forwarded-proto", "https"),
            ]
        );
    }
}
