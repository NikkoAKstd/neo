//! WebSocket `/api/ws` + JSON-RPC dispatch, over a real TCP socket on
//! loopback (the server is started with `neo_server::serve`, so
//! `ConnectInfo` is real).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::ws::{default_dispatcher, Handler};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::assert_same_shape;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const LOGIN: &str = "alice@example.com";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Srv {
    addr: SocketAddr,
    state: AppState,
    _dir: tempfile::TempDir,
}

/// Starts a server; `tune` may change the state (dispatcher, limits) first.
async fn start(tune: impl FnOnce(&mut AppState)) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = "http://127.0.0.1:9/v1".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let mut state = AppState::build(store, Arc::new(cfg), dir.path());
    tune(&mut state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        state,
        _dir: dir,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn ticket(srv: &Srv) -> String {
    let id = Identity {
        login: LOGIN.into(),
    };
    srv.state
        .auth
        .tokens
        .mint_ticket(&id, now())
        .unwrap()
        .as_str()
        .to_owned()
}

async fn try_connect(
    srv: &Srv,
    ticket: &str,
) -> Result<Client, tokio_tungstenite::tungstenite::Error> {
    let url = format!("ws://{}/api/ws?ticket={}", srv.addr, ticket);
    tokio_tungstenite::connect_async(url).await.map(|(c, _)| c)
}

/// Connects with a fresh ticket and consumes the `gateway.ready` frame.
async fn connect(srv: &Srv) -> Client {
    let mut c = try_connect(srv, &ticket(srv)).await.unwrap();
    let ready = next_json(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready");
    c
}

async fn next_msg(c: &mut Client) -> Option<Message> {
    let r = tokio::time::timeout(Duration::from_secs(5), c.next())
        .await
        .expect("timed out waiting for a frame");
    r.and_then(|m| m.ok())
}

async fn next_json(c: &mut Client) -> Value {
    loop {
        match next_msg(c).await.expect("connection ended") {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message {other:?}"),
        }
    }
}

/// `rx.recv()` bounded to 10 s, with a clear failure instead of a hang.
async fn recv_bounded<T>(rx: &mut mpsc::UnboundedReceiver<T>, what: &str) -> T {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap_or_else(|_| panic!("timed out after 10 s waiting for {what}"))
        .unwrap_or_else(|| panic!("channel closed while waiting for {what}"))
}

async fn send(c: &mut Client, v: Value) {
    c.send(Message::text(v.to_string())).await.unwrap();
}

/// Reads until the connection is closed; returns the close code if a
/// Close frame was seen (`None` for a plain drop).
async fn until_closed(c: &mut Client, within: Duration) -> Option<u16> {
    let end = tokio::time::Instant::now() + within;
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, c.next()).await {
            Err(_) => panic!("connection still open after {within:?}"),
            Ok(None) | Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(Message::Close(f)))) => return f.map(|f| u16::from(f.code)),
            Ok(Some(Ok(_))) => continue,
        }
    }
}

fn recorded(line: usize) -> Value {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/contract/recorded/ws_ready.jsonl"
    ))
    .unwrap();
    let v: Value = serde_json::from_str(&neo_testkit::with_our_names(
        text.lines().nth(line).unwrap(),
    ))
    .unwrap();
    v["frame"].clone()
}

fn handler<F, Fut>(f: F) -> Handler
where
    F: Fn(neo_server::ws::Ctx, Value) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Value, neo_protocol::RpcError>> + Send + 'static,
{
    Arc::new(move |ctx, p| Box::pin(f(ctx, p)))
}

#[tokio::test]
async fn connection_without_valid_ticket_is_closed() {
    let srv = start(|_| {}).await;
    // The upgrade is refused with HTTP 401 (R23a) for missing, unknown tickets.
    for url in [
        format!("ws://{}/api/ws", srv.addr),
        format!("ws://{}/api/ws?ticket=nope", srv.addr),
    ] {
        match tokio_tungstenite::connect_async(url).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
                assert_eq!(resp.status().as_u16(), 401)
            }
            other => panic!("expected HTTP 401, got {:?}", other.map(|_| ())),
        }
    }
}

