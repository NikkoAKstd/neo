//! Slack: the relay between neo and Slack, and the scenarios.
//!
//! No API of Slack writes as a person nor presses a button. The relay does it in their place, on a message that really
//! is in Slack; everything neo then does there is real. `NEO_LIVE_SLACK_BY_HAND=1` leaves the main path to a person.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as Ws, WebSocketUpgrade};
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use base64::Engine;
use futures::{SinkExt, StreamExt};
use neo_store::chat_config::ChatChannel;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::WebSocketStream;

use crate::bench::{
    asked, check, made_for_tests, settings, tag, wait, wait_for, Call, Calls, Step, Suite,
};
use crate::slack_double as double;
use crate::support::{
    self, can_write, ran, start_in, text, tool_call, user_messages, writes_a_file, Srv, LOGIN,
};

const API: &str = "https://slack.com/api";
const JSON: &str = "application/json; charset=utf-8";
const FORM: &str = "application/x-www-form-urlencoded";
/// How long Slack and neo have, together.
const SOON: Duration = Duration::from_secs(30);
/// How long nothing must happen.
const QUIET: Duration = Duration::from_secs(2);
/// How long a person has to do what is asked.
const BY_HAND: Duration = Duration::from_secs(180);

// ------------------------------------------------------------------ the relay

/// What the relay does with the next call of a method.
#[derive(Clone, Debug)]
enum Fault {
    /// Slack never sees the call.
    Status(u16, Option<u64>),
    Refused(&'static str),
    /// Slack does it, and neo never knows.
    AnswerLost,
}

enum Down {
    Frame(String),
    Cut,
}

/// A message neo sent.
#[derive(Clone)]
struct Sent {
    method: String,
    body: Value,
    /// Slack's answer.
    got: Value,
}

#[derive(Default)]
struct Seen {
    faults: VecDeque<(&'static str, Fault)>,
    /// What neo asked for and Slack received.
    sent: Vec<Sent>,
    /// What the buttons pressed by the relay got back.
    told: Vec<Value>,
    events: Vec<Value>,
    clicks: usize,
    /// Every message that is now in Slack because of this run: `(channel, ts)`.
    made: Vec<(String, String)>,
    /// The addresses Slack gave for its sockets.
    sockets: HashMap<usize, String>,
    /// The addresses of the files, which neo reaches through the relay.
    places: Vec<String>,
    /// The files that are now in Slack because of this run.
    files: Vec<String>,
    /// The connection neo opened last.
    down: Option<mpsc::UnboundedSender<Down>>,
}

struct Relay {
    addr: SocketAddr,
    api: String,
    http: reqwest::Client,
    calls: Calls,
    seen: Mutex<Seen>,
    opened: AtomicUsize,
    acked: AtomicUsize,
}

impl Relay {
    async fn start(api: String, calls: Calls) -> Arc<Relay> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let r = Arc::new(Relay {
            addr: listener.local_addr().unwrap(),
            api,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
            calls,
            seen: Mutex::default(),
            opened: AtomicUsize::new(0),
            acked: AtomicUsize::new(0),
        });
        let app = Router::new()
            .route("/api/{method}", any(passed_on))
            .route("/link", get(link))
            .route("/told", any(told))
            .route("/bytes/{n}", any(bytes))
            .with_state(r.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        r
    }

    fn fault(&self, method: &'static str, fault: Fault) {
        self.seen.lock().unwrap().faults.push_back((method, fault));
    }

    fn next_fault(&self, method: &str) -> Option<Fault> {
        let mut g = self.seen.lock().unwrap();
        let i = g.faults.iter().position(|(m, _)| *m == method)?;
        g.faults.remove(i).map(|(_, f)| f)
    }

    /// Asks Slack, and notes the call. `None`: Slack does not answer.
    async fn ask(
        &self,
        method: &str,
        verb: Method,
        query: Option<&str>,
        token: &str,
        kind: &str,
        body: Bytes,
    ) -> Option<(StatusCode, HeaderMap, Value)> {
        let query = query.map(|q| format!("?{q}")).unwrap_or_default();
        let got = self
            .http
            .request(verb, format!("{}/{method}{query}", self.api))
            .header(header::AUTHORIZATION, token)
            .header(header::CONTENT_TYPE, kind)
            .body(body)
            .send()
            .await;
        let mut call = Call {
            method: method.to_owned(),
            status: 0,
            error: "no_answer".into(),
            id: String::new(),
            provoked: false,
        };
        let Ok(r) = got else {
            self.calls.add(call);
            return None;
        };
        let (status, headers) = (r.status(), r.headers().clone());
        let v: Value =
            serde_json::from_slice(&r.bytes().await.unwrap_or_default()).unwrap_or_default();
        call.status = status.as_u16();
        call.error = v["error"].as_str().unwrap_or_default().to_owned();
        let id = headers.get("x-slack-req-id").and_then(|v| v.to_str().ok());
        call.id = id.unwrap_or_default().to_owned();
        self.calls.add(call);
        if method == "chat.postMessage" && v["ok"] == true {
            let word = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
            self.seen
                .lock()
                .unwrap()
                .made
                .push((word("channel"), word("ts")));
        }
        if method == "files.completeUploadExternal" && v["ok"] == true {
            let ids = v["files"].as_array().into_iter().flatten();
            let ids = ids.filter_map(|f| f["id"].as_str().map(str::to_owned));
            self.seen.lock().unwrap().files.extend(ids);
        }
        Some((status, headers, v))
    }

