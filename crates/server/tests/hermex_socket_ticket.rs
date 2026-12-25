//! `POST /api/webapp/socket-ticket?socket=gateway&profile=` : le ticket que hermex demande pour
//! discuter avec un bot. La connexion ouverte avec lui répond pour ce profil quand une requête n'en
//! nomme aucun.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use futures::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn http(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let t = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {t}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_profile_ticket_binds_the_socket_to_that_bot() {
    let srv = start(vec![]).await;
    let (st, _) = http(
        &srv,
        "POST",
        "/api/profiles",
        Some(json!({"name": "coder"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Refusals: another socket, an unknown profile, an invalid name; no token at all.
    for (uri, want) in [
        ("/api/webapp/socket-ticket?socket=host-terminal", 400),
        ("/api/webapp/socket-ticket", 400),
        (
            "/api/webapp/socket-ticket?socket=gateway&profile=nobody",
            404,
        ),
        (
            "/api/webapp/socket-ticket?socket=gateway&profile=..%2Fx",
            400,
        ),
    ] {
        let (st, _) = http(&srv, "POST", uri, None).await;
        assert_eq!(st.as_u16(), want, "{uri}");
    }
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/webapp/socket-ticket?socket=gateway")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let (st, v) = http(
        &srv,
        "POST",
        "/api/webapp/socket-ticket?socket=gateway&profile=coder",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let ticket = v["ticket"].as_str().unwrap().to_owned();
    assert!(v["ttl_seconds"].as_u64().unwrap() > 0);

    let url = format!("ws://{}/api/ws?ticket={ticket}", srv.addr);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(next_json(&mut c).await["params"]["type"], "gateway.ready");

    // No profile named: the session is the bot's. Naming one still wins.
    let made = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let stored = made["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let other = call(
        &mut c,
        2,
        "session.create",
        json!({"cols": 96, "profile": "default"}),
    )
    .await;
    let other = other["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let _ = (
        c.send(tokio_tungstenite::tungstenite::Message::Close(None))
            .await,
        c.next().await,
    );
    // A session with no message may stay out of the list: look the row up by id.
    for (id, profile) in [(&stored, "coder"), (&other, "default")] {
        let (st, row) = http(
            &srv,
            "GET",
            &format!("/api/sessions/{id}?profile={profile}"),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{id} should belong to {profile}: {row}");
    }
    let (st, _) = http(
        &srv,
        "GET",
        &format!("/api/sessions/{stored}?profile=default"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // The ticket is single use.
    let url = format!("ws://{}/api/ws?ticket={ticket}", srv.addr);
    assert!(tokio_tungstenite::connect_async(url).await.is_err());
}
