//! A Slack to test against: it keeps the messages, gives the errors Slack names, and refuses what Slack documents as
//! refused. What a program may do comes from the app file neo gives to people (`docs/examples/slack-app.yaml`).

use std::sync::{Arc, Mutex};

use axum::extract::ws::{Message as Ws, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::sync::mpsc;

pub const TEAM: &str = "T0TEST";
pub const PERSON: &str = "U0PERSON";
pub const CHANNEL: &str = "C0TEST";
pub const APP_TOKEN: &str = "xapp-test";
pub const BOT_TOKEN: &str = "xoxb-test";
const DM: &str = "D0TEST";
const BOT: &str = "U0BOT";

#[derive(Default)]
struct Inside {
    /// `{channel, ts, thread_ts, user, bot_id, text, blocks, reactions}`.
    messages: Vec<Value>,
    /// Shown to the person only.
    alone: Vec<Value>,
    count: u64,
    sockets: Vec<mpsc::UnboundedSender<String>>,
    revoked: bool,
    files: Vec<File>,
}

/// A file being uploaded, then shared.
struct File {
    id: String,
    name: String,
    length: usize,
    bytes: Vec<u8>,
}

#[derive(Clone)]
pub struct Double {
    pub addr: std::net::SocketAddr,
    inside: Arc<Mutex<Inside>>,
}

/// The right each method asks for.
fn scope(method: &str) -> Option<&'static str> {
    Some(match method {
        "chat.postMessage" | "chat.postEphemeral" | "chat.update" | "chat.delete" => "chat:write",
        "reactions.add" | "reactions.remove" => "reactions:write",
        "conversations.replies" => "im:history",
        "users.info" => "users:read",
        "files.info" => "files:read",
        "files.getUploadURLExternal" | "files.completeUploadExternal" | "files.delete" => {
            "files:write"
        }
        "auth.test" | "auth.revoke" => return None,
        _ => "unknown",
    })
}

/// What Slack refuses in the blocks of a message.
fn bad_blocks(blocks: &Value) -> bool {
    let Some(all) = blocks.as_array() else {
        return !blocks.is_null();
    };
    let longer = |v: &Value, max: usize| {
        v.as_str()
            .is_none_or(|s| s.is_empty() || s.chars().count() > max)
    };
    all.len() > 50
        || all.iter().any(|b| match b["type"].as_str() {
            Some("markdown") => longer(&b["text"], 12_000),
            Some("actions") => b["elements"].as_array().is_none_or(|e| {
                e.is_empty()
                    || e.len() > 25
                    || e.iter().any(|x| {
                        x["type"] != "button"
                            || longer(&x["action_id"], 255)
                            || longer(&x["value"], 2000)
                            || x["text"]["type"] != "plain_text"
                            || longer(&x["text"]["text"], 75)
                            || !matches!(x["style"].as_str(), None | Some("primary" | "danger"))
                    })
            }),
            _ => true,
        })
}

