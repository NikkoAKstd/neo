//! Load test: the REAL `neo-server` with many people at once, against a model and a tools daemon simulated by this
//! test. Nothing is paid for.
//!
//! `cargo test --release -p neo-server --test load -- --ignored --nocapture`
//!
//! - `NEO_LOAD_USERS` (default `10,25,50,100`): people connected at once, one `chat` run each.
//! - `NEO_LOAD_SLOTS` (default `2,8,32`): `tools.max_concurrent_turns`, one `chat` run each.
//! - `NEO_LOAD_ONLY`: the scenarios to run (default: all), such as `chat,tools`.
//! - `NEO_LOAD_POSTGRES`: a PostgreSQL URL allowed to create databases; without it, those scenarios are left out.
//! - `NEO_LOAD_OUT`: file the results are written to, one JSON object per line.
#![cfg(unix)]

mod real_server;

use std::convert::Infallible;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::response::Response;
use futures::{SinkExt, StreamExt};
use neo_store::config::Config;
use neo_tools::wire::{Request, Response as ToolResponse};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::Message;

use real_server::*;

/// The simulated model: the first piece of text after `think`, then `PIECES` pieces, one every `PIECE`.
const PIECES: usize = 10;
const PIECE: Duration = Duration::from_millis(20);
/// How long a tool runs, and how long a person takes to answer an approval card.
const TOOL: Duration = Duration::from_millis(50);
const ANSWER: Duration = Duration::from_millis(100);

fn list(var: &str, default: &str) -> Vec<usize> {
    let text = std::env::var(var).unwrap_or_else(|_| default.into());
    text.split(',').map(|n| n.trim().parse().unwrap()).collect()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

// ------------------------------------------------------------ the model

/// A model without memory: what it answers depends on the request alone, so any number of people can share it.
struct Model {
    url: String,
    /// When each scheduled job was answered.
    jobs: Arc<Mutex<Vec<Instant>>>,
}

fn event(delta: Value, finish: Value) -> String {
    let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
    let v = json!({"id": "load", "object": "chat.completion.chunk", "choices": [choice]});
    format!("data: {v}\n\n")
}

fn call_events(name: &str, args: Value) -> Vec<String> {
    let f = json!({"name": name, "arguments": args.to_string()});
    let call = json!({"index": 0, "id": format!("c_{name}"), "type": "function", "function": f});
    vec![
        event(json!({"tool_calls": [call]}), Value::Null),
        event(json!({}), "tool_calls".into()),
    ]
}

fn text_events(pieces: usize) -> Vec<String> {
    let mut ev = vec![event(json!({"content": "pong "}), Value::Null); pieces];
    ev.push(event(json!({}), "stop".into()));
    ev
}

/// What the model answers. The marks (`[tools]`…) are in the messages of the scenarios.
fn reply(req: &Value) -> Vec<String> {
    let messages = req["messages"].as_array().cloned().unwrap_or_default();
    let last = messages.iter().rposition(|m| m["role"] == "user");
    let last = last.unwrap_or(0);
    let asked = messages.get(last).map(Value::to_string).unwrap_or_default();
    let done = messages[last..].iter().filter(|m| m["role"] == "tool");
    // The server also asks for the title of each conversation, without tools.
    let tools = req["tools"].as_array().is_some_and(|t| !t.is_empty());
    match done.count() {
        _ if !tools => text_events(1),
        0 if asked.contains("[tools]") => call_events("read_file", json!({"path": "a.txt"})),
        1 if asked.contains("[tools]") => {
            call_events("shell_exec", json!({"command": "rm -rf build"}))
        }
        0 if asked.contains("[fan]") => {
            let child = json!({"goal": "one part of the work"});
            call_events("delegate_task", json!({"tasks": [child, child, child]}))
        }
        _ if asked.contains("[long]") => text_events(3000),
        _ => text_events(PIECES),
    }
}

async fn model(think: Duration) -> Model {
    let jobs = Arc::new(Mutex::new(Vec::new()));
    let seen = jobs.clone();
    let answer = move |body: axum::body::Bytes| async move {
        let req: Value = serde_json::from_slice(&body).unwrap();
        if req["tools"].is_array() && req["messages"].to_string().contains("[job]") {
            seen.lock().unwrap().push(Instant::now());
        }
        let mut events = reply(&req);
        let usage = json!({"prompt_tokens": 10, "completion_tokens": PIECES});
        events.push(format!(
            "data: {}\n\n",
            json!({"choices": [], "usage": usage})
        ));
        events.push("data: [DONE]\n\n".into());
        let pieces =
            futures::stream::iter(events.into_iter().enumerate()).then(move |(n, e)| async move {
                tokio::time::sleep(if n == 0 { think } else { PIECE }).await;
                Ok::<_, Infallible>(e)
            });
        Response::builder()
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(pieces))
            .unwrap()
    };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    let app = axum::Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(l, app).await });
    Model { url, jobs }
}