#[tokio::test]
async fn ticket_cannot_be_reused_for_second_connection() {
    let srv = start(|_| {}).await;
    let t = ticket(&srv);
    let _first = try_connect(&srv, &t).await.unwrap();
    match try_connect(&srv, &t).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status().as_u16(), 401)
        }
        other => panic!("expected HTTP 401, got {:?}", other.map(|_| ())),
    }
}

#[tokio::test]
async fn gateway_ready_is_first_frame_and_matches_recording() {
    let srv = start(|_| {}).await;
    let mut c = try_connect(&srv, &ticket(&srv)).await.unwrap();
    let first = next_json(&mut c).await;
    let expected = recorded(2);
    assert_same_shape(&first, &expected, &["replay_epoch"]);
    let brand = &first["params"]["payload"]["skin"]["branding"];
    assert_eq!(brand["agent_name"], "Neo");
    assert_eq!(first["params"]["payload"]["heartbeat"], true);
    assert_eq!(first["params"]["payload"]["change_events"], true);
    let epoch = first["params"]["payload"]["replay_epoch"].as_str().unwrap();
    assert_eq!(epoch.len(), 32);
}

#[tokio::test]
async fn client_capabilities_response_matches_recording() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(&mut c, recorded(3)).await;
    let resp = next_json(&mut c).await;
    assert_eq!(resp, recorded(4));
}

#[tokio::test]
async fn unknown_method_returns_32601_and_keeps_connection() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(&mut c, json!({"jsonrpc":"2.0","id":7,"method":"no.such"})).await;
    let r = next_json(&mut c).await;
    assert_eq!(r["id"], 7);
    assert_eq!(r["error"]["code"], -32601);
    send(&mut c, recorded(3)).await;
    assert_eq!(next_json(&mut c).await["id"], 1);
}

#[tokio::test]
async fn invalid_json_returns_32700_and_keeps_connection() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    c.send(Message::text("{not json")).await.unwrap();
    let r = next_json(&mut c).await;
    assert_eq!(r["error"]["code"], -32700);
    assert_eq!(r["id"], Value::Null);
    send(&mut c, recorded(3)).await;
    assert_eq!(next_json(&mut c).await["id"], 1);
}

#[tokio::test]
async fn non_rpc_json_returns_32600_and_keeps_connection() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    for frame in ["[1,2]", "42", "{\"hello\":true}"] {
        c.send(Message::text(frame)).await.unwrap();
        let r = next_json(&mut c).await;
        assert_eq!(r["error"]["code"], -32600, "frame {frame}");
        assert_eq!(r["id"], Value::Null);
    }
    send(&mut c, recorded(3)).await;
    assert_eq!(next_json(&mut c).await["id"], 1);
}

#[tokio::test]
async fn id_null_request_gets_invalid_request_error() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(
        &mut c,
        json!({"jsonrpc":"2.0","id":null,"method":"client.capabilities","params":{}}),
    )
    .await;
    let r = next_json(&mut c).await;
    assert_eq!(r["error"]["code"], -32600);
    assert_eq!(r["id"], Value::Null);
}

#[tokio::test]
async fn frame_with_result_and_error_is_invalid_request() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(
        &mut c,
        json!({"jsonrpc":"2.0","id":3,"result":{},"error":{"code":-1,"message":"m"}}),
    )
    .await;
    let r = next_json(&mut c).await;
    assert_eq!(r["error"]["code"], -32600);
}

#[tokio::test]
async fn notification_gets_no_response() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(&mut c, json!({"jsonrpc":"2.0","method":"no.such"})).await;
    send(
        &mut c,
        json!({"jsonrpc":"2.0","method":"client.capabilities","params":"bad"}),
    )
    .await;
    send(&mut c, json!({"jsonrpc":"2.0","id":9,"method":"no.such"})).await;
    // The first frame back answers the request, not the notifications.
    let r = next_json(&mut c).await;
    assert_eq!(r["id"], 9);
    assert_eq!(r["error"]["code"], -32601);
}

#[tokio::test]
async fn client_capabilities_sets_flag_and_validates_params() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(
        &mut c,
        json!({"jsonrpc":"2.0","id":1,"method":"client.capabilities","params":[1]}),
    )
    .await;
    assert_eq!(next_json(&mut c).await["error"]["code"], -32602);
}

