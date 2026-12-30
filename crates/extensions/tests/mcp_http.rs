//! Transport HTTP « streamable » contre un faux serveur `axum` local (en `http` pour le
//! test : la règle `https` est appliquée par la configuration, pas par le transport).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use futures_util::StreamExt;
use neo_extensions::mcp::{http_client, HttpTransport, McpClient, McpError};
use serde_json::{json, Value};

const T: Duration = Duration::from_secs(5);
const SECRET: &str = "s3cret-token-value";

#[derive(Default)]
struct St {
    mode: &'static str,
    inits: AtomicUsize,
    lists: AtomicUsize,
    other_hits: AtomicUsize,
    deletes: Mutex<Vec<(Option<String>, Option<String>)>>,
    session: Mutex<Option<String>>,
    seen: Mutex<Vec<(HeaderMap, Value)>>,
}

fn json_resp(v: Value) -> Response {
    Response::builder()
        .header("content-type", "application/json")
        .body(Body::from(v.to_string()))
        .unwrap()
}

fn status(code: StatusCode) -> Response {
    Response::builder()
        .status(code)
        .body(Body::empty())
        .unwrap()
}

fn tools_result(id: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [
        {"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}
    ]}})
}

async fn mcp(State(st): State<Arc<St>>, headers: HeaderMap, body: Bytes) -> Response {
    let msg: Value = serde_json::from_slice(&body).unwrap();
    st.seen.lock().unwrap().push((headers.clone(), msg.clone()));
    let method = msg["method"].as_str().unwrap_or("").to_string();
    let id = msg["id"].clone();
    if method == "initialize" {
        match st.mode {
            "redirect" => {
                return Response::builder()
                    .status(StatusCode::FOUND)
                    .header("location", "/other")
                    .body(Body::empty())
                    .unwrap()
            }
            "unauth" => return status(StatusCode::UNAUTHORIZED),
            "forbidden" => return status(StatusCode::FORBIDDEN),
            _ => {}
        }
        let n = st.inits.fetch_add(1, Ordering::SeqCst) + 1;
        let sid = format!("sess-{n}");
        *st.session.lock().unwrap() = Some(sid.clone());
        let mut r = json_resp(json!({"jsonrpc": "2.0", "id": id, "result": {
            "protocolVersion": if st.mode == "expire_downgrade" && n >= 2 { "2024-11-05" } else { "2025-06-18" },
            "capabilities": {},
            "serverInfo": {"name": "fake", "version": "1"}}}));
        r.headers_mut()
            .insert("mcp-session-id", sid.parse().unwrap());
        return r;
    }
    let current = st.session.lock().unwrap().clone();
    let given = headers
        .get("mcp-session-id")
        .map(|v| v.to_str().unwrap().to_string());
    if current.is_none() || given != current {
        return status(StatusCode::NOT_FOUND);
    }
    if id.is_null() {
        return status(StatusCode::ACCEPTED);
    }
    if method == "tools/list" {
        let k = st.lists.fetch_add(1, Ordering::SeqCst);
        match st.mode {
            "expire" | "expire_downgrade" if k == 0 => {
                *st.session.lock().unwrap() = None;
                return status(StatusCode::NOT_FOUND);
            }
            "expire_always" => {
                *st.session.lock().unwrap() = None;
                return status(StatusCode::NOT_FOUND);
            }
            "huge" => {
                let big = "x".repeat(3 * 1024 * 1024);
                return json_resp(json!({"jsonrpc": "2.0", "id": id, "result": {"pad": big}}));
            }
            "sse" => {
                let notif = json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
                let body = format!(
                    ": commentaire\r\nevent: message\r\ndata: {notif}\r\n\r\ndata: {}\n\n",
                    tools_result(&id)
                );
                return Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from(body))
                    .unwrap();
            }
            "sse_trickle" => {
                // 3 Mio d'une seule ligne sans fin, en morceaux de 16 octets (un balayage
                // quadratique relirait ~1 Mio par morceau : ~10^11 comparaisons).
                let head = futures_util::stream::iter([Ok::<_, std::convert::Infallible>(
                    Bytes::from_static(b"data: \""),
                )]);
                let body = head.chain(futures_util::stream::iter(
                    (0..3 * 1024 * 1024 / 16).map(|_| Ok(Bytes::from_static(b"zzzzzzzzzzzzzzzz"))),
                ));
                return Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(body))
                    .unwrap();
            }
            "sse_cr" => {
                let notif = json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
                let body = format!(
                    ": c\revent: message\rdata: {notif}\r\rdata: {}\r\r",
                    tools_result(&id)
                );
                return Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from(body))
                    .unwrap();
            }
            "sse_huge" => {
                let body = format!("data: \"{}\"\n\n", "y".repeat(5 * 1024 * 1024));
                return Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from(body))
                    .unwrap();
            }
            _ => {}
        }
        return json_resp(tools_result(&id));
    }
    json_resp(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no"}}))
}

async fn delete(State(st): State<Arc<St>>, headers: HeaderMap) -> StatusCode {
    let h = |n: &str| headers.get(n).map(|v| v.to_str().unwrap().to_string());
    st.deletes
        .lock()
        .unwrap()
        .push((h("mcp-session-id"), h("mcp-protocol-version")));
    StatusCode::NO_CONTENT
}

async fn other(State(st): State<Arc<St>>) -> StatusCode {
    st.other_hits.fetch_add(1, Ordering::SeqCst);
    StatusCode::OK
}

