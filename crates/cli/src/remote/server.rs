//! The way to a neo server: who we are (the same loopback sign-in as the mobile app), its HTTP routes and
//! its WebSocket. The tokens live as long as the process; only the sign-in made in a browser is kept
//! (`browser`), so that it is not asked at every command.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use reqwest::{header, Client, Method, Response, StatusCode, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::handshake::client::generate_key;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use super::browser;
use crate::term::Terminal;
use crate::{cli_err, CliError, Result};

/// Where the server is asked to send the sign-in code. Nobody listens there: the code is read in the answer.
const REDIRECT: &str = "http://127.0.0.1:49152/callback";
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);
/// Some calls write a summary with a model before they answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);
const PING: Duration = Duration::from_secs(25);
/// Nothing heard for this long (not even a pong): the connection is dead.
const SILENCE: Duration = Duration::from_secs(70);

struct Tokens {
    access: String,
    /// None behind a single sign-on: the person signs in again there.
    refresh: Option<String>,
    expires_at: i64,
}

pub struct Server {
    base: Url,
    http: Client,
    home: Option<PathBuf>,
    term: Arc<dyn Terminal>,
    /// The way to the server is a page to sign in on.
    page: AtomicBool,
    tokens: tokio::sync::Mutex<Option<Tokens>>,
}

/// `https://host[:port]`; `http` only for this machine (a tunnel), since the tokens travel there.
pub fn address(typed: &str) -> Result<Url> {
    let typed = typed.trim();
    let full = if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    };
    let url = Url::parse(&full).map_err(|e| CliError(format!("--server: {e}")))?;
    let host = url.host_str().unwrap_or_default().to_owned();
    if host.is_empty() || !matches!(url.scheme(), "https" | "http") {
        return Err(CliError("--server: give an https:// address".into()));
    }
    if url.scheme() == "http" && !local(&url) {
        return Err(CliError(format!(
            "--server: http:// is only for this machine; use https://{host}"
        )));
    }
    let bare = url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none();
    if !bare {
        return Err(CliError(
            "--server: only the address of the server, like https://neo.example.ts.net".into(),
        ));
    }
    Ok(url)
}

fn local(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    )
}

