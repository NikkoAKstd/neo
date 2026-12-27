//! Slack, in Socket Mode: neo opens the connection, nothing has to be reachable from the Internet. What comes through
//! it is Slack's: the connection was opened with the app's own token.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use neo_store::chat_config::SlackSettings;
use neo_store::config::read_secret;
use neo_store::ChatAccount;
use reqwest::{header, StatusCode};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;

use super::{click, receive, Card, Message, Place, Platform, Sent};
use crate::app::AppState;

pub const NAME: &str = "slack";
const API: &str = "https://slack.com/api";
const TIMEOUT: Duration = Duration::from_secs(20);
/// A silent connection is asked whether it lives, then given up.
const PING: Duration = Duration::from_secs(30);
const DEAD: Duration = Duration::from_secs(100);
/// How long an old connection is still read once Slack asks for a new one.
const DRAIN: Duration = Duration::from_secs(20);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const MAX_FRAME: usize = 4 * 1024 * 1024;
/// Longest wait Slack may ask for before a call is given up.
const MAX_RETRY_AFTER: u64 = 60;
const TRIES: usize = 4;
/// Slack takes 12,000 characters of Markdown in a message.
const MAX_CHARS: usize = 11_000;
const REACTION: &str = "eyes";

type Socket = WebSocketStream<reqwest::Upgraded>;

pub struct Slack {
    http: reqwest::Client,
    api: String,
    /// The tests talk to a server of their own.
    real: bool,
    home: PathBuf,
    app_env: String,
    bot_env: String,
    /// Workspace and account of the bot.
    me: OnceLock<(String, String)>,
    connected: AtomicBool,
}

/// What a connection brings.
enum Got {
    Event(Value),
    Click(Value),
}

impl Slack {
    pub fn new(cfg: &SlackSettings, home: &Path) -> Slack {
        let real = cfg.api_url.is_empty();
        Slack {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            api: if real {
                API.into()
            } else {
                cfg.api_url.clone()
            },
            real,
            home: home.to_path_buf(),
            app_env: cfg.app_token_env.clone(),
            bot_env: cfg.bot_token_env.clone(),
            me: OnceLock::new(),
            connected: AtomicBool::new(false),
        }
    }

    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    /// A method of the API. Only what Slack surely did not take is sent again: a message is never posted twice.
    async fn call(&self, method: &str, token_env: &str, body: Value) -> Sent<Value> {
        let token =
            read_secret(&self.home, token_env).ok_or_else(|| format!("{token_env} is not set"))?;
        for turn in 1..=TRIES {
            let got = self
                .http
                .post(format!("{}/{method}", self.api))
                .timeout(TIMEOUT)
                .bearer_auth(&token)
                .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
                .body(body.to_string())
                .send()
                .await;
            let wait = match got {
                Err(e) if e.is_connect() && turn < TRIES => 1 << turn,
                Err(_) => return Err(format!("{method}: Slack does not answer")),
                Ok(r) if r.status() == StatusCode::TOO_MANY_REQUESTS && turn < TRIES => {
                    let after = r.headers().get(header::RETRY_AFTER);
                    let after = after.and_then(|v| v.to_str().ok()?.parse().ok());
                    after.unwrap_or(1u64).min(MAX_RETRY_AFTER)
                }
                Ok(r) => {
                    let status = r.status().as_u16();
                    let v: Value = r
                        .bytes()
                        .await
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .unwrap_or_default();
                    if v["ok"] == true {
                        return Ok(v);
                    }
                    // An error name of Slack, never a text of a person.
                    let why = v["error"].as_str().unwrap_or("no answer").to_owned();
                    return Err(format!("{method}: {why} (HTTP {status})"));
                }
            };
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
        Err(format!("{method}: too many requests"))
    }

    async fn bot(&self, method: &str, body: Value) -> Sent<Value> {
        self.call(method, &self.bot_env, body).await
    }

    async fn connect(&self) -> Sent<Socket> {
        if self.me.get().is_none() {
            let v = self.bot("auth.test", json!({})).await?;
            let word = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
            let _ = self.me.set((word("team_id"), word("user_id")));
        }
        let v = self
            .call("apps.connections.open", &self.app_env, json!({}))
            .await?;
        let url = url::Url::parse(v["url"].as_str().unwrap_or_default())
            .map_err(|_| "apps.connections.open: no address".to_owned())?;
        if self.real && !(url.scheme() == "wss" && is_slack(&url)) {
            return Err("apps.connections.open: the address is not one of Slack".into());
        }
        let key = generate_key();
        let asked = self
            .http
            .get(url.as_str().replacen("ws", "http", 1))
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, &key)
            .send();
        let late = |_| "the WebSocket does not answer".to_owned();
        let got = tokio::time::timeout(TIMEOUT, asked)
            .await
            .map_err(late)?
            .map_err(|_| "the WebSocket does not answer".to_owned())?;
        let accept = got.headers().get(header::SEC_WEBSOCKET_ACCEPT);
        let ours =
            accept.is_some_and(|a| a.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes());
        if got.status() != StatusCode::SWITCHING_PROTOCOLS || !ours {
            return Err(format!("the WebSocket was refused (HTTP {})", got.status()));
        }
        let io = got
            .upgrade()
            .await
            .map_err(|_| "the WebSocket was cut".to_owned())?;
        let limits = WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        Ok(WebSocketStream::from_raw_socket(io, Role::Client, Some(limits)).await)
    }

