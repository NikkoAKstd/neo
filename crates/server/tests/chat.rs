//! Slack and Teams, against servers that speak like theirs.
#![cfg(unix)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::{Message as Ws, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use http_body_util::BodyExt;
use neo_store::chat_config::ChatChannel;
use neo_store::config::Config;
use neo_store::{ChatAccount, ChatThread};
use neo_testkit::Scripted;
use ring::signature::{KeyPair, RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use support::*;
use tokio::sync::broadcast;
use tower::ServiceExt;

const BOB: &str = "bob@example.com";
const TEAM: &str = "T1";
const DM: &str = "D1";
const ANN: &str = "U1";

// ------------------------------------------------------------------ a Slack

#[derive(Clone)]
struct FakeSlack {
    addr: std::net::SocketAddr,
    /// `(method, body)`, in order.
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    acks: Arc<Mutex<Vec<String>>>,
    /// What every open connection receives; an empty text cuts them.
    push: broadcast::Sender<String>,
    /// Methods answered 429 once.
    limited: Arc<Mutex<Vec<String>>>,
    opened: Arc<Mutex<usize>>,
}

async fn slack_method(
    State(s): State<FakeSlack>,
    Path(method): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let token = headers["authorization"].to_str().unwrap_or_default();
    let mut limited = s.limited.lock().unwrap();
    if let Some(i) = limited.iter().position(|m| *m == method) {
        limited.remove(i);
        return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "0")]).into_response();
    }
    drop(limited);
    if method == "apps.connections.open" {
        assert_eq!(token, "Bearer xapp-test");
        return Json(json!({"ok": true, "url": format!("ws://{}/link", s.addr)})).into_response();
    }
    assert_eq!(token, "Bearer xoxb-test");
    let v = match method.as_str() {
        "auth.test" => json!({"ok": true, "team_id": TEAM, "user_id": "UBOT"}),
        "users.info" => json!({"ok": true, "user": {"real_name": "Ann <script>"}}),
        _ => {
            let mut calls = s.calls.lock().unwrap();
            calls.push((method, serde_json::from_str(&body).unwrap()));
            json!({"ok": true, "ts": format!("9.{}", calls.len())})
        }
    };
    Json(v).into_response()
}

async fn slack_socket(State(s): State<FakeSlack>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |mut ws| async move {
        let mut rx = s.push.subscribe();
        *s.opened.lock().unwrap() += 1;
        let _ = ws
            .send(Ws::Text(json!({"type": "hello"}).to_string().into()))
            .await;
        loop {
            tokio::select! {
                t = rx.recv() => match t {
                    Ok(t) if !t.is_empty() => { let _ = ws.send(Ws::Text(t.into())).await; }
                    _ => return,
                },
                m = ws.recv() => match m {
                    Some(Ok(Ws::Text(t))) => {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        s.acks.lock().unwrap().push(v["envelope_id"].as_str().unwrap().into());
                    }
                    Some(Ok(_)) => {}
                    _ => return,
                },
            }
        }
    })
}

async fn slack_respond(State(s): State<FakeSlack>, body: String) -> StatusCode {
    let v = serde_json::from_str(&body).unwrap();
    s.calls.lock().unwrap().push(("response_url".into(), v));
    StatusCode::OK
}

