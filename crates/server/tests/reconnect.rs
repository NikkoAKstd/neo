//! `session.resume` re-attaches a (new) connection to a live session and
//! exposes the in-flight turn, so that a client that lost its socket catches
//! up: `running`, `turn_started_at`, `inflight {assistant, streaming, user}`,
//! then the rest of the stream, without gap or duplicate.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use neo_server::auth::Identity;
use neo_server::methods::inflight::Inflight;
use neo_server::methods::sinks::MAX_SINKS_PER_SESSION;
use neo_server::methods::SessionRegistry;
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

// ------------------------------------------------------------- helpers

struct Srv {
    addr: SocketAddr,
    state: AppState,
    _fake: FakeLlm,
    _dir: tempfile::TempDir,
}

/// `n` distinct chunks `w0 `, `w1 `, ... : a gap or a duplicate is visible.
fn chunks(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("w{i} ")).collect()
}

async fn start(script: Vec<Scripted>, delay: Duration) -> Srv {
    let fake = FakeLlm::start_with_delay(script, delay);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build(store, Arc::new(cfg), dir.path());
    let sloop = state
        .take_supervisor_loop()
        .expect("the loop is in the state");
    tokio::spawn(sloop.run());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        state,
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
        let m = tokio::time::timeout(Duration::from_secs(15), c.next())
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

/// The response to request `id` and the frames that arrived before it (events
/// emitted between the attachment and the response: the app buffers them).
async fn call_with_early(
    c: &mut Client,
    id: i64,
    method: &str,
    params: Value,
) -> (Value, Vec<Value>) {
    send(c, id, method, params).await;
    let mut early = Vec::new();
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return (f, early);
        }
        early.push(f);
    }
}

async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    call_with_early(c, id, method, params).await.0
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

fn delta_text(f: &Value) -> Option<&str> {
    is_event(f, "message.delta")
        .then(|| f["params"]["payload"]["text"].as_str())
        .flatten()
}

