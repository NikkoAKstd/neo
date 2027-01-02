//! Slack, in Socket Mode: neo opens the connection, nothing has to be reachable from the Internet. What comes through
//! it is Slack's: the connection was opened with the app's own token.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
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

use super::files::{capped, TRANSFER};
use super::{
    click, lock, rate_click, receive, setup, Card, Given, Incoming, Message, Missed, Outgoing,
    Place, Platform, Sent,
};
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
/// The rights a workspace gives to read the files of a message, and to post one. neo works without them.
const READ_FILES: &str = "files:read";
const WRITE_FILES: &str = "files:write";
const JSON: &str = "application/json; charset=utf-8";
const FORM: &str = "application/x-www-form-urlencoded";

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
    /// The rights of the bot, as Slack repeats them with each answer.
    rights: Mutex<Option<String>>,
    /// The names of the channels, once Slack has said them.
    names: Mutex<std::collections::HashMap<String, String>>,
    connected: AtomicBool,
    /// Why the last connection failed.
    problem: Mutex<Option<String>>,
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
            http: neo_core::outbound::client_builder()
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
            rights: Mutex::new(None),
            names: Mutex::default(),
            connected: AtomicBool::new(false),
            problem: Mutex::new(None),
        }
    }

    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn problem(&self) -> Option<String> {
        let why = lock(&self.problem).clone();
        why.map(|w| setup::code_of(&w))
            .filter(|_| !self.connected())
    }

    /// Whether Slack takes these tokens, before they are kept.
    pub async fn check(
        &self,
        app_token: &str,
        bot_token: &str,
    ) -> Result<setup::Workspace, setup::Rejected> {
        let no = |field| move |why: String| setup::rejected(field, setup::code_of(&why));
        let v = self
            .ask_as(bot_token, "auth.test", true, JSON, "{}".into())
            .await
            .map_err(no("bot_token"))?;
        self.ask_as(app_token, "apps.connections.open", false, JSON, "{}".into())
            .await
            .map_err(no("app_token"))?;
        let missing = setup::slack_rights().into_iter().filter(|r| self.lacks(r));
        Ok(setup::Workspace {
            name: v["team"].as_str().unwrap_or_default().to_owned(),
            missing: missing.collect(),
        })
    }

    /// A method of the API. Only what Slack surely did not take is sent again: a message is never posted twice.
    async fn call(&self, method: &str, token_env: &str, body: Value) -> Sent<Value> {
        self.ask(method, token_env, JSON, body.to_string()).await
    }

    async fn ask(&self, method: &str, token_env: &str, kind: &str, body: String) -> Sent<Value> {
        let token =
            read_secret(&self.home, token_env).ok_or_else(|| format!("{token_env} is not set"))?;
        self.ask_as(&token, method, token_env == self.bot_env, kind, body)
            .await
    }

    /// The same with this token; `bot`: it is the one whose rights matter.
    async fn ask_as(
        &self,
        token: &str,
        method: &str,
        bot: bool,
        kind: &str,
        body: String,
    ) -> Sent<Value> {
        for turn in 1..=TRIES {
            let got = self
                .http
                .post(format!("{}/{method}", self.api))
                .timeout(TIMEOUT)
                .bearer_auth(token)
                .header(header::CONTENT_TYPE, kind)
                .body(body.clone())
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
                    let rights = r.headers().get("x-oauth-scopes");
                    if let Some(s) = rights.and_then(|v| v.to_str().ok()) {
                        if bot {
                            *lock(&self.rights) = Some(s.to_owned());
                        }
                    }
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

    /// The name of a channel. `None` when Slack does not say it: the app lacks `channels:read` (`groups:read` for a
    /// private channel), or Slack does not answer in time.
    pub async fn channel_name(&self, id: &str) -> Option<String> {
        if let Some(name) = lock(&self.names).get(id) {
            return Some(name.clone());
        }
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("channel", id)
            .finish();
        let ask = self.ask("conversations.info", &self.bot_env, FORM, form);
        let v = tokio::time::timeout(Duration::from_secs(3), ask)
            .await
            .ok()?
            .ok()?;
        // Slack allows only lower case, digits, `-` and `_`, in any alphabet.
        let name: String = v["channel"]["name"]
            .as_str()?
            .chars()
            .filter(|c| !c.is_control() && !c.is_whitespace())
            .take(80)
            .collect();
        (!name.is_empty()).then(|| {
            lock(&self.names).insert(id.to_owned(), name.clone());
            name
        })
    }

    /// Slack says that the bot is not a member of the channel, and it has no right to post from outside. Asked each
    /// time: someone may just have invited it. No answer: `false`, the sending says what is wrong.
    pub async fn outside(&self, id: &str) -> bool {
        let open = lock(&self.rights)
            .as_deref()
            .is_some_and(|all| all.split(',').any(|s| s.trim() == "chat:write.public"));
        if open {
            return false;
        }
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("channel", id)
            .finish();
        let ask = self.ask("conversations.info", &self.bot_env, FORM, form);
        match tokio::time::timeout(Duration::from_secs(3), ask).await {
            Ok(Ok(v)) => v["channel"]["is_member"] == false,
            _ => false,
        }
    }

    /// Slack said that the bot does not have this right. What it did not say is tried.
    fn lacks(&self, right: &str) -> bool {
        lock(&self.rights)
            .as_deref()
            .is_some_and(|all| !all.split(',').any(|s| s.trim() == right))
    }

    /// An address of Slack over https: the only ones that get its token, or a file.
    fn ours(&self, url: &str) -> Option<url::Url> {
        let u = url::Url::parse(url).ok()?;
        let ok = if self.real {
            u.scheme() == "https" && u.port().is_none() && is_slack(&u)
        } else {
            url::Url::parse(&self.api).is_ok_and(|a| a.origin() == u.origin())
        };
        (ok && u.username().is_empty()).then_some(u)
    }

    /// A step of the upload of a file. It takes no JSON.
    async fn upload_step(&self, method: &str, fields: &[(&str, &str)]) -> Result<Value, Missed> {
        let form = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish();
        self.ask(method, &self.bot_env, FORM, form)
            .await
            .map_err(|why| {
                if why.contains("missing_scope") {
                    Missed::Right(WRITE_FILES)
                } else {
                    Missed::Failed
                }
            })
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
                    *lock(&self.problem) = Some(why.clone());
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
            *lock(&self.problem) = None;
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
            files: e["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(file_of)
                .collect(),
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
            let action = word("/actions/0/action_id");
            let yes = matches!(action, "neo_yes" | "neo_good");
            if !yes && !matches!(action, "neo_no" | "neo_bad") {
                return;
            }
            let who = ChatAccount {
                platform: NAME.into(),
                team,
                account: word("/user/id").to_owned(),
                name: String::new(),
            };
            let channel = word("/container/channel_id");
            if matches!(action, "neo_good" | "neo_bad") {
                let told = rate_click(&app, &who, word("/actions/0/value"), yes)
                    .await
                    .unwrap_or_else(|why| why);
                if let Some(me) = app.chat.slack.clone() {
                    let body = json!({"replace_original": false, "response_type": "ephemeral", "text": told});
                    me.respond(word("/response_url"), body).await;
                }
                return;
            }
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
        if let Some(url) = self.ours(url) {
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
        let mut body = json!({
            "channel": to.channel, "text": plain(text), "blocks": blocks,
            "unfurl_links": false, "unfurl_media": false, "link_names": false, "parse": "none",
        });
        // Outside a thread, the field is left out.
        if !to.thread.is_empty() {
            body["thread_ts"] = json!(to.thread);
        }
        let v = self.bot("chat.postMessage", body).await?;
        Ok(v["ts"].as_str().unwrap_or_default().to_owned())
    }
}

/// A file as an event shows it. One Slack does not hold, or does not give any more, has no address.
fn file_of(f: &Value) -> Incoming {
    let word = |k: &str| f[k].as_str().filter(|s| !s.is_empty());
    let held = !matches!(
        word("mode"),
        Some("external" | "tombstone" | "hidden_by_limit")
    ) && f["is_external"] != true
        && word("file_access") != Some("access_denied");
    let url = word("url_private_download").or(word("url_private"));
    Incoming {
        name: word("name").or(word("title")).unwrap_or_default().into(),
        mime: word("mimetype").unwrap_or_default().to_ascii_lowercase(),
        size: f["size"].as_u64(),
        url: url.filter(|_| held).unwrap_or_default().into(),
        signed: true,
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

    async fn say_rated(&self, to: &Place, text: &str, key: &str) -> Sent<()> {
        let button = |id: &str, thumb: &str| {
            json!({
                "type": "button", "action_id": id, "value": key,
                "text": {"type": "plain_text", "text": thumb},
            })
        };
        let blocks = json!([
            markdown(text),
            {"type": "actions", "elements": [button("neo_good", "👍"), button("neo_bad", "👎")]},
        ]);
        self.post(to, text, blocks).await.map(drop)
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

    async fn fetch(&self, _: &Place, file: &Incoming, max: usize) -> Result<Vec<u8>, Missed> {
        if self.lacks(READ_FILES) {
            return Err(Missed::Right(READ_FILES));
        }
        let url = self.ours(&file.url).ok_or(Missed::NotGiven)?;
        let token = read_secret(&self.home, &self.bot_env).ok_or(Missed::Failed)?;
        let r = self
            .http
            .get(url)
            .timeout(TRANSFER)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| Missed::Failed)?;
        // Without the right, Slack shows the page to sign in, or the way to it.
        let kind = r.headers().get(header::CONTENT_TYPE);
        let page = kind.is_some_and(|k| k.as_bytes().starts_with(b"text/html"));
        if r.status().is_redirection() || (page && !file.mime.starts_with("text/")) {
            return Err(Missed::Right(READ_FILES));
        }
        match r.status().as_u16() {
            200 => capped(r, max).await,
            401 | 403 | 404 | 410 => Err(Missed::NotGiven),
            _ => Err(Missed::Failed),
        }
    }

    async fn give(&self, to: &Place, file: &Outgoing) -> Result<Given, Missed> {
        if self.lacks(WRITE_FILES) {
            return Err(Missed::Right(WRITE_FILES));
        }
        let size = file.data.len().to_string();
        let asked = [("filename", file.name.as_str()), ("length", &size)];
        let v = self
            .upload_step("files.getUploadURLExternal", &asked)
            .await?;
        let (url, id) = (
            v["upload_url"].as_str().unwrap_or_default(),
            v["file_id"].as_str().ok_or(Missed::Failed)?,
        );
        // The address is enough by itself: the token does not go with it.
        let r = self
            .http
            .post(self.ours(url).ok_or(Missed::Failed)?)
            .timeout(TRANSFER)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(file.data.clone())
            .send()
            .await
            .map_err(|_| Missed::Failed)?;
        if !r.status().is_success() {
            return Err(Missed::Failed);
        }
        let files = json!([{"id": id, "title": file.name}]).to_string();
        let there = [
            ("files", files.as_str()),
            ("channel_id", &to.channel),
            ("thread_ts", &to.thread),
        ];
        self.upload_step("files.completeUploadExternal", &there)
            .await?;
        Ok(Given::Sent)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_address_of_slack_gets_the_token() {
        let s = Slack::new(&SlackSettings::default(), Path::new("/nowhere"));
        assert!(s
            .ours("https://files.slack.com/files-pri/T1-F1/a.pdf")
            .is_some());
        for bad in [
            "http://files.slack.com/a",
            "https://files.slack.com.evil.example/a",
            "https://evilslack.com/a",
            "https://files.slack.com:8443/a",
            "https://me@files.slack.com/a",
            "https://evil.example/#.slack.com",
            "file:///etc/passwd",
            "",
        ] {
            assert!(s.ours(bad).is_none(), "{bad}");
        }
    }
}