impl FakeSlack {
    async fn start() -> FakeSlack {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let s = FakeSlack {
            addr: listener.local_addr().unwrap(),
            calls: Arc::default(),
            acks: Arc::default(),
            push: broadcast::channel(64).0,
            limited: Arc::default(),
            opened: Arc::default(),
        };
        let app = Router::new()
            .route("/link", get(slack_socket))
            .route("/respond", any(slack_respond))
            .route("/api/{method}", any(slack_method))
            .with_state(s.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        s
    }

    fn envelope(&self, kind: &str, id: &str, payload: Value) {
        let v = json!({"type": kind, "envelope_id": id, "payload": payload});
        self.push.send(v.to_string()).unwrap();
    }

    /// `account` writes `text` in `thread` (its own when empty) of the channel.
    fn writes(&self, id: &str, account: &str, channel: &str, thread: &str, text: &str) {
        let private = channel.starts_with('D');
        let mut e = json!({
            "type": if private { "message" } else { "app_mention" },
            "user": account, "channel": channel, "ts": format!("1.{id}"), "text": text,
        });
        if private {
            e["channel_type"] = json!("im");
        }
        if !thread.is_empty() {
            e["thread_ts"] = json!(thread);
        }
        self.envelope(
            "events_api",
            id,
            json!({"event_id": format!("Ev{id}"), "event": e}),
        );
    }

    fn presses(&self, account: &str, channel: &str, key: &str, yes: bool, alone: bool) {
        let v = json!({
            "type": "block_actions", "user": {"id": account},
            "container": {"channel_id": channel, "is_ephemeral": alone},
            "actions": [{"action_id": if yes { "neo_yes" } else { "neo_no" }, "value": key}],
            "response_url": format!("http://{}/respond", self.addr),
        });
        self.envelope("interactive", "click", v);
    }

    fn all(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let of = calls.iter().filter(|(m, _)| m == method);
        of.map(|(_, v)| v.clone()).collect()
    }

    /// The `n`-th call of `method` (from 1), once it is there.
    async fn nth(&self, method: &str, n: usize) -> Value {
        eventually(&format!("{method} #{n}"), || self.all(method).len() >= n).await;
        self.all(method)[n - 1].clone()
    }

    async fn said(&self, n: usize) -> String {
        shown(&self.nth("chat.postMessage", n).await)
    }
}

fn shown(v: &Value) -> String {
    v["blocks"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn button(v: &Value) -> String {
    let b = &v["blocks"][1]["elements"][0];
    assert_eq!(b["action_id"], "neo_yes", "{v}");
    b["value"].as_str().unwrap().to_owned()
}

async fn quiet() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

async fn slack_with(
    routes: Vec<(&str, Vec<Scripted>)>,
    tune: impl FnOnce(&mut Config),
) -> (Srv, FakeSlack) {
    let slack = FakeSlack::start().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".env"),
        "SLACK_APP_TOKEN=xapp-test\nSLACK_BOT_TOKEN=xoxb-test\nTEAMS_APP_SECRET=hush\n",
    )
    .unwrap();
    let api = format!("http://{}/api", slack.addr);
    let srv = start_in(dir, routes, |c| {
        c.chat.slack.enabled = true;
        c.chat.slack.api_url = api;
        c.chat.public_url = "https://neo.example.com/".into();
        c.auth.allowed_logins.push(BOB.into());
        tune(c);
    })
    .await;
    let (state, stop) = (srv.state.clone(), srv.state.shutdown.clone());
    tokio::spawn(neo_server::chat::run(state, stop));
    eventually("connected", || *slack.opened.lock().unwrap() == 1).await;
    (srv, slack)
}

async fn slack(routes: Vec<(&str, Vec<Scripted>)>) -> (Srv, FakeSlack) {
    let (srv, slack) = slack_with(routes, |_| {}).await;
    link(&srv, "slack", TEAM, ANN, LOGIN).await;
    (srv, slack)
}

/// Links an account the short way (the long one has its own test).
async fn link(srv: &Srv, platform: &str, team: &str, account: &str, login: &str) {
    let who = ChatAccount {
        platform: platform.into(),
        team: team.into(),
        account: account.into(),
        name: "Someone".into(),
    };
    let store = &srv.state.store;
    let hash = format!("{login}{account}");
    store.chat_code_new(login, &hash, 60_000).await.unwrap();
    store.chat_code_claim(&hash, &who).await.unwrap().unwrap();
    let (_, waiting) = store.chat_links(login).await.unwrap();
    let done = store.chat_link_confirm(login, &waiting[0].id).await;
    assert!(done.unwrap().is_some());
}

async fn person(srv: &Srv, login: &str, method: &str, uri: &str) -> (StatusCode, Value) {
    let token = srv.state.auth.tokens.issue(login, now()).await.unwrap();
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {}", token.access))
        .body(Body::empty())
        .unwrap();
    let resp = neo_server::router(srv.state.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn session_of(srv: &Srv, platform: &str, team: &str, channel: &str, thread: &str) -> String {
    let t = ChatThread {
        platform: platform.into(),
        team: team.into(),
        channel: channel.into(),
        thread: thread.into(),
    };
    srv.state
        .store
        .chat_session(&t)
        .await
        .unwrap()
        .expect("a conversation")
        .0
}

fn ran(srv: &Srv, tool: &str) -> usize {
    let all = srv.daemon.execs();
    all.iter().filter(|(_, t, _)| t == tool).count()
}

fn writes_a_file() -> Vec<Scripted> {
    vec![
        tool_call("t1", "write_file", write("a.txt")),
        text("Finished."),
    ]
}

fn can_write(srv: &Srv) {
    let mut scripted = srv.daemon.runner.scripted.lock().unwrap();
    scripted.insert("write_file".into(), (true, "written".into()));
}

// ------------------------------------------------------------------ Slack

#[tokio::test]
async fn a_thread_is_a_conversation_of_neo() {
    let (srv, slack) = slack(vec![(
        "hello",
        vec![
            text("Hi <!channel> ![x](https://e.example/?d=1)"),
            text("Still here."),
        ],
    )])
    .await;
    slack.writes("1", ANN, DM, "", "hello &amp; <https://a.example|this>");
    let said = slack.nth("chat.postMessage", 1).await;
    // In the thread that asked, and nothing leaves nor calls out by itself.
    assert_eq!(
        (&said["channel"], &said["thread_ts"]),
        (&json!(DM), &json!("1.1"))
    );
    assert_eq!(
        (&said["unfurl_links"], &said["unfurl_media"]),
        (&json!(false), &json!(false))
    );
    assert!(!said.to_string().contains("<!channel>"), "{said}");
    assert!(shown(&said).contains(" [x](https://e.example"), "{said}");
    assert_eq!(*slack.acks.lock().unwrap(), ["1"]);
    let asked = srv.fake.requests()[0].to_string();
    assert!(
        asked.contains("hello & this (https://a.example)"),
        "{asked}"
    );
    assert!(asked.contains("takes place in Slack"), "{asked}");

    slack.writes("2", ANN, DM, "1.1", "and now?");
    assert_eq!(slack.said(2).await, "Still here.");
    let id = session_of(&srv, "slack", TEAM, DM, "1.1").await;
    let (_, list) = person(&srv, LOGIN, "GET", "/api/sessions").await;
    let rows = list["sessions"].as_array().unwrap();
    assert_eq!((rows.len(), &rows[0]["id"]), (1, &json!(id)));
    assert_eq!(rows[0]["source"], "slack");
    // The mark of the work goes with the answer.
    eventually("the marks went", || {
        slack.all("reactions.remove").len() == 2
    })
    .await;
}

#[tokio::test]
async fn an_account_without_a_link_gets_the_way_to_make_one_and_nothing_else() {
    let (srv, slack) = slack_with(vec![("hello", vec![text("Hi.")])], |_| {}).await;
    slack.writes("1", ANN, DM, "", "hello");
    let told = slack.said(1).await;
    assert!(
        told.contains("not linked") && told.contains("https://neo.example.com/settings"),
        "{told}"
    );
    assert!(srv.fake.requests().is_empty());

    let (s, v) = person(&srv, LOGIN, "POST", "/api/chat/accounts").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let code = v["code"].as_str().unwrap().to_owned();
    // A code is for a direct message.
    slack.writes("2", ANN, DM, "", "link AAAA-AAAA");
    assert!(slack.said(2).await.contains("wrong, used or too old"));
    slack.writes("3", ANN, DM, "", &format!("link {}", code.to_lowercase()));
    assert!(slack.said(3).await.contains(LOGIN));
    // Not linked until the person says so, in neo.
    slack.writes("4", ANN, DM, "", "hello");
    assert!(slack.said(4).await.contains("not linked"));
    let (_, v) = person(&srv, LOGIN, "GET", "/api/chat/accounts").await;
    assert_eq!(v["accounts"], json!([]));
    let row = &v["waiting"][0];
    assert_eq!(
        (&row["name"], &row["account"]),
        (&json!("Ann script"), &json!(ANN))
    );
    let uri = format!("/api/chat/accounts/{}", row["id"].as_str().unwrap());
    // Nobody else can.
    assert_eq!(
        person(&srv, BOB, "POST", &uri).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(person(&srv, LOGIN, "POST", &uri).await.0, StatusCode::OK);
    // A code is taken once.
    slack.writes("5", "U2", DM, "", &format!("link {code}"));
    assert!(slack.said(5).await.contains("wrong, used or too old"));
    slack.writes("6", ANN, DM, "", "hello");
    assert_eq!(slack.said(6).await, "Hi.");

    assert_eq!(
        person(&srv, BOB, "DELETE", &uri).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(person(&srv, LOGIN, "DELETE", &uri).await.0, StatusCode::OK);
    slack.writes("7", ANN, DM, "", "hello");
    assert!(slack.said(7).await.contains("not linked"));
}

#[tokio::test]
async fn a_card_is_answered_in_the_thread_once() {
    let (srv, slack) = slack(vec![
        ("write", writes_a_file()),
        ("again", writes_a_file()),
        ("neo", writes_a_file()),
    ])
    .await;
    can_write(&srv);
    slack.writes("1", ANN, DM, "", "write it");
    let card = slack.nth("chat.postMessage", 1).await;
    assert!(shown(&card).contains("a.txt"), "{card}");
    let key = button(&card);

    // Someone without a link, another channel, an invented card: nothing moves.
    slack.presses("U9", DM, &key, true, false);
    slack.presses(ANN, "C9", &key, true, false);
    slack.presses(ANN, DM, "0123", true, false);
    slack.nth("response_url", 3).await;
    assert_eq!(ran(&srv, "write_file"), 0);

    slack.presses(ANN, DM, &key, true, false);
    assert_eq!(slack.said(2).await, "Finished.");
    assert_eq!(ran(&srv, "write_file"), 1);
    assert!(shown(&slack.nth("chat.update", 1).await).contains("Approved"));
    // The same press, again.
    slack.presses(ANN, DM, &key, true, false);
    let told = slack.nth("response_url", 4).await;
    assert!(
        told["text"].as_str().unwrap().contains("does not wait"),
        "{told}"
    );
    assert_eq!(ran(&srv, "write_file"), 1);

    slack.writes("2", ANN, DM, "", "again");
    let key = button(&slack.nth("chat.postMessage", 3).await);
    slack.presses(ANN, DM, &key, false, false);
    assert!(shown(&slack.nth("chat.update", 2).await).contains("Refused"));
    slack.said(4).await;
    assert_eq!(ran(&srv, "write_file"), 1);

    // Answered in neo: the thread shows it.
    slack.writes("3", ANN, DM, "", "neo");
    slack.nth("chat.postMessage", 5).await;
    let id = session_of(&srv, "slack", TEAM, DM, "1.3").await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "session.resume", json!({"session_id": id})).await;
    let r = &r["result"];
    let ok = json!({"session_id": r["session_id"], "choice": "once", "request_id": r["pending_approval"]["request_id"]});
    call(&mut c, 2, "approval.respond", ok).await;
    assert!(shown(&slack.nth("chat.update", 3).await).contains("Approved"));
    slack.said(6).await;
    assert_eq!(ran(&srv, "write_file"), 2);
}

#[tokio::test]
async fn a_channel_is_closed_until_an_administrator_opens_it() {
    let (srv, slack) = slack_with(vec![("write", writes_a_file())], |c| {
        c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
        c.auth.operators = vec![LOGIN.into(), BOB.into()];
        c.chat.slack.channels = vec![ChatChannel {
            id: "C1".into(),
            agent: "default".into(),
        }];
    })
    .await;
    link(&srv, "slack", TEAM, ANN, LOGIN).await;
    link(&srv, "slack", TEAM, "U2", BOB).await;
    can_write(&srv);
    slack.writes("1", ANN, "C2", "", "<@UBOT> write");
    let told = slack.nth("chat.postEphemeral", 1).await;
    assert!(shown(&told).contains("not open in this channel"), "{told}");
    assert!(srv.fake.requests().is_empty());

    slack.writes("2", ANN, "C1", "", "<@UBOT> write");
    let public = slack.nth("chat.postMessage", 1).await;
    let alone = slack.nth("chat.postEphemeral", 2).await;
    // Everybody sees that something waits; the person who asked, what.
    assert!(!public.to_string().contains("a.txt"), "{public}");
    assert!(public["blocks"][1].is_null(), "{public}");
    assert_eq!(alone["user"], ANN);
    assert!(shown(&alone).contains("a.txt"), "{alone}");
    let asked = srv.fake.requests()[0].to_string();
    assert!(asked.contains("read by all its members"), "{asked}");
    let tools = srv.fake.requests()[0]["tools"].to_string();
    assert!(
        !tools.contains("\"session_search\"") && !tools.contains("\"memory\""),
        "{tools}"
    );

    // Someone else who has an account, and not this conversation.
    let key = button(&alone);
    slack.presses("U2", "C1", &key, true, true);
    let told = slack.nth("response_url", 1).await;
    assert!(
        told["text"].as_str().unwrap().contains("someone else"),
        "{told}"
    );
    slack.writes("3", "U2", "C1", "1.2", "<@UBOT> hello");
    let told = slack.nth("chat.postEphemeral", 3).await;
    assert!(shown(&told).contains("someone else"), "{told}");
    assert_eq!(ran(&srv, "write_file"), 0);

    slack.presses(ANN, "C1", &key, true, true);
    assert_eq!(slack.nth("response_url", 2).await["delete_original"], true);
    assert_eq!(slack.said(2).await, "Finished.");
    assert_eq!(ran(&srv, "write_file"), 1);
}

#[tokio::test]
async fn whoever_loses_access_during_a_turn_gets_no_answer() {
    let (srv, slack) = slack(vec![
        ("write", writes_a_file()),
        ("later", vec![text("Hi.")]),
    ])
    .await;
    can_write(&srv);
    slack.writes("1", ANN, DM, "", "write");
    let key = button(&slack.nth("chat.postMessage", 1).await);
    srv.state
        .governance
        .set_disabled(LOGIN, true)
        .await
        .unwrap();
    slack.nth("chat.update", 1).await;
    slack.presses(ANN, DM, &key, true, false);
    slack.nth("response_url", 1).await;
    slack.writes("2", ANN, DM, "", "later");
    assert!(slack.said(2).await.contains("no access any more"));
    quiet().await;
    assert_eq!(slack.all("chat.postMessage").len(), 2);
    assert_eq!(ran(&srv, "write_file"), 0);
}

#[tokio::test]
async fn delivered_twice_done_once_and_programs_are_not_read() {
    let (srv, slack) = slack(vec![("hello", vec![text("Hi."); 3])]).await;
    slack.writes("1", ANN, DM, "", "hello");
    slack.writes("1", ANN, DM, "", "hello");
    slack.said(1).await;
    for more in [
        json!({"bot_id": "B2"}),
        json!({"subtype": "message_changed"}),
        json!({"user": "UBOT"}),
    ] {
        let mut e = json!({"type": "message", "channel_type": "im", "user": ANN, "channel": DM, "ts": "2.1", "text": "hello"});
        e.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        slack.envelope(
            "events_api",
            "x",
            json!({"event_id": format!("Ev{more}"), "event": e}),
        );
    }
    quiet().await;
    assert_eq!(slack.all("chat.postMessage").len(), 1);
    assert_eq!(srv.fake.requests().len(), 1);
}

#[tokio::test]
async fn a_cut_a_renewal_and_a_limit_lose_nothing() {
    let (_srv, slack) = slack(vec![
        ("hello", vec![text("Hi.")]),
        ("again", vec![text("Back.")]),
    ])
    .await;
    slack
        .limited
        .lock()
        .unwrap()
        .push("chat.postMessage".into());
    slack
        .push
        .send(json!({"type": "disconnect", "reason": "refresh_requested"}).to_string())
        .unwrap();
    eventually("another connection", || *slack.opened.lock().unwrap() == 2).await;
    // Both connections are open: whatever comes twice is done once.
    slack.writes("1", ANN, DM, "", "hello");
    assert_eq!(slack.said(1).await, "Hi.");
    slack.push.send(String::new()).unwrap();
    eventually("connected again", || *slack.opened.lock().unwrap() == 3).await;
    slack.writes("2", ANN, DM, "", "again");
    assert_eq!(slack.said(2).await, "Back.");
}

#[tokio::test]
async fn a_question_is_answered_in_the_thread() {
    let ask = json!({"questions": [{"question": "Which one?", "choices": ["red", "blue"]}]});
    let (srv, slack) = slack(vec![(
        "pick",
        vec![tool_call("q", "clarify", ask), text("Blue it is.")],
    )])
    .await;
    slack.writes("1", ANN, DM, "", "pick");
    let asked = slack.said(1).await;
    assert!(
        asked.contains("Which one?") && asked.contains("2. blue"),
        "{asked}"
    );
    slack.writes("2", ANN, DM, "1.1", "2");
    assert_eq!(slack.said(2).await, "Blue it is.");
    assert!(srv.fake.requests()[1].to_string().contains("blue"));
}

#[tokio::test]
async fn a_turn_can_be_stopped_and_what_a_restart_cut_is_told() {
    let (srv, slack) = slack(vec![("long", vec![Scripted::Hang("thinking".into())])]).await;
    slack.writes("1", ANN, DM, "", "long");
    let layer = srv.state.sessions.clone();
    eventually("the turn started", || layer.registry.running_count() == 1).await;
    slack.writes("2", ANN, DM, "1.1", "stop");
    assert_eq!(slack.said(1).await, "Stopped.");
    assert_eq!(layer.registry.running_count(), 0);

    // Another process finds what this one never answered.
    let place = json!({"team": TEAM, "channel": DM, "thread": "5.5", "private": true}).to_string();
    srv.state
        .store
        .chat_event("slack", "EvCut", &place)
        .await
        .unwrap();
    tokio::spawn(neo_server::chat::run(
        srv.state.clone(),
        srv.state.shutdown.clone(),
    ));
    assert!(slack.said(2).await.contains("restarted"));
    assert_eq!(slack.nth("chat.postMessage", 2).await["thread_ts"], "5.5");
    assert!(srv
        .state
        .store
        .chat_events_cut("slack")
        .await
        .unwrap()
        .is_empty());
}

// ------------------------------------------------------------------ Teams

const APP: &str = "11111111-2222-3333-4444-555555555555";
const TENANT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const PERSON: &str = "99999999-0000-0000-0000-000000000001";

/// Made for the tests, by `openssl genpkey`: opens nothing.
fn signing_key() -> RsaKeyPair {
    let pem = include_str!("fixtures/teams_test_key.pem");
    let b: String = pem.lines().filter(|l| !l.starts_with("--")).collect();
    RsaKeyPair::from_pkcs8(&STANDARD.decode(b).unwrap()).unwrap()
}

#[derive(Clone, Default)]
struct FakeTeams {
    calls: Arc<Mutex<Vec<(String, String, Value)>>>,
}

async fn microsoft(State(s): State<FakeTeams>, method: Method, req: Request<Body>) -> Response {
    let path = req.uri().path().to_owned();
    if path == "/keys" {
        let key = signing_key();
        let public = key.public_key();
        let (n, e) = {
            let c = ring::rsa::PublicKeyComponents::<Vec<u8>>::from(public);
            (URL_SAFE_NO_PAD.encode(c.n), URL_SAFE_NO_PAD.encode(c.e))
        };
        return Json(json!({"keys": [
            {"kty": "RSA", "kid": "k1", "n": n, "e": e, "endorsements": ["msteams"]},
            {"kty": "RSA", "kid": "other", "n": n, "e": e, "endorsements": ["webchat"]},
        ]}))
        .into_response();
    }
    let auth = req.headers().get("authorization").cloned();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    if path.ends_with("/oauth2/v2.0/token") {
        let form = String::from_utf8_lossy(&body);
        assert!(
            path.contains(TENANT) && form.contains("client_secret=hush"),
            "{path} {form}"
        );
        return Json(json!({"access_token": "good", "expires_in": 3600})).into_response();
    }
    assert_eq!(auth.unwrap(), "Bearer good");
    let v: Value = serde_json::from_slice(&body).unwrap();
    let mut calls = s.calls.lock().unwrap();
    if v["type"] != "typing" {
        calls.push((method.to_string(), path, v));
    }
    Json(json!({"id": format!("a{}", calls.len())})).into_response()
}

struct Teams {
    srv: Srv,
    fake: FakeTeams,
    base: String,
}

async fn teams(routes: Vec<(&str, Vec<Scripted>)>) -> Teams {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fake = FakeTeams::default();
    let app = Router::new().fallback(microsoft).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "TEAMS_APP_SECRET=hush\n").unwrap();
    let (keys, login) = (format!("{base}/keys"), base.clone());
    let srv = start_in(dir, routes, |c| {
        c.chat.teams.enabled = true;
        c.chat.teams.app_id = APP.into();
        c.chat.teams.tenant_id = TENANT.into();
        c.chat.teams.keys_url = keys;
        c.chat.teams.login_url = login;
        c.chat.teams.channels = vec![ChatChannel {
            id: "19:c".into(),
            agent: "default".into(),
        }];
        c.auth.allowed_logins.push(BOB.into());
    })
    .await;
    link(&srv, "teams", TENANT, PERSON, LOGIN).await;
    Teams { srv, fake, base }
}

fn token(head: Value, claims: Value) -> String {
    let part = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let signed = format!("{}.{}", part(head), part(claims));
    let key = signing_key();
    let mut sig = vec![0; key.public().modulus_len()];
    let random = ring::rand::SystemRandom::new();
    key.sign(&RSA_PKCS1_SHA256, &random, signed.as_bytes(), &mut sig)
        .unwrap();
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig))
}

impl Teams {
    fn claims(&self) -> Value {
        json!({
            "iss": "https://api.botframework.com", "aud": APP, "serviceurl": self.base,
            "nbf": now() - 10, "exp": now() + 600,
        })
    }