async fn start(mode: &'static str) -> (Arc<St>, String) {
    let st = Arc::new(St {
        mode,
        ..Default::default()
    });
    let app = Router::new()
        .route("/mcp", post(mcp).delete(delete))
        .route("/other", post(other).get(other))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (st, format!("http://{addr}/mcp"))
}

fn transport(url: &str) -> HttpTransport {
    HttpTransport::new(
        url,
        vec![("Authorization".into(), format!("Bearer {SECRET}"))],
        http_client().unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn reponse_json_et_session() {
    let (st, url) = start("json").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let tools = c.list_tools(T).await.unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    {
        let seen = st.seen.lock().unwrap();
        let (h0, m0) = &seen[0];
        assert_eq!(m0["method"], "initialize");
        assert!(h0.get("mcp-session-id").is_none());
        assert!(h0.get("mcp-protocol-version").is_none());
        assert_eq!(h0["accept"], "application/json, text/event-stream");
        assert_eq!(h0["content-type"], "application/json");
        assert_eq!(h0["authorization"], format!("Bearer {SECRET}").as_str());
        let (h2, m2) = &seen[2];
        assert_eq!(seen[1].1["method"], "notifications/initialized");
        assert_eq!(seen[1].0["mcp-session-id"], "sess-1");
        assert_eq!(m2["method"], "tools/list");
        assert_eq!(h2["mcp-session-id"], "sess-1");
        assert_eq!(h2["mcp-protocol-version"], "2025-06-18");
    }
    c.close().await;
    let deletes = st.deletes.lock().unwrap().clone();
    assert_eq!(
        deletes,
        vec![(Some("sess-1".to_string()), Some("2025-06-18".to_string()))]
    );
}

#[tokio::test]
async fn reponse_sse_en_deux_evenements() {
    let (_st, url) = start("sse").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let tools = c.list_tools(T).await.unwrap();
    assert_eq!(tools[0].name, "echo");
    assert!(
        c.tools_changed(),
        "notification du premier événement traitée"
    );
}

#[tokio::test]
async fn redirection_refusee_sans_suivre() {
    let (st, url) = start("redirect").await;
    let e = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .err()
        .unwrap();
    assert_eq!(e, McpError::Protocol("redirects are not followed".into()));
    assert_eq!(st.other_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn interdit() {
    let (_st, url) = start("forbidden").await;
    let e = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .err()
        .unwrap();
    assert_eq!(
        e,
        McpError::Remote {
            code: 403,
            message: "unauthorized".into()
        }
    );
}

#[tokio::test]
async fn ligne_sse_sans_fin_au_goutte_a_goutte_bornee_en_temps() {
    let (_st, url) = start("sse_trickle").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let r = tokio::time::timeout(
        Duration::from_secs(20),
        c.list_tools(Duration::from_secs(60)),
    )
    .await
    .expect("lecture linéaire : finit bien avant 20 s");
    assert_eq!(r.err(), Some(McpError::TooLarge));
}

#[tokio::test]
async fn sse_avec_retours_chariot_seuls() {
    let (_st, url) = start("sse_cr").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let tools = c.list_tools(T).await.unwrap();
    assert_eq!(tools[0].name, "echo");
    assert!(c.tools_changed());
}

#[tokio::test]
async fn non_autorise() {
    let (_st, url) = start("unauth").await;
    let e = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .err()
        .unwrap();
    assert_eq!(
        e,
        McpError::Remote {
            code: 401,
            message: "unauthorized".into()
        }
    );
    assert!(!format!("{e} {e:?}").contains(SECRET));
}

#[tokio::test]
async fn corps_de_3_mio_refuse() {
    for mode in ["huge", "sse_huge"] {
        let (_st, url) = start(mode).await;
        let c = McpClient::connect(Box::new(transport(&url)), T)
            .await
            .unwrap();
        let e = c.list_tools(T).await.err().unwrap();
        assert_eq!(e, McpError::TooLarge, "{mode}");
    }
}

#[tokio::test]
async fn session_expiree_reinitialisee_une_fois() {
    let (st, url) = start("expire").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let tools = c.list_tools(T).await.unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(st.inits.load(Ordering::SeqCst), 2);
    let last = st.seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.0["mcp-session-id"], "sess-2");

    // Deux requêtes concurrentes qui trouvent la session expirée : une seule
    // ré-initialisation.
    let (st, url) = start("expire").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let (a, b) = tokio::join!(c.list_tools(T), c.ping(T));
    assert!(a.is_ok(), "{a:?}");
    assert!(matches!(b, Ok(()) | Err(McpError::Remote { .. })), "{b:?}");
    assert_eq!(st.inits.load(Ordering::SeqCst), 2);

    // La version de la ré-initialisation est revérifiée.
    let (_st, url) = start("expire_downgrade").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let e = c.list_tools(T).await.err().unwrap();
    assert_eq!(
        e,
        McpError::Protocol("unsupported MCP protocol version 2024-11-05".into())
    );

    let (st, url) = start("expire_always").await;
    let c = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .unwrap();
    let e = c.list_tools(T).await.err().unwrap();
    assert_eq!(e, McpError::Protocol("MCP session expired".into()));
    assert_eq!(st.inits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn serveur_injoignable() {
    // Un serveur qui raccroche aussitôt : erreur sans URL ni en-tête. Son port reste pris : libéré, le serveur d'un
    // test voisin pourrait le recevoir.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || l.incoming().for_each(drop));
    let url = format!("http://{addr}/mcp?key={SECRET}");
    let e = McpClient::connect(Box::new(transport(&url)), T)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, McpError::Unavailable(_)), "{e:?}");
    assert!(!format!("{e} {e:?}").contains(SECRET));
}
