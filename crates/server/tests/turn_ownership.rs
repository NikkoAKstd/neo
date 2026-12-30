//! Turns belong to the session, not to the WebSocket connection: they survive
//! the connection closing, end on server shutdown and on `MAX_TURN_DURATION`,
//! and their frames go to the attached sinks.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::methods::inflight::{Inflight, MAX_INFLIGHT_BYTES};
use neo_server::methods::sinks::{SinkSet, MAX_SINKS_PER_SESSION};
use neo_server::methods::supervisor::{TurnSupervisor, MAX_TURN_DURATION};
use neo_server::methods::TURN_TIMEOUT_MESSAGE;
use neo_server::stats::Watchdog;
use neo_server::ws::dispatch::{ConnState, Ctx, Emitter};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::{SessionId, Store};
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

const LOGIN: &str = "alice@example.com";
type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ unit level

/// An emitter and the receiving end of its queue.
fn emitter(queue: usize) -> (Emitter, mpsc::Receiver<String>) {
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
    (ctx.emitter(), rx)
}

#[test]
fn sinkset_caps_at_four_and_evicts_oldest() {
    assert_eq!(MAX_SINKS_PER_SESSION, 4);
    let set = SinkSet::default();
    let mut rxs = Vec::new();
    let mut ids = Vec::new();
    for _ in 0..5 {
        let (e, rx) = emitter(8);
        ids.push(e.conn_id());
        set.attach(e);
        rxs.push(rx);
    }
    assert_eq!(set.len(), 4, "the fifth attachment evicts the oldest");
    set.broadcast("frame");
    // The oldest (first) sink got nothing, the four others got the frame.
    assert!(rxs[0].try_recv().is_err());
    for rx in rxs.iter_mut().skip(1) {
        assert_eq!(rx.try_recv().unwrap(), "frame");
    }
    // Ids are distinct per connection.
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 5);
}

#[test]
fn sinkset_attaching_the_same_connection_twice_keeps_one_sink() {
    let set = SinkSet::default();
    let (e, mut rx) = emitter(8);
    set.attach(e.clone());
    set.attach(e);
    assert_eq!(set.len(), 1);
    set.broadcast("x");
    assert_eq!(rx.try_recv().unwrap(), "x");
    assert!(rx.try_recv().is_err(), "delivered once");
}

#[test]
fn sinkset_removes_closed_emitters() {
    let set = SinkSet::default();
    let (alive, mut alive_rx) = emitter(8);
    let (gone, gone_rx) = emitter(8);
    let (full, _full_rx) = emitter(1);
    set.attach(alive);
    set.attach(gone);
    set.attach(full.clone());
    assert_eq!(set.len(), 3);

    drop(gone_rx); // its connection is closed
    assert!(full.emit("fill".into()).is_ok()); // its queue is now full
    set.broadcast("frame");

    // The closed one and the one whose queue was full are detached.
    assert_eq!(set.len(), 1);
    assert!(full.is_closed(), "a full queue closes that connection");
    assert_eq!(alive_rx.try_recv().unwrap(), "frame");
}

#[test]
fn inflight_is_capped_at_one_mib() {
    assert_eq!(MAX_INFLIGHT_BYTES, 1024 * 1024);
    let inflight = Inflight::new("hello".into());
    let chunk = "é".repeat(1000); // multi-byte: the cut must stay on a char boundary
    for _ in 0..2000 {
        inflight.push_text(&chunk);
    }
    let snap = inflight.snapshot();
    assert_eq!(snap.user, "hello");
    assert!(snap.assistant.len() <= MAX_INFLIGHT_BYTES);
    assert!(snap.assistant.len() > MAX_INFLIGHT_BYTES - 4);
    assert!(snap.assistant.chars().all(|c| c == 'é'));
}

#[tokio::test]
async fn supervisor_loop_ends_on_shutdown_after_draining() {
    assert_eq!(MAX_TURN_DURATION, Duration::from_secs(1800));
    let shutdown = CancellationToken::new();
    let (sup, sloop) = TurnSupervisor::new(shutdown.clone());
    let finished = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();

    let handle = tokio::spawn(sloop.run());
    while !sup.is_running() {
        tokio::task::yield_now().await;
    }
    let (token, flag) = (shutdown.clone(), finished.clone());
    sup.spawn(Box::pin(async move {
        let _ = started_tx.send(());
        token.cancelled().await;
        // Cleanup that takes a moment: the loop must wait for it.
        tokio::time::sleep(Duration::from_millis(100)).await;
        flag.store(true, Ordering::SeqCst);
    }))
    .unwrap();

    started_rx.await.unwrap();
    assert!(!handle.is_finished(), "runs until shutdown");

    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the loop ends after shutdown")
        .unwrap();
    assert!(
        finished.load(Ordering::SeqCst),
        "the task was drained, not dropped"
    );
    // The loop is gone: nothing can be spawned any more.
    assert!(sup.spawn(Box::pin(async {})).is_err());
}