// ------------------------------------------------------------ the tools

/// A tools daemon whose every tool takes [`TOOL`] and works.
fn tools_daemon(path: &std::path::Path) {
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (r, w) = stream.into_split();
            let w = Arc::new(tokio::sync::Mutex::new(w));
            tokio::spawn(async move {
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let w = w.clone();
                    tokio::spawn(async move {
                        let resp = match Request::parse(line.as_bytes()) {
                            Ok(Request::Exec { call_id, .. }) => {
                                tokio::time::sleep(TOOL).await;
                                ToolResponse::Result {
                                    call_id,
                                    ok: true,
                                    content: "done".into(),
                                    truncated: false,
                                }
                            }
                            Ok(Request::Ping {}) => ToolResponse::Pong,
                            _ => return,
                        };
                        let mut b = serde_json::to_vec(&resp).unwrap();
                        b.push(b'\n');
                        let _ = w.lock().await.write_all(&b).await;
                    });
                }
            });
        }
    });
}

// ------------------------------------------------------------ one person

/// Milliseconds since the message was sent; `tools` and `approval` are durations.
#[derive(Debug, Default)]
struct Turn {
    accepted: f64,
    started: f64,
    first_text: f64,
    tools: f64,
    approval: f64,
    /// Waiting for a slot again, once the card is answered.
    again: f64,
    /// A fan-out: from the end of the turn to the one that receives the results.
    sub_agents: f64,
    done: f64,
    /// Why it failed.
    failed: Option<String>,
}

impl Turn {
    fn queued(&self) -> f64 {
        (self.started - self.accepted).max(0.0) + self.again
    }

    /// What is neither a tool nor a person: the model, and neo's own work.
    fn provider(&self) -> f64 {
        self.done - self.started - self.tools - self.approval - self.again - self.sub_agents
    }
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

async fn send(c: &mut Client, id: i64, method: &str, params: Value) {
    let f = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    c.send(Message::text(f.to_string())).await.unwrap();
}

fn idle(f: &Value) -> bool {
    f["params"]["type"] == "session.info" && f["params"]["payload"]["running"] == false
}

/// Sends `text` and follows the conversation until it is idle for the `ends`-th time: a fan-out ends with the turn that
/// receives the results of the sub-agents.
async fn turn(c: &mut Client, id: i64, session: &str, text: &str, ends: usize) -> Turn {
    let sent = Instant::now();
    let at = || ms(sent.elapsed());
    let params = json!({"session_id": session, "text": text});
    send(c, id, "prompt.submit", params).await;
    let (mut t, mut left, mut tool_from, mut slot_from) = (Turn::default(), ends, 0.0, 0.0);
    loop {
        let f = frame(c).await;
        if f["id"] == json!(id) {
            t.accepted = at();
            if let Some(e) = f.get("error") {
                t.failed = Some(format!("refused: {}", e["message"]));
                return t;
            }
        }
        if f["method"] == "approval" {
            let from = at();
            tokio::time::sleep(ANSWER).await;
            let card = &f["params"]["request_id"];
            let p = json!({"session_id": session, "choice": "once", "request_id": card});
            send(c, id + 5000, "approval.respond", p).await;
            t.approval += at() - from;
        }
        match f["params"]["type"].as_str() {
            Some("message.start") if t.started == 0.0 => t.started = at(),
            Some("message.start") => t.sub_agents += at() - t.done,
            Some("message.delta") if t.first_text == 0.0 => t.first_text = at(),
            Some("status.update") => match f["params"]["payload"]["kind"].as_str() {
                Some("waiting_slot") => slot_from = at(),
                Some("slot_taken") => t.again += at() - slot_from,
                _ => {}
            },
            Some("tool.start") => tool_from = at(),
            Some("tool.complete") => t.tools += at() - tool_from,
            Some("message.complete") => t.done = at(),
            Some("error") => {
                t.failed = Some(format!("error: {}", f["params"]["payload"]["message"]))
            }
            _ => {}
        }
        if idle(&f) {
            left -= 1;
            if left == 0 || t.failed.is_some() {
                // The time a person takes is inside the time of the tool, and so is the wait for a slot after it.
                t.tools = (t.tools - t.approval - t.again).max(0.0);
                return t;
            }
        }
    }
}

// ------------------------------------------------------------ measures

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
    let ticks = after.split_whitespace().skip(11).take(2);
    ticks.filter_map(|n| n.parse::<f64>().ok()).sum::<f64>() / 100.0
}

