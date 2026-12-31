//! Endurance and resource tests (spec section 9). They run the REAL
//! `neo-server` binary as a separate process, against an in-process fake
//! LLM, and read its resident memory from `VmRSS` in `/proc/<pid>/status`
//! (Linux).
//!
//! All tests are `#[ignore]`d: run them with
//! `cargo test -p neo-server --test soak -- --ignored --nocapture`
//! (nightly CI does so under a 1 GiB / 2 CPU constraint). The thresholds are
//! asserted on Linux only; elsewhere the measured RSS is printed for
//! information. On Linux an unreadable RSS is a FAILURE, never a silent pass.
//!
//! Environment:
//! - `NEO_SOAK_TURNS` (default 8000): turns of `rss_plateaus`.
//! - `NEO_SOAK_SUMMARY`: file the measured numbers are appended to
//!   (markdown table rows; used for the CI job summary).

mod real_server;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use neo_testkit::{FakeLlm, Scripted};

use real_server::*;

fn short_replies(n: usize) -> Vec<Scripted> {
    (0..n)
        .map(|_| Scripted::Text(vec!["pong ".into(), "pong".into()]))
        .collect()
}

fn soak_turns() -> usize {
    std::env::var("NEO_SOAK_TURNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8000)
}

// ------------------------------------------------------------ the tests

#[tokio::test]
#[ignore = "endurance test, run by the nightly CI (Linux)"]
async fn rss_plateaus() {
    let turns = soak_turns();
    assert!(turns >= 80, "NEO_SOAK_TURNS must be at least 80");
    // More replies than turns: the server also asks the model for the title of each conversation.
    let fake = FakeLlm::start(short_replies(turns * 2));
    let srv = Server::start(&format!("{}/v1", fake.base_url));

    // A handful of sessions (3 per connection) over three connections.
    let mut conns = Vec::new();
    let mut next_id = 1;
    for _ in 0..3 {
        let mut c = connect(srv.addr).await;
        let mut sessions = Vec::new();
        for _ in 0..3 {
            sessions.push(create_session(&mut c, next_id).await);
            next_id += 1;
        }
        conns.push((c, sessions));
    }

    // `(turn, RSS)`, eighty times over the run.
    let mut samples = Vec::new();
    for turn in 1..=turns {
        let n = conns.len();
        let (c, sessions) = &mut conns[turn % n];
        let session = sessions[(turn / n) % sessions.len()].clone();
        next_id += 1;
        start_turn(c, next_id, &session).await;
        finish_turn(c).await;
        if turn % (turns / 80).max(1) == 0 {
            samples.extend(srv.rss().map(|r| (turn, r)));
            fake.forget_requests();
        }
    }
    let stats = server_stats(srv.addr).await;
    println!("SOAK server stats after {turns} turns: {stats}");
    if samples.is_empty() {
        return rss_unavailable("rss_plateaus");
    }
    // The memory grows until the caches are full and the conversations reach the size at which they are summed up,
    // then stays: what is judged is the second part of the run, on medians, since one reading moves by several MiB.
    let median = |from: usize, to: usize| {
        let window = samples.iter().filter(|(t, _)| (from..=to).contains(t));
        let mut v: Vec<u64> = window.map(|(_, r)| *r).collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    let eighth = turns / 8;
    let (early, settled) = (median(1, eighth), median(5 * eighth, 6 * eighth));
    let last = median(7 * eighth, turns);
    report("rss_plateaus", "RSS at the start", early);
    let what = format!("RSS around turn {}", 11 * turns / 16);
    report("rss_plateaus", &what, settled);
    report("rss_plateaus", "RSS at the end", last);
    check_below(
        "rss_plateaus",
        &format!("growth over the last turns of {turns}"),
        last.saturating_sub(settled),
        15 * MIB,
    );
}

#[tokio::test]
#[ignore = "resource test, run by the nightly CI (Linux)"]
async fn idle_rss_under_100mb() {
    let fake = FakeLlm::start(vec![]);
    let srv = Server::start(&format!("{}/v1", fake.base_url));
    tokio::time::sleep(Duration::from_secs(5)).await;
    let rss = srv.rss().expect("RSS of the server process");
    check_below("idle_rss", "RSS after 5 s idle", rss, 100 * MIB);
}

#[tokio::test]
#[ignore = "resource test, run by the nightly CI (Linux)"]
async fn ten_connections_two_turns_under_150mb() {
    // Slow SSE events keep the two turns genuinely running together.
    let fake = FakeLlm::start_with_delay(short_replies(20), Duration::from_millis(100));
    let srv = Server::start(&format!("{}/v1", fake.base_url));

    let mut conns = Vec::new();
    for i in 0..10 {
        let mut c = connect(srv.addr).await;
        let session = create_session(&mut c, 1).await;
        conns.push((c, session, 100 * (i + 1)));
    }
    let stats = server_stats(srv.addr).await;
    println!("SOAK server stats with 10 connections: {stats}");

    let peak = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler = {
        let (peak, stop, pid) = (peak.clone(), stop.clone(), srv.pid());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(r) = rss_of(pid) {
                    peak.fetch_max(r, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    };

    // Five rounds of two simultaneous turns, the other 8 connections idle.
    for round in 0..5 {
        let mut it = conns.iter_mut();
        let (c1, s1, id1) = it.next().unwrap();
        let (c2, s2, id2) = it.next().unwrap();
        *id1 += 1;
        *id2 += 1;
        start_turn(c1, *id1, s1).await;
        start_turn(c2, *id2, s2).await;
        finish_turn(c1).await;
        finish_turn(c2).await;
        println!("SOAK ten_connections: round {round} done");
    }
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();

    let peak = peak.load(Ordering::Relaxed);
    if peak == 0 {
        rss_unavailable("ten_connections");
        return;
    }
    check_below(
        "ten_connections",
        "peak RSS (10 connections, 2 turns at once)",
        peak,
        150 * MIB,
    );
}