#[tokio::test]
async fn gateway_ping_answers_ok() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(
        &mut c,
        json!({"jsonrpc":"2.0","id":5,"method":"gateway.ping"}),
    )
    .await;
    assert_eq!(next_json(&mut c).await["result"], json!({"ok": true}));
}

#[tokio::test]
async fn capabilities_flag_is_visible_to_handlers() {
    let (tx, mut rx) = mpsc::unbounded_channel::<bool>();
    let srv = start(move |s| {
        let mut d = default_dispatcher();
        d.register(
            "test.flag",
            handler(move |ctx, _| {
                let tx = tx.clone();
                async move {
                    tx.send(ctx.state.server_requests()).unwrap();
                    Ok(json!({}))
                }
            }),
        );
        s.dispatcher = Arc::new(d);
    })
    .await;
    let mut c = connect(&srv).await;
    send(&mut c, json!({"jsonrpc":"2.0","id":1,"method":"test.flag"})).await;
    next_json(&mut c).await;
    assert!(!recv_bounded(&mut rx, "the first test.flag report").await);
    send(&mut c, recorded(3)).await;
    next_json(&mut c).await;
    send(&mut c, json!({"jsonrpc":"2.0","id":2,"method":"test.flag"})).await;
    next_json(&mut c).await;
    assert!(recv_bounded(&mut rx, "the second test.flag report").await);
}

#[tokio::test]
async fn oversized_frame_closes_connection_with_1009() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    let big = "x".repeat(neo_server::ws::limits::MAX_TRANSPORT_MESSAGE_BYTES + 1);
    let _ = c.send(Message::text(big)).await;
    let code = until_closed(&mut c, Duration::from_secs(5)).await;
    assert_eq!(code, Some(u16::from(CloseCode::Size)));
}

#[tokio::test]
async fn idle_connection_is_closed_after_timeout() {
    let srv = start(|s| s.ws.idle_timeout = Duration::from_millis(300)).await;
    let mut c = connect(&srv).await;
    let code = until_closed(&mut c, Duration::from_secs(5)).await;
    assert_eq!(code, Some(u16::from(CloseCode::Away)));
}

#[tokio::test]
async fn any_frame_resets_the_idle_timer() {
    // 5 x 400 ms = 2 s > the 1.5 s idle timeout, with 1.1 s of margin
    // between two pings: without the reset the connection would be closed.
    let srv = start(|s| s.ws.idle_timeout = Duration::from_millis(1500)).await;
    let mut c = connect(&srv).await;
    for _ in 0..5 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        c.send(Message::Ping(vec![1].into())).await.unwrap();
    }
    // Still alive after 2 s > idle timeout.
    send(&mut c, recorded(3)).await;
    loop {
        let v = next_json(&mut c).await;
        if v["id"] == 1 {
            break;
        }
    }
}

fn flood_dispatcher(report: mpsc::UnboundedSender<usize>) -> neo_server::ws::Dispatcher {
    let mut d = default_dispatcher();
    d.register(
        "test.flood",
        handler(move |ctx, _| {
            let report = report.clone();
            async move {
                let frame = "x".repeat(64 * 1024);
                let mut sent = 0usize;
                while ctx.emit(frame.clone()).is_ok() {
                    sent += 1;
                    tokio::task::yield_now().await;
                    if sent > 100_000 {
                        break;
                    }
                }
                let _ = report.send(sent);
                Ok(json!({}))
            }
        }),
    );
    d
}

#[tokio::test]
async fn slow_client_is_disconnected_when_outbound_queue_full() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let srv = start(move |s| s.dispatcher = Arc::new(flood_dispatcher(tx))).await;
    let mut c = connect(&srv).await;
    send(
        &mut c,
        json!({"jsonrpc":"2.0","id":1,"method":"test.flood"}),
    )
    .await;
    // The client does not read: the flood handler must observe backpressure
    // (an Err from emit) after a bounded number of frames.
    let sent = tokio::time::timeout(Duration::from_secs(20), rx.recv())
        .await
        .expect("flood handler never saw backpressure")
        .unwrap();
    assert!(sent < 5_000, "unbounded queueing: {sent} frames accepted");
    // Now the client reads: it ends with 1013 or a dropped connection.
    let code = until_closed(&mut c, Duration::from_secs(20)).await;
    assert!(
        code.is_none() || code == Some(u16::from(CloseCode::Again)),
        "{code:?}"
    );
}