/// The machine of the measures (Linux): processors and memory.
fn machine() -> String {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let field = |text: &str, name: &str| {
        let line = text.lines().find(|l| l.starts_with(name));
        let value = line.and_then(|l| l.split_once(':'));
        value.map_or("unknown".to_owned(), |(_, v)| v.trim().to_owned())
    };
    let kb: f64 = field(&read("/proc/meminfo"), "MemTotal")
        .trim_end_matches(" kB")
        .parse()
        .unwrap_or(0.0);
    let cpus = std::thread::available_parallelism().map_or(0, |n| n.get());
    let model = field(&read("/proc/cpuinfo"), "model name");
    format!("{cpus} × {model}, {:.0} GiB", kb / 1024.0 / 1024.0)
}

/// What the process wrote to disk so far, in bytes (Linux): the load of SQLite.
fn written(pid: u32) -> u64 {
    let io = std::fs::read_to_string(format!("/proc/{pid}/io")).unwrap_or_default();
    let line = io.lines().find_map(|l| l.strip_prefix("write_bytes: "));
    line.and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// Follows the server while the scenario runs.
struct Watch {
    pid: u32,
    begun: Instant,
    cpu: f64,
    written: u64,
    over: Arc<AtomicBool>,
    memory: tokio::task::JoinHandle<u64>,
}

impl Watch {
    fn start(srv: &Server) -> Watch {
        let (pid, over) = (srv.pid(), Arc::new(AtomicBool::new(false)));
        let stop = over.clone();
        let memory = tokio::spawn(async move {
            let mut most = 0;
            while !stop.load(Ordering::Relaxed) {
                most = most.max(rss_of(pid).unwrap_or(0));
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            most
        });
        Watch {
            pid,
            begun: Instant::now(),
            cpu: cpu_s(pid),
            written: written(pid),
            over,
            memory,
        }
    }

    async fn end(self) -> Value {
        let wall = self.begun.elapsed().as_secs_f64();
        self.over.store(true, Ordering::Relaxed);
        let disk = (written(self.pid) - self.written) as f64 / MIB as f64;
        json!({
            "wall_s": (wall * 10.0).round() / 10.0,
            "cpu_percent": ((cpu_s(self.pid) - self.cpu) / wall * 100.0).round(),
            "memory_mib": self.memory.await.unwrap() / MIB,
            "disk_written_mib": (disk * 10.0).round() / 10.0,
        })
    }
}

fn merge(mut a: Value, b: Value) -> Value {
    let more = b.as_object().unwrap().clone();
    a.as_object_mut().unwrap().extend(more);
    a
}

fn summary(turns: &[Turn], watch: Value) -> Value {
    let good: Vec<&Turn> = turns.iter().filter(|t| t.failed.is_none()).collect();
    let mut why = std::collections::BTreeMap::<&str, usize>::new();
    for t in turns.iter().filter_map(|t| t.failed.as_deref()) {
        *why.entry(t).or_default() += 1;
    }
    let of = |f: fn(&Turn) -> f64| percentiles(good.iter().map(|t| f(t)).collect());
    let per_s = good.len() as f64 / watch["wall_s"].as_f64().unwrap().max(0.1);
    let r = json!({
        "turns": turns.len(), "failed": turns.len() - good.len(), "why": why,
        "turns_per_s": (per_s * 10.0).round() / 10.0,
        "accepted_ms": of(|t| t.accepted),
        "queued_ms": of(Turn::queued),
        "first_text_ms": of(|t| (t.first_text - t.started).max(0.0)),
        "provider_ms": of(Turn::provider),
        "tools_ms": of(|t| t.tools),
        "approval_ms": of(|t| t.approval),
        "sub_agents_ms": of(|t| t.sub_agents),
        "total_ms": of(|t| t.done),
    });
    merge(r, watch)
}

// ------------------------------------------------------------ the scenarios

type People = Vec<(Client, String)>;

async fn people(srv: &Server, users: usize) -> People {
    let mut all = Vec::new();
    for _ in 0..users {
        let mut c = connect(srv.addr).await;
        // This client answers approval cards.
        let p = json!({"server_requests": true});
        call(&mut c, 2, "client.capabilities", p).await;
        let session = create_session(&mut c, 1).await;
        all.push((c, session));
    }
    all
}

/// Everyone sends `text` at the same moment, `turns` times in a row.
async fn all_send(people: People, text: &'static str, turns: usize, ends: usize) -> Vec<Turn> {
    let person = |(mut c, session): (Client, String)| async move {
        let mut done = Vec::new();
        for n in 0..turns {
            done.push(turn(&mut c, 10 + n as i64, &session, text, ends).await);
        }
        done
    };
    let tasks: Vec<_> = people
        .into_iter()
        .map(|p| tokio::spawn(person(p)))
        .collect();
    let mut turns = Vec::new();
    for t in tasks {
        turns.extend(t.await.unwrap());
    }
    turns
}

/// `users` people who talk to the model.
async fn chat(
    users: usize,
    slots: usize,
    think: Duration,
    tune: impl FnOnce(&mut Config),
) -> Value {
    let model = model(think).await;
    let srv = Server::start_with(&model.url, |c| {
        c.tools.max_concurrent_turns = slots;
        tune(c);
    });
    let people = people(&srv, users).await;
    let watch = Watch::start(&srv);
    let turns = all_send(people, "ping", 2, 1).await;
    let r = json!({"users": users, "slots": slots});
    merge(r, summary(&turns, watch.end().await))
}

/// The same with tools: a file read, then a command run after an approval; or work given to three sub-agents.
async fn with_tools(users: usize, slots: usize, text: &'static str, ends: usize) -> Value {
    let model = model(Duration::ZERO).await;
    let dir = tempfile::Builder::new().prefix("nl").tempdir().unwrap();
    let socket = dir.path().join("t.sock");
    tools_daemon(&socket);
    let srv = Server::start_with(&model.url, |c| {
        c.tools.max_concurrent_turns = slots;
        c.tools.enabled = true;
        c.tools.socket = socket.to_str().unwrap().into();
    });
    let people = people(&srv, users).await;
    let watch = Watch::start(&srv);
    let turns = all_send(people, text, 1, ends).await;
    if text == "[tools]" {
        let used = turns.iter().all(|t| t.tools > 0.0 && t.approval > 0.0);
        assert!(
            used,
            "every turn runs the tools and asks for an approval: {:?}",
            turns[0]
        );
    }
    let r = json!({"users": users, "slots": slots});
    merge(r, summary(&turns, watch.end().await))
}

/// `users` people who talk to the model while as many others left a card without an answer.
async fn forgotten_cards(users: usize, slots: usize) -> Value {
    let model = model(Duration::ZERO).await;
    let dir = tempfile::Builder::new().prefix("nl").tempdir().unwrap();
    let socket = dir.path().join("t.sock");
    tools_daemon(&socket);
    let srv = Server::start_with(&model.url, |c| {
        c.tools.max_concurrent_turns = slots;
        c.tools.enabled = true;
        c.tools.socket = socket.to_str().unwrap().into();
    });
    let mut away = people(&srv, users).await;
    for (c, session) in &mut away {
        let ask = json!({"session_id": session, "text": "[tools]"});
        send(c, 10, "prompt.submit", ask).await;
        while frame(c).await["method"] != "approval" {}
    }
    let people = people(&srv, users).await;
    let watch = Watch::start(&srv);
    let turns = all_send(people, "ping", 2, 1).await;
    let r = json!({"users": users, "slots": slots, "cards": away.len()});
    merge(r, summary(&turns, watch.end().await))
}

/// Each person speaks to a room of two agents, who both answer.
async fn rooms(users: usize, slots: usize) -> Value {
    let model = model(Duration::ZERO).await;
    let srv = Server::start_with(&model.url, |c| c.tools.max_concurrent_turns = slots);
    let mut c = connect(srv.addr).await;
    let r = call(&mut c, 1, "profiles.create", json!({"name": "coder"})).await;
    assert!(r["error"].is_null(), "{r}");
    let members = json!([
        {"member_id": "m1", "profile": "default", "handle": "default"},
        {"member_id": "m2", "profile": "coder", "handle": "coder"},
    ]);
    let mut all = Vec::new();
    for n in 0..users {
        let mut c = connect(srv.addr).await;
        let room = format!("room-{n}");
        let p = json!({"room_id": room, "name": room, "members": members});
        let r = call(&mut c, 2, "groups.create", p).await;
        assert!(r["error"].is_null(), "{r}");
        all.push((c, room));
    }
    let watch = Watch::start(&srv);
    let speak = |(mut c, room): (Client, String)| async move {
        let sent = Instant::now();
        let payload = json!({"text": "@all ping", "thread_id": "t1"});
        let p = json!({"room_id": room, "event_id": "e1", "payload": payload});
        let r = call(&mut c, 3, "groups.send", p).await;
        assert!(r["error"].is_null(), "{r}");
        for id in 4.. {
            let p = json!({"room_id": room, "since_seq": 0, "limit": 100});
            let log = call(&mut c, id, "groups.log", p).await;
            let events = log["result"]["events"].as_array().cloned();
            let events = events.unwrap_or_default();
            let of = |kind: &str| events.iter().filter(|e| e["kind"] == kind).count();
            if of("turn.settled") + of("turn.failed") >= 2 {
                return (of("message.member") == 2).then(|| ms(sent.elapsed()));
            }
            assert!(sent.elapsed() < Duration::from_secs(180), "{events:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        None
    };
    let tasks: Vec<_> = all.into_iter().map(|p| tokio::spawn(speak(p))).collect();
    let mut took = Vec::new();
    for t in tasks {
        took.extend(t.await.unwrap());
    }
    let r = json!({"users": users, "slots": slots, "turns": users, "failed": users - took.len(),
                   "total_ms": percentiles(took)});
    merge(r, watch.end().await)
}

/// `jobs` scheduled jobs start, then `users` people write: people pass first, and every job ends.
async fn jobs(users: usize, slots: usize, jobs: usize) -> Value {
    let model = model(Duration::ZERO).await;
    let srv = Server::start_with(&model.url, |c| {
        c.tools.max_concurrent_turns = slots;
        c.cron.enabled = true;
    });
    let people = people(&srv, users).await;
    let auth = format!("Bearer {}", access_token(srv.addr).await);
    let auth = [("Authorization", auth)];
    let mut ids = Vec::new();
    for n in 0..jobs {
        let job = json!({"name": format!("job {n}"), "prompt": "[job] report", "schedule": "every 60m",
                         "deliver": "local"});
        let (s, _, b) = http(srv.addr, "POST", "/api/cron/jobs", &auth, Some(&job)).await;
        assert_eq!(s, 200, "{b}");
        let job: Value = serde_json::from_str(&b).unwrap();
        ids.push(job["id"].as_str().unwrap().to_owned());
    }
    let watch = Watch::start(&srv);
    let begun = Instant::now();
    // Each call answers when its job ends: all of them are sent at once, and people write meanwhile.
    let mut started = tokio::task::JoinSet::new();
    for id in ids {
        let (addr, auth) = (srv.addr, auth.clone());
        started.spawn(async move {
            let path = format!("/api/cron/jobs/{id}/trigger");
            let (s, _, b) = http(addr, "POST", &path, &auth, None).await;
            assert_eq!(s, 200, "{b}");
        });
    }
    // Every job is there before the first message.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let turns = all_send(people, "ping", 2, 1).await;
    let people_done = begun.elapsed();
    let answered = || model.jobs.lock().unwrap().clone();
    while answered().len() < jobs && begun.elapsed() < Duration::from_secs(120) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    started.join_all().await;
    let answered: Vec<f64> = answered().iter().map(|t| ms(*t - begun)).collect();
    let before = answered.iter().filter(|t| **t < ms(people_done)).count();
    let r = json!({"users": users, "slots": slots, "jobs": jobs, "jobs_lost": jobs - answered.len(),
                   "jobs_started_before_the_last_person": before, "job_wait_ms": percentiles(answered)});
    merge(r, summary(&turns, watch.end().await))
}

/// Everyone asks for a long answer, then stops it at the same moment: half of them still wait for a slot.
async fn cancel(users: usize, slots: usize) -> Value {
    let model = model(Duration::ZERO).await;
    let srv = Server::start_with(&model.url, |c| c.tools.max_concurrent_turns = slots);
    let mut all = people(&srv, users).await;
    for (c, session) in &mut all {
        let p = json!({"session_id": session, "text": "[long]"});
        let r = call(c, 10, "prompt.submit", p).await;
        assert!(r["error"].is_null(), "{r}");
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let watch = Watch::start(&srv);
    let stop = |(mut c, session): (Client, String)| async move {
        let sent = Instant::now();
        send(
            &mut c,
            11,
            "session.interrupt",
            json!({"session_id": session}),
        )
        .await;
        while !idle(&frame(&mut c).await) {}
        ms(sent.elapsed())
    };
    let tasks: Vec<_> = all.into_iter().map(|p| tokio::spawn(stop(p))).collect();
    let mut took = Vec::new();
    for t in tasks {
        took.push(t.await.unwrap());
    }
    let r = json!({"users": users, "slots": slots, "turns": users, "failed": 0,
                   "cancel_ms": percentiles(took)});
    merge(r, watch.end().await)
}

// ------------------------------------------------------------ PostgreSQL

struct Pg {
    admin: tokio_postgres::Client,
    name: String,
    url: String,
}

/// A database of its own, empty.
async fn database(url: &str) -> Pg {
    let (admin, conn) = tokio_postgres::connect(url, tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("neo_load_{}_{n}", std::process::id());
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .await
        .unwrap();
    let (base, query) = url.split_once('?').unwrap_or((url, "sslmode=disable"));
    let (server, _) = base.rsplit_once('/').unwrap();
    let url = format!("{server}/{name}?{query}");
    Pg { admin, name, url }
}

impl Pg {
    async fn number(&self, sql: &str) -> i64 {
        self.admin
            .query_one(sql, &[&self.name])
            .await
            .unwrap()
            .get(0)
    }

    async fn transactions(&self) -> i64 {
        self.number("SELECT xact_commit FROM pg_stat_database WHERE datname = $1")
            .await
    }

    /// Cuts the connections of neo, except the one that says it is the active server.
    async fn cut(&self) -> i64 {
        self.number(
            "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE datname = $1 \
             AND pid NOT IN (SELECT pid FROM pg_locks WHERE locktype = 'advisory' AND granted)",
        )
        .await
    }
}

/// `chat` on PostgreSQL. With `cut`, the database closes the connections of neo every half second.
async fn postgres(url: &str, users: usize, slots: usize, cut: bool) -> Value {
    let pg = database(url).await;
    let model = model(Duration::ZERO).await;
    let env = [("NEO_DATABASE_URL", pg.url.as_str())];
    let srv = Server::start_with_env(&model.url, &env, |c| {
        c.tools.max_concurrent_turns = slots;
        c.database.url_env = Some("NEO_DATABASE_URL".into());
    });
    srv.wait_active().await;
    let people = people(&srv, users).await;
    let watch = Watch::start(&srv);
    let (begun, before) = (Instant::now(), pg.transactions().await);
    let mut cuts = 0;
    let turns = {
        let talk = all_send(people, "ping", 2, 1);
        tokio::pin!(talk);
        loop {
            tokio::select! {
                t = &mut talk => break t,
                _ = tokio::time::sleep(Duration::from_millis(500)), if cut => cuts += pg.cut().await,
            }
        }
    };
    let wall = begun.elapsed().as_secs_f64();
    // PostgreSQL counts with a delay.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let per_s = (pg.transactions().await - before) as f64 / wall;
    let watch = watch.end().await;
    let r = json!({"users": users, "slots": slots, "connections_cut": cuts,
                   "transactions_per_s": per_s.round()});
    drop(srv);
    let drop_it = format!("DROP DATABASE {} WITH (FORCE)", pg.name);
    pg.admin.batch_execute(&drop_it).await.unwrap();
    merge(
        r,
        summary(
            &turns,
            merge(watch, json!({"wall_s": (wall * 10.0).round() / 10.0})),
        ),
    )
}

// ------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
#[ignore = "load test, run on a schedule"]
async fn under_load() {
    let out = std::env::var("NEO_LOAD_OUT").ok();
    let mut out = out.map(|p| std::fs::File::create(p).unwrap());
    let only = std::env::var("NEO_LOAD_ONLY").unwrap_or_default();
    let wanted = |name: &str| only.is_empty() || only.split(',').any(|o| o.trim() == name);
    let mut keep = |name: &str, r: Value| {
        let r = merge(json!({"scenario": name, "machine": machine()}), r);
        println!("LOAD {r}");
        if let Some(f) = &mut out {
            writeln!(f, "{r}").unwrap();
        }
        r
    };
    let now = Duration::ZERO;

    if wanted("chat") {
        for slots in list("NEO_LOAD_SLOTS", "2,8,32") {
            for users in list("NEO_LOAD_USERS", "10,25,50,100") {
                let r = keep("chat", chat(users, slots, now, |_| {}).await);
                assert_eq!(r["failed"], 0, "{r}");
            }
        }
    }
    if wanted("slow_model") {
        for slots in [8, 32] {
            let r = chat(50, slots, Duration::from_secs(2), |_| {}).await;
            assert_eq!(keep("slow_model", r)["failed"], 0);
        }
    }
    if wanted("tools") {
        for users in [10, 50] {
            let r = keep("tools", with_tools(users, 8, "[tools]", 1).await);
            assert_eq!(r["failed"], 0, "{r}");
        }
    }
    if wanted("forgotten_cards") {
        let r = keep("forgotten_cards", forgotten_cards(10, 2).await);
        assert_eq!(r["failed"], 0, "{r}");
    }
    if wanted("sub_agents") {
        for users in [10, 25] {
            let r = keep("sub_agents", with_tools(users, 8, "[fan]", 2).await);
            assert_eq!(r["failed"], 0, "{r}");
        }
    }
    if wanted("rooms") {
        for users in [10, 25] {
            let r = keep("rooms", rooms(users, 8).await);
            assert_eq!(r["failed"], 0, "{r}");
        }
    }
    if wanted("jobs") {
        let r = keep("jobs", jobs(10, 2, 15).await);
        assert_eq!(
            (&r["failed"], &r["jobs_lost"]),
            (&json!(0), &json!(0)),
            "{r}"
        );
    }
    if wanted("cancel") {
        for users in [16, 100] {
            keep("cancel", cancel(users, 8).await);
        }
    }
    if wanted("overload") {
        // Room for 12 turns, 50 people: the others are told at once, and nobody who was accepted is lost.
        let small = |c: &mut Config| c.tools.max_waiting_turns = 10;
        let r = keep("overload", chat(50, 2, now, small).await);
        let refused = r["why"].as_object().unwrap();
        assert!(!refused.is_empty(), "{r}");
        let clear = |k: &String| k.contains("too many messages already wait");
        assert!(refused.keys().all(clear), "{r}");
    }
    let Ok(url) = std::env::var("NEO_LOAD_POSTGRES") else {
        println!("LOAD without PostgreSQL: NEO_LOAD_POSTGRES is not set");
        return;
    };
    if wanted("postgres") {
        for users in [10, 100] {
            let r = keep("postgres", postgres(&url, users, 8, false).await);
            assert_eq!(r["failed"], 0, "{r}");
        }
    }
    if wanted("postgres_cuts") {
        keep("postgres_cuts", postgres(&url, 50, 8, true).await);
    }
}