fn random(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    neo_server::auth::os_random(&mut b).map_err(|_| CliError("no random source".into()))?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Server {
    pub fn new(base: Url, home: Option<PathBuf>, term: Arc<dyn Terminal>) -> Result<Server> {
        let mut http = Client::builder()
            .user_agent(concat!("neo-cli/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .http1_only();
        if local(&base) {
            http = http.no_proxy();
        }
        let kept = home.as_deref().and_then(|h| browser::kept(h, &base));
        Ok(Server {
            base,
            http: http.build().map_err(cli_err)?,
            home,
            term,
            page: AtomicBool::new(kept.is_some()),
            tokens: tokio::sync::Mutex::new(kept.map(|k| Tokens {
                access: k.access_token,
                refresh: None,
                expires_at: k.expires_at,
            })),
        })
    }

    pub fn host(&self) -> &str {
        self.base.host_str().unwrap_or_default()
    }

    /// The address to type again.
    pub fn shown(&self) -> String {
        let full = self.base.as_str().trim_end_matches('/');
        full.strip_prefix("https://").unwrap_or(full).to_owned()
    }

    /// `path` may end with `?query`, already encoded.
    fn url(&self, path: &str) -> Url {
        let mut u = self.base.clone();
        let (path, query) = match path.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (path, None),
        };
        u.set_path(path);
        u.set_query(query);
        u
    }

    fn unreachable(&self, e: &reqwest::Error) -> CliError {
        let mut why: &dyn std::error::Error = e;
        while let Some(next) = why.source() {
            why = next;
        }
        CliError(format!("cannot reach {}: {why}", self.host()))
    }

    /// Our identity is what the way to the server says it is (Tailscale); the server turns it into tokens.
    async fn sign_in(&self) -> Result<Tokens> {
        let (verifier, state) = (random(32)?, random(16)?);
        let url = self.authorize(&verifier, &state, REDIRECT);
        let got = self
            .http
            .get(url)
            .timeout(HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        let status = got.status();
        let target = got
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        if !target.starts_with(REDIRECT) {
            if self.asks_on_a_page(status, got).await? {
                return self.sign_in_there().await;
            }
            return Err(CliError(format!(
                "{} does not answer like a neo server (HTTP {})",
                self.host(),
                status.as_u16()
            )));
        }
        let back = Url::parse(&target).map_err(cli_err)?;
        let code = browser::code_in(&back, &state, self.host())?;
        self.exchange(&code, &verifier).await
    }

    /// The same sign-in, made by the browser of the person: only it can go through the page of their company.
    async fn sign_in_there(&self) -> Result<Tokens> {
        let host = self.host();
        if !self.term.interactive() {
            return Err(CliError(format!(
                "{host} asks to sign in on a page: do it once from a terminal, with neo --server {}",
                self.shown()
            )));
        }
        let (verifier, state) = (random(32)?, random(16)?);
        let door = browser::Door::open().await?;
        let page = self.authorize(&verifier, &state, &door.redirect);
        let code = door.code(&page, &state, host, &*self.term).await?;
        self.page.store(true, Ordering::Relaxed);
        let mut new = self.exchange(&code, &verifier).await?;
        new.refresh = None;
        if let Some(home) = &self.home {
            if let Err(e) = browser::keep(home, &self.base, &new.access, new.expires_at) {
                self.term
                    .say(&format!("this sign-in could not be kept: {e}\n"));
            }
        }
        Ok(new)
    }

    fn authorize(&self, verifier: &str, state: &str, redirect: &str) -> Url {
        let mut url = self.url("/auth/native/authorize");
        url.query_pairs_mut()
            .append_pair(
                "code_challenge",
                &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            )
            .append_pair("code_challenge_method", "S256")
            .append_pair("redirect_uri", redirect)
            .append_pair("state", state);
        url
    }

    async fn exchange(&self, code: &str, verifier: &str) -> Result<Tokens> {
        self.tokens(
            "/auth/native/token",
            json!({"code": code, "code_verifier": verifier}),
        )
        .await
    }

    /// Whether what refused us is a sign-in page, and not neo itself.
    async fn asks_on_a_page(&self, status: StatusCode, got: Response) -> Result<bool> {
        if from_neo(&read(got).await) {
            return match status {
                StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => Err(CliError(format!(
                    "{} does not know who you are: reach it through Tailscale (https://<machine>.<tailnet>.ts.net), not directly",
                    self.host()
                ))),
                _ => Ok(false),
            };
        }
        Ok(held(status))
    }

    /// What the sign-in page answers in place of neo, once we are signed in: it lets the browser alone through.
    fn page_in_the_way(&self) -> CliError {
        CliError(format!(
            "the sign-in page in front of {} does not let the terminal through: its administrator has routes to open there (docs/installation/kubernetes-sso.md, \"neo --server\")",
            self.host()
        ))
    }

    async fn tokens(&self, path: &str, body: Value) -> Result<Tokens> {
        let got = self
            .http
            .post(self.url(path))
            .timeout(HTTP_TIMEOUT)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(|e| self.unreachable(&e))?;
        let status = got.status();
        let v = read(got).await;
        if held(status) && !from_neo(&v) && self.page.load(Ordering::Relaxed) {
            return Err(self.page_in_the_way());
        }
        let v = v.unwrap_or_default();
        let text = |k: &str| v[k].as_str().map(str::to_owned);
        match (text("access_token"), text("refresh_token")) {
            (Some(access), Some(refresh)) if status.is_success() => Ok(Tokens {
                access,
                refresh: Some(refresh),
                expires_at: v["expires_at"].as_f64().map_or(0, |t| t as i64),
            }),
            _ => Err(CliError(format!(
                "{} refused the sign-in (HTTP {})",
                self.host(),
                status.as_u16()
            ))),
        }
    }

    /// A valid access token; `again`: the last one was refused.
    async fn bearer(&self, again: bool) -> Result<String> {
        let mut kept = self.tokens.lock().await;
        if let Some(t) = kept.as_ref() {
            if !again && t.expires_at > now() + 60 {
                return Ok(t.access.clone());
            }
        }
        let renewed = match kept.take().and_then(|old| old.refresh) {
            Some(refresh) => self
                .tokens("/auth/native/refresh", json!({"refresh_token": refresh}))
                .await
                .ok(),
            None => None,
        };
        let new = match renewed {
            Some(t) => t,
            None => self.sign_in().await?,
        };
        let access = new.access.clone();
        *kept = Some(new);
        Ok(access)
    }

    /// A route of the API: its JSON, or what it refused.
    pub async fn api(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut again = false;
        loop {
            let mut req = self
                .http
                .request(method.clone(), self.url(path))
                .timeout(HTTP_TIMEOUT)
                .bearer_auth(self.bearer(again).await?);
            if let Some(b) = &body {
                req = req
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(b.to_string());
            }
            let got = req.send().await.map_err(|e| self.unreachable(&e))?;
            let status = got.status();
            let v = read(got).await;
            if held(status) && !from_neo(&v) && self.page.load(Ordering::Relaxed) {
                return Err(self.page_in_the_way());
            }
            if status == StatusCode::UNAUTHORIZED && !again {
                again = true;
                continue;
            }
            if status.is_success() {
                return v.ok_or_else(|| CliError(format!("{} sent no JSON", self.host())));
            }
            let why = v
                .and_then(|v| v["detail"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
            return Err(CliError(why));
        }
    }

    /// Opens the WebSocket. `answers`: we can show the cards of the server (a terminal is there).
    pub async fn open(&self, answers: bool) -> Result<(Link, mpsc::UnboundedReceiver<Frame>)> {
        let ticket = self
            .api(Method::POST, "/api/auth/ws-ticket", Some(json!({})))
            .await?;
        let ticket = ticket["ticket"].as_str().unwrap_or_default();
        let key = generate_key();
        let offer = format!("neo-gateway-v1, neo-gateway-ticket.{ticket}");
        let asked = self
            .http
            .get(self.url("/api/ws"))
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, &key)
            .header(header::SEC_WEBSOCKET_PROTOCOL, offer)
            .send();
        let late = || CliError(format!("{} does not answer", self.host()));
        let got = tokio::time::timeout(HTTP_TIMEOUT, asked)
            .await
            .map_err(|_| late())?
            .map_err(|e| self.unreachable(&e))?;
        let accept = got.headers().get(header::SEC_WEBSOCKET_ACCEPT);
        let ours =
            accept.is_some_and(|a| a.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes());
        if held(got.status()) && self.page.load(Ordering::Relaxed) {
            return Err(self.page_in_the_way());
        }
        if got.status() != StatusCode::SWITCHING_PROTOCOLS || !ours {
            return Err(CliError(format!(
                "{} refused the WebSocket (HTTP {}): does the proxy in front of it let /api/ws through?",
                self.host(),
                got.status().as_u16()
            )));
        }
        let io = got.upgrade().await.map_err(|e| self.unreachable(&e))?;
        let ws = WebSocketStream::from_raw_socket(io, Role::Client, None).await;
        let (frames, rx) = mpsc::unbounded_channel();
        let (tx, orders) = mpsc::unbounded_channel();
        let waiting = Waiting::default();
        tokio::spawn(pump(ws, orders, frames, waiting.clone()));
        let link = Link {
            tx,
            waiting,
            next: AtomicI64::new(1),
        };
        link.call("client.capabilities", json!({"server_requests": answers}))
            .await?;
        Ok((link, rx))
    }
}

/// The images of a message go to the server, like those of the web page.
#[async_trait::async_trait]
impl crate::input::Images for Server {
    async fn keep(&self, name: &str, data: Vec<u8>) -> std::result::Result<String, String> {
        let kind = match data.as_slice() {
            [0x89, b'P', b'N', b'G', ..] => "png",
            [0xff, 0xd8, 0xff, ..] => "jpeg",
            [b'G', b'I', b'F', b'8', ..] => "gif",
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
            _ => return Err("not a PNG, JPEG, GIF or WebP image".into()),
        };
        let data = base64::engine::general_purpose::STANDARD.encode(data);
        let body = json!({
            "filename": name,
            "data_url": format!("data:image/{kind};base64,{data}"),
        });
        let kept = self
            .api(Method::POST, "/api/chat/image-upload", Some(body))
            .await
            .map_err(|e| e.0)?;
        match kept["name"].as_str() {
            Some(name) => Ok(crate::attach::line(name)),
            None => Err("the server did not keep it".into()),
        }
    }
}

/// The statuses of a page that asks to sign in.
fn held(status: StatusCode) -> bool {
    status.is_redirection() || matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
}

/// neo says why it refuses; what stands in front of it says it otherwise.
fn from_neo(v: &Option<Value>) -> bool {
    v.as_ref().is_some_and(|v| v["detail"].is_string())
}

async fn read(got: Response) -> Option<Value> {
    serde_json::from_slice(&got.bytes().await.ok()?).ok()
}

/// What the server sends besides the answers to our calls.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// An event of the live session `session`.
    Event {
        kind: String,
        session: String,
        payload: Value,
    },
    /// A card to answer.
    Ask {
        id: String,
        method: String,
        params: Value,
    },
    /// The connection is gone.
    Lost,
}

/// Why a call has no result.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    Lost,
    Error { code: i64, message: String },
}

impl From<Refusal> for CliError {
    fn from(r: Refusal) -> CliError {
        CliError(match r {
            Refusal::Lost => "the connection to the server was lost".into(),
            Refusal::Error { message, .. } => message,
        })
    }
}

type Answer = std::result::Result<Value, Refusal>;
type Waiting = Arc<Mutex<HashMap<i64, oneshot::Sender<Answer>>>>;

fn lock(w: &Waiting) -> std::sync::MutexGuard<'_, HashMap<i64, oneshot::Sender<Answer>>> {
    w.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct Link {
    tx: mpsc::UnboundedSender<String>,
    waiting: Waiting,
    next: AtomicI64,
}

impl Link {
    pub async fn call(&self, method: &str, params: Value) -> Answer {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.waiting).insert(id, tx);
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if self.tx.send(frame.to_string()).is_err() {
            lock(&self.waiting).remove(&id);
            return Err(Refusal::Lost);
        }
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(Refusal::Lost),
            Err(_) => {
                lock(&self.waiting).remove(&id);
                Err(Refusal::Error {
                    code: 0,
                    message: format!("{method}: the server did not answer in time"),
                })
            }
        }
    }
}

