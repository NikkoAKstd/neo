//! le jeton OAuth est posé par le serveur hôte dans l'en-tête
//! `Authorization` de chaque requête HTTP, un 401 le fait invalider puis réessayer une fois,
//! et rien du jeton ne figure dans une erreur. (Upstream : `test_mcp_tool_401_handling`,
//! `test_mcp_oauth_bidirectional::test_neo_provider_forwards_401_triggers_refresh`.)

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use neo_extensions::mcp::{http_client, HttpTransport, McpAuth, McpClient, McpError};
use serde_json::{json, Value};

const T: Duration = Duration::from_secs(5);

struct Server {
    good: Mutex<String>,
    seen: Mutex<Vec<Option<String>>>,
}

async fn mcp(State(st): State<Arc<Server>>, headers: HeaderMap, body: Bytes) -> Response {
    let got = headers
        .get("authorization")
        .map(|v| v.to_str().unwrap().to_string());
    st.seen.lock().unwrap().push(got.clone());
    if got.as_deref() != Some(&format!("Bearer {}", st.good.lock().unwrap())) {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(Body::empty())
            .unwrap();
    }
    let msg: Value = serde_json::from_slice(&body).unwrap();
    let id = msg["id"].clone();
    let result = match msg["method"].as_str().unwrap_or("") {
        "initialize" => json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
        "tools/list" => json!({"tools": []}),
        _ => json!({}),
    };
    if id.is_null() {
        return Response::builder()
            .status(StatusCode::ACCEPTED)
            .body(Body::empty())
            .unwrap();
    }
    Response::builder()
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
        ))
        .unwrap()
}

async fn start(good: &str) -> (Arc<Server>, String) {
    let st = Arc::new(Server {
        good: Mutex::new(good.into()),
        seen: Mutex::default(),
    });
    let app = Router::new()
        .route("/mcp", post(mcp))
        .with_state(st.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (st, format!("http://{addr}/mcp"))
}

/// Un fournisseur de jetons : le jeton courant, et celui qu'un rafraîchissement donne.
struct Auth {
    current: Mutex<Option<String>>,
    after_refresh: Option<String>,
    refreshes: AtomicUsize,
}

#[async_trait]
impl McpAuth for Auth {
    async fn authorization(&self) -> Option<String> {
        self.current
            .lock()
            .unwrap()
            .clone()
            .map(|t| format!("Bearer {t}"))
    }
    async fn unauthorized(&self) -> bool {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        match &self.after_refresh {
            Some(t) => {
                *self.current.lock().unwrap() = Some(t.clone());
                true
            }
            None => false,
        }
    }
}

fn transport(url: &str, a: Arc<Auth>) -> HttpTransport {
    HttpTransport::new_with_auth(url, vec![], http_client().unwrap(), Some(a)).unwrap()
}

#[tokio::test]
async fn the_token_is_sent_on_every_request() {
    let (st, url) = start("tok1").await;
    let a = Arc::new(Auth {
        current: Mutex::new(Some("tok1".into())),
        after_refresh: None,
        refreshes: AtomicUsize::new(0),
    });
    let c = McpClient::connect(Box::new(transport(&url, a.clone())), T)
        .await
        .unwrap();
    c.list_tools(T).await.unwrap();
    let seen = st.seen.lock().unwrap().clone();
    assert!(seen.len() >= 3);
    assert!(seen.iter().all(|s| s.as_deref() == Some("Bearer tok1")));
    assert_eq!(a.refreshes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_401_refreshes_once_and_retries_with_the_new_token() {
    let (st, url) = start("fresh").await;
    let a = Arc::new(Auth {
        current: Mutex::new(Some("stale".into())),
        after_refresh: Some("fresh".into()),
        refreshes: AtomicUsize::new(0),
    });
    McpClient::connect(Box::new(transport(&url, a.clone())), T)
        .await
        .unwrap();
    assert_eq!(a.refreshes.load(Ordering::SeqCst), 1);
    let seen = st.seen.lock().unwrap().clone();
    assert_eq!(seen[0].as_deref(), Some("Bearer stale"));
    assert_eq!(seen[1].as_deref(), Some("Bearer fresh"));
}

#[tokio::test]
async fn a_refresh_that_does_not_help_is_an_unauthorized_error_without_the_token() {
    let (_, url) = start("other").await;
    let a = Arc::new(Auth {
        current: Mutex::new(Some("SECRET-stale-token".into())),
        after_refresh: None,
        refreshes: AtomicUsize::new(0),
    });
    let e = McpClient::connect(Box::new(transport(&url, a.clone())), T)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, McpError::Remote { code: 401, .. }), "{e:?}");
    assert_eq!(a.refreshes.load(Ordering::SeqCst), 1, "un seul essai");
    assert!(!format!("{e} {e:?}").contains("SECRET"));
}

#[tokio::test]
async fn without_a_token_nothing_is_sent() {
    let (st, url) = start("x").await;
    let a = Arc::new(Auth {
        current: Mutex::new(None),
        after_refresh: None,
        refreshes: AtomicUsize::new(0),
    });
    let e = McpClient::connect(Box::new(transport(&url, a)), T)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, McpError::Remote { code: 401, .. }));
    assert!(
        st.seen.lock().unwrap().is_empty(),
        "aucune requête sans jeton"
    );
}
