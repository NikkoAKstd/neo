//! Byte budget of the per-connection outbound queue: over a real
//! socket for the writer/reader behaviour, and on bare `Ctx`/`Emitter`
//! values (a queue nobody drains = a paused writer) for the exact accounting.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::ws::limits::MAX_OUTBOUND_QUEUE_BYTES;
use neo_server::ws::{default_dispatcher, ConnState, Ctx, EmitError, Handler};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

const LOGIN: &str = "alice@example.com";
const MIB: usize = 1024 * 1024;
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// What a test handler recorded about the connection that called it.
#[derive(Clone)]
struct Probe {
    state: Arc<ConnState>,
    cancel: CancellationToken,
}
type Probes = Arc<Mutex<HashMap<String, Probe>>>;

struct Srv {
    addr: SocketAddr,
    state: AppState,
    probes: Probes,
    _dir: tempfile::TempDir,
}

fn handler<F, Fut>(f: F) -> Handler
where
    F: Fn(Ctx, Value) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Value, neo_protocol::RpcError>> + Send + 'static,
{
    Arc::new(move |ctx, p| Box::pin(f(ctx, p)))
}

/// `test.emit {tag, n, size, pace?, drain?}`: records the connection under `tag`,
/// then emits `n` frames of `size` bytes without waiting (stopping at the
/// first refusal). With `pace`, waits (bounded) for the writer to drain below
/// 1 MiB before each frame, like a producer that keeps up with its reader.
/// Answers `{sent, refused}`.
fn dispatcher(probes: Probes) -> neo_server::ws::Dispatcher {
    let probes_for_seq = probes.clone();
    let mut d = default_dispatcher();
    d.register(
        "test.emit",
        handler(move |ctx, p| {
            let probes = probes.clone();
            async move {
                let tag = p["tag"].as_str().unwrap_or("").to_owned();
                probes.lock().unwrap().insert(
                    tag,
                    Probe {
                        state: ctx.state.clone(),
                        cancel: ctx.cancel.clone(),
                    },
                );
                let n = p["n"].as_u64().unwrap_or(0);
                let size = p["size"].as_u64().unwrap_or(0) as usize;
                let pace = p["pace"].as_bool().unwrap_or(false);
                let frame = "x".repeat(size);
                let (mut sent, mut refused) = (0u64, false);
                for _ in 0..n {
                    if pace {
                        let end = tokio::time::Instant::now() + Duration::from_secs(20);
                        while ctx.state.pending_bytes() > MIB && tokio::time::Instant::now() < end {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                    }
                    if ctx.emit(frame.clone()).is_err() {
                        refused = true;
                        break;
                    }
                    sent += 1;
                }
                if p["drain"].as_bool().unwrap_or(false) {
                    // The response is a frame too: let the queue empty first.
                    let end = tokio::time::Instant::now() + Duration::from_secs(20);
                    while ctx.state.pending_bytes() > 0 && tokio::time::Instant::now() < end {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                }
                Ok(json!({"sent": sent, "refused": refused}))
            }
        }),
    );
    // `test.seq {tag, sizes}`: emits one frame per size; before the second one it
    // waits (bounded) for the writer to have dequeued the first (`pending == 0`).
    let probes2 = probes_for_seq;
    d.register(
        "test.seq",
        handler(move |ctx, p| {
            let probes = probes2.clone();
            async move {
                let tag = p["tag"].as_str().unwrap_or("").to_owned();
                probes.lock().unwrap().insert(
                    tag.clone(),
                    Probe {
                        state: ctx.state.clone(),
                        cancel: ctx.cancel.clone(),
                    },
                );
                let sizes: Vec<usize> = p["sizes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_u64().unwrap() as usize)
                    .collect();
                let mut refused = 0;
                for (i, size) in sizes.into_iter().enumerate() {
                    let end = tokio::time::Instant::now() + Duration::from_secs(3);
                    while i == 1
                        && ctx.state.pending_bytes() > 0
                        && tokio::time::Instant::now() < end
                    {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    if ctx.emit("x".repeat(size)).is_err() {
                        refused += 1;
                    }
                }
                probes.lock().unwrap().insert(
                    format!("{tag}.done"),
                    Probe {
                        state: ctx.state.clone(),
                        cancel: ctx.cancel.clone(),
                    },
                );
                Ok(json!({"refused": refused}))
            }
        }),
    );
    d
}

async fn start() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = "http://127.0.0.1:9/v1".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let mut state = AppState::build(store, Arc::new(cfg), dir.path());
    let probes = Probes::default();
    state.dispatcher = Arc::new(dispatcher(probes.clone()));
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
        probes,
        _dir: dir,
    }
}

async fn connect(srv: &Srv) -> Client {
    let id = Identity {
        login: LOGIN.into(),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let t = srv.state.auth.tokens.mint_ticket(&id, now).unwrap();
    let url = format!("ws://{}/api/ws?ticket={}", srv.addr, t.as_str());
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ready = next_text(&mut c).await;
    assert!(ready.contains("gateway.ready"));
    c
}

async fn next_text(c: &mut Client) -> String {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(20), c.next())
            .await
            .expect("timed out waiting for a frame")
            .expect("connection ended")
            .expect("read error");
        match m {
            Message::Text(t) => return t.as_str().to_owned(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message {other:?}"),
        }
    }
}

async fn call_emit(c: &mut Client, id: u64, params: Value) {
    let req = json!({"jsonrpc":"2.0","id":id,"method":"test.emit","params":params});
    c.send(Message::text(req.to_string())).await.unwrap();
}

/// Reads frames until the JSON-RPC response with `id`; returns it and the
/// number of other (flood) frames seen before.
async fn read_response(c: &mut Client, id: u64) -> (Value, usize) {
    let mut others = 0;
    loop {
        let t = next_text(c).await;
        if t.len() < 1000 {
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                if v["id"] == id {
                    return (v, others);
                }
            }
        }
        others += 1;
    }
}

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

async fn probe(srv: &Srv, tag: &str) -> Probe {
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(p) = srv.probes.lock().unwrap().get(tag) {
            return p.clone();
        }
        assert!(tokio::time::Instant::now() < end, "no probe {tag}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(tokio::time::Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A context on a queue of `queue` frames nobody drains (a paused writer).
fn paused_ctx(queue: usize) -> (Ctx, mpsc::Receiver<String>) {
    let (tx, rx) = mpsc::channel::<String>(queue);
    let (spawn_tx, _spawn_rx) = mpsc::channel(1);
    let ctx = Ctx::new(
        Identity {
            login: LOGIN.into(),
        },
        tx,
        spawn_tx,
        CancellationToken::new(),
        Arc::new(ConnState::default()),
    );
    (ctx, rx)
}

#[tokio::test]
async fn queue_over_byte_budget_closes_with_1013() {
    let srv = start().await;
    let mut c = connect(&srv).await;
    // 40 x 2 MiB = 80 MiB: far over the budget, yet only 40 of the 64 frame
    // slots, so only the byte budget can refuse. The client does not read.
    call_emit(&mut c, 1, json!({"tag":"a","n":40,"size":2*MIB})).await;
    let p = probe(&srv, "a").await;
    tokio::time::timeout(Duration::from_secs(10), p.cancel.cancelled())
        .await
        .expect("connection not cancelled once the byte budget was exceeded");
    // Now the client reads: 1013 (or a dropped socket when the flush failed).
    let code = until_closed(&mut c, Duration::from_secs(20)).await;
    assert!(
        code.is_none() || code == Some(u16::from(CloseCode::Again)),
        "{code:?}"
    );
}

#[tokio::test]
async fn byte_counter_returns_to_zero_after_drain() {
    let srv = start().await;
    let mut c = connect(&srv).await;
    // 50 x 100 KiB = 5 MiB: under both bounds.
    call_emit(&mut c, 1, json!({"tag":"a","n":50,"size":100*1024})).await;
    let (resp, others) = read_response(&mut c, 1).await;
    assert_eq!(resp["result"]["sent"], 50);
    assert_eq!(resp["result"]["refused"], false);
    assert_eq!(others, 50);
    let p = probe(&srv, "a").await;
    wait_until("pending_bytes back to 0", || p.state.pending_bytes() == 0).await;
    assert!(!p.cancel.is_cancelled());
}

#[tokio::test]
async fn fast_reader_never_hits_the_budget() {
    let srv = start().await;
    let mut c = connect(&srv).await;
    // 400 x 64 KiB = 25 MiB in total, three times the budget, but paced.
    call_emit(
        &mut c,
        1,
        json!({"tag":"a","n":400,"size":64*1024,"pace":true}),
    )
    .await;
    let (resp, others) = read_response(&mut c, 1).await;
    assert_eq!(resp["result"]["sent"], 400, "{resp}");
    assert_eq!(resp["result"]["refused"], false);
    assert_eq!(others, 400);
    let p = probe(&srv, "a").await;
    assert!(!p.cancel.is_cancelled());
    wait_until("pending_bytes back to 0", || p.state.pending_bytes() == 0).await;
}

#[tokio::test]
async fn budget_is_per_connection_not_global() {
    let srv = start().await;
    let mut stalled = connect(&srv).await;
    let mut fast = connect(&srv).await;
    call_emit(&mut stalled, 1, json!({"tag":"slow","n":40,"size":2*MIB})).await;
    let slow = probe(&srv, "slow").await;
    tokio::time::timeout(Duration::from_secs(10), slow.cancel.cancelled())
        .await
        .expect("stalled connection not closed");
    // The other connection, with its own counter, is unaffected and can
    // itself use most of the budget.
    call_emit(&mut fast, 1, json!({"tag":"fast","n":3,"size":2*MIB})).await;
    let (resp, others) = read_response(&mut fast, 1).await;
    assert_eq!(resp["result"]["sent"], 3);
    assert_eq!(others, 3);
    let f = probe(&srv, "fast").await;
    assert!(!f.cancel.is_cancelled());
    wait_until("fast drained", || f.state.pending_bytes() == 0).await;
    let _ = until_closed(&mut stalled, Duration::from_secs(20)).await;
}

#[tokio::test]
async fn oversized_frame_reaches_a_real_reader_when_queue_is_empty() {
    let srv = start().await;
    let mut c = connect(&srv).await;
    let big = MAX_OUTBOUND_QUEUE_BYTES + 4 * MIB;
    call_emit(&mut c, 1, json!({"tag":"a","n":1,"size":big,"drain":true})).await;
    let mut got = 0;
    let mut saw = false;
    while !saw {
        let t = next_text(&mut c).await;
        if t.len() >= big {
            got = t.len();
        } else if t.contains("\"id\":1") {
            saw = true;
        }
    }
    assert_eq!(got, big);
    let p = probe(&srv, "a").await;
    assert!(!p.cancel.is_cancelled());
    wait_until("drained", || p.state.pending_bytes() == 0).await;
}

/// Frames of `sizes` through `test.seq` to a client that does NOT read
/// until the handler is done (so the writer stays mid-write of the first
/// frame, whose bytes must no longer count). Returns the probe, the
/// handler's response and the number of other frames received afterwards.
async fn run_seq(srv: &Srv, tag: &str, sizes: &[usize]) -> (Probe, Value, usize) {
    let mut c = connect(srv).await;
    let req =
        json!({"jsonrpc":"2.0","id":1,"method":"test.seq","params":{"tag":tag,"sizes":sizes}});
    c.send(Message::text(req.to_string())).await.unwrap();
    let done = probe(srv, &format!("{tag}.done")).await;
    assert!(
        !done.cancel.is_cancelled(),
        "refused while the head frame was being written"
    );
    let (resp, others) = read_response(&mut c, 1).await;
    (probe(srv, tag).await, resp, others)
}

#[tokio::test]
async fn oversized_frame_followed_by_small_frames_is_not_refused() {
    let srv = start().await;
    let big = MAX_OUTBOUND_QUEUE_BYTES + 4 * MIB; // 12 MiB
    let sizes = [big, MIB, 1000, 2000, 3000, 4000];
    let (p, resp, others) = run_seq(&srv, "a", &sizes).await;
    assert_eq!(resp["result"]["refused"], 0, "{resp}");
    assert_eq!(others, sizes.len());
    assert!(!p.cancel.is_cancelled());
    wait_until("pending_bytes back to 0", || p.state.pending_bytes() == 0).await;
}

#[tokio::test]
async fn near_budget_frame_followed_by_small_event_is_not_refused() {
    let srv = start().await;
    let near = 79 * MIB / 10; // 7.9 MiB
    let (p, resp, others) = run_seq(&srv, "a", &[near, 200_000, 200_000]).await;
    assert_eq!(resp["result"]["refused"], 0, "{resp}");
    assert_eq!(others, 3);
    assert!(!p.cancel.is_cancelled());

    // Deterministic seam: while the 7.9 MiB frame is still WAITING, the
    // budget bounds what comes behind it.
    let (ctx, _rx) = paused_ctx(64);
    assert_eq!(ctx.emit("x".repeat(near)), Ok(()));
    assert_eq!(ctx.emit("y".repeat(200_000)), Err(EmitError::Overloaded));
    assert_eq!(ctx.state.close_code(), Some(1013));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_emitters_never_jointly_exceed_the_budget() {
    let (ctx, _rx) = paused_ctx(256);
    let admitted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for t in 0..32usize {
        let em = ctx.emitter();
        let admitted = admitted.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..4 {
                // One task sends oversize frames, the others 1 MiB ones.
                let size = if t == 0 { 12 * MIB } else { MIB };
                if em.emit("x".repeat(size)).is_ok() {
                    admitted.fetch_add(size, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let total = admitted.load(std::sync::atomic::Ordering::SeqCst);
    // At most the budget, or one oversize admission on an empty queue.
    assert!(total <= MAX_OUTBOUND_QUEUE_BYTES.max(12 * MIB), "{total}");
    assert!(total >= MIB);
    assert_eq!(ctx.state.pending_bytes(), total, "counter is exact");
}

#[tokio::test]
async fn single_oversized_frame_is_admitted_when_queue_is_empty_and_rejected_when_not() {
    let big = || "x".repeat(MAX_OUTBOUND_QUEUE_BYTES + 4 * MIB); // 12 MiB

    // Empty queue: admitted, though alone over the budget.
    let (ctx, _rx) = paused_ctx(64);
    assert_eq!(ctx.emit(big()), Ok(()));
    assert_eq!(ctx.state.pending_bytes(), 12 * MIB);
    assert!(!ctx.cancel.is_cancelled());

    // A 1 KiB frame still WAITING: the same frame is refused, 1013.
    let (ctx, _rx) = paused_ctx(64);
    assert_eq!(ctx.emit("y".repeat(1024)), Ok(()));
    assert_eq!(ctx.emit(big()), Err(EmitError::Overloaded));
    assert!(ctx.cancel.is_cancelled());
    assert_eq!(ctx.state.close_code(), Some(1013));
    assert_eq!(ctx.state.pending_bytes(), 1024, "refusal leaks nothing");

    // An oversize frame still WAITING: a second one is refused too.
    let (ctx, _rx) = paused_ctx(64);
    assert_eq!(ctx.emit(big()), Ok(()));
    assert_eq!(ctx.emit(big()), Err(EmitError::Overloaded));
}

#[tokio::test]
async fn budget_is_inclusive_at_the_limit() {
    let (ctx, _rx) = paused_ctx(64);
    assert_eq!(ctx.emit("a".repeat(MAX_OUTBOUND_QUEUE_BYTES - 1)), Ok(()));
    assert_eq!(ctx.emit("b".to_owned()), Ok(()), "exactly the budget");
    assert_eq!(ctx.state.pending_bytes(), MAX_OUTBOUND_QUEUE_BYTES);
    assert_eq!(ctx.emit("c".to_owned()), Err(EmitError::Overloaded));
    assert!(ctx.cancel.is_cancelled());
}

#[tokio::test]
async fn rollback_on_try_send_failure_keeps_the_counter_exact() {
    // Frame-count queue of 1: the second frame is refused by `try_send`
    // AFTER its bytes were reserved; they must be given back.
    let (ctx, _rx) = paused_ctx(1);
    assert_eq!(ctx.emit("a".repeat(1000)), Ok(()));
    assert_eq!(ctx.emit("b".repeat(500)), Err(EmitError::Overloaded));
    assert_eq!(ctx.state.pending_bytes(), 1000);
    assert!(ctx.cancel.is_cancelled());

    // Closed queue: bytes are given back too.
    let (ctx, rx2) = paused_ctx(4);
    drop(rx2);
    assert_eq!(ctx.emit("c".repeat(300)), Err(EmitError::Closed));
    assert_eq!(ctx.state.pending_bytes(), 0);
}

#[tokio::test]
async fn sinks_share_the_connection_counter() {
    let (ctx, _rx) = paused_ctx(64);
    let sink = ctx.emitter(); // what a session keeps
    let sink2 = sink.clone();
    assert_eq!(ctx.emit("a".repeat(MIB)), Ok(()));
    assert_eq!(sink.emit("b".repeat(2 * MIB)), Ok(()));
    assert_eq!(sink2.emit("c".repeat(3 * MIB)), Ok(()));
    assert_eq!(ctx.state.pending_bytes(), 6 * MIB);
    // 6 + 3 > 8 through the Ctx: the sinks' bytes count against it.
    assert_eq!(ctx.emit("d".repeat(3 * MIB)), Err(EmitError::Overloaded));
    assert!(ctx.cancel.is_cancelled());
    assert!(sink.is_closed());
    assert_eq!(ctx.state.pending_bytes(), 6 * MIB);
}