    /// The address of a file, seen from neo.
    fn through(&self, url: &str) -> String {
        let mut g = self.seen.lock().unwrap();
        g.places.push(url.to_owned());
        format!("http://{}/bytes/{}", self.addr, g.places.len() - 1)
    }

    /// Something for neo, as if Slack said it.
    fn say(&self, kind: &str, id: &str, payload: Value) {
        let v = json!({"type": kind, "envelope_id": format!("relay-{id}"), "payload": payload});
        if let Some(down) = &self.seen.lock().unwrap().down {
            let _ = down.send(Down::Frame(v.to_string()));
        }
    }

    fn cut(&self) {
        if let Some(down) = &self.seen.lock().unwrap().down {
            let _ = down.send(Down::Cut);
        }
    }

    /// What neo sent by `method` in the thread `thread`.
    fn sent(&self, method: &str, thread: &str) -> Vec<Sent> {
        let g = self.seen.lock().unwrap();
        let of = |s: &&Sent| s.method == method && s.body["thread_ts"] == thread;
        g.sent.iter().filter(of).cloned().collect()
    }

    async fn dial(&self, url: &str) -> Option<WebSocketStream<reqwest::Upgraded>> {
        let r = self
            .http
            .get(url.replacen("ws", "http", 1))
            .timeout(Duration::from_secs(86_400))
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, generate_key())
            .send()
            .await
            .ok()?;
        let io = r.upgrade().await.ok()?;
        Some(WebSocketStream::from_raw_socket(io, Role::Client, None).await)
    }
}

async fn passed_on(
    State(r): State<Arc<Relay>>,
    Path(method): Path<String>,
    RawQuery(query): RawQuery,
    verb: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fault = r.next_fault(&method);
    let provoked = |status: u16, error: &str| {
        r.calls.add(Call {
            method: method.clone(),
            status,
            error: error.to_owned(),
            id: String::new(),
            provoked: true,
        });
    };
    match &fault {
        Some(Fault::Status(status, after)) => {
            provoked(*status, "");
            let mut resp = StatusCode::from_u16(*status).unwrap().into_response();
            if let Some(s) = after {
                resp.headers_mut().insert(header::RETRY_AFTER, (*s).into());
            }
            return resp;
        }
        Some(Fault::Refused(why)) => {
            provoked(200, why);
            return Json(json!({"ok": false, "error": why})).into_response();
        }
        _ => {}
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let kind = headers.get(header::CONTENT_TYPE);
    let kind = kind.and_then(|v| v.to_str().ok()).unwrap_or(JSON);
    let sent = if kind == FORM {
        let all = url::form_urlencoded::parse(&body).into_owned();
        json!(all.collect::<HashMap<String, String>>())
    } else {
        serde_json::from_slice(&body).unwrap_or(Value::Null)
    };
    let asked = r.ask(&method, verb, query.as_deref(), token, kind, body);
    let Some((status, heads, mut v)) = asked.await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    if method == "apps.connections.open" {
        if let Some(url) = v["url"].as_str().map(str::to_owned) {
            let mut g = r.seen.lock().unwrap();
            let n = g.sockets.len();
            g.sockets.insert(n, url);
            v["url"] = json!(format!("ws://{}/link?n={n}", r.addr));
        }
    }
    if let Some(url) = v["upload_url"].as_str() {
        v["upload_url"] = json!(r.through(url));
    }
    let got = v.clone();
    r.seen.lock().unwrap().sent.push(Sent {
        method: method.clone(),
        body: sent,
        got,
    });
    if matches!(fault, Some(Fault::AnswerLost)) {
        provoked(0, "answer_lost");
        let cut = futures::stream::iter([Err::<Bytes, _>(std::io::Error::other("cut"))]);
        return Body::from_stream(cut).into_response();
    }
    let mut resp = (status, Json(v)).into_response();
    for h in ["retry-after", "x-oauth-scopes"] {
        if let Some(v) = heads.get(h) {
            resp.headers_mut().insert(h, v.clone());
        }
    }
    resp
}

/// A file, from Slack or to it, with the headers neo gives.
async fn bytes(
    State(r): State<Arc<Relay>>,
    Path(n): Path<usize>,
    verb: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(url) = r.seen.lock().unwrap().places.get(n).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut ask = r.http.request(verb, url);
    for h in [header::AUTHORIZATION, header::CONTENT_TYPE] {
        if let Some(v) = headers.get(&h) {
            ask = ask.header(h, v);
        }
    }
    let Ok(got) = ask.body(body).send().await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let (status, kind) = (
        got.status(),
        got.headers().get(header::CONTENT_TYPE).cloned(),
    );
    let mut resp = (status, got.bytes().await.unwrap_or_default()).into_response();
    if let Some(k) = kind {
        resp.headers_mut().insert(header::CONTENT_TYPE, k);
    }
    resp
}

async fn told(State(r): State<Arc<Relay>>, Json(v): Json<Value>) -> StatusCode {
    r.seen.lock().unwrap().told.push(v);
    StatusCode::OK
}

async fn link(
    State(r): State<Arc<Relay>>,
    Query(q): Query<HashMap<String, usize>>,
    ws: WebSocketUpgrade,
) -> Response {
    let url = q
        .get("n")
        .and_then(|n| r.seen.lock().unwrap().sockets.get(n).cloned());
    let Some(url) = url else {
        return StatusCode::NOT_FOUND.into_response();
    };
    ws.on_upgrade(move |mut neo| async move {
        let Some(mut slack) = r.dial(&url).await else {
            return;
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        r.seen.lock().unwrap().down = Some(tx);
        loop {
            tokio::select! {
                f = slack.next() => {
                    let t = match f {
                        Some(Ok(Frame::Text(t))) => t.to_string(),
                        Some(Ok(Frame::Close(_)) | Err(_)) | None => return,
                        Some(Ok(_)) => continue,
                    };
                    let v: Value = serde_json::from_str(&t).unwrap_or_default();
                    match v["type"].as_str() {
                        Some("hello") => { r.opened.fetch_add(1, Ordering::SeqCst); }
                        Some("events_api") => r.seen.lock().unwrap().events.push(v["payload"]["event"].clone()),
                        Some("interactive") => r.seen.lock().unwrap().clicks += 1,
                        _ => {}
                    }
                    if neo.send(Ws::Text(t.into())).await.is_err() { return }
                }
                m = neo.recv() => match m {
                    Some(Ok(Ws::Text(t))) => {
                        r.acked.fetch_add(1, Ordering::SeqCst);
                        // Slack knows nothing of what the relay said.
                        if !t.contains("\"relay-") && slack.send(Frame::Text(t.as_str().into())).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(_)) => {}
                    _ => return,
                },
                d = rx.recv() => match d {
                    Some(Down::Frame(t)) => if neo.send(Ws::Text(t.into())).await.is_err() { return },
                    _ => return,
                },
            }
        }
    })
}

// ------------------------------------------------------------------ the bench

/// Where the scenarios run.
struct Site {
    api: String,
    team: String,
    person: String,
    channel: String,
    app_token: String,
    bot_token: String,
    /// Someone does what a person does, instead of the relay.
    by_hand: bool,
    double: Option<double::Double>,
}

struct Bench {
    suite: Suite,
    site: Site,
    relay: Arc<Relay>,
    srv: Srv,
    tag: String,
    /// The conversation between the person and the app.
    dm: String,
    count: AtomicUsize,
}

/// A thread someone opened.
struct Thread {
    channel: String,
    ts: String,
}

async fn neo(site: &Site, relay: &Relay, bot_token: &str) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    env_file(dir.path(), &site.app_token, bot_token);
    let twice = |t: &str| {
        vec![
            text(&format!("{t} one.")),
            text(&format!("{t} two.")),
            text(&format!("{t} three.")),
        ]
    };
    let routes = vec![
        ("answer", vec![text("Answer.")]),
        ("approve", writes_a_file()),
        ("refuse", writes_a_file()),
        ("channel", writes_a_file()),
        ("repeated", twice("Repeated")),
        ("order", twice("Order")),
        ("reconnect", vec![text("Reconnected.")]),
        ("limit", vec![text("Limited.")]),
        ("broken", twice("Broken")),
        ("lost", twice("Lost")),
        ("right", twice("Right")),
        ("token", vec![text("Token.")]),
        ("revoked", vec![text("Revoked.")]),
        (
            "read this file",
            vec![
                tool_call(
                    "t1",
                    "artifact",
                    json!({"action": "create", "title": "Total", "kind": "text", "content": "42"}),
                ),
                text("The total is 42."),
            ],
        ),
    ];
    let api = format!("http://{}/api", relay.addr);
    let channels = vec![ChatChannel {
        id: site.channel.clone(),
        agent: "default".into(),
    }];
    let srv = start_in(dir, routes, |c| {
        c.chat.slack.enabled = true;
        c.chat.slack.api_url = api;
        c.chat.slack.channels = channels;
        c.chat.max_per_minute = 600;
    })
    .await;
    can_write(&srv);
    support::can_keep(&srv);
    support::link(&srv, "slack", &site.team, &site.person, LOGIN).await;
    tokio::spawn(neo_server::chat::run(
        srv.state.clone(),
        srv.state.shutdown.clone(),
    ));
    srv
}

fn env_file(dir: &std::path::Path, app: &str, bot: &str) {
    std::fs::write(
        dir.join(".env"),
        format!("SLACK_APP_TOKEN={app}\nSLACK_BOT_TOKEN={bot}\n"),
    )
    .unwrap();
}

fn connected(srv: &Srv) -> bool {
    srv.state
        .chat
        .status()
        .iter()
        .any(|(n, _, on)| *n == "slack" && *on)
}

impl Bench {
    /// The app itself calls Slack, for the needs of the test.
    async fn slack(&self, method: &str, body: Value) -> Step<Value> {
        let token = format!("Bearer {}", self.site.bot_token);
        for _ in 0..5 {
            // What only reads takes its arguments in the address.
            let form = || {
                let mut q = url::form_urlencoded::Serializer::new(String::new());
                for (k, v) in body.as_object().unwrap() {
                    q.append_pair(k, v.as_str().unwrap());
                }
                q.finish()
            };
            let (verb, query, kind, sent) = match method {
                "conversations.replies" | "files.info" => {
                    (Method::GET, Some(form()), JSON, Bytes::new())
                }
                m if m.starts_with("files.") => (Method::POST, None, FORM, form().into()),
                _ => (Method::POST, None, JSON, Bytes::from(body.to_string())),
            };
            let got = self
                .relay
                .ask(method, verb, query.as_deref(), &token, kind, sent)
                .await;
            let (status, heads, v) = got.ok_or(format!("{method}: no answer"))?;
            if status == StatusCode::TOO_MANY_REQUESTS {
                let after = heads
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()?.parse().ok());
                tokio::time::sleep(Duration::from_secs(after.unwrap_or(1u64).min(60))).await;
                continue;
            }
            check(v["ok"] == true, &format!("{method} is accepted"))?;
            return Ok(v);
        }
        Err(format!("{method}: too many requests"))
    }

    /// A message in Slack that stands for one of the person, in `thread` or by itself.
    async fn stands_for(&self, channel: &str, thread: Option<&str>, what: &str) -> Step<String> {
        let mut body =
            json!({"channel": channel, "text": format!("[neo test {}] {what}", self.tag)});
        if let Some(t) = thread {
            body["thread_ts"] = json!(t);
        }
        let v = self.slack("chat.postMessage", body).await?;
        Ok(v["ts"].as_str().unwrap_or_default().to_owned())
    }

    /// The event Slack makes of a message of the person.
    fn event(&self, t: &Thread, ts: &str, what: &str) -> Value {
        let private = t.channel == self.dm;
        let mut e = json!({
            "type": if private { "message" } else { "app_mention" },
            "user": self.site.person, "channel": t.channel, "ts": ts, "text": what,
        });
        if private {
            e["channel_type"] = json!("im");
        }
        if ts != t.ts {
            e["thread_ts"] = json!(t.ts);
        }
        json!({"event_id": format!("EvRelay{}{ts}", self.tag), "event": e})
    }

    fn deliver(&self, payload: Value) {
        let n = self.count.fetch_add(1, Ordering::SeqCst);
        self.relay.say("events_api", &n.to_string(), payload);
    }

    /// The person opens a thread in the conversation with the app (`private`) or in the channel.
    async fn opens(&self, private: bool, what: &str, by_hand: bool) -> Step<Thread> {
        if by_hand {
            return self.opens_by_hand(private, what).await;
        }
        let channel = if private {
            &self.dm
        } else {
            &self.site.channel
        };
        let ts = self.stands_for(channel, None, what).await?;
        let t = Thread {
            channel: channel.clone(),
            ts,
        };
        self.deliver(self.event(&t, &t.ts, what));
        Ok(t)
    }

    async fn opens_by_hand(&self, private: bool, what: &str) -> Step<Thread> {
        let from = self.relay.seen.lock().unwrap().events.len();
        match &self.site.double {
            Some(d) => d.writes(
                if private {
                    &self.site.person
                } else {
                    &self.site.channel
                },
                None,
                what,
            ),
            None if private => eprintln!("\n>>> In Slack, send neo this direct message:  {what}\n"),
            None => eprintln!("\n>>> In Slack, in the test channel, write:  @neo {what}\n"),
        }
        wait_for("the message of the person", BY_HAND, || {
            let g = self.relay.seen.lock().unwrap();
            let theirs = |e: &&Value| {
                e["user"] == self.site.person.as_str()
                    && e["text"]
                        .as_str()
                        .is_some_and(|t| t.to_lowercase().contains(what))
            };
            let e = g.events[from..].iter().find(theirs)?;
            Some(Thread {
                channel: e["channel"].as_str()?.to_owned(),
                ts: e["ts"].as_str()?.to_owned(),
            })
        })
        .await
    }

    /// The person presses a button of `card`.
    async fn presses(&self, card: &Sent, yes: bool, by_hand: bool) -> Step {
        let r = &self.relay;
        if by_hand {
            let before = r.seen.lock().unwrap().clicks;
            match &self.site.double {
                Some(d) => d.presses(yes, &format!("http://{}/told", r.addr)),
                None => eprintln!(
                    "\n>>> In Slack, press:  {}\n",
                    if yes { "Approve once" } else { "Refuse" }
                ),
            }
            return wait("the press of the person", BY_HAND, || {
                r.seen.lock().unwrap().clicks > before
            })
            .await;
        }
        let b = &card.body["blocks"][1]["elements"][usize::from(!yes)];
        let n = self.count.fetch_add(1, Ordering::SeqCst);
        r.say("interactive", &n.to_string(), json!({
            "type": "block_actions", "user": {"id": self.site.person},
            "container": {"channel_id": card.body["channel"], "is_ephemeral": card.method == "chat.postEphemeral"},
            "actions": [{"action_id": b["action_id"], "value": b["value"]}],
            "response_url": format!("http://{}/told", r.addr),
        }));
        Ok(())
    }

    /// The `n`-th thing neo posts in the thread (from 1), as Slack took it.
    async fn post(&self, method: &str, t: &Thread, n: usize, what: &str) -> Step<Sent> {
        let s = wait_for(what, SOON, || {
            self.relay.sent(method, &t.ts).get(n - 1).cloned()
        })
        .await?;
        check(s.got["ok"] == true, &format!("Slack takes {what}"))?;
        Ok(s)
    }

    /// Slack gives back the thread with `text` in it `times` times, a moment later at most.
    async fn holds(&self, t: &Thread, text: &str, times: usize, what: &str) -> Step {
        let mut found = 0;
        for _ in 0..5 {
            let v = self
                .slack(
                    "conversations.replies",
                    json!({"channel": t.channel, "ts": t.ts}),
                )
                .await?;
            let all = v["messages"].as_array().ok_or("the thread is readable")?;
            let has = |m: &&Value| m["text"].as_str().is_some_and(|t| t.contains(text));
            found = all.iter().filter(has).count();
            if found >= times {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        check(found == times, &format!("{what} ({found} found)"))
    }

    async fn quiet(&self) {
        tokio::time::sleep(QUIET).await;
    }
}

fn shown(s: &Sent) -> &str {
    s.body["blocks"][0]["text"].as_str().unwrap_or_default()
}

// ------------------------------------------------------------------ the scenarios

const BOTH: &[&str] = &["message", "press"];
const MESSAGE: &[&str] = &["message"];

impl Bench {
    async fn delivery(&self) -> Step {
        let ts = self.stands_for(&self.dm, None, "delivery").await?;
        // Slack sends it through the socket, and neo acknowledges it.
        let r = &self.relay;
        wait("the event of a message", SOON, || {
            r.seen
                .lock()
                .unwrap()
                .events
                .iter()
                .any(|e| e["ts"] == ts.as_str())
        })
        .await?;
        wait("neo's acknowledgement", SOON, || {
            r.acked.load(Ordering::SeqCst) > 0
        })
        .await?;
        self.quiet().await;
        // Written by a program: neo does not answer.
        check(
            r.sent("chat.postMessage", &ts).is_empty(),
            "neo does not answer a program",
        )
    }

    async fn answer(&self) -> Step {
        let hand = self.site.by_hand;
        let from = self.suite.calls.len();
        let t = self.opens(true, "answer", hand).await?;
        self.post("chat.postMessage", &t, 1, "the answer").await?;
        self.holds(&t, "Answer.", 1, "the answer is in the thread, once")
            .await?;
        let mark = |m: &str| {
            self.suite.calls.all()[from..]
                .iter()
                .any(|c| c.method == m && c.error.is_empty())
        };
        wait("the mark on the message, then its removal", SOON, || {
            mark("reactions.add") && mark("reactions.remove")
        })
        .await
    }

    /// A file goes to the agent with the message, and one comes back in the thread.
    async fn files(&self) -> Step {
        let ts = self.stands_for(&self.dm, None, "files").await?;
        let t = Thread {
            channel: self.dm.clone(),
            ts,
        };
        // The app puts a file in the thread, in the place of the person.
        let bytes = "The total is 42.";
        let v = self
            .slack(
                "files.getUploadURLExternal",
                json!({"filename": "bill.txt", "length": bytes.len().to_string()}),
            )
            .await?;
        let (url, id) = (
            v["upload_url"].as_str().unwrap_or_default(),
            v["file_id"].as_str().unwrap_or_default(),
        );
        let put = self.relay.http.post(url).body(bytes).send().await;
        check(
            put.is_ok_and(|r| r.status().is_success()),
            "Slack takes the bytes",
        )?;
        let files = json!([{"id": id, "title": "bill.txt"}]).to_string();
        let there = json!({"files": files, "channel_id": t.channel, "thread_ts": t.ts});
        self.slack("files.completeUploadExternal", there).await?;
        let mut f = self.slack("files.info", json!({"file": id})).await?["file"].take();
        let real = f["url_private_download"].as_str().unwrap_or_default();
        f["url_private_download"] = json!(self.relay.through(real));
        let mut e = self.event(&t, &t.ts, "read this file");
        e["event"]["files"] = json!([f]);
        e["event"]["subtype"] = json!("file_share");
        self.deliver(e);

        self.post("chat.postMessage", &t, 1, "the answer").await?;
        let kept = |(_, tool, args): &(String, String, Value)| {
            let b64 = base64::engine::general_purpose::STANDARD;
            let data = args["data"].as_str().and_then(|d| b64.decode(d).ok());
            tool == "write_bytes" && data.as_deref() == Some(bytes.as_bytes())
        };
        check(
            self.srv.daemon.execs().iter().any(kept),
            "the agent has the bytes of the file",
        )?;
        let asked = self.srv.fake.requests();
        let told = asked.iter().flat_map(user_messages);
        check(
            told.into_iter()
                .any(|m| m.contains("[Attached file: bill.txt — @file:uploads/")),
            "the agent knows where it is",
        )?;
        self.post(
            "files.completeUploadExternal",
            &t,
            1,
            "the file of the agent",
        )
        .await
        .map(drop)
    }

    async fn approval(&self) -> Step {
        let hand = self.site.by_hand;
        let before = ran(&self.srv, "write_file");
        let t = self.opens(true, "approve", hand).await?;
        let card = self.post("chat.postMessage", &t, 1, "the card").await?;
        check(shown(&card).contains("a.txt"), "the card shows the action")?;
        check(
            ran(&self.srv, "write_file") == before,
            "nothing runs before the approval",
        )?;
        self.presses(&card, true, hand).await?;
        self.post("chat.postMessage", &t, 2, "the end of the turn")
            .await?;
        check(
            ran(&self.srv, "write_file") == before + 1,
            "the action runs once",
        )?;
        self.closed(&card, "Approved").await?;
        self.holds(&t, "Finished.", 1, "the answer is in the thread, once")
            .await?;
        // The same press, again.
        let had = self.relay.seen.lock().unwrap().told.len();
        self.presses(&card, true, false).await?;
        wait("a word on a card that waits no more", SOON, || {
            self.relay.seen.lock().unwrap().told.len() > had
        })
        .await?;
        check(
            ran(&self.srv, "write_file") == before + 1,
            "a second press does nothing",
        )
    }

    async fn refusal(&self) -> Step {
        let before = ran(&self.srv, "write_file");
        let t = self.opens(true, "refuse", false).await?;
        let card = self.post("chat.postMessage", &t, 1, "the card").await?;
        self.presses(&card, false, false).await?;
        self.post("chat.postMessage", &t, 2, "the end of the turn")
            .await?;
        self.closed(&card, "Refused").await?;
        check(ran(&self.srv, "write_file") == before, "nothing runs")
    }

    /// The card says how it ended, and Slack took the change.
    async fn closed(&self, card: &Sent, how: &str) -> Step {
        let ts = &card.got["ts"];
        wait("the card changed in Slack", SOON, || {
            let g = self.relay.seen.lock().unwrap();
            g.sent.iter().any(|s| {
                s.method == "chat.update"
                    && s.body["ts"] == *ts
                    && s.got["ok"] == true
                    && shown(s).contains(how)
            })
        })
        .await
    }

    async fn channel(&self) -> Step {
        let hand = self.site.by_hand;
        let before = ran(&self.srv, "write_file");
        let t = self.opens(false, "channel", hand).await?;
        let public = self
            .post("chat.postMessage", &t, 1, "what everybody sees")
            .await?;
        let alone = self
            .post("chat.postEphemeral", &t, 1, "the card of the person")
            .await?;
        check(
            !public.body.to_string().contains("a.txt"),
            "the action is not shown to everybody",
        )?;
        check(
            shown(&alone).contains("a.txt"),
            "the action is shown to the person",
        )?;
        self.presses(&alone, true, hand).await?;
        self.post("chat.postMessage", &t, 2, "the end of the turn")
            .await?;
        self.closed(&public, "Approved").await?;
        check(
            ran(&self.srv, "write_file") == before + 1,
            "the action runs once",
        )
    }

    async fn repeated(&self) -> Step {
        let ts = self.stands_for(&self.dm, None, "repeated").await?;
        let t = Thread {
            channel: self.dm.clone(),
            ts,
        };
        // As Slack does when it doubts: the same event, in another envelope.
        for _ in 0..3 {
            self.deliver(self.event(&t, &t.ts, "repeated"));
        }
        self.post("chat.postMessage", &t, 1, "the answer").await?;
        self.quiet().await;
        self.holds(&t, "Repeated", 1, "one answer for the same event")
            .await
    }

    async fn order(&self) -> Step {
        let t = self.opens(true, "order", false).await?;
        self.post("chat.postMessage", &t, 1, "the first answer")
            .await?;
        let earlier = self
            .stands_for(&self.dm, Some(&t.ts), "order, earlier")
            .await?;
        let later = self
            .stands_for(&self.dm, Some(&t.ts), "order, later")
            .await?;
        self.deliver(self.event(&t, &later, "written later"));
        tokio::time::sleep(Duration::from_millis(500)).await;
        self.deliver(self.event(&t, &earlier, "written earlier"));
        self.post("chat.postMessage", &t, 3, "an answer to each message")
            .await?;
        self.quiet().await;
        self.holds(&t, "Order", 3, "an answer to each message, once")
            .await
    }

    async fn reconnect(&self) -> Step {
        let r = &self.relay;
        let before = r.opened.load(Ordering::SeqCst);
        r.cut();
        wait("another connection", SOON, || {
            r.opened.load(Ordering::SeqCst) > before && connected(&self.srv)
        })
        .await?;
        let t = self.opens(true, "reconnect", false).await?;
        self.post("chat.postMessage", &t, 1, "the answer")
            .await
            .map(drop)
    }

    async fn limit(&self) -> Step {
        self.relay
            .fault("chat.postMessage", Fault::Status(429, Some(1)));
        // The message that opens the thread goes straight to Slack: only neo meets the fault.
        let t = self.opens(true, "limit", false).await?;
        self.post("chat.postMessage", &t, 1, "the answer, after the wait")
            .await?;
        self.quiet().await;
        self.holds(&t, "Limited.", 1, "the answer is in the thread, once")
            .await
    }

    /// Slack fails on one answer (`fault`): it is never sent again blindly, and the next one arrives.
    async fn fails_once(
        &self,
        what: &'static str,
        word: &str,
        fault: Fault,
        arrived: usize,
    ) -> Step {
        self.relay.fault("chat.postMessage", fault);
        let from = self.suite.calls.len();
        let t = self.opens(true, what, false).await?;
        wait("the failure", SOON, || {
            self.suite.calls.all()[from..].iter().any(|c| c.provoked)
        })
        .await?;
        self.quiet().await;
        self.holds(&t, word, arrived, "nothing is posted twice")
            .await?;
        let ts = self.stands_for(&self.dm, Some(&t.ts), what).await?;
        self.deliver(self.event(&t, &ts, "again"));
        self.post("chat.postMessage", &t, arrived + 1, "the next answer")
            .await
            .map(drop)
    }

    /// neo starts with a token Slack does not know, then gets the good one.
    async fn bad_token(&self) -> Step {
        let relay = Relay::start(self.site.api.clone(), self.suite.calls.clone()).await;
        let from = self.suite.calls.len();
        let srv = neo(&self.site, &relay, "xoxb-0-not-a-token").await;
        let refused = || {
            self.suite.calls.all()[from..]
                .iter()
                .any(|c| c.method == "auth.test" && c.error == "invalid_auth")
        };
        let got = async {
            wait("Slack refuses the token", SOON, refused).await?;
            check(!connected(&srv), "neo does not say it is connected")?;
            env_file(srv._dir.path(), &self.site.app_token, &self.site.bot_token);
            wait("neo connects with the good token", SOON, || connected(&srv)).await
        }
        .await;
        // Slack shares the events between the connections of an app: this one must not take those of the others.
        srv.state.shutdown.cancel();
        wait("the second connection closed", SOON, || !connected(&srv)).await?;
        got
    }

    /// The token is revoked for good: last, because nothing works after.
    async fn revoked(&self) -> Step {
        let t = Thread {
            channel: self.dm.clone(),
            ts: "1700000000.000001".into(),
        };
        self.slack("auth.revoke", json!({})).await?;
        let from = self.suite.calls.len();
        self.deliver(self.event(&t, &t.ts, "revoked"));
        let refused = |c: &&Call| {
            matches!(
                c.error.as_str(),
                "token_revoked" | "invalid_auth" | "account_inactive"
            )
        };
        let posts = || {
            let all = self.suite.calls.all();
            let of = all[from..]
                .iter()
                .filter(|c| c.method == "chat.postMessage");
            of.filter(refused).count()
        };
        wait("Slack refuses the answer", SOON, || posts() > 0).await?;
        self.quiet().await;
        check(posts() == 1, "neo does not insist")
    }

    /// Removes what this run left in Slack.
    async fn cleanup(&self) -> Step {
        // The turns are over: nothing is posted behind the cleanup.
        self.quiet().await;
        let (made, files) = {
            let mut g = self.relay.seen.lock().unwrap();
            (std::mem::take(&mut g.made), std::mem::take(&mut g.files))
        };
        let mut left = 0;
        for f in files {
            left += usize::from(
                self.slack("files.delete", json!({"file": f}))
                    .await
                    .is_err(),
            );
        }
        for (channel, ts) in made {
            if self
                .slack("chat.delete", json!({"channel": channel, "ts": ts}))
                .await
                .is_err()
            {
                left += 1;
            }
        }
        check(
            left == 0,
            &format!("every message is removed ({left} left)"),
        )?;
        check(
            self.site.double.as_ref().is_none_or(|d| d.left() == 0),
            "nothing is left",
        )
    }
}

async fn run(suite: Suite, site: Site) -> Suite {
    let relay = Relay::start(site.api.clone(), suite.calls.clone()).await;
    // Before anything else: is this the place that was named, and is it made for tests?
    let ask = async {
        let token = format!("Bearer {}", site.bot_token);
        let got = relay
            .ask("auth.test", Method::POST, None, &token, JSON, "{}".into())
            .await;
        let (_, _, v) = got.ok_or("Slack answers")?;
        check(v["ok"] == true, "Slack knows the token of the bot")?;
        check(
            v["team_id"] == site.team.as_str(),
            "the workspace is the one named by NEO_LIVE_SLACK_TEAM",
        )?;
        check(
            v["is_enterprise_install"] != true,
            "the app is installed in one workspace only",
        )?;
        check(
            v["team"].as_str().is_some_and(made_for_tests),
            "the name of the workspace holds the word `test`: these tests never run anywhere else",
        )
    };
    if !suite.run("workspace", &[], ask).await {
        return suite;
    }
    let srv = neo(&site, &relay, &site.bot_token).await;
    let mut b = Bench {
        suite,
        site,
        relay,
        srv,
        tag: tag(),
        dm: String::new(),
        count: AtomicUsize::new(0),
    };
    let first = async {
        wait("neo connected", SOON, || {
            connected(&b.srv) && b.relay.opened.load(Ordering::SeqCst) == 1
        })
        .await?;
        let hello =
            json!({"channel": b.site.person, "text": format!("[neo test {}] begins", b.tag)});
        let v = b.slack("chat.postMessage", hello).await?;
        Step::Ok(v["channel"].as_str().unwrap_or_default().to_owned())
    };
    let dm = Mutex::new(String::new());
    let ok = b.suite.run("connection", &[], async {
        *dm.lock().unwrap() = first.await?;
        Ok(())
    });
    let ok = ok.await;
    b.dm = dm.into_inner().unwrap();
    let s = &b.suite;
    let hand = b.site.by_hand;
    if ok && hand && !s.live() {
        // The rest is the business of `contract::slack`.
        s.run("answer", &[], b.answer()).await;
        s.run("approval", &[], b.approval()).await;
        s.run("approval in a channel", &[], b.channel()).await;
        s.run("cleanup", &[], b.cleanup()).await;
        b.srv.state.shutdown.cancel();
        return b.suite;
    }
    if ok {
        let by = |all: &'static [&'static str]| if hand { &[] } else { all };
        s.run("delivery", &[], b.delivery()).await;
        s.run("answer", by(MESSAGE), b.answer()).await;
        s.run("files", MESSAGE, b.files()).await;
        s.run("approval", by(BOTH), b.approval()).await;
        s.run("refusal", BOTH, b.refusal()).await;
        s.run("approval in a channel", by(BOTH), b.channel()).await;
        s.run("repeated event", MESSAGE, b.repeated()).await;
        s.run("late events, out of order", MESSAGE, b.order()).await;
        s.run("connection cut", MESSAGE, b.reconnect()).await;
        s.run("rate limit", MESSAGE, b.limit()).await;
        let f = Fault::Status(503, None);
        s.run(
            "service error",
            MESSAGE,
            b.fails_once("broken", "Broken", f, 0),
        )
        .await;
        s.run(
            "answer of Slack lost",
            MESSAGE,
            b.fails_once("lost", "Lost", Fault::AnswerLost, 1),
        )
        .await;
        let f = Fault::Refused("missing_scope");
        s.run(
            "right removed",
            MESSAGE,
            b.fails_once("right", "Right", f, 0),
        )
        .await;
        s.run("wrong token, then the good one", &[], b.bad_token())
            .await;
    }
    b.suite.run("cleanup", &[], b.cleanup()).await;
    if ok && (!b.suite.live() || asked("NEO_LIVE_SLACK_REVOKE")) {
        b.suite.run("token revoked", MESSAGE, b.revoked()).await;
    } else {
        b.suite.skip(
            "token revoked",
            "NEO_LIVE_SLACK_REVOKE=1 is not set: the app has to be installed again after it",
        );
    }
    b.srv.state.shutdown.cancel();
    b.suite
}

pub async fn contract(by_hand: bool) {
    let d = double::Double::start().await;
    let site = Site {
        api: d.api(),
        team: double::TEAM.into(),
        person: double::PERSON.into(),
        channel: double::CHANNEL.into(),
        app_token: double::APP_TOKEN.into(),
        bot_token: double::BOT_TOKEN.into(),
        by_hand,
        double: Some(d),
    };
    let name = if by_hand { "slack by hand" } else { "slack" };
    run(Suite::new(name, "contract"), site).await.finish();
}

pub async fn live() {
    let mut suite = Suite::new("slack", "live");
    suite.pause = Duration::from_secs(1);
    let needed = [
        "NEO_LIVE_SLACK_TEAM",
        "NEO_LIVE_SLACK_PERSON",
        "NEO_LIVE_SLACK_CHANNEL",
        "NEO_LIVE_SLACK_APP_TOKEN",
        "NEO_LIVE_SLACK_BOT_TOKEN",
    ];
    let Some(s) = settings(&suite, &needed) else {
        return;
    };
    let get = |i: usize| s[needed[i]].trim().to_owned();
    let site = Site {
        api: API.into(),
        team: get(0),
        person: get(1),
        channel: get(2),
        app_token: get(3),
        bot_token: get(4),
        by_hand: asked("NEO_LIVE_SLACK_BY_HAND"),
        double: None,
    };
    run(suite, site).await.finish();
}