#[tokio::test]
async fn connection_tasks_are_cancelled_on_close() {
    struct Guard(Arc<AtomicBool>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let dropped = Arc::new(AtomicBool::new(false));
    let d2 = dropped.clone();
    let srv = start(move |s| {
        let mut d = default_dispatcher();
        d.register(
            "test.hang",
            handler(move |_ctx, _| {
                let g = Guard(d2.clone());
                async move {
                    let _g = g;
                    std::future::pending::<()>().await;
                    Ok(json!({}))
                }
            }),
        );
        s.dispatcher = Arc::new(d);
    })
    .await;
    let mut c = connect(&srv).await;
    send(&mut c, json!({"jsonrpc":"2.0","id":1,"method":"test.hang"})).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!dropped.load(Ordering::SeqCst), "handler dropped too early");
    drop(c);
    let end = tokio::time::Instant::now() + Duration::from_secs(5);
    while !dropped.load(Ordering::SeqCst) {
        assert!(
            tokio::time::Instant::now() < end,
            "handler future not dropped"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn two_connections_are_independent() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let srv = start(move |s| s.dispatcher = Arc::new(flood_dispatcher(tx))).await;
    let mut slow = connect(&srv).await;
    send(
        &mut slow,
        json!({"jsonrpc":"2.0","id":1,"method":"test.flood"}),
    )
    .await;
    let mut fast = connect(&srv).await;
    let started = tokio::time::Instant::now();
    send(&mut fast, recorded(3)).await;
    let r = next_json(&mut fast).await;
    assert_eq!(r["id"], 1);
    // Far below the 30 s write timeout the slow peer would otherwise impose.
    assert!(started.elapsed() < Duration::from_secs(4));
    // The slow one ends on its own, the fast one is still usable.
    recv_bounded(&mut rx, "the flooding handler to finish").await;
    send(
        &mut fast,
        json!({"jsonrpc":"2.0","id":2,"method":"no.such"}),
    )
    .await;
    assert_eq!(next_json(&mut fast).await["id"], 2);
    drop(slow);
}

#[tokio::test]
async fn in_flight_cap_uses_overloaded_code() {
    let srv = start(|s| {
        s.ws.max_inflight = 1;
        let mut d = default_dispatcher();
        d.register(
            "test.block",
            handler(|_ctx, _| async {
                std::future::pending::<()>().await;
                Ok(json!({}))
            }),
        );
        s.dispatcher = Arc::new(d);
    })
    .await;
    let mut c = connect(&srv).await;
    let req = |id: i64| json!({"jsonrpc":"2.0","id":id,"method":"test.block"});
    send(&mut c, req(1)).await;
    send(&mut c, req(2)).await;
    let v = next_json(&mut c).await;
    assert_eq!(v["id"], 2);
    assert_eq!(v["error"]["code"], -32001);
    assert_eq!(v["error"]["message"], "too many requests in flight");
}

#[test]
fn ws_config_epoch_fails_closed_without_a_random_source() {
    use neo_server::auth::{os_random, AuthError};
    use neo_server::ws::WsConfig;
    let failing = |_: &mut [u8]| Err(AuthError::Rng);
    assert_eq!(WsConfig::try_new(failing).unwrap_err(), AuthError::Rng);
    let cfg = WsConfig::try_new(os_random).unwrap();
    assert_eq!(cfg.replay_epoch.len(), 32);
    // `Default` never panics and still yields 32 hex digits.
    assert_eq!(WsConfig::default().replay_epoch.len(), 32);
}

#[tokio::test]
async fn invalid_method_with_an_id_is_answered_with_that_id() {
    let srv = start(|_| {}).await;
    let mut c = connect(&srv).await;
    send(&mut c, json!({"jsonrpc":"2.0","id":41,"method":42})).await;
    let r = next_json(&mut c).await;
    assert_eq!(r["error"]["code"], -32600);
    assert_eq!(r["id"], 41);
    send(&mut c, json!({"jsonrpc":"2.0","id":"abc","method":{}})).await;
    let r = next_json(&mut c).await;
    assert_eq!(r["error"]["code"], -32600);
    assert_eq!(r["id"], "abc");
}