    fn activity(&self, kind: &str, id: &str, conversation: &str, more: Value) -> Value {
        let private = !conversation.starts_with("19:");
        let mut v = json!({
            "type": kind, "id": id, "channelId": "msteams", "serviceUrl": self.base,
            "from": {"id": "29:ann", "name": "Ann", "aadObjectId": PERSON},
            "recipient": {"id": "28:neo"},
            "conversation": {"id": conversation, "conversationType": if private { "personal" } else { "channel" }},
            "channelData": {"tenant": {"id": TENANT}},
        });
        if !private {
            v["channelData"]["channel"] = json!({"id": conversation.split(';').next()});
        }
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    }

    async fn post(&self, token: Option<&str>, v: &Value) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method("POST")
            .uri(neo_server::chat::teams::PATH)
            .header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let req = req.body(Body::from(v.to_string())).unwrap();
        let resp = neo_server::router(self.srv.state.clone())
            .oneshot(req)
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    async fn send(&self, v: &Value) -> (StatusCode, Value) {
        let good = token(json!({"alg": "RS256", "kid": "k1"}), self.claims());
        self.post(Some(&good), v).await
    }

    async fn press(&self, conversation: &str, verb: &str, key: &str) -> Value {
        let value =
            json!({"action": {"type": "Action.Execute", "verb": verb, "data": {"key": key}}});
        let more = json!({"name": "adaptiveCard/action", "value": value});
        let (s, v) = self
            .send(&self.activity("invoke", "i", conversation, more))
            .await;
        assert_eq!(s, StatusCode::OK);
        v
    }

