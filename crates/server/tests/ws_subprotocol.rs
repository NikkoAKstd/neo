//! Ouverture du WebSocket comme le fait hermex : le ticket est dans l'en-tête `Sec-WebSocket-Protocol`
//! (`neo-gateway-v1, neo-gateway-ticket.<ticket>`), pas dans l'URL. Le serveur répond avec le
//! seul sous-protocole public, jamais celui qui porte le ticket.
#![cfg(unix)]

mod support;

use futures::StreamExt;
use neo_server::auth::Identity;
use serde_json::Value;
use support::*;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};

fn ticket(srv: &Srv) -> String {
    srv.state
        .auth
        .tokens
        .mint_ticket(
            &Identity {
                login: LOGIN.into(),
            },
            now(),
        )
        .unwrap()
        .as_str()
        .to_owned()
}

/// Opens `/api/ws` (plus `query`) offering `protocols`; `Err(status)` when the upgrade is refused.
async fn open(
    srv: &Srv,
    query: &str,
    protocols: Option<&str>,
) -> Result<(Client, Option<String>), u16> {
    let url = format!("ws://{}/api/ws{query}", srv.addr);
    let mut req = url.into_client_request().unwrap();
    if let Some(p) = protocols {
        req.headers_mut()
            .insert("Sec-WebSocket-Protocol", p.parse().unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((c, resp)) => {
            let chosen = resp
                .headers()
                .get("sec-websocket-protocol")
                .map(|v| v.to_str().unwrap().to_owned());
            Ok((c, chosen))
        }
        Err(Error::Http(resp)) => Err(resp.status().as_u16()),
        Err(e) => panic!("unexpected error: {e}"),
    }
}

async fn first_frame(c: &mut Client) -> Value {
    let m = tokio::time::timeout(std::time::Duration::from_secs(5), c.next())
        .await
        .expect("no frame")
        .expect("closed")
        .expect("ws error");
    match m {
        Message::Text(t) => serde_json::from_str(t.as_str()).unwrap(),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn a_ticket_in_the_subprotocol_opens_the_socket_and_is_never_echoed() {
    let srv = start(vec![]).await;
    let t = ticket(&srv);
    let offer = format!("neo-gateway-v1, neo-gateway-ticket.{t}");
    let (mut c, chosen) = open(&srv, "", Some(&offer)).await.expect("101");
    // Only the public protocol is selected: the one that carries the ticket is a credential.
    assert_eq!(chosen.as_deref(), Some("neo-gateway-v1"));
    let ready = first_frame(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready", "{ready}");
    // Single use, as ever.
    assert_eq!(open(&srv, "", Some(&offer)).await.err(), Some(401));
}

#[tokio::test]
async fn an_ambiguous_or_incomplete_offer_is_refused_with_401() {
    let srv = start(vec![]).await;
    let (a, b) = (ticket(&srv), ticket(&srv));
    let empty = "neo-gateway-ticket.".to_owned();
    let cases = [
        // No public protocol next to the ticket.
        format!("neo-gateway-ticket.{a}"),
        // Two tickets.
        format!("neo-gateway-v1, neo-gateway-ticket.{a}, neo-gateway-ticket.{b}"),
        // An empty ticket.
        format!("neo-gateway-v1, {empty}"),
        // An unknown ticket.
        "neo-gateway-v1, neo-gateway-ticket.nope".to_owned(),
    ];
    for offer in cases {
        assert_eq!(
            open(&srv, "", Some(&offer)).await.err(),
            Some(401),
            "{offer}"
        );
    }
    // The valid tickets were not spent by those refusals that never read them.
    let ok = format!("neo-gateway-v1, neo-gateway-ticket.{a}");
    assert!(open(&srv, "", Some(&ok)).await.is_ok());
}

#[tokio::test]
async fn the_query_ticket_still_works_and_the_protocol_wins_when_both_are_given() {
    let srv = start(vec![]).await;
    // Query only, no subprotocol offered: nothing is selected.
    let (_c, chosen) = open(&srv, &format!("?ticket={}", ticket(&srv)), None)
        .await
        .expect("101");
    assert_eq!(chosen, None);
    // Public protocol offered with a query ticket: it is echoed.
    let (_c, chosen) = open(
        &srv,
        &format!("?ticket={}", ticket(&srv)),
        Some("neo-gateway-v1"),
    )
    .await
    .expect("101");
    assert_eq!(chosen.as_deref(), Some("neo-gateway-v1"));
    // Both given: the subprotocol ticket is the one used.
    let offer = format!("neo-gateway-v1, neo-gateway-ticket.{}", ticket(&srv));
    assert!(open(&srv, "?ticket=garbage", Some(&offer)).await.is_ok());
    // Nothing at all.
    assert_eq!(open(&srv, "", None).await.err(), Some(401));
    assert_eq!(
        open(&srv, "", Some("neo-gateway-v1")).await.err(),
        Some(401)
    );
}