impl Double {
    pub async fn start() -> Double {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let d = Double {
            addr: listener.local_addr().unwrap(),
            inside: Arc::default(),
        };
        let app = Router::new()
            .route("/api/{method}", any(called))
            .route("/socket", get(socket))
            .route("/upload/{id}", axum::routing::post(uploaded))
            .route("/files/{id}", get(download))
            .with_state(d.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        d
    }

    pub fn api(&self) -> String {
        format!("http://{}/api", self.addr)
    }

    /// Slack gives each event to one of the open connections.
    fn event(&self, kind: &str, payload: Value) {
        let mut g = self.inside.lock().unwrap();
        g.count += 1;
        let v =
            json!({"type": kind, "envelope_id": format!("env-{}", g.count), "payload": payload});
        g.sockets.retain(|s| !s.is_closed());
        if let Some(s) = g.sockets.last() {
            let _ = s.send(v.to_string());
        }
    }

    fn keep(&self, channel: &str, thread: &Value, from: Value, body: &Value) -> String {
        let mut g = self.inside.lock().unwrap();
        g.count += 1;
        let ts = format!("1700000000.{:06}", g.count);
        let mut m = json!({
            "type": "message", "channel": channel, "ts": ts, "text": body["text"], "blocks": body["blocks"],
            "reactions": [],
        });
        m["thread_ts"] = thread.clone();
        m.as_object_mut()
            .unwrap()
            .extend(from.as_object().unwrap().clone());
        g.messages.push(m);
        ts
    }

    /// The person writes, in Slack itself.
    pub fn writes(&self, channel: &str, thread: Option<&str>, text: &str) {
        let private = channel == PERSON;
        let channel = if private { DM } else { channel };
        let text = if private {
            text.to_owned()
        } else {
            format!("<@{BOT}> {text}")
        };
        let ts = self.keep(
            channel,
            &json!(thread),
            json!({"user": PERSON}),
            &json!({"text": text}),
        );
        let mut e = json!({
            "type": if private { "message" } else { "app_mention" },
            "user": PERSON, "channel": channel, "ts": ts, "text": text,
        });
        if private {
            e["channel_type"] = json!("im");
        }
        if let Some(t) = thread {
            e["thread_ts"] = json!(t);
        }
        self.event(
            "events_api",
            json!({"event_id": format!("Ev{ts}"), "event": e}),
        );
    }

    /// The person presses a button of the last card they see.
    pub fn presses(&self, yes: bool, respond: &str) {
        let (card, alone) = {
            let g = self.inside.lock().unwrap();
            let has = |m: &&Value| m["blocks"][1]["type"] == "actions";
            match g.alone.last().filter(has) {
                Some(m) => (m.clone(), true),
                None => (g.messages.iter().rev().find(has).unwrap().clone(), false),
            }
        };
        if alone {
            self.inside.lock().unwrap().alone.clear();
        }
        let b = &card["blocks"][1]["elements"][usize::from(!yes)];
        self.event(
            "interactive",
            json!({
                "type": "block_actions", "user": {"id": PERSON},
                "container": {"channel_id": card["channel"], "is_ephemeral": alone},
                "actions": [{"action_id": b["action_id"], "value": b["value"]}],
                "response_url": respond,
            }),
        );
    }

    /// What is left in the conversations.
    pub fn left(&self) -> usize {
        let g = self.inside.lock().unwrap();
        g.messages.iter().filter(|m| m["user"] == BOT).count()
    }

    fn act(&self, method: &str, body: &Value) -> Result<Value, &'static str> {
        let word = |k: &str| body[k].as_str().unwrap_or_default();
        let place = match word("channel") {
            PERSON | DM => DM,
            CHANNEL => CHANNEL,
            _ if method.starts_with("auth.") || method == "users.info" => "",
            _ if method.starts_with("files.") && method != "files.completeUploadExternal" => "",
            _ if method.starts_with("files.") => match word("channel_id") {
                DM => DM,
                CHANNEL => CHANNEL,
                _ => return Err("channel_not_found"),
            },
            _ => return Err("channel_not_found"),
        };
        let find = |g: &Inside, ts: &str| {
            g.messages
                .iter()
                .position(|m| m["channel"] == place && m["ts"] == ts)
                .ok_or("message_not_found")
        };
        match method {
            "auth.test" => {
                Ok(json!({"team": "neo test", "team_id": TEAM, "user_id": BOT, "bot_id": "B0BOT"}))
            }
            "auth.revoke" => {
                self.inside.lock().unwrap().revoked = true;
                Ok(json!({"revoked": true}))
            }
            "users.info" => Ok(json!({"user": {"id": PERSON, "real_name": "Test Person"}})),
            "chat.postMessage" | "chat.postEphemeral" | "chat.update" => {
                if word("text").is_empty() && body["blocks"].is_null() {
                    return Err("no_text");
                }
                if bad_blocks(&body["blocks"]) {
                    return Err("invalid_blocks");
                }
                if method == "chat.update" {
                    let mut g = self.inside.lock().unwrap();
                    let i = find(&g, word("ts"))?;
                    if g.messages[i]["user"] != BOT {
                        return Err("cant_update_message");
                    }
                    g.messages[i]["text"] = body["text"].clone();
                    g.messages[i]["blocks"] = body["blocks"].clone();
                    return Ok(json!({"channel": place, "ts": word("ts")}));
                }
                if method == "chat.postEphemeral" {
                    if word("user") != PERSON {
                        return Err("user_not_in_channel");
                    }
                    let mut m = body.clone();
                    m["channel"] = json!(place);
                    self.inside.lock().unwrap().alone.push(m);
                    return Ok(json!({"message_ts": "1700000000.999999"}));
                }
                let from = json!({"user": BOT, "bot_id": "B0BOT"});
                let ts = self.keep(place, &body["thread_ts"], from, body);
                if place == DM {
                    // A conversation with the app: it hears itself.
                    let e = json!({
                        "type": "message", "channel_type": "im", "user": BOT, "bot_id": "B0BOT", "channel": DM,
                        "ts": ts, "thread_ts": body["thread_ts"], "text": body["text"],
                    });
                    self.event(
                        "events_api",
                        json!({"event_id": format!("Ev{ts}"), "event": e}),
                    );
                }
                Ok(json!({"channel": place, "ts": ts}))
            }
            "chat.delete" => {
                let mut g = self.inside.lock().unwrap();
                let i = find(&g, word("ts"))?;
                if g.messages[i]["user"] != BOT {
                    return Err("cant_delete_message");
                }
                g.messages.remove(i);
                Ok(json!({}))
            }
            "reactions.add" | "reactions.remove" => {
                let mut g = self.inside.lock().unwrap();
                let i = find(&g, word("timestamp"))?;
                let all = g.messages[i]["reactions"].as_array_mut().unwrap();
                let at = all.iter().position(|r| *r == body["name"]);
                match (method, at) {
                    ("reactions.add", None) => all.push(body["name"].clone()),
                    ("reactions.add", Some(_)) => return Err("already_reacted"),
                    (_, Some(i)) => drop(all.remove(i)),
                    _ => return Err("no_reaction"),
                }
                Ok(json!({}))
            }
            "conversations.replies" => {
                if place != DM {
                    return Err("missing_scope");
                }
                let g = self.inside.lock().unwrap();
                let all: Vec<&Value> = g
                    .messages
                    .iter()
                    .filter(|m| {
                        m["channel"] == DM
                            && (m["ts"] == word("ts") || m["thread_ts"] == word("ts"))
                    })
                    .collect();
                if all.is_empty() {
                    return Err("thread_not_found");
                }
                Ok(json!({"messages": all}))
            }
            "files.getUploadURLExternal" => {
                let length: usize = word("length").parse().map_err(|_| "invalid_arguments")?;
                if word("filename").is_empty() || length == 0 {
                    return Err("invalid_arguments");
                }
                let mut g = self.inside.lock().unwrap();
                let id = format!("F{}", g.files.len() + 1);
                g.files.push(File {
                    id: id.clone(),
                    name: word("filename").to_owned(),
                    length,
                    bytes: Vec::new(),
                });
                let url = format!("http://{}/upload/{id}", self.addr);
                Ok(json!({"upload_url": url, "file_id": id}))
            }
            "files.completeUploadExternal" => {
                let files: Vec<Value> =
                    serde_json::from_str(word("files")).map_err(|_| "invalid_arguments")?;
                let known = {
                    let g = self.inside.lock().unwrap();
                    find(&g, word("thread_ts")).map_err(|_| "invalid_thread_ts")?;
                    let ready = |f: &Value| {
                        g.files
                            .iter()
                            .any(|x| x.id == f["id"] && x.bytes.len() == x.length)
                    };
                    !files.is_empty() && files.iter().all(ready)
                };
                if !known {
                    return Err("file_not_found");
                }
                let from = json!({"user": BOT, "bot_id": "B0BOT", "files": files});
                self.keep(
                    place,
                    &body["thread_ts"],
                    from,
                    &json!({"text": "", "blocks": null}),
                );
                Ok(json!({"files": files}))
            }
            "files.info" => {
                let g = self.inside.lock().unwrap();
                let f = g.files.iter().find(|f| f.id == word("file"));
                let f = f.ok_or("file_not_found")?;
                Ok(json!({"file": {
                    "id": f.id, "name": f.name, "size": f.length, "mimetype": "text/plain", "mode": "hosted",
                    "url_private_download": format!("http://{}/files/{}", self.addr, f.id),
                }}))
            }
            "files.delete" => {
                let mut g = self.inside.lock().unwrap();
                g.files.retain(|f| f.id != word("file"));
                g.messages
                    .retain(|m| m["files"][0]["id"].as_str() != Some(word("file")));
                Ok(json!({}))
            }
            _ => Err("unknown_method"),
        }
    }
}