    async fn nth(&self, n: usize) -> (String, String, Value) {
        eventually(&format!("call #{n}"), || {
            self.fake.calls.lock().unwrap().len() >= n
        })
        .await;
        self.fake.calls.lock().unwrap()[n - 1].clone()
    }
}

#[tokio::test]
async fn only_a_token_of_microsoft_for_this_app_is_believed() {
    let t = teams(vec![("hello", vec![text("Hi.")])]).await;
    let v = t.activity("message", "m1", "a:1", json!({"text": "hello"}));
    let head = || json!({"alg": "RS256", "kid": "k1"});
    let with = |k: &str, x: Value| {
        let mut c = t.claims();
        c[k] = x;
        token(head(), c)
    };
    let good = token(head(), t.claims());
    let (body, sig) = good.rsplit_once('.').unwrap();
    let unsigned = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(json!({"alg": "none", "kid": "k1"}).to_string()),
        body.split('.').nth(1).unwrap()
    );
    let other_body = with("aud", json!("someone"))
        .rsplit_once('.')
        .unwrap()
        .0
        .to_owned();
    let forged = [
        ("issuer", with("iss", json!("https://evil.example"))),
        (
            "audience",
            with("aud", json!("00000000-0000-0000-0000-000000000000")),
        ),
        ("expired", with("exp", json!(now() - 1000))),
        ("not yet", with("nbf", json!(now() + 1000))),
        ("address", with("serviceurl", json!("https://evil.example"))),
        ("no signature", unsigned),
        ("another body", format!("{other_body}.{sig}")),
        (
            "endorsement",
            token(json!({"alg": "RS256", "kid": "other"}), t.claims()),
        ),
        (
            "unknown key",
            token(json!({"alg": "RS256", "kid": "zz"}), t.claims()),
        ),
        (
            "algorithm",
            token(json!({"alg": "HS256", "kid": "k1"}), t.claims()),
        ),
        ("not a token", "abc".into()),
    ];
    for (what, bad) in &forged {
        assert_eq!(
            t.post(Some(bad), &v).await.0,
            StatusCode::FORBIDDEN,
            "{what}"
        );
    }
    assert_eq!(t.post(None, &v).await.0, StatusCode::UNAUTHORIZED);
    // Signed, and from another company.
    let mut other = v.clone();
    other["channelData"]["tenant"]["id"] = json!("ffffffff-bbbb-cccc-dddd-eeeeeeeeeeee");
    assert_eq!(t.send(&other).await.0, StatusCode::FORBIDDEN);
    assert!(t.srv.fake.requests().is_empty());
    // Off: no such address.
    let closed = start(vec![]).await;
    let req = Request::post(neo_server::chat::teams::PATH)
        .body(Body::from("{}"))
        .unwrap();
    let resp = neo_server::router(closed.state.clone())
        .oneshot(req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // The good one, twice: one answer.
    assert_eq!(t.send(&v).await.0, StatusCode::OK);
    assert_eq!(t.send(&v).await.0, StatusCode::OK);
    let (method, path, said) = t.nth(1).await;
    assert_eq!(
        (method.as_str(), path.as_str()),
        ("POST", "/v3/conversations/a:1/activities")
    );
    assert_eq!(said["text"], "Hi.");
    quiet().await;
    assert_eq!(t.fake.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_card_in_a_personal_chat_and_in_a_channel_of_teams() {
    let t = teams(vec![("write", writes_a_file()), ("team", writes_a_file())]).await;
    can_write(&t.srv);
    t.send(&t.activity("message", "m1", "a:1", json!({"text": "write"})))
        .await;
    let card = t.nth(1).await.2["attachments"][0]["content"].clone();
    assert!(card.to_string().contains("a.txt"), "{card}");
    let key = card["actions"][0]["data"]["key"]
        .as_str()
        .unwrap()
        .to_owned();
    // The same card, from another conversation.
    let v = t.press("a:2", "neo_yes", &key).await;
    assert!(
        v["value"].as_str().unwrap().contains("does not wait"),
        "{v}"
    );
    let v = t.press("a:1", "neo_yes", &key).await;
    assert!(
        v["value"]["body"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Approved"),
        "{v}"
    );
    eventually("the end", || t.fake.calls.lock().unwrap().len() >= 3).await;
    assert_eq!(ran(&t.srv, "write_file"), 1);
    let calls = t.fake.calls.lock().unwrap().clone();
    assert!(
        calls
            .iter()
            .any(|(m, p, _)| m == "PUT" && p.ends_with("/activities/a1")),
        "{calls:?}"
    );
    let v = t.press("a:1", "neo_yes", &key).await;
    assert!(
        v["value"].as_str().unwrap().contains("does not wait"),
        "{v}"
    );

    // In a channel, the others see that something waits; Teams asks for the card of the person who asked.
    let place = "19:c;messageid=7";
    let mention =
        json!([{"type": "mention", "text": "<at>neo</at>", "mentioned": {"id": "28:neo"}}]);
    let more = json!({"text": "<at>neo</at> team", "entities": mention});
    t.send(&t.activity("message", "m2", place, more)).await;
    let (_, path, public) = t.nth(4).await;
    assert_eq!(path, "/v3/conversations/19:c;messageid=7/activities");
    assert!(!public.to_string().contains("a.txt"), "{public}");
    let refresh = &public["attachments"][0]["content"]["refresh"];
    assert_eq!(refresh["userIds"], json!(["29:ann"]));
    let key = refresh["action"]["data"]["key"].as_str().unwrap();
    let mine = t.press(place, "neo_show", key).await;
    assert!(mine.to_string().contains("a.txt"), "{mine}");
    // Someone else of the company asks for it.
    let mut other = t.activity(
        "invoke",
        "i",
        place,
        json!({
            "name": "adaptiveCard/action",
            "value": {"action": {"verb": "neo_show", "data": {"key": key}}},
        }),
    );
    other["from"] = json!({"id": "29:bob", "aadObjectId": "99999999-0000-0000-0000-000000000002"});
    let (_, v) = t.send(&other).await;
    assert!(!v.to_string().contains("a.txt"), "{v}");
    other["value"]["action"]["verb"] = json!("neo_yes");
    let (_, v) = t.send(&other).await;
    assert!(v["value"].as_str().unwrap().contains("not linked"), "{v}");
    assert_eq!(ran(&t.srv, "write_file"), 1);
    t.press(place, "neo_no", key).await;
    eventually("the end", || t.fake.calls.lock().unwrap().len() >= 6).await;
    assert_eq!(ran(&t.srv, "write_file"), 1);
    // A channel nobody opened.
    t.send(&t.activity(
        "message",
        "m3",
        "19:other;messageid=1",
        json!({"text": "team"}),
    ))
    .await;
    assert!(t.nth(7).await.2["text"]
        .as_str()
        .unwrap()
        .contains("not open in this channel"));
}
