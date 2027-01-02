//! Slack and Teams, against servers that speak like theirs.
#![cfg(unix)]

#[path = "support/microsoft.rs"]
mod microsoft;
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
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use http_body_util::BodyExt;
use microsoft::{public_key, token};
use neo_store::chat_config::ChatChannel;
use neo_store::config::Config;
use neo_store::ChatThread;
use neo_testkit::Scripted;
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
    /// What the workspace gave the bot.
    rights: Arc<Mutex<String>>,
    /// The files asked for, and the bytes received.
    asked: Arc<Mutex<Vec<String>>>,
    received: Arc<Mutex<Vec<Vec<u8>>>>,
}

/// A file of a message, by its name.
fn content(name: &str) -> Vec<u8> {
    match name {
        "photo.png" => b"\x89PNG\r\n\x1a\nrest".to_vec(),
        "fake.png" => b"<html>".to_vec(),
        "endless.txt" => vec![b'a'; 11 * 1024 * 1024],
        _ => b"%PDF-1.4 the total is 42".to_vec(),
    }
}

async fn slack_file(
    State(s): State<FakeSlack>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    assert_eq!(headers["authorization"], "Bearer xoxb-test");
    s.asked.lock().unwrap().push(name.clone());
    if name == "page.pdf" {
        return axum::response::Html("Sign in to Slack").into_response();
    }
    content(&name).into_response()
}