/// Sets a flag when dropped (the task was dropped/aborted).
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn supervisor_drain_grace_abort_ends_the_loop() {
    let shutdown = CancellationToken::new();
    let (sup, sloop) = TurnSupervisor::new(shutdown.clone());
    let dropped = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();

    let grace = Duration::from_millis(150);
    let handle = tokio::spawn(sloop.run_with_grace(grace));
    while !sup.is_running() {
        tokio::task::yield_now().await;
    }
    let guard = DropFlag(dropped.clone());
    sup.spawn(Box::pin(async move {
        let _guard = guard;
        let _ = started_tx.send(());
        // A turn that ignores cancellation altogether.
        loop {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }))
    .unwrap();
    started_rx.await.unwrap();

    let t0 = std::time::Instant::now();
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the loop ends at the grace deadline")
        .unwrap();
    assert!(
        t0.elapsed() >= grace - Duration::from_millis(20),
        "the loop waited for the grace: {:?}",
        t0.elapsed()
    );
    assert!(
        dropped.load(Ordering::SeqCst),
        "the stubborn turn was aborted"
    );
}

// ------------------------------------------------------- server level

struct Srv {
    addr: SocketAddr,
    state: AppState,
    supervisor: tokio::task::JoinHandle<()>,
    _fake: FakeLlm,
    _dir: tempfile::TempDir,
}

fn text(chunks: &[&str]) -> Scripted {
    Scripted::Text(chunks.iter().map(|s| s.to_string()).collect())
}

async fn start(script: Vec<Scripted>, delay: Duration) -> Srv {
    start_driven(script, delay, true).await
}

/// `drive` false leaves the supervisor loop untaken (a forgotten loop).
async fn start_driven(script: Vec<Scripted>, delay: Duration, drive: bool) -> Srv {
    start_watched(
        script,
        delay,
        drive,
        Watchdog::with_reader(1, Arc::new(|| None)),
    )
    .await
}

async fn start_watched(
    script: Vec<Scripted>,
    delay: Duration,
    drive: bool,
    memory: Watchdog,
) -> Srv {
    let fake = FakeLlm::start_with_delay(script, delay);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build_with_watchdog(store, Arc::new(cfg), dir.path(), memory);
    let supervisor = if drive {
        let sloop = state
            .take_supervisor_loop()
            .expect("the loop is in the state");
        tokio::spawn(sloop.run())
    } else {
        tokio::spawn(async {})
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        state,
        supervisor,
        _fake: fake,
        _dir: dir,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn connect(srv: &Srv) -> Client {
    let id = Identity {
        login: LOGIN.into(),
    };
    let ticket = srv
        .state
        .auth
        .tokens
        .mint_ticket(&id, now())
        .unwrap()
        .as_str()
        .to_owned();
    let url = format!("ws://{}/api/ws?ticket={}", srv.addr, ticket);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ready = next_json(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready");
    c
}

async fn next_json(c: &mut Client) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), c.next())
            .await
            .expect("timed out waiting for a frame")
            .expect("connection ended")
            .expect("ws error");
        match m {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message {other:?}"),
        }
    }
}

async fn send(c: &mut Client, id: i64, method: &str, params: Value) {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
}

async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    send(c, id, method, params).await;
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

async fn read_until(c: &mut Client, mut pred: impl FnMut(&Value) -> bool) -> Vec<Value> {
    let mut out = Vec::new();
    loop {
        let f = next_json(c).await;
        let done = pred(&f);
        out.push(f);
        if done {
            return out;
        }
    }
}

fn is_event(f: &Value, kind: &str) -> bool {
    f["method"] == "event" && f["params"]["type"] == kind
}

