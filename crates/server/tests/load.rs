//! Load test: the REAL `neo-server` with many people at once, against a local fake model. Nothing is paid for.
//!
//! `cargo test --release -p neo-server --test load -- --ignored --nocapture`
//!
//! - `NEO_LOAD_USERS` (default `10,25,50,100`): people connected at once, one run each.
//! - `NEO_LOAD_SLOTS` (default `2,8`): `tools.max_concurrent_turns`, one run each.
//! - `NEO_LOAD_OUT`: file the results are written to, one JSON object per line.

mod real_server;

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

use real_server::*;

const TURNS: usize = 2;
/// The fake model: this many pieces of text, one every `PIECE`.
const PIECES: usize = 10;
const PIECE: Duration = Duration::from_millis(20);

fn list(var: &str, default: &str) -> Vec<usize> {
    let text = std::env::var(var).unwrap_or_else(|_| default.into());
    text.split(',').map(|n| n.trim().parse().unwrap()).collect()
}

async fn frame(c: &mut Client) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(180), c.next());
        match m.await.expect("no frame in 180 s").unwrap().unwrap() {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected message {other:?}"),
        }
    }
}

/// Milliseconds since the message was sent.
struct Turn {
    accepted: f64,
    started: f64,
    first_text: f64,
    done: f64,
    /// Why it failed.
    failed: Option<String>,
}

async fn turn(c: &mut Client, id: i64, session: &str) -> Turn {
    let sent = Instant::now();
    let at = || sent.elapsed().as_secs_f64() * 1000.0;
    let f = json!({"jsonrpc":"2.0","id":id,"method":"prompt.submit",
                   "params":{"session_id": session, "text": "ping"}});
    c.send(Message::text(f.to_string())).await.unwrap();
    let mut t = Turn {
        accepted: 0.0,
        started: 0.0,
        first_text: 0.0,
        done: 0.0,
        failed: None,
    };
    loop {
        let f = frame(c).await;
        if f["id"] == json!(id) {
            t.accepted = at();
            if let Some(e) = f.get("error") {
                t.failed = Some(format!("refused: {}", e["message"]));
                return t;
            }
        }
        match f["params"]["type"].as_str() {
            Some("message.start") => t.started = at(),
            Some("message.delta") if t.first_text == 0.0 => t.first_text = at(),
            Some("message.complete") => t.done = at(),
            Some("error") => {
                t.failed = Some(format!("error: {}", f["params"]["payload"]["message"]))
            }
            Some("session.info") if f["params"]["payload"]["running"] == false => return t,
            _ => {}
        }
    }
}

fn percentiles(mut v: Vec<f64>) -> Value {
    v.sort_by(f64::total_cmp);
    let at = |p: f64| match v.len() {
        0 => 0.0,
        n => v[((n as f64 * p).ceil() as usize).clamp(1, n) - 1].round(),
    };
    json!({"p50": at(0.50), "p95": at(0.95), "p99": at(0.99)})
}

/// Processor time used by the process so far, in seconds (Linux).
fn cpu_s(pid: u32) -> f64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit(')').next().unwrap_or_default();
    let ticks: f64 = after
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|n| n.parse::<f64>().ok())
        .sum();
    ticks / 100.0
}

async fn run(users: usize, slots: usize) -> Value {
    let reply = Scripted::Text(vec!["pong ".into(); PIECES]);
    // More replies than turns: the server also asks for the title of each conversation.
    let fake = FakeLlm::start_with_delay(vec![reply; users * (TURNS + 2)], PIECE);
    let srv = Server::start_with(&format!("{}/v1", fake.base_url), |c| {
        c.tools.max_concurrent_turns = slots
    });
    let mut people = Vec::new();
    for _ in 0..users {
        let mut c = connect(srv.addr).await;
        let session = create_session(&mut c, 1).await;
        people.push((c, session));
    }

    let (pid, over) = (srv.pid(), Arc::new(AtomicBool::new(false)));
    let memory = tokio::spawn({
        let over = over.clone();
        async move {
            let mut most = 0;
            while !over.load(Ordering::Relaxed) {
                most = most.max(rss_of(pid).unwrap_or(0));
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            most
        }
    });
    let (begun, cpu) = (Instant::now(), cpu_s(pid));
    let tasks: Vec<_> = people
        .into_iter()
        .map(|(mut c, session)| {
            tokio::spawn(async move {
                let mut turns = Vec::new();
                for n in 0..TURNS {
                    turns.push(turn(&mut c, 10 + n as i64, &session).await);
                }
                turns
            })
        })
        .collect();
    let mut turns = Vec::new();
    for t in tasks {
        turns.extend(t.await.unwrap());
    }
    let wall = begun.elapsed().as_secs_f64();
    over.store(true, Ordering::Relaxed);
    let good: Vec<&Turn> = turns.iter().filter(|t| t.failed.is_none()).collect();
    let mut why = std::collections::BTreeMap::<&str, usize>::new();
    for t in turns.iter().filter_map(|t| t.failed.as_deref()) {
        *why.entry(t).or_default() += 1;
    }
    let of = |f: fn(&Turn) -> f64| percentiles(good.iter().map(|t| f(t)).collect());
    json!({
        "users": users, "slots": slots, "turns": turns.len(), "failed": turns.len() - good.len(), "why": why,
        "wall_s": (wall * 10.0).round() / 10.0,
        "turns_per_s": (good.len() as f64 / wall * 10.0).round() / 10.0,
        "accepted_ms": of(|t| t.accepted),
        "queued_ms": of(|t| t.started - t.accepted),
        "first_text_ms": of(|t| t.first_text - t.started),
        "running_ms": of(|t| t.done - t.started),
        "total_ms": of(|t| t.done),
        "cpu_percent": ((cpu_s(pid) - cpu) / wall * 100.0).round(),
        "memory_mib": memory.await.unwrap() / MIB,
    })
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "load test, run on a schedule"]
async fn many_people_at_once() {
    let mut out = std::env::var("NEO_LOAD_OUT")
        .ok()
        .map(|p| std::fs::File::create(p).unwrap());
    for slots in list("NEO_LOAD_SLOTS", "2,8") {
        for users in list("NEO_LOAD_USERS", "10,25,50,100") {
            let r = run(users, slots).await;
            println!("LOAD {r}");
            if let Some(f) = &mut out {
                writeln!(f, "{r}").unwrap();
            }
        }
    }
}