fn seq_of(f: &Value) -> Option<u64> {
    f["params"]["seq"].as_u64()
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

async fn resume(c: &mut Client, id: i64, stored: &str) -> (Value, Vec<Value>) {
    call_with_early(
        c,
        id,
        "session.resume",
        json!({"session_id": stored, "omit_messages": true}),
    )
    .await
}

/// Reads `c` up to its `message.complete`; the delta texts and every frame.
async fn drain_to_complete(c: &mut Client) -> (Vec<String>, Vec<Value>) {
    let frames = read_until(c, |f| is_event(f, "message.complete")).await;
    let deltas = frames
        .iter()
        .filter_map(|f| delta_text(f).map(str::to_owned))
        .collect();
    (deltas, frames)
}

fn sinks_len(srv: &Srv, rt: &str) -> usize {
    srv.state
        .sessions
        .registry
        .get_runtime(rt)
        .expect("session registered")
        .sinks
        .len()
}

/// Polls (bounded) until `pred` holds.
async fn wait_for(what: &str, mut pred: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while !pred() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

fn slow_script(n: usize) -> Vec<Scripted> {
    vec![Scripted::Text(chunks(n))]
}

// --------------------------------------------------------------- tests

#[tokio::test]
async fn resume_on_running_session_returns_running_inflight_and_attaches() {
    let srv = start(slow_script(60), Duration::from_millis(30)).await;
    let mut a = connect(&srv).await;
    let (rt, stored) = create_and_submit(&mut a).await;
    for _ in 0..3 {
        read_until(&mut a, |f| delta_text(f).is_some()).await;
    }

    let mut b = connect(&srv).await;
    assert_eq!(sinks_len(&srv, &rt), 1, "only A is attached");
    let (r, _early) = resume(&mut b, 1, &stored).await;
    let res = &r["result"];
    assert_eq!(res["running"], true);
    assert_eq!(res["status"], "running");
    assert_eq!(res["info"]["running"], true);
    assert!(res["turn_started_at"].as_f64().unwrap() > 0.0);
    assert_eq!(res["session_id"], rt.as_str());
    assert_eq!(res["resumed"], stored.as_str());
    let inflight = &res["inflight"];
    assert_eq!(inflight["streaming"], true);
    assert_eq!(inflight["user"], "go");
    let assistant = inflight["assistant"].as_str().unwrap();
    assert!(assistant.starts_with("w0 w1 w2 "), "got {assistant:?}");
    assert_eq!(sinks_len(&srv, &rt), 2, "B is attached next to A");

    // The rest of the stream reaches B.
    let (deltas, _) = drain_to_complete(&mut b).await;
    assert!(!deltas.is_empty());
}

#[tokio::test]
async fn deltas_continue_on_new_connection_after_reconnect() {
    let n = 80;
    let srv = start(slow_script(n), Duration::from_millis(25)).await;
    let mut a = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    for _ in 0..4 {
        read_until(&mut a, |f| delta_text(f).is_some()).await;
    }
    drop(a); // the network drops

    let mut b = connect(&srv).await;
    let (r, early) = resume(&mut b, 1, &stored).await;
    assert_eq!(r["result"]["running"], true, "the turn survived the drop");
    let seeded = r["result"]["inflight"]["assistant"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(seeded.len() < chunks(n).concat().len(), "mid-stream");

    // Deltas buffered during the resume come first, then the live ones.
    let mut received: Vec<String> = early
        .iter()
        .filter_map(|f| delta_text(f).map(str::to_owned))
        .collect();
    let (rest, frames) = drain_to_complete(&mut b).await;
    received.extend(rest);
    let terminals = frames
        .iter()
        .filter(|f| is_event(f, "message.complete") || is_event(f, "error"))
        .count();
    assert_eq!(terminals, 1, "exactly one terminal for B");
    assert!(
        frames
            .iter()
            .any(|f| is_event(f, "message.complete")
                && f["params"]["payload"]["status"] == "complete")
    );

    let full = chunks(n).concat();
    assert_eq!(
        format!("{seeded}{}", received.concat()),
        full,
        "inflight + deltas received = final text: no gap, no duplicate"
    );

    // And what was persisted is the same text.
    wait_for("the turn to be persisted", || {
        srv.state.sessions.registry.running_count() == 0
    })
    .await;
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(msgs.last().unwrap().content, full);
}

#[tokio::test]
async fn reconnect_after_turn_finished_reports_idle_with_persisted_message() {
    let srv = start(slow_script(5), Duration::from_millis(5)).await;
    let mut a = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    let (_, _) = drain_to_complete(&mut a).await;
    drop(a);
    wait_for("the session to be idle", || {
        srv.state.sessions.registry.running_count() == 0
    })
    .await;

    let mut b = connect(&srv).await;
    let r = call(
        &mut b,
        1,
        "session.resume",
        json!({"session_id": stored, "omit_messages": false}),
    )
    .await;
    let res = &r["result"];
    assert_eq!(res["running"], false, "no phantom running");
    assert_eq!(res["status"], "idle");
    assert_eq!(res["info"]["running"], false);
    assert!(res["turn_started_at"].is_null());
    assert!(res.get("inflight").is_none(), "no inflight when idle");
    let msgs = res["messages"].as_array().unwrap();
    let last = msgs.last().unwrap();
    assert_eq!(last["role"], "assistant");
    assert_eq!(last["text"], chunks(5).concat());
}

#[tokio::test]
async fn two_connections_receive_the_same_stream() {
    let n = 60;
    let srv = start(slow_script(n), Duration::from_millis(25)).await;
    let mut a = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    read_until(&mut a, |f| delta_text(f).is_some()).await;
    let mut b = connect(&srv).await;
    let (r, early) = resume(&mut b, 1, &stored).await;
    let seeded = r["result"]["inflight"]["assistant"]
        .as_str()
        .unwrap()
        .to_owned();

    let (a_deltas, a_frames) = drain_to_complete(&mut a).await;
    let (b_deltas, b_frames) = drain_to_complete(&mut b).await;
    let b_all: String = early
        .iter()
        .filter_map(|f| delta_text(f))
        .chain(b_deltas.iter().map(String::as_str))
        .collect();
    assert_eq!(format!("{seeded}{b_all}"), chunks(n).concat());
    // B's deltas are a suffix of A's.
    let a_all = a_deltas.concat();
    assert!(a_all.ends_with(&b_all), "B saw the same stream as A");
    // Same terminal frame, same seq.
    let term = |fr: &[Value]| {
        fr.iter()
            .find(|f| is_event(f, "message.complete"))
            .cloned()
            .unwrap()
    };
    assert_eq!(seq_of(&term(&a_frames)), seq_of(&term(&b_frames)));
}

#[tokio::test]
async fn interrupt_from_second_connection_stops_turn() {
    let srv = start(slow_script(200), Duration::from_millis(30)).await;
    let mut a = connect(&srv).await;
    let (rt, stored) = create_and_submit(&mut a).await;
    read_until(&mut a, |f| delta_text(f).is_some()).await;
    let mut b = connect(&srv).await;
    let _ = resume(&mut b, 1, &stored).await;

    let r = call(&mut b, 2, "session.interrupt", json!({"session_id": rt})).await;
    assert_eq!(r["result"]["status"], "interrupted");

    for c in [&mut a, &mut b] {
        let frames = read_until(c, |f| is_event(f, "message.complete")).await;
        let last = frames.last().unwrap();
        assert_eq!(last["params"]["payload"]["status"], "interrupted");
    }
    wait_for("the session to be idle", || {
        srv.state.sessions.registry.running_count() == 0
    })
    .await;
    let msgs = srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap();
    assert!(msgs.last().unwrap().interrupted);
    assert!(msgs.last().unwrap().content.matches('w').count() < 200);
}

#[tokio::test]
async fn resume_storm_does_not_leak_sinks() {
    let srv = start(slow_script(300), Duration::from_millis(30)).await;
    let mut a = connect(&srv).await;
    let (rt, stored) = create_and_submit(&mut a).await;
    read_until(&mut a, |f| delta_text(f).is_some()).await;

    let mut clients = Vec::new();
    for i in 0..50 {
        let mut c = connect(&srv).await;
        let (r, _) = resume(&mut c, 1, &stored).await;
        assert_eq!(r["result"]["running"], true);
        assert!(sinks_len(&srv, &rt) <= MAX_SINKS_PER_SESSION, "after {i}");
        // Half of them go away right after resuming.
        if i % 2 == 0 {
            clients.push(c);
        }
    }
    assert!(sinks_len(&srv, &rt) <= MAX_SINKS_PER_SESSION);

    // End the turn, close everything: dead sinks are not kept.
    // (A was evicted and closed by the storm: any connection can interrupt.)
    let mut z = connect(&srv).await;
    let _ = call(&mut z, 3, "session.interrupt", json!({"session_id": rt})).await;
    drop(z);
    drop(clients);
    drop(a);
    wait_for("the session to be idle", || {
        srv.state.sessions.registry.running_count() == 0
    })
    .await;
    // Closing is observed asynchronously and attaching purges closed sinks:
    // resume again, with bounded polling, until only this connection is left.
    let mut c = connect(&srv).await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (r, _) = resume(&mut c, 9, &stored).await;
            assert_eq!(r["result"]["running"], false);
            if sinks_len(&srv, &rt) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("only the live connection remains attached");
}

#[tokio::test]
async fn seq_is_monotonic_across_reattach() {
    let srv = start(slow_script(50), Duration::from_millis(25)).await;
    let mut a = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    let seen_by_a = read_until(&mut a, |f| delta_text(f).is_some_and(|_| true)).await;
    let last_a_before = seen_by_a.iter().filter_map(seq_of).max().unwrap();

    let mut b = connect(&srv).await;
    let (_, early) = resume(&mut b, 1, &stored).await;
    let (_, b_rest) = drain_to_complete(&mut b).await;
    let (_, a_rest) = drain_to_complete(&mut a).await;

    let b_seqs: Vec<u64> = early.iter().chain(&b_rest).filter_map(seq_of).collect();
    assert!(!b_seqs.is_empty());
    assert!(
        b_seqs.windows(2).all(|w| w[0] < w[1]),
        "strictly increasing on B"
    );
    assert!(
        b_seqs[0] > last_a_before,
        "B continues the session's numbering"
    );
    // The same event carries the same seq on both connections.
    let a_seqs: Vec<u64> = a_rest.iter().filter_map(seq_of).collect();
    assert!(a_seqs.windows(2).all(|w| w[0] < w[1]));
    for s in &b_seqs {
        assert!(a_seqs.contains(s), "seq {s} is on A too");
    }
}

/// An emitter on a queue of `queue` frames nobody reads, and the token the
/// connection would be cancelled with.
fn stuck_emitter(queue: usize) -> (Emitter, CancellationToken, mpsc::Receiver<String>) {
    let (tx, rx) = mpsc::channel::<String>(queue);
    let (spawn_tx, _spawn_rx) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    let ctx = Ctx::new(
        Identity {
            login: LOGIN.into(),
        },
        tx,
        spawn_tx,
        cancel.clone(),
        Arc::new(ConnState::default()),
    );
    (ctx.emitter(), cancel, rx)
}

#[tokio::test]
async fn slow_second_connection_is_detached_without_stopping_the_first() {
    let n = 40;
    let srv = start(slow_script(n), Duration::from_millis(10)).await;
    let mut a = connect(&srv).await;
    let (rt, _stored) = create_and_submit(&mut a).await;
    read_until(&mut a, |f| delta_text(f).is_some()).await;

    // A second connection that never reads: its queue (1 frame) overflows.
    let (slow, slow_cancel, _slow_rx) = stuck_emitter(1);
    let attached = srv.state.sessions.registry.attach(&rt, slow.clone());
    assert!(attached.is_some());
    assert_eq!(sinks_len(&srv, &rt), 2);

    let (deltas, _) = drain_to_complete(&mut a).await;
    assert!(!deltas.is_empty());
    assert!(
        slow_cancel.is_cancelled(),
        "the slow connection is closed (1013 policy)"
    );
    assert_eq!(sinks_len(&srv, &rt), 1, "and detached");
    // The first connection got everything through to the end.
    wait_for("the turn to end", || {
        srv.state.sessions.registry.running_count() == 0
    })
    .await;
}

// ------------------------------------------- attach/snapshot atomicity

/// A turn streams `n` deltas as fast as it can from one thread while another
/// attaches a connection at a random point. Whatever the instant, the text a
/// connection can reconstruct (snapshot + frames received) is exactly the
/// text streamed: no delta lost between "snapshot" and "attached", none seen
/// twice between "attached" and "snapshot".
#[test]
fn attach_and_snapshot_are_atomic_no_gap_no_duplicate() {
    const N: usize = 4000;
    const ROUNDS: usize = 40;
    for round in 0..ROUNDS {
        let registry = SessionRegistry::new(4);
        let session = registry.ensure("stored-x").unwrap();
        let guard = registry
            .begin_turn(
                &session.runtime_id,
                CancellationToken::new(),
                "user".to_owned(),
            )
            .unwrap();
        let inflight: Arc<Inflight> = guard.turn().inflight.clone();
        let (tx, mut rx) = mpsc::channel::<String>(N + 64);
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
        let go = std::sync::Barrier::new(2);
        // A pseudo-random attach point, different at each round.
        let spin = (round * 7919 + 13) % 2500;

        let snapshot = std::thread::scope(|sc| {
            let producer = sc.spawn(|| {
                go.wait();
                for i in 0..N {
                    let text = format!("d{i};");
                    session.broadcast_streamed(
                        "message.delta",
                        json!({"text": text, "turn_id": "t"}),
                        &inflight,
                        &text,
                    );
                }
            });
            go.wait();
            let mut x = 0u64;
            for k in 0..spin * 10 {
                x = x.wrapping_add(k as u64);
                std::hint::black_box(x);
            }
            let attached = registry
                .attach(&session.runtime_id, ctx.emitter())
                .expect("registered");
            producer.join().unwrap();
            attached.running.expect("the turn runs").assistant
        });

        let mut got = snapshot;
        while let Ok(f) = rx.try_recv() {
            let v: Value = serde_json::from_str(&f).unwrap();
            got.push_str(v["params"]["payload"]["text"].as_str().unwrap());
        }
        let expected: String = (0..N).map(|i| format!("d{i};")).collect();
        assert!(
            got == expected,
            "round {round}: reconstructed {} bytes, expected {}",
            got.len(),
            expected.len()
        );
        drop(guard);
    }
}

/// Same property end to end: a client resuming at a random moment of a
/// fast stream reconstructs the final text.
#[tokio::test]
async fn resume_at_random_moments_reconstructs_the_final_text() {
    let n = 120;
    let rounds = 20usize;
    let script: Vec<Scripted> = (0..rounds).map(|_| Scripted::Text(chunks(n))).collect();
    let srv = start(script, Duration::from_millis(1)).await;
    let full = chunks(n).concat();
    let mut ctl = connect(&srv).await;
    let r = call(&mut ctl, 1, "session.create", json!({"cols": 96})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut id = 10;
    for round in 0..rounds {
        id += 1;
        let r = call(
            &mut ctl,
            id,
            "prompt.submit",
            json!({"session_id": rt, "text": "go"}),
        )
        .await;
        assert_eq!(r["result"]["status"], "streaming");
        let mut b = connect(&srv).await;
        tokio::time::sleep(Duration::from_millis(((round * 13) % 90) as u64)).await;
        let (res, early) = resume(&mut b, 1, &stored).await;
        let (seeded, mut got) = match res["result"].get("inflight") {
            Some(i) => (i["assistant"].as_str().unwrap().to_owned(), String::new()),
            None => (String::new(), String::new()),
        };
        let running = res["result"]["running"] == true;
        for f in &early {
            if let Some(t) = delta_text(f) {
                got.push_str(t);
            }
        }
        if running {
            let (deltas, _) = drain_to_complete(&mut b).await;
            got.push_str(&deltas.concat());
            assert_eq!(format!("{seeded}{got}"), full, "round {round}");
        }
        // Wait for the controlling connection's terminal, then the idle state.
        read_until(&mut ctl, |f| is_event(f, "message.complete")).await;
        wait_for("the session to be idle", || {
            srv.state.sessions.registry.running_count() == 0
        })
        .await;
    }
}

// ------------------------------------------------ review fixes (round 1)

/// A resume whose store reads straddle the end of the turn must never leave
/// the client idle-without-reply: the hook (right after the attachment, before
/// the store is read) holds the resume while the turn finishes and sends its
/// terminal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_racing_the_end_of_the_turn_never_misses_the_final_reply() {
    let n = 12;
    let srv = start(slow_script(n), Duration::from_millis(10)).await;
    let (reached_tx, reached_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    let reached_tx = std::sync::Mutex::new(reached_tx);
    srv.state.sessions.set_resume_hook(Arc::new(move || {
        let _ = reached_tx.lock().unwrap().send(());
        let _ = release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(20));
    }));

    let mut a = connect(&srv).await;
    let (_rt, stored) = create_and_submit(&mut a).await;
    read_until(&mut a, |f| delta_text(f).is_some()).await;

    let mut b = connect(&srv).await;
    send(
        &mut b,
        1,
        "session.resume",
        json!({"session_id": stored, "omit_messages": false}),
    )
    .await;
    tokio::task::spawn_blocking(move || reached_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("the resume reached the hook");

    // The turn ends meanwhile: reply persisted, guard dropped, terminal sent.
    read_until(&mut a, |f| is_event(f, "message.complete")).await;
    wait_for("the session to be idle", || {
        srv.state.sessions.registry.running_count() == 0
    })
    .await;
    release_tx.send(()).unwrap();

    let mut frames = Vec::new();
    let resp = loop {
        let f = next_json(&mut b).await;
        if f.get("id") == Some(&json!(1)) {
            break f;
        }
        frames.push(f);
    };
    let res = &resp["result"];
    let full = chunks(n).concat();
    if res["running"] == true {
        assert!(
            frames.iter().any(|f| is_event(f, "message.complete")),
            "running:true must come with the terminal on this connection"
        );
    } else {
        assert_eq!(res["message_count"], 2, "idle: the reply is counted");
        let msgs = res["messages"].as_array().unwrap();
        assert_eq!(msgs.last().unwrap()["text"], full.as_str());
    }
}

#[test]
fn fifth_attach_closes_the_evicted_connection() {
    let set = neo_server::methods::sinks::SinkSet::default();
    let mut keep = Vec::new();
    let mut cancels = Vec::new();
    for _ in 0..5 {
        let (e, cancel, rx) = stuck_emitter(8);
        set.attach(e);
        cancels.push(cancel);
        keep.push(rx);
    }
    assert_eq!(set.len(), MAX_SINKS_PER_SESSION);
    assert!(cancels[0].is_cancelled(), "the oldest is closed (1013)");
    assert!(cancels[1..].iter().all(|c| !c.is_cancelled()));
}

#[tokio::test]
async fn resume_turn_started_at_matches_session_info_source() {
    let srv = start(slow_script(30), Duration::from_millis(20)).await;
    let mut a = connect(&srv).await;
    let (rt, stored) = create_and_submit(&mut a).await;
    read_until(&mut a, |f| delta_text(f).is_some()).await;
    let mut b = connect(&srv).await;
    let (r, _) = resume(&mut b, 1, &stored).await;
    let since = srv.state.sessions.registry.running_since(&rt).unwrap();
    assert_eq!(r["result"]["turn_started_at"].as_f64().unwrap(), since);
    assert_eq!(
        r["result"]["info"]["turn_started_at"].as_f64().unwrap(),
        since
    );
}