    /// Stays connected until `shutdown`.
    pub async fn listen(&self, app: AppState, shutdown: CancellationToken) {
        let (tx, mut rx) = mpsc::channel::<Got>(64);
        let log = app.sessions.log.clone();
        // One reader: the messages of a thread keep their order.
        let reader = tokio::spawn({
            let app = app.clone();
            async move {
                while let Some(got) = rx.recv().await {
                    let Some(me) = app.chat.slack.clone() else {
                        return;
                    };
                    match got {
                        Got::Event(v) => {
                            if let Some(m) = me.message(&v).await {
                                receive(&app, m).await;
                            }
                        }
                        Got::Click(v) => me.clicked(&app, v),
                    }
                }
            }
        });
        let mut backoff = Duration::from_secs(1);
        let mut said = String::new();
        while !shutdown.is_cancelled() {
            let ws = tokio::select! {
                _ = shutdown.cancelled() => break,
                ws = self.connect() => ws,
            };
            let mut ws = match ws {
                Ok(ws) => ws,
                Err(why) => {
                    // The same reason is written once.
                    if why != said {
                        log.warn(&format!("slack: not connected ({why})"));
                        said = why;
                    }
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        _ = tokio::time::sleep(backoff) => {}
                    }
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    continue;
                }
            };
            if !self.connected.swap(true, Ordering::Relaxed) {
                log.info("slack: connected");
            }
            said.clear();
            let since = tokio::time::Instant::now();
            match pump(&mut ws, &tx, &shutdown).await {
                None => {
                    // Slack sends to any open connection: the old one is read until it closes.
                    let (tx, shutdown) = (tx.clone(), shutdown.clone());
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(DRAIN, async {
                            while pump(&mut ws, &tx, &shutdown).await.is_none() {}
                        })
                        .await;
                    });
                }
                Some(stopped) => {
                    self.connected.store(false, Ordering::Relaxed);
                    if stopped {
                        break;
                    }
                }
            }
            // A connection that does not last is not asked for again at once.
            if since.elapsed() < Duration::from_secs(10) {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(MAX_BACKOFF);
            } else {
                backoff = Duration::from_secs(1);
            }
        }
        self.connected.store(false, Ordering::Relaxed);
        reader.abort();
    }

    /// The message an event is, if it calls the agent.
    async fn message(&self, payload: &Value) -> Option<Message> {
        let (team, bot) = self.me.get()?;
        let e = &payload["event"];
        let word = |k: &str| e[k].as_str().filter(|s| !s.is_empty());
        let private = match e["type"].as_str()? {
            "message" if word("channel_type") == Some("im") => true,
            "app_mention" => false,
            _ => return None,
        };
        // Edits, deletions, joins; and what a program writes (neo included): two bots would answer each other for ever.
        let plain = matches!(word("subtype"), None | Some("file_share"));
        if !plain || word("bot_id").is_some() || word("user") == Some(bot) {
            return None;
        }
        let (account, channel, ts) = (word("user")?, word("channel")?, word("ts")?);
        let place = Place {
            team: team.clone(),
            channel: channel.to_owned(),
            thread: word("thread_ts").unwrap_or(ts).to_owned(),
            private,
            service: String::new(),
            person: String::new(),
        };
        Some(Message {
            event: payload["event_id"].as_str()?.to_owned(),
            id: ts.to_owned(),
            from: ChatAccount {
                platform: NAME.into(),
                team: team.clone(),
                account: account.to_owned(),
                name: self.name_of(account, private).await,
            },
            place,
            text: super::format::from_slack(word("text").unwrap_or_default(), bot),
            files: e["files"].as_array().is_some_and(|f| !f.is_empty()),
        })
    }

    /// The name of an account, for the person who confirms it. Only a direct message can link one.
    async fn name_of(&self, account: &str, private: bool) -> String {
        if !private {
            return account.to_owned();
        }
        let got = self
            .http
            .get(format!("{}/users.info", self.api))
            .query(&[("user", account)])
            .timeout(Duration::from_secs(5))
            .bearer_auth(read_secret(&self.home, &self.bot_env).unwrap_or_default())
            .send()
            .await;
        let v: Value = match got {
            Ok(r) => r
                .bytes()
                .await
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            Err(_) => Value::Null,
        };
        let shown = v["user"]["real_name"]
            .as_str()
            .or(v["user"]["name"].as_str());
        super::clean_name(shown.unwrap_or(account))
    }

    /// A button was pressed. Answered at the side: a press waits for no message.
    fn clicked(&self, app: &AppState, v: Value) {
        let Some((team, _)) = self.me.get().cloned() else {
            return;
        };
        let app = app.clone();
        tokio::spawn(async move {
            let word = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or_default();
            let yes = match word("/actions/0/action_id") {
                "neo_yes" => true,
                "neo_no" => false,
                _ => return,
            };
            let who = ChatAccount {
                platform: NAME.into(),
                team,
                account: word("/user/id").to_owned(),
                name: String::new(),
            };
            let channel = word("/container/channel_id");
            let done = click(&app, &who, channel, word("/actions/0/value"), yes).await;
            let Some(me) = app.chat.slack.clone() else {
                return;
            };
            // The card only this person saw in a channel cannot be changed otherwise. A direct message is updated by
            // whoever posted it.
            let seen_alone = v.pointer("/container/is_ephemeral") == Some(&Value::Bool(true));
            let body = match (&done, seen_alone) {
                (Ok(()), true) => json!({"delete_original": true}),
                (Ok(()), false) => return,
                (Err(why), alone) => {
                    json!({"replace_original": alone, "response_type": "ephemeral", "text": why})
                }
            };
            me.respond(word("/response_url"), body).await;
        });
    }

    async fn respond(&self, url: &str, body: Value) {
        let ok = url::Url::parse(url)
            .is_ok_and(|u| !self.real || (u.scheme() == "https" && is_slack(&u)));
        if ok {
            let _ = self
                .http
                .post(url)
                .timeout(TIMEOUT)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body.to_string())
                .send()
                .await;
        }
    }

    /// Posts in the thread. No preview is made of the links: fetching them would carry their address out.
    async fn post(&self, to: &Place, text: &str, blocks: Value) -> Sent<String> {
        let v = self
            .bot(
                "chat.postMessage",
                json!({
                    "channel": to.channel, "thread_ts": to.thread, "text": plain(text), "blocks": blocks,
                    "unfurl_links": false, "unfurl_media": false, "link_names": false, "parse": "none",
                }),
            )
            .await?;
        Ok(v["ts"].as_str().unwrap_or_default().to_owned())
    }
}