async fn slack_upload(
    State(s): State<FakeSlack>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> &'static str {
    // The address is enough: the token stays with neo.
    assert!(headers.get("authorization").is_none());
    s.received.lock().unwrap().push(body.to_vec());
    "OK"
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
        if token != "Bearer xapp-test" {
            return Json(json!({"ok": false, "error": "missing_scope"})).into_response();
        }
        return Json(json!({"ok": true, "url": format!("ws://{}/link", s.addr)})).into_response();
    }
    if method == "auth.test" && token != "Bearer xoxb-test" {
        return Json(json!({"ok": false, "error": "invalid_auth"})).into_response();
    }
    assert_eq!(token, "Bearer xoxb-test");
    let v = match method.as_str() {
        "auth.test" => json!({"ok": true, "team_id": TEAM, "team": "Acme", "user_id": "UBOT"}),
        "users.info" => json!({"ok": true, "user": {"real_name": "Ann <script>"}}),
        // A form, as the real one takes no JSON. A channel of the list Slack knows nothing about keeps its id.
        "conversations.info" if body == "channel=C1" => {
            json!({"ok": true, "channel": {"name": "general"}})
        }
        "conversations.info" if body == "channel=C3" => {
            json!({"ok": true, "channel": {"name": "private-club", "is_member": false}})
        }
        "conversations.info" => json!({"ok": false, "error": "missing_scope"}),
        // The steps of an upload take a form.
        "files.getUploadURLExternal" | "files.completeUploadExternal" => {
            let form: std::collections::BTreeMap<String, String> =
                url::form_urlencoded::parse(body.as_bytes())
                    .into_owned()
                    .collect();
            s.calls.lock().unwrap().push((method, json!(form)));
            json!({"ok": true, "file_id": "F1", "upload_url": format!("http://{}/upload", s.addr)})
        }
        _ => {
            let mut calls = s.calls.lock().unwrap();
            calls.push((method, serde_json::from_str(&body).unwrap()));
            json!({"ok": true, "ts": format!("9.{}", calls.len())})
        }
    };
    let rights = s.rights.lock().unwrap().clone();
    ([("x-oauth-scopes", rights)], Json(v)).into_response()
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
            rights: Arc::new(Mutex::new("chat:write,files:read,files:write".into())),
            asked: Arc::default(),
            received: Arc::default(),
        };
        let app = Router::new()
            .route("/link", get(slack_socket))
            .route("/respond", any(slack_respond))
            .route("/files/{name}", get(slack_file))
            .route("/upload", axum::routing::post(slack_upload))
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
        self.sends(id, account, channel, thread, text, json!(null));
    }

    /// A file as Slack shows it in an event.
    fn file(&self, name: &str, mime: &str, size: usize) -> Value {
        json!({
            "id": "F0", "name": name, "mimetype": mime, "size": size, "mode": "hosted",
            "url_private_download": format!("http://{}/files/{name}", self.addr),
        })
    }

    /// The same as `writes`, with files.
    fn sends(
        &self,
        id: &str,
        account: &str,
        channel: &str,
        thread: &str,
        text: &str,
        files: Value,
    ) {
        let private = channel.starts_with('D');
        let mut e = json!({
            "type": if private { "message" } else { "app_mention" },
            "user": account, "channel": channel, "ts": format!("1.{id}"), "text": text,
        });
        if private {
            e["channel_type"] = json!("im");
        }
        if !files.is_null() {
            e["files"] = files;
            if private {
                e["subtype"] = json!("file_share");
            }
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
        told.contains("not linked")
            && told.contains("https://neo.example.com/settings/?tab=integrations"),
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

fn presents(title: &str, content: &str) -> Vec<Scripted> {
    let args = json!({"action": "create", "title": title, "kind": "markdown", "content": content});
    vec![tool_call("t1", "artifact", args), text("Here it is.")]
}

fn asked_of(srv: &Srv) -> String {
    let all = srv.fake.requests();
    user_messages(all.last().unwrap()).pop().unwrap()
}

#[tokio::test]
async fn the_files_of_a_message_reach_the_agent_and_the_others_are_told() {
    let (srv, slack) = slack(vec![(
        "the total",
        vec![text("42."), text("No file."), text("Again.")],
    )])
    .await;
    can_keep(&srv);
    // An address that is not Slack's: never called, with or without the token.
    let thief = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut elsewhere = slack.file("stolen.pdf", "application/pdf", 10);
    elsewhere["url_private_download"] = json!(format!("http://{}/x", thief.local_addr().unwrap()));
    let mut drive = slack.file("drive.pdf", "application/pdf", 10);
    drive["mode"] = json!("external");
    let files = json!([
        slack.file("a]b.pdf", "application/pdf", 24),
        slack.file("photo.png", "image/png", 12),
        slack.file("fake.png", "image/png", 6),
        slack.file("big.zip", "application/zip", 11 * 1024 * 1024),
        elsewhere,
        drive,
        slack.file("seventh.pdf", "application/pdf", 24),
    ]);
    slack.sends("1", ANN, DM, "", "what is the total?", files);
    let told = slack.said(1).await;
    for (name, why) in [
        ("fake.png", "this kind of image"),
        ("big.zip", "too large"),
        ("stolen.pdf", "does not give it"),
        ("drive.pdf", "does not give it"),
    ] {
        let line = told.lines().find(|l| l.contains(name)).unwrap_or_default();
        assert!(line.contains(why), "{name}: {told}");
    }
    assert!(told.contains("first 6 files"), "{told}");
    assert_eq!(slack.said(2).await, "42.");
    assert_eq!(
        *slack.asked.lock().unwrap(),
        ["a]b.pdf", "photo.png", "fake.png"]
    );
    let quick = Duration::from_millis(100);
    assert!(tokio::time::timeout(quick, thief.accept()).await.is_err());

    // The agent has the words, the files where it reads them, and knows what they are worth.
    let asked = asked_of(&srv);
    assert!(asked.starts_with("what is the total?"), "{asked}");
    assert!(
        asked.contains("[Attached file: a_b.pdf — @file:uploads/")
            && asked.contains("-a_b.pdf]")
            && asked.contains("[Attached image: photo.png — Examine it")
            && asked
                .contains("(Not received: fake.png, big.zip, stolen.pdf, drive.pdf, seventh.pdf)")
            && asked.contains(neo_core::taint::CHAT_FILES_MARK),
        "{asked}"
    );
    let kept = srv.daemon.execs();
    let kept: Vec<_> = kept.iter().filter(|(_, t, _)| t == "write_bytes").collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    // In the workspace of the agent, under a name of its own: nobody's file is replaced.
    let path = kept[0].2["path"].as_str().unwrap();
    assert!(
        path.starts_with("@workspace/uploads/") && path.ends_with("-a_b.pdf"),
        "{path}"
    );
    assert_ne!(path, "@workspace/uploads/a_b.pdf");
    let images = std::fs::read_dir(srv._dir.path().join("images")).unwrap();
    assert_eq!(images.count(), 1);

    // More bytes than Slack announced: cut, and the words are still answered.
    let files = json!([slack.file("endless.txt", "text/plain", 5)]);
    slack.sends("2", ANN, DM, "1.1", "and this one?", files);
    assert!(slack.said(3).await.contains("too large"));
    assert_eq!(slack.said(4).await, "No file.");
    // Files alone, none of them usable: said, and no turn.
    let before = srv.fake.requests().len();
    let files = json!([slack.file("fake.png", "image/png", 6)]);
    slack.sends("3", ANN, DM, "1.1", "", files);
    assert!(slack.said(5).await.contains("this kind of image"));
    quiet().await;
    assert_eq!(srv.fake.requests().len(), before);
    // One alone, usable.
    let files = json!([slack.file("photo.png", "image/png", 12)]);
    slack.sends("4", ANN, DM, "1.1", "", files);
    assert_eq!(slack.said(6).await, "Again.");
    assert!(asked_of(&srv).starts_with("Look at the attached image."));
}

#[tokio::test]
async fn a_file_is_only_downloaded_for_a_linked_account_that_calls_neo() {
    let (srv, slack) = slack(vec![("hello", vec![text("Hi.")])]).await;
    let files = || json!([slack.file("a.pdf", "application/pdf", 24)]);
    // Not linked; and a channel nobody opened.
    slack.sends("1", "U2", DM, "", "hello", files());
    assert!(slack.said(1).await.contains("not linked"));
    slack.sends("2", ANN, "C9", "", "hello", files());
    slack.nth("chat.postEphemeral", 1).await;
    quiet().await;
    assert!(slack.asked.lock().unwrap().is_empty());
    assert!(srv.fake.requests().is_empty());
}

#[tokio::test]
async fn a_workspace_without_the_new_rights_works_as_before_and_is_told() {
    let (srv, slack) = slack(vec![("hello", {
        let mut all = vec![text("Hi.")];
        all.extend(presents("The plan", "Step one"));
        all.push(text("Read."));
        all
    })])
    .await;
    can_keep(&srv);
    *slack.rights.lock().unwrap() = "chat:write,reactions:write".into();
    let files = || json!([slack.file("a.pdf", "application/pdf", 24)]);
    slack.sends("1", ANN, DM, "", "hello", files());
    let told = slack.said(1).await;
    assert!(
        told.contains("files:read") && told.contains("a.pdf"),
        "{told}"
    );
    assert_eq!(slack.said(2).await, "Hi.");
    slack.writes("2", ANN, DM, "1.1", "make a plan");
    assert_eq!(slack.said(3).await, "Here it is.");
    let told = slack.said(4).await;
    assert!(
        told.contains("files:write")
            && told.contains("the-plan.md")
            && told.contains("https://neo.example.com/?id="),
        "{told}"
    );
    assert!(slack.asked.lock().unwrap().is_empty());
    assert!(slack.received.lock().unwrap().is_empty());
    // Given meanwhile: known without a restart.
    *slack.rights.lock().unwrap() = "chat:write,files:read".into();
    slack.sends("3", ANN, DM, "1.1", "and now?", files());
    assert_eq!(slack.said(5).await, "Read.");
    assert_eq!(*slack.asked.lock().unwrap(), ["a.pdf"]);
    // Slack shows its sign-in page instead of the file: not taken for the file.
    let files = json!([slack.file("page.pdf", "application/pdf", 24)]);
    slack.sends("4", ANN, DM, "1.1", "", files);
    assert!(slack.said(6).await.contains("files:read"));
}

#[tokio::test]
async fn what_the_agent_presents_goes_to_a_private_chat_and_never_to_a_channel() {
    let (srv, slack) = slack_with(
        vec![
            ("private", {
                let mut all = presents("Le plan d'été", "Step one xoxb-test");
                all.push(text("Nothing new."));
                all
            }),
            ("public", presents("The plan", "Step one")),
        ],
        |c| {
            c.chat.slack.channels = vec![ChatChannel {
                id: "C1".into(),
                agent: "default".into(),
            }]
        },
    )
    .await;
    link(&srv, "slack", TEAM, ANN, LOGIN).await;
    slack.writes("1", ANN, DM, "", "private");
    assert_eq!(slack.said(1).await, "Here it is.");
    let there = slack.nth("files.completeUploadExternal", 1).await;
    assert_eq!(
        (&there["channel_id"], &there["thread_ts"]),
        (&json!(DM), &json!("1.1"))
    );
    assert!(there["files"].as_str().unwrap().contains("\"F1\""));
    let asked = slack.nth("files.getUploadURLExternal", 1).await;
    assert_eq!(asked["filename"], "le-plan-d-été.md");
    let bytes = slack.received.lock().unwrap()[0].clone();
    assert_eq!(asked["length"], bytes.len().to_string());
    // A secret does not leave in a file either.
    let sent = String::from_utf8(bytes).unwrap();
    assert!(
        sent.starts_with("Step one") && !sent.contains("xoxb-test"),
        "{sent}"
    );
    // The next answer does not bring it again.
    slack.writes("2", ANN, DM, "1.1", "and?");
    assert_eq!(slack.said(2).await, "Nothing new.");
    slack.writes("3", ANN, "C1", "", "public");
    assert_eq!(slack.said(3).await, "Here it is.");
    quiet().await;
    assert_eq!(slack.received.lock().unwrap().len(), 1);
    assert_eq!(slack.all("files.getUploadURLExternal").len(), 1);
}

// ------------------------------------------------------------------ Teams

const APP: &str = "11111111-2222-3333-4444-555555555555";
const TENANT: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const PERSON: &str = "99999999-0000-0000-0000-000000000001";

/// A file put in someone's OneDrive: its range, and the bytes.
type Put = (String, Vec<u8>);

#[derive(Clone, Default)]
struct FakeTeams {
    put: Arc<Mutex<Vec<Put>>>,
    calls: Arc<Mutex<Vec<(String, String, Value)>>>,
}

async fn microsoft(State(s): State<FakeTeams>, method: Method, req: Request<Body>) -> Response {
    let path = req.uri().path().to_owned();
    if path == "/keys" {
        return Json(
            json!({"keys": [public_key("k1", "msteams"), public_key("other", "webchat")]}),
        )
        .into_response();
    }
    let auth = req.headers().get("authorization").cloned();
    let range = req.headers().get("content-range");
    let range = range.map_or(String::new(), |r| r.to_str().unwrap().to_owned());
    let body = req.into_body().collect().await.unwrap().to_bytes();
    if path.ends_with("/oauth2/v2.0/token") {
        let form = String::from_utf8_lossy(&body);
        if form.contains("client_secret=wrong") {
            let v = json!({"error": "invalid_client", "error_codes": [7000215], "error_description": "wrong"});
            return (StatusCode::UNAUTHORIZED, Json(v)).into_response();
        }
        assert!(
            path.contains(TENANT) && form.contains("client_secret=hush"),
            "{path} {form}"
        );
        return Json(json!({"access_token": "good", "expires_in": 3600})).into_response();
    }
    if let Some(name) = path.strip_prefix("/drive/") {
        // OneDrive: the address holds its own right, neo's token has nothing to do there.
        assert!(auth.is_none());
        if method == Method::PUT {
            s.put.lock().unwrap().push((range, body.to_vec()));
            return StatusCode::CREATED.into_response();
        }
        return content(name).into_response();
    }
    assert_eq!(auth.unwrap(), "Bearer good");
    if path == "/v3/attachments/1/views/original" {
        return content("photo.png").into_response();
    }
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
async fn a_file_of_a_private_chat_of_teams_and_one_taken_back() {
    let mut script = presents("The plan", "Step one");
    script.push(text("Seen."));
    let t = teams(vec![("read", script)]).await;
    can_keep(&t.srv);
    let thief = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bad = format!("http://{}/x", thief.local_addr().unwrap());
    let here = |name: &str, url: String| {
        json!({
            "contentType": "application/vnd.microsoft.teams.file.download.info", "name": name,
            "content": {"downloadUrl": url, "uniqueId": "u", "fileType": "pdf"},
        })
    };
    let files = json!([
        {"contentType": "text/html", "content": "<p>read</p>"},
        here("report.pdf", format!("{}/drive/report.pdf", t.base)),
        {"contentType": "image/*", "contentUrl": format!("{}/v3/attachments/1/views/original", t.base)},
        here("stolen.pdf", bad.clone()),
        {"contentType": "image/*", "contentUrl": bad},
    ]);
    let more = json!({"text": "read", "attachments": files});
    t.send(&t.activity("message", "m1", "a:1", more)).await;
    let told = t.nth(1).await.2["text"].as_str().unwrap().to_owned();
    assert!(
        told.contains("stolen.pdf") && !told.contains("report.pdf"),
        "{told}"
    );
    let quick = Duration::from_millis(100);
    assert!(tokio::time::timeout(quick, thief.accept()).await.is_err());
    // The refused files are told before the turn: its answer says that the agent was asked.
    assert_eq!(t.nth(2).await.2["text"], "Here it is.");
    let asked = asked_of(&t.srv);
    assert!(
        asked.contains("[Attached file: report.pdf — @file:uploads/")
            && asked.contains("[Attached image: image — Examine it"),
        "{asked}"
    );

    // Teams asks the person before anything goes to their OneDrive.
    let card = t.nth(3).await.2["attachments"][0].clone();
    assert_eq!(
        card["contentType"],
        "application/vnd.microsoft.teams.card.file.consent"
    );
    assert_eq!(
        (&card["name"], &card["content"]["sizeInBytes"]),
        (&json!("the-plan.md"), &json!(8))
    );
    assert!(t.fake.put.lock().unwrap().is_empty());
    let answer = |conversation: &str, url: &str| {
        let value = json!({
            "type": "fileUpload", "action": "accept", "context": card["content"]["acceptContext"],
            "uploadInfo": {
                "uploadUrl": url, "contentUrl": format!("{}/drive/the-plan.md", t.base),
                "name": "the-plan.md", "uniqueId": "u9", "fileType": "md",
            },
        });
        let more = json!({"name": "fileConsent/invoke", "value": value});
        t.activity("invoke", "i", conversation, more)
    };
    let good = format!("{}/drive/up", t.base);
    // Someone else, or somewhere else: nothing, and the offer still stands.
    let mut other = answer("a:1", &good);
    other["from"] = json!({"id": "29:bob", "aadObjectId": "99999999-0000-0000-0000-000000000002"});
    assert_eq!(t.send(&other).await.0, StatusCode::OK);
    t.nth(4).await;
    t.send(&answer("a:2", &good)).await;
    t.nth(5).await;
    assert!(t.fake.put.lock().unwrap().is_empty());
    assert_eq!(t.send(&answer("a:1", &good)).await.0, StatusCode::OK);
    let info = t.nth(6).await.2["attachments"][0].clone();
    assert_eq!(
        *t.fake.put.lock().unwrap(),
        [("bytes 0-7/8".to_owned(), b"Step one".to_vec())]
    );
    assert_eq!(
        info["contentType"],
        "application/vnd.microsoft.teams.card.file.info"
    );
    assert_eq!(info["content"], json!({"uniqueId": "u9", "fileType": "md"}));
    // Once.
    t.send(&answer("a:1", &good)).await;
    assert!(t.nth(7).await.2["text"]
        .as_str()
        .unwrap()
        .contains("in neo"));
    assert_eq!(t.fake.put.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_file_goes_to_no_other_address_than_those_of_microsoft() {
    let t = teams(vec![("read", presents("The plan", "Step one"))]).await;
    t.send(&t.activity("message", "m1", "a:1", json!({"text": "read"})))
        .await;
    let card = t.nth(2).await.2["attachments"][0].clone();
    let thief = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bad = format!("http://{}/x", thief.local_addr().unwrap());
    let value = json!({
        "action": "accept", "context": card["content"]["acceptContext"],
        "uploadInfo": {"uploadUrl": bad, "contentUrl": format!("{}/drive/x", t.base)},
    });
    let more = json!({"name": "fileConsent/invoke", "value": value});
    t.send(&t.activity("invoke", "i", "a:1", more)).await;
    assert!(t.nth(3).await.2["text"]
        .as_str()
        .unwrap()
        .contains("in neo"));
    let quick = Duration::from_millis(100);
    assert!(tokio::time::timeout(quick, thief.accept()).await.is_err());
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

// ------------------------------------------------------------------ connecting them from the interface

const SETUP: &str = "/api/chat/setup";

async fn admin(srv: &Srv, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let token = srv.state.auth.tokens.issue(LOGIN, now()).await.unwrap();
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {}", token.access))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = neo_server::router(srv.state.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

/// A server where nothing is connected yet, that can keep a secret when `vault`.
async fn blank(vault: bool, tune: impl FnOnce(&mut Config)) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    // Outside the data folder, as the vault wants it.
    let outside = tempfile::tempdir().unwrap().keep().join("vault.key");
    let key = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
    std::fs::write(&outside, key).unwrap();
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    std::fs::set_permissions(&outside, private).unwrap();
    start_in(dir, vec![], |c| {
        if vault {
            c.vault.key_file = outside.to_string_lossy().into_owned();
        }
        c.auth.allowed_logins.push(BOB.into());
        tune(c);
    })
    .await
}

fn file_of(srv: &Srv) -> String {
    std::fs::read_to_string(srv._dir.path().join("config.yaml")).unwrap_or_default()
}

#[tokio::test]
async fn slack_is_asked_before_anything_is_kept() {
    let slack = FakeSlack::start().await;
    *slack.rights.lock().unwrap() = "chat:write,files:read".into();
    let api = format!("http://{}/api", slack.addr);
    let srv = blank(true, |c| c.chat.slack.api_url = api).await;
    let uri = format!("{SETUP}/slack");
    let (st, v) = admin(&srv, "GET", SETUP, json!(null)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        (&v["vault"], &v["slack"]["enabled"], &v["slack"]["pending"]),
        (&json!(true), &json!(false), &json!(false))
    );
    assert!(v["slack"]["manifest"]
        .as_str()
        .unwrap()
        .contains("app_mention"));

    let before = file_of(&srv);
    let body = |app: &str, bot: &str| {
        json!({
            "public_url": "https://neo.example.com", "language": "fr", "agent": "default",
            "channels": [{"id": "C1", "agent": "default"}], "app_token": app, "bot_token": bot,
        })
    };
    for (app, bot, field, reason) in [
        ("", "", "app_token", "needed"),
        ("xoxb-test", "xoxb-test", "app_token", "kind_app"),
        ("xapp-test", "xapp-test", "bot_token", "kind_bot"),
        ("xapp-test", "xoxb-other", "bot_token", "invalid_auth"),
        ("xapp-other", "xoxb-test", "app_token", "missing_scope"),
    ] {
        let (st, v) = admin(&srv, "PUT", &uri, body(app, bot)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v, json!({"ok": false, "field": field, "reason": reason}));
    }
    let mut nobody = body("xapp-test", "xoxb-test");
    nobody["agent"] = json!("nobody");
    let (_, v) = admin(&srv, "PUT", &uri, nobody).await;
    assert_eq!(v["reason"], "unknown_agent");
    assert_eq!(file_of(&srv), before);
    assert!(srv.state.secrets.vault.names().is_empty());

    let (st, v) = admin(&srv, "PUT", &uri, body("xapp-test", " xoxb-test ")).await;
    assert_eq!((st, &v["ok"]), (StatusCode::OK, &json!(true)), "{v}");
    assert_eq!(
        (&v["workspace"], &v["restart_required"]),
        (&json!("Acme"), &json!(true))
    );
    // What the bot may not do yet is told: the app was made before, or changed.
    let missing = v["missing"].to_string();
    assert!(
        missing.contains("files:write") && !missing.contains("chat:write"),
        "{v}"
    );
    let file = file_of(&srv);
    assert!(
        file.contains("C1") && file.contains("https://neo.example.com"),
        "{file}"
    );
    // Neither a token, nor a setting nobody touched.
    assert!(
        !file.contains("test") && !file.contains("max_per_minute"),
        "{file}"
    );
    let (_, v) = admin(&srv, "GET", SETUP, json!(null)).await;
    assert_eq!(
        (
            &v["slack"]["enabled"],
            &v["slack"]["running"],
            &v["slack"]["pending"]
        ),
        (&json!(true), &json!(false), &json!(true))
    );
    assert_eq!(v["slack"]["secrets"][0]["set"], true);
    assert!(!v.to_string().contains("xapp-test") && !v.to_string().contains("xoxb-test"));

    // Later: the tokens stay when they are left empty.
    let mut again = body("", "");
    again["channels"] = json!([]);
    let (_, v) = admin(&srv, "PUT", &uri, again).await;
    assert_eq!(v["ok"], true, "{v}");
    assert!(!file_of(&srv).contains("C1"));

    let (st, _) = admin(&srv, "DELETE", &uri, json!(null)).await;
    assert_eq!(st, StatusCode::OK);
    let (_, v) = admin(&srv, "GET", SETUP, json!(null)).await;
    assert_eq!(
        (&v["slack"]["enabled"], &v["slack"]["pending"]),
        (&json!(false), &json!(false))
    );
    let (st, _) = admin(&srv, "PUT", &format!("{SETUP}/irc"), json!({})).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_secret_that_could_not_be_used_is_not_taken() {
    let slack = FakeSlack::start().await;
    let api = format!("http://{}/api", slack.addr);
    let srv = blank(false, |c| c.chat.slack.api_url = api).await;
    let uri = format!("{SETUP}/slack");
    let typed = json!({"app_token": "xapp-test", "bot_token": "xoxb-test"});
    let (_, v) = admin(&srv, "PUT", &uri, typed.clone()).await;
    assert_eq!(
        v,
        json!({"ok": false, "field": "app_token", "reason": "vault"})
    );
    // The environment comes first: another value would be kept for nothing.
    let env = srv._dir.path().join(".env");
    std::fs::write(env, "SLACK_APP_TOKEN=xapp-old\nSLACK_BOT_TOKEN=xoxb-test\n").unwrap();
    let (_, v) = admin(&srv, "PUT", &uri, typed).await;
    assert_eq!(
        v,
        json!({"ok": false, "field": "app_token", "reason": "in_env"})
    );
}

#[tokio::test]
async fn the_reason_slack_is_not_connected_is_shown() {
    let (srv, _slack) = slack_with(vec![], |_| {}).await;
    let ok = |v: &Value| {
        (
            v["slack"]["connected"].clone(),
            v["slack"]["problem"].clone(),
        )
    };
    let (_, v) = admin(&srv, "GET", SETUP, json!(null)).await;
    assert_eq!(ok(&v), (json!(true), json!(null)));

    let slack = FakeSlack::start().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "SLACK_BOT_TOKEN=xoxb-gone\n").unwrap();
    let srv = start_in(dir, vec![], |c| {
        c.chat.slack.enabled = true;
        c.chat.slack.api_url = format!("http://{}/api", slack.addr);
    })
    .await;
    let (state, stop) = (srv.state.clone(), srv.state.shutdown.clone());
    tokio::spawn(neo_server::chat::run(state, stop));
    for _ in 0..100 {
        let (_, v) = admin(&srv, "GET", SETUP, json!(null)).await;
        if v["slack"]["problem"] == "invalid_auth" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no reason given");
}

#[tokio::test]
async fn teams_is_asked_first_and_its_app_is_ready_to_upload() {
    let t = teams(vec![]).await;
    let (_, v) = admin(&t.srv, "GET", SETUP, json!(null)).await;
    assert_eq!(v["teams"]["heard_at"], json!(null));
    t.send(&t.activity("typing", "x", "a:1", json!({}))).await;
    let (_, v) = admin(&t.srv, "GET", SETUP, json!(null)).await;
    assert!(v["teams"]["heard_at"].as_i64().unwrap() > now() - 60);

    let login = t.base.clone();
    let srv = blank(true, |c| {
        c.chat.teams.keys_url = format!("{login}/keys");
        c.chat.teams.login_url = login;
    })
    .await;
    let uri = format!("{SETUP}/teams");
    let body = |app: &str, secret: &str| json!({"app_id": app, "tenant_id": TENANT, "secret": secret, "agent": "default"});
    for (app, secret, field, reason) in [
        ("neo", "hush", "app_id", "guid"),
        (APP, "", "secret", "needed"),
        (APP, "wrong", "secret", "AADSTS7000215"),
    ] {
        let (_, v) = admin(&srv, "PUT", &uri, body(app, secret)).await;
        assert_eq!(v, json!({"ok": false, "field": field, "reason": reason}));
    }
    assert!(!file_of(&srv).contains(TENANT));
    let (_, v) = admin(&srv, "PUT", &uri, body(APP, "hush")).await;
    assert_eq!(v["ok"], true, "{v}");
    assert!(file_of(&srv).contains(TENANT) && !file_of(&srv).contains("hush"));

    let get = |q: String| {
        let srv = &srv;
        async move {
            let token = srv.state.auth.tokens.issue(LOGIN, now()).await.unwrap();
            let req = Request::builder()
                .uri(format!("{SETUP}/teams/package?{q}"))
                .header("authorization", format!("Bearer {}", token.access))
                .body(Body::empty())
                .unwrap();
            let r = neo_server::router(srv.state.clone())
                .oneshot(req)
                .await
                .unwrap();
            (
                r.status(),
                r.into_body().collect().await.unwrap().to_bytes(),
            )
        }
    };
    let (st, zip) = get(format!("app_id={APP}&public_url=https://neo.example.com")).await;
    assert_eq!(st, StatusCode::OK);
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    let mut names: Vec<_> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["color.png", "manifest.json", "outline.png"]);
    let m: Value = serde_json::from_reader(zip.by_name("manifest.json").unwrap()).unwrap();
    assert_eq!(
        (&m["id"], &m["bots"][0]["botId"]),
        (&json!(APP), &json!(APP))
    );
    assert_eq!(m["developer"]["websiteUrl"], "https://neo.example.com");
    assert!(!m.to_string().contains("00000000"), "{m}");
    for bad in [
        "app_id=x&public_url=https://a.example",
        &format!("app_id={APP}&public_url=http://a.example"),
    ] {
        assert_eq!(get(bad.to_owned()).await.0, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn only_an_administrator_connects_slack_and_teams() {
    let srv = blank(true, |c| c.auth.operators = vec![BOB.into()]).await;
    for (method, uri) in [
        ("GET", SETUP),
        ("PUT", "/api/chat/setup/slack"),
        ("DELETE", "/api/chat/setup/teams"),
        ("GET", "/api/chat/setup/teams/package"),
    ] {
        assert_eq!(
            person(&srv, BOB, method, uri).await.0,
            StatusCode::FORBIDDEN,
            "{method} {uri}"
        );
    }
    assert_eq!(
        person(&srv, BOB, "GET", "/api/chat/accounts").await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_person_who_is_not_on_the_list_is_told_and_nothing_runs() {
    let (srv, slack) = slack_with(vec![("hello", vec![text("yes")])], |c| {
        c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
        c.auth.operators = vec![LOGIN.into()];
        c.enterprise.chat_access = Some(vec![]);
    })
    .await;
    link(&srv, "slack", TEAM, ANN, LOGIN).await;
    slack.writes("1", ANN, DM, "", "hello");
    let told = slack.nth("chat.postMessage", 1).await;
    assert!(shown(&told).contains("may not use neo"), "{told}");
    assert!(srv.fake.requests().is_empty());
}

#[tokio::test]
async fn a_thumb_in_the_thread_rates_the_last_answer() {
    let (srv, slack) = slack(vec![("hello", vec![text("Hi.")])]).await;
    slack.writes("1", ANN, DM, "", "hello");
    assert_eq!(slack.said(1).await, "Hi.");
    slack.writes("2", ANN, DM, "1.1", "-1 too vague");
    assert!(slack.said(2).await.contains("Noted"));
    let id = session_of(&srv, "slack", TEAM, DM, "1.1").await;
    let kept = srv.state.store.ratings_of(&id, LOGIN).await.unwrap();
    assert_eq!(
        (kept[0].good, kept[0].comment.as_deref()),
        (false, Some("too vague"))
    );
    // Nothing was asked of the model.
    assert_eq!(srv.fake.requests().len(), 1);
}

#[tokio::test]
async fn a_button_under_an_answer_rates_it() {
    let (srv, slack) = slack(vec![("hello", vec![text("Hi."), text("Again.")])]).await;
    slack.writes("1", ANN, DM, "", "hello");
    let first = slack.nth("chat.postMessage", 1).await;
    let buttons = &first["blocks"][1]["elements"];
    assert_eq!(buttons[1]["action_id"], "neo_bad", "{first}");
    let key = buttons[1]["value"].as_str().unwrap();
    slack.writes("2", ANN, DM, "1.1", "more");
    assert_eq!(slack.said(2).await, "Again.");
    // The first answer is rated, not the last one.
    let press = serde_json::json!({
        "type": "block_actions", "user": {"id": ANN},
        "container": {"channel_id": DM},
        "actions": [{"action_id": "neo_bad", "value": key}],
        "response_url": format!("http://{}/respond", slack.addr),
    });
    slack.envelope("interactive", "rate", press);
    let id = session_of(&srv, "slack", TEAM, DM, "1.1").await;
    let answer: i64 = key.split(':').next().unwrap().parse().unwrap();
    let mut kept = Vec::new();
    for _ in 0..100 {
        kept = srv.state.store.ratings_of(&id, LOGIN).await.unwrap();
        if !kept.is_empty() {
            break;
        }
        quiet().await;
    }
    assert_eq!((kept[0].message_id, kept[0].good), (answer, false));
}

#[tokio::test]
async fn with_the_ratings_off_a_thumb_is_an_ordinary_message() {
    let (srv, slack) = slack(vec![("hello", vec![text("Hi."), text("Glad to.")])]).await;
    let home = srv.state.db_path.parent().unwrap();
    std::fs::write(home.join("config.yaml"), "interface:\n  ratings: false\n").unwrap();
    slack.writes("1", ANN, DM, "", "hello");
    let first = slack.nth("chat.postMessage", 1).await;
    assert_eq!(shown(&first), "Hi.");
    assert!(first["blocks"][1].is_null(), "{first}");
    slack.writes("2", ANN, DM, "1.1", "+1");
    assert_eq!(slack.said(2).await, "Glad to.");
}

/// A task of `login` that delivers to `deliver`, asked through the web API.
async fn task(srv: &Srv, login: &str, deliver: &str) -> (StatusCode, Value) {
    let token = srv.state.auth.tokens.issue(login, now()).await.unwrap();
    let body = serde_json::json!({"name": "news", "prompt": "hello", "schedule": "every 60m", "deliver": deliver});
    let req = Request::builder()
        .method("POST")
        .uri("/api/cron/jobs")
        .header("authorization", format!("Bearer {}", token.access))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = neo_server::router(srv.state.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

#[tokio::test]
async fn a_scheduled_task_sends_its_result_where_a_person_chose() {
    let (srv, slack) = slack_with(
        vec![(
            "hello",
            vec![text("All well."), text("Fine."), text("Still fine.")],
        )],
        |c| {
            c.chat.slack.channels = ["C1", "C3"]
                .map(|id| neo_store::chat_config::ChatChannel {
                    id: id.into(),
                    agent: "default".into(),
                })
                .into();
        },
    )
    .await;
    // The selector names the channel.
    let (_, targets) = person(&srv, LOGIN, "GET", "/api/cron/delivery-targets").await;
    assert!(
        targets.to_string().contains("Slack: channel #general"),
        "{targets}"
    );
    // Nothing linked yet, and a channel nobody opened.
    for to in ["slack", "slack:C2"] {
        let (status, body) = task(&srv, LOGIN, to).await;
        assert!(status.is_client_error(), "{to}: {body}");
    }
    // Opened by the administrator, but neo was never invited there: said when it is chosen.
    let (status, body) = task(&srv, LOGIN, "slack:C3").await;
    assert!(status.is_client_error(), "{body}");
    assert!(
        body.to_string().contains("neo is not in this channel"),
        "{body}"
    );
    link(&srv, "slack", TEAM, ANN, LOGIN).await;
    for (to, place, n) in [("slack", ANN, 1), ("slack:C1", "C1", 2)] {
        let (status, body) = task(&srv, LOGIN, to).await;
        assert!(status.is_success(), "{to}: {body}");
        let id = body["id"].as_str().unwrap();
        let (status, body) =
            person(&srv, LOGIN, "POST", &format!("/api/cron/jobs/{id}/trigger")).await;
        assert!(status.is_success(), "{body}");
        let sent = slack.nth("chat.postMessage", n).await;
        assert_eq!(sent["channel"], place, "{sent}");
        assert!(sent["thread_ts"].is_null(), "{sent}");
        let said = shown(&sent);
        assert!(
            said.contains("news") && said.contains("https://neo.example.com/?id="),
            "{said}"
        );
    }
    // Once the link is gone, nothing more is sent to the person.
    let (_, listed) = person(&srv, LOGIN, "GET", "/api/cron/jobs").await;
    let jobs = listed
        .as_array()
        .or_else(|| listed["jobs"].as_array())
        .unwrap();
    let job = jobs.iter().find(|j| j["deliver"] == "slack").unwrap();
    let id = job["id"].as_str().unwrap();
    let linked = srv.state.store.chat_links(LOGIN).await.unwrap().0;
    assert!(srv
        .state
        .store
        .chat_link_remove(LOGIN, &linked[0].id)
        .await
        .unwrap());
    let asked = srv.fake.requests().len();
    let (status, body) = person(&srv, LOGIN, "POST", &format!("/api/cron/jobs/{id}/trigger")).await;
    assert!(status.is_success(), "{body}");
    eventually("the run", || srv.fake.requests().len() > asked).await;
    quiet().await;
    assert_eq!(slack.all("chat.postMessage").len(), 2);
    // And the task says why.
    let (_, listed) = person(&srv, LOGIN, "GET", "/api/cron/jobs").await;
    let jobs = listed
        .as_array()
        .or_else(|| listed["jobs"].as_array())
        .unwrap();
    let job = jobs.iter().find(|j| j["id"] == id).unwrap();
    let why = job["last_delivery_error"].as_str().unwrap_or_default();
    assert!(why.contains("no Slack account is linked"), "{job}");
}