/// Creates a session and submits a prompt; returns `(runtime, stored)`.
async fn create_and_submit(c: &mut Client) -> (String, String) {
    let r = call(c, 1, "session.create", json!({"cols": 96})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming");
    (rt, stored)
}

/// Polls until the session is idle and both messages are stored.
async fn settled_messages(state: &AppState, stored: &str) -> Vec<neo_store::MessageRecord> {
    let id = SessionId(stored.to_owned());
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let msgs = state.store.load_messages(&id).await.unwrap();
            if state.sessions.registry.running_count() == 0
                && state.sessions.limiter.available() == 2
                && msgs.len() == 2
            {
                return msgs;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("turn ended, messages stored, state cleared")
}

#[tokio::test]
async fn turn_survives_connection_close() {
    let chunks: Vec<&str> = vec!["slow "; 10];
    let srv = start(vec![text(&chunks)], Duration::from_millis(50)).await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut c).await;
    for _ in 0..2 {
        read_until(&mut c, |f| is_event(f, "message.delta")).await;
    }
    drop(c); // the connection vanishes mid-turn

    let msgs = settled_messages(&srv.state, &stored).await;
    assert!(!msgs[1].interrupted, "the turn ran to its end");
    assert_eq!(msgs[1].content.matches("slow").count(), 10);
}

#[tokio::test]
async fn server_shutdown_cancels_running_turn_and_persists_interrupted() {
    let chunks: Vec<&str> = vec!["slow "; 60];
    let srv = start(vec![text(&chunks)], Duration::from_millis(50)).await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut c).await;
    read_until(&mut c, |f| is_event(f, "message.delta")).await;

    srv.state.shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(10), srv.supervisor)
        .await
        .expect("the supervisor loop ends after draining")
        .unwrap();

    let msgs = settled_messages(&srv.state, &stored).await;
    assert!(msgs[1].interrupted, "partial reply is marked interrupted");
    assert!(msgs[1].content.starts_with("slow"));
    assert!(msgs[1].content.matches("slow").count() < 60);
}

#[tokio::test]
async fn max_turn_duration_interrupts_with_fixed_error() {
    let chunks: Vec<&str> = vec!["slow "; 80];
    let srv = start(vec![text(&chunks)], Duration::from_millis(50)).await;
    srv.state
        .sessions
        .set_max_turn_duration(Duration::from_millis(400));
    let mut c = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut c).await;

    let frames = read_until(&mut c, |f| {
        is_event(f, "session.info") && f["params"]["payload"]["running"] == false
    })
    .await;
    let terminals: Vec<&Value> = frames
        .iter()
        .filter(|f| is_event(f, "message.complete") || is_event(f, "error"))
        .collect();
    assert_eq!(terminals.len(), 1, "exactly one terminal frame");
    assert!(is_event(terminals[0], "error"));
    assert_eq!(
        terminals[0]["params"]["payload"]["message"],
        TURN_TIMEOUT_MESSAGE
    );

    let msgs = settled_messages(&srv.state, &stored).await;
    assert!(msgs[1].interrupted, "partial reply is marked interrupted");
    assert!(msgs[1].content.matches("slow").count() < 80);
}