/// Moves the frames both ways until one side goes; the calls still waiting then fail.
async fn pump<S>(
    mut ws: WebSocketStream<S>,
    mut orders: mpsc::UnboundedReceiver<String>,
    frames: mpsc::UnboundedSender<Frame>,
    waiting: Waiting,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut ping = tokio::time::interval(PING);
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            order = orders.recv() => match order {
                Some(text) => if ws.send(Message::text(text)).await.is_err() { break },
                None => {
                    let _ = ws.close(None).await;
                    break;
                }
            },
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE || ws.send(Message::Ping(Default::default())).await.is_err() {
                    break;
                }
            }
            got = ws.next() => {
                heard = Instant::now();
                match got {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(v) = serde_json::from_str(t.as_str()) {
                            dispatch(v, &frames, &waiting);
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
    let _ = frames.send(Frame::Lost);
    lock(&waiting).clear();
}

fn dispatch(mut v: Value, frames: &mpsc::UnboundedSender<Frame>, waiting: &Waiting) {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    match (v["method"].as_str(), v["id"].clone()) {
        (None, id) => {
            let Some(tx) = id.as_i64().and_then(|id| lock(waiting).remove(&id)) else {
                return;
            };
            let _ = tx.send(match v.get("error") {
                Some(e) if !e.is_null() => Err(Refusal::Error {
                    code: e["code"].as_i64().unwrap_or(0),
                    message: e["message"].as_str().unwrap_or("refused").to_owned(),
                }),
                _ => Ok(v["result"].take()),
            });
        }
        (Some("event"), Value::Null) => {
            let p = &mut v["params"];
            let session = text(&p["session_id"]);
            // The events of no session (a list to read again) are for the screens.
            if !session.is_empty() {
                let _ = frames.send(Frame::Event {
                    kind: text(&p["type"]),
                    session,
                    payload: p["payload"].take(),
                });
            }
        }
        (Some(method), Value::String(id)) => {
            let _ = frames.send(Frame::Ask {
                id,
                method: method.to_owned(),
                params: v["params"].take(),
            });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_https_unless_it_is_this_machine() {
        let ok = |s: &str| address(s).map(|u| u.to_string());
        assert_eq!(ok("neo.a.ts.net").unwrap(), "https://neo.a.ts.net/");
        assert_eq!(ok("https://neo:8443/").unwrap(), "https://neo:8443/");
        assert_eq!(
            ok("http://127.0.0.1:9119").unwrap(),
            "http://127.0.0.1:9119/"
        );
        for bad in [
            "http://neo.a.ts.net",
            "ftp://neo",
            "https://me:pw@neo",
            "https://neo/chat",
            "https://neo?x=1",
            "http://127.0.0.1.evil.net",
            "",
        ] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_answer_goes_to_its_call_and_the_rest_to_the_conversation() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let waiting = Waiting::default();
        let (a, mut answered) = oneshot::channel();
        lock(&waiting).insert(7, a);
        for v in [
            json!({"id": 7, "error": {"code": 4009, "message": "session busy"}}),
            json!({"id": 8, "result": {}}),
            json!({"method": "event", "params": {"type": "sessions.changed", "session_id": ""}}),
            json!({"method": "event", "params": {"type": "message.start", "session_id": "s", "payload": {}}}),
            json!({"id": "srq-1", "method": "approval", "params": {"command": "ls"}}),
        ] {
            dispatch(v, &tx, &waiting);
        }
        assert_eq!(
            answered.try_recv().unwrap(),
            Err(Refusal::Error {
                code: 4009,
                message: "session busy".into()
            })
        );
        assert!(matches!(rx.try_recv(), Ok(Frame::Event { kind, .. }) if kind == "message.start"));
        assert!(matches!(rx.try_recv(), Ok(Frame::Ask { id, .. }) if id == "srq-1"));
        assert!(rx.try_recv().is_err());
    }
}