/// The rights of the bot: those of the file neo gives to people.
fn rights() -> Vec<&'static str> {
    let file = include_str!("../../../../docs/examples/slack-app.yaml");
    file.lines()
        .filter_map(|l| l.trim_start().strip_prefix("- ")?.split_whitespace().next())
        .filter(|r| r.contains(':'))
        .collect()
}

async fn uploaded(
    State(d): State<Double>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let mut g = d.inside.lock().unwrap();
    let f = g.files.iter_mut().find(|f| f.id == id);
    let Some(f) = f.filter(|f| f.length == body.len()) else {
        return axum::http::StatusCode::BAD_REQUEST.into_response();
    };
    f.bytes = body.to_vec();
    format!("OK - {}", body.len()).into_response()
}

/// Without the token, or the right, Slack shows the page to sign in: no error.
async fn download(State(d): State<Double>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let token = headers.get("authorization").and_then(|v| v.to_str().ok());
    if token != Some("Bearer xoxb-test") || !rights().contains(&"files:read") {
        return axum::response::Html("<html>Sign in</html>").into_response();
    }
    let g = d.inside.lock().unwrap();
    match g.files.iter().find(|f| f.id == id) {
        Some(f) => ([("content-type", "text/plain")], f.bytes.clone()).into_response(),
        None => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}

async fn called(
    State(d): State<Double>,
    Path(method): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let token = token.strip_prefix("Bearer ").unwrap_or_default();
    let rights = rights();
    let kind = headers.get("content-type").and_then(|v| v.to_str().ok());
    let form = kind.is_some_and(|k| k.starts_with("application/x-www-form-urlencoded"));
    // The methods of the files read no JSON.
    let wants_form = method.starts_with("files.") && query.is_empty();
    let revoked = d.inside.lock().unwrap().revoked;
    let body = match query.is_empty() {
        true if form => json!(url::form_urlencoded::parse(body.as_bytes())
            .into_owned()
            .collect::<std::collections::BTreeMap<_, _>>()),
        true => serde_json::from_str(&body).unwrap_or(Value::Null),
        false => json!(query),
    };
    let got = match (method.as_str(), token) {
        ("apps.connections.open", APP_TOKEN) => {
            Ok(json!({"url": format!("ws://{}/socket", d.addr)}))
        }
        ("apps.connections.open", BOT_TOKEN) => Err("not_allowed_token_type"),
        (_, BOT_TOKEN) if revoked => Err("token_revoked"),
        (m, BOT_TOKEN) if scope(m).is_some_and(|s| !rights.contains(&s)) => Err("missing_scope"),
        (_, BOT_TOKEN) if wants_form && !form => Err("invalid_arguments"),
        (m, BOT_TOKEN) => d.act(m, &body),
        _ => Err("invalid_auth"),
    };
    let v = match got {
        Ok(mut v) => {
            v["ok"] = json!(true);
            v
        }
        Err(e) => json!({"ok": false, "error": e}),
    };
    d.inside.lock().unwrap().count += 1;
    let id = format!("req-{}", d.inside.lock().unwrap().count);
    let heads = [("x-slack-req-id", id), ("x-oauth-scopes", rights.join(","))];
    (heads, Json(v)).into_response()
}

async fn socket(State(d): State<Double>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |mut ws| async move {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _ = ws
            .send(Ws::Text(json!({"type": "hello"}).to_string().into()))
            .await;
        d.inside.lock().unwrap().sockets.push(tx);
        loop {
            tokio::select! {
                t = rx.recv() => match t {
                    Some(t) => { let _ = ws.send(Ws::Text(t.into())).await; }
                    None => return,
                },
                m = ws.recv() => if !matches!(m, Some(Ok(_))) { return },
            }
        }
    })
}