fn is_slack(u: &url::Url) -> bool {
    u.host_str()
        .is_some_and(|h| h == "slack.com" || h.ends_with(".slack.com"))
}

/// The text of a notification: the beginning, without anything Slack would act on.
fn plain(text: &str) -> String {
    let start: String = text.chars().take(300).collect();
    start
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn markdown(text: &str) -> Value {
    json!({"type": "markdown", "text": text})
}

fn with_buttons(card: &Card) -> Value {
    let button = |id: &str, text: &str, style: &str| {
        json!({
            "type": "button", "action_id": id, "value": card.key, "style": style,
            "text": {"type": "plain_text", "text": text},
        })
    };
    json!([
        markdown(&format!("**{}**\n{}", card.title, card.detail)),
        {"type": "actions", "elements": [
            button("neo_yes", &card.yes, "primary"),
            button("neo_no", &card.no, "danger"),
        ]},
    ])
}

/// Reads one connection. `None`: Slack asks for another one. `Some(true)`: neo stops. `Some(false)`: it was lost.
async fn pump(
    ws: &mut Socket,
    tx: &mpsc::Sender<Got>,
    shutdown: &CancellationToken,
) -> Option<bool> {
    let mut heard = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(PING);
    loop {
        let frame = tokio::select! {
            _ = shutdown.cancelled() => {
                let _ = ws.close(None).await;
                return Some(true);
            }
            _ = tick.tick() => {
                if heard.elapsed() > DEAD || ws.send(Frame::Ping(Vec::new().into())).await.is_err() {
                    return Some(false);
                }
                continue;
            }
            f = ws.next() => f,
        };
        heard = tokio::time::Instant::now();
        let text = match frame {
            Some(Ok(Frame::Text(t))) => t,
            Some(Ok(Frame::Close(_)) | Err(_)) | None => return Some(false),
            Some(Ok(_)) => continue,
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let got = match v["type"].as_str() {
            Some("disconnect") => {
                // Turned off for the app: asking again at once is useless.
                return if v["reason"] == "link_disabled" {
                    Some(false)
                } else {
                    None
                };
            }
            Some("events_api") => Some(Got::Event(v["payload"].clone())),
            Some("interactive") => Some(Got::Click(v["payload"].clone())),
            _ => None,
        };
        // Received: Slack does not send it again. What is not finished is told at the next start.
        if let Some(id) = v["envelope_id"].as_str() {
            let ack = json!({"envelope_id": id}).to_string();
            if let Some(got) = got {
                if tx.send(got).await.is_err() {
                    return Some(true);
                }
            }
            if ws.send(Frame::Text(ack.into())).await.is_err() {
                return Some(false);
            }
        }
    }
}

#[async_trait::async_trait]
impl Platform for Slack {
    fn max_chars(&self) -> usize {
        MAX_CHARS
    }

    async fn say(&self, to: &Place, text: &str) -> Sent<()> {
        self.post(to, text, json!([markdown(text)])).await.map(drop)
    }

    async fn aside(&self, to: &Place, account: &str, text: &str) -> Sent<()> {
        if to.private {
            return self.say(to, text).await;
        }
        self.bot(
            "chat.postEphemeral",
            json!({
                "channel": to.channel, "thread_ts": to.thread, "user": account,
                "text": plain(text), "blocks": [markdown(text)],
            }),
        )
        .await
        .map(drop)
    }

    async fn card(&self, to: &Place, account: &str, card: &Card) -> Sent<String> {
        let blocks = with_buttons(card);
        if to.private {
            return self.post(to, &card.title, blocks).await;
        }
        let posted = self
            .post(to, &card.public, json!([markdown(&card.public)]))
            .await?;
        self.bot(
            "chat.postEphemeral",
            json!({
                "channel": to.channel, "thread_ts": to.thread, "user": account,
                "text": plain(&card.title), "blocks": blocks,
            }),
        )
        .await?;
        Ok(posted)
    }

    async fn card_end(&self, to: &Place, posted: &str, text: &str) -> Sent<()> {
        self.bot(
            "chat.update",
            json!({"channel": to.channel, "ts": posted, "text": plain(text), "blocks": [markdown(text)]}),
        )
        .await
        .map(drop)
    }

    async fn working(&self, to: &Place, message: &str, on: bool) {
        let method = if on {
            "reactions.add"
        } else {
            "reactions.remove"
        };
        let _ = self
            .bot(
                method,
                json!({"channel": to.channel, "timestamp": message, "name": REACTION}),
            )
            .await;
    }
}