#[tokio::test]
async fn supervisor_refuses_work_unless_its_loop_is_driven() {
    let shutdown = CancellationToken::new();
    let (sup, sloop) = TurnSupervisor::new(shutdown.clone());
    assert!(!sup.is_running());
    assert_eq!(
        sup.spawn(Box::pin(async {})),
        Err(neo_server::ws::SpawnError::Closed),
        "not driven yet: refused, not queued"
    );
    let handle = tokio::spawn(sloop.run());
    tokio::time::timeout(Duration::from_secs(5), async {
        while !sup.is_running() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("running once driven");
    assert!(sup.spawn(Box::pin(async {})).is_ok());
    shutdown.cancel();
    handle.await.unwrap();
    assert!(!sup.is_running());
    assert!(sup.spawn(Box::pin(async {})).is_err());
}

#[tokio::test]
async fn submit_with_undriven_loop_is_a_clear_error_and_leaves_session_idle() {
    let srv = start_driven(vec![text(&["a "])], Duration::ZERO, false).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for id in [2, 3] {
        let r = call(
            &mut c,
            id,
            "prompt.submit",
            json!({"session_id": rt, "text": "go"}),
        )
        .await;
        assert_eq!(r["error"]["message"], "server shutting down", "{r}");
    }
    assert_eq!(srv.state.sessions.registry.running_count(), 0);
    // Refused before any write: no user row was persisted.
    assert_eq!(user_rows(&srv, &stored).await, 0);
}

#[tokio::test]
async fn terminal_survives_registry_eviction_between_guard_drop_and_emission() {
    let srv = start(vec![text(&["hi "])], Duration::ZERO).await;
    let evicted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (reg, count) = (srv.state.sessions.registry.clone(), evicted.clone());
    srv.state
        .sessions
        .set_before_conclude_hook(Arc::new(move || {
            count.fetch_add(reg.evict_idle(), Ordering::SeqCst);
        }));
    let mut c = connect(&srv).await;
    create_and_submit(&mut c).await;
    let frames = read_until(&mut c, |f| {
        is_event(f, "session.info") && f["params"]["payload"]["running"] == false
    })
    .await;
    assert!(evicted.load(Ordering::SeqCst) >= 1, "the entry was evicted");
    let terminals = frames
        .iter()
        .filter(|f| is_event(f, "message.complete") || is_event(f, "error"))
        .count();
    assert_eq!(terminals, 1, "the terminal still reached the sink");
}

// ------------------------------------- reserve before persisting (P15b)

use neo_server::methods::supervisor::{Priority, SpawnPermit, DEFAULT_ACCEPTED};
use neo_server::ws::SpawnError;

/// Takes all the room for the turns someone waits for; the next `reserve` is `Full`.
fn exhaust(sup: &TurnSupervisor) -> Vec<SpawnPermit> {
    let mut held = Vec::new();
    loop {
        match sup.reserve(Priority::Interactive) {
            Ok(p) => held.push(p),
            Err(SpawnError::Full) => return held,
            Err(_) => panic!("loop not driven"),
        }
        assert!(held.len() <= DEFAULT_ACCEPTED, "capacity is bounded");
    }
}

async fn user_rows(srv: &Srv, stored: &str) -> usize {
    srv.state
        .store
        .load_messages(&SessionId(stored.to_owned()))
        .await
        .unwrap()
        .iter()
        .filter(|m| m.role == neo_store::Role::User)
        .count()
}

#[tokio::test]
async fn dropped_permit_returns_capacity() {
    let (sup, sloop) = TurnSupervisor::new(CancellationToken::new());
    tokio::spawn(sloop.run());
    while !sup.is_running() {
        tokio::task::yield_now().await;
    }
    let mut held = exhaust(&sup);
    assert_eq!(held.len(), DEFAULT_ACCEPTED);
    let reserve = || sup.reserve(Priority::Interactive);
    assert!(matches!(reserve(), Err(SpawnError::Full)));
    // A crowd takes nothing from the scheduled jobs.
    assert!(sup.reserve(Priority::Background).is_ok());
    drop(held.pop());
    let again = reserve();
    assert!(again.is_ok(), "the dropped permit's slot is free again");
    assert!(matches!(reserve(), Err(SpawnError::Full)));
}

#[tokio::test]
async fn refused_spawn_leaves_no_user_row_and_a_retry_stores_exactly_one() {
    let srv = start(vec![text(&["ok "])], Duration::ZERO).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let held = exhaust(&srv.state.sessions.supervisor);

    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    assert_eq!(r["error"]["code"], -32001, "{r}");
    let said = r["error"]["message"].as_str().unwrap();
    assert!(said.contains("too many messages already wait"), "{said}");
    assert_eq!(user_rows(&srv, &stored).await, 0, "nothing persisted");
    assert_eq!(
        srv.state.sessions.registry.running_count(),
        0,
        "guard released"
    );

    // Capacity is back: the retry stores exactly one user message.
    drop(held);
    send(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    read_until(&mut c, |f| {
        is_event(f, "session.info") && f["params"]["payload"]["running"] == false
    })
    .await;
    assert_eq!(user_rows(&srv, &stored).await, 1);
}

#[tokio::test]
async fn persist_failure_after_reserve_returns_the_capacity() {
    // The failure is staged with a SQLite trigger: SQLite only.
    if neo_store::testing_on_postgres() {
        return;
    }
    let srv = start(vec![text(&["ok "])], Duration::ZERO).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let db = rusqlite::Connection::open(srv._dir.path().join("neo.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_insert BEFORE INSERT ON messages \
         BEGIN SELECT RAISE(ABORT, 'disk is full'); END;",
    )
    .unwrap();
    for id in 2..2 + 2 * DEFAULT_ACCEPTED as i64 {
        let r = call(
            &mut c,
            id,
            "prompt.submit",
            json!({"session_id": rt, "text": "go"}),
        )
        .await;
        assert_eq!(r["error"]["message"], "storage error", "{r}");
    }
    // More failures than slots, yet every slot is still free.
    let held = exhaust(&srv.state.sessions.supervisor);
    assert_eq!(held.len(), DEFAULT_ACCEPTED);
}

#[tokio::test]
async fn broadcast_reaches_all_live_sinks_of_a_running_turn() {
    let chunks: Vec<&str> = vec!["tok "; 12];
    let srv = start(vec![text(&chunks)], Duration::from_millis(40)).await;
    let mut a = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    let mut b = connect(&srv).await;
    let r = call(&mut b, 7, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["running"], true, "attached while the turn runs");

    let done =
        |f: &Value| is_event(f, "session.info") && f["params"]["payload"]["running"] == false;
    let from_a = read_until(&mut a, done).await;
    let from_b = read_until(&mut b, done).await;
    let key = |f: &Value| {
        (
            f["params"]["seq"].as_u64().unwrap(),
            f["params"]["type"].clone(),
        )
    };
    let events = |v: &[Value]| -> Vec<(u64, Value)> {
        v.iter()
            .filter(|f| f["method"] == "event")
            .map(key)
            .collect()
    };
    let (ea, eb) = (events(&from_a), events(&from_b));
    assert!(!eb.is_empty() && eb.last().unwrap().1 == "session.info");
    // B joined mid-turn: everything it received after attaching is exactly
    // the tail of what A received, same frames, same order.
    let first = eb[0].0;
    let tail_a: Vec<_> = ea
        .iter()
        .filter(|(seq, _)| *seq >= first)
        .cloned()
        .collect();
    assert_eq!(tail_a, eb);
    assert!(
        eb.iter().any(|(_, t)| t == "message.delta"),
        "joined while deltas were still streaming"
    );
    assert!(ea.iter().any(|(_, t)| t == "message.complete"));
}

/// Shutdown between `reserve` and `send` (the user message is written in between): the loop is
/// gone, so the task is dropped at once, never left in a channel nobody reads.
#[tokio::test]
async fn a_task_sent_after_the_loop_ended_is_dropped_not_parked() {
    let shutdown = CancellationToken::new();
    let (sup, sloop) = TurnSupervisor::new(shutdown.clone());
    let handle = tokio::spawn(sloop.run());
    while !sup.is_running() {
        tokio::task::yield_now().await;
    }
    let permit = sup.reserve(Priority::Interactive).expect("the loop runs");
    shutdown.cancel();
    handle.await.unwrap();
    let dropped = Arc::new(AtomicBool::new(false));
    let guard = DropFlag(dropped.clone());
    permit.send(Box::pin(async move {
        let _guard = guard;
    }));
    assert!(
        dropped.load(Ordering::SeqCst),
        "the task must not wait for ever"
    );
}

/// A message neo said it had queued is played later, not dropped, when the server cannot take it at the moment its
/// turn comes (here: short of memory; a full server goes the same way).
#[tokio::test]
async fn a_queued_message_survives_a_server_that_cannot_take_it_yet() {
    let used = Arc::new(AtomicU64::new(0));
    let memory = {
        let used = used.clone();
        let read = move || Some(used.load(Ordering::SeqCst));
        Watchdog::with_reader_ttl(100, Arc::new(read), Duration::ZERO)
    };
    let script = vec![text(&["one ", "two ", "three "]), text(&["later "])];
    let srv = start_watched(script, Duration::from_millis(200), true, memory).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let submit = |text: &str| json!({"session_id": rt, "text": text, "queued": true});
    let r = call(&mut c, 2, "prompt.submit", submit("first")).await;
    assert_eq!(r["result"]["status"], "streaming", "{r}");
    let r = call(&mut c, 3, "prompt.submit", submit("second")).await;
    assert_eq!(r["result"]["status"], "queued", "{r}");

    used.store(1000, Ordering::SeqCst);
    read_until(&mut c, |f| {
        is_event(f, "session.info") && f["params"]["payload"]["running"] == false
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(user_rows(&srv, &stored).await, 1);
    used.store(0, Ordering::SeqCst);
    read_until(&mut c, |f| is_event(f, "message.complete")).await;
    assert_eq!(user_rows(&srv, &stored).await, 2);
}
