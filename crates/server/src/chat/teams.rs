//! Microsoft Teams: Microsoft calls `POST /api/chat/teams`, neo answers through its Bot Connector.
//!
//! Every call carries a token Microsoft signs. Checked, in this order, before the body means anything: the signature
//! (RS256, by a key Microsoft publishes and endorses for Teams), the issuer, the audience (this app), the validity, and
//! that the address to answer at is the one that was signed. Then the tenant: the one of the company, no other.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use neo_store::chat_config::TeamsSettings;
use neo_store::config::read_secret;
use neo_store::ChatAccount;
use reqwest::{header, Method};
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde_json::{json, Value};

use super::files::{capped, TRANSFER};
use super::{
    card_for, click, lock, rate_click, receive, Card, Given, Incoming, Message, Missed, Outgoing,
    Place, Platform, Sent,
};
use crate::app::AppState;

pub const NAME: &str = "teams";
pub const PATH: &str = "/api/chat/teams";
const MAX_BODY: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
const KEYS: &str = "https://login.botframework.com/v1/.well-known/keys";
const LOGIN: &str = "https://login.microsoftonline.com";
const ISSUER: &str = "https://api.botframework.com";
const SCOPE: &str = "https://api.botframework.com/.default";
/// Clocks may differ by this much, seconds.
const SKEW: i64 = 300;
const KEYS_KEPT: Duration = Duration::from_secs(12 * 3600);
/// An unknown key makes neo ask again, at most this often.
const KEYS_AGAIN: Duration = Duration::from_secs(60);
const TRIES: usize = 4;
const MAX_RETRY_AFTER: u64 = 60;
/// Teams takes about 80 KB in UTF-16.
const MAX_CHARS: usize = 20_000;
/// A file someone sent in a private chat, the question whether they want one, and where it went.
const FILE_HERE: &str = "application/vnd.microsoft.teams.file.download.info";
const FILE_ASKED: &str = "application/vnd.microsoft.teams.card.file.consent";
const FILE_THERE: &str = "application/vnd.microsoft.teams.card.file.info";

/// A key Microsoft signs with.
#[derive(Clone)]
struct Key {
    id: String,
    n: Vec<u8>,
    e: Vec<u8>,
    /// The channels it signs for.
    endorsed: Vec<String>,
}

/// What neo shows Microsoft to get a token.
pub enum Proof {
    /// The client secret of the bot.
    Secret(String),
    /// The token of the pod's identity (workload identity): no secret to keep.
    Identity(String),
}

pub struct Teams {
    http: reqwest::Client,
    app_id: String,
    tenant: String,
    secret_env: String,
    /// The file of the pod's identity, used when there is no secret.
    identity_file: Option<PathBuf>,
    home: PathBuf,
    keys_url: String,
    login_url: String,
    /// The tests talk to a server of their own.
    real: bool,
    keys: Mutex<Option<(Instant, Vec<Key>)>>,
    /// The token neo answers with, and until when it is good.
    token: Mutex<Option<(Instant, String)>>,
    /// When Microsoft last called, seconds; 0: never.
    heard: AtomicI64,
}

#[derive(Debug, PartialEq, Eq)]
enum Refused {
    /// Not Microsoft, or not for this app.
    Forged(&'static str),
    /// The keys cannot be read: nothing can be believed.
    Unavailable,
}

/// The token file of the pod's identity, when the pod has one.
pub fn identity_file() -> Option<PathBuf> {
    std::env::var_os(neo_core::llm::AZURE_TOKEN_FILE_ENV)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

fn b64(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}

impl Teams {
    pub fn new(cfg: &TeamsSettings, home: &Path) -> Teams {
        let real = cfg.keys_url.is_empty() && cfg.login_url.is_empty();
        let or = |v: &str, default: &str| {
            if v.is_empty() {
                default.to_owned()
            } else {
                v.to_owned()
            }
        };
        Teams {
            http: neo_core::outbound::client_builder()
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            app_id: cfg.app_id.to_ascii_lowercase(),
            tenant: cfg.tenant_id.to_ascii_lowercase(),
            secret_env: cfg.secret_env.clone(),
            identity_file: identity_file(),
            home: home.to_path_buf(),
            keys_url: or(&cfg.keys_url, KEYS),
            login_url: or(&cfg.login_url, LOGIN),
            real,
            keys: Mutex::new(None),
            token: Mutex::new(None),
            heard: AtomicI64::new(0),
        }
    }

    // -------------------------------------------------------------- who calls

    async fn key(&self, id: &str) -> Result<Key, Refused> {
        let known = lock(&self.keys).clone();
        if let Some((at, keys)) = &known {
            let found = keys.iter().find(|k| k.id == id);
            match found {
                Some(k) if at.elapsed() < KEYS_KEPT => return Ok(k.clone()),
                None if at.elapsed() < KEYS_AGAIN => return Err(Refused::Forged("unknown key")),
                _ => {}
            }
        }
        let got = async {
            let r = self
                .http
                .get(&self.keys_url)
                .timeout(TIMEOUT)
                .send()
                .await
                .ok()?;
            let v: Value = serde_json::from_slice(&r.bytes().await.ok()?).ok()?;
            let keys: Vec<Key> = v["keys"].as_array()?.iter().filter_map(read_key).collect();
            (!keys.is_empty()).then_some(keys)
        }
        .await;
        let Some(keys) = got else {
            return Err(Refused::Unavailable);
        };
        let found = keys.iter().find(|k| k.id == id).cloned();
        *lock(&self.keys) = Some((Instant::now(), keys));
        found.ok_or(Refused::Forged("unknown key"))
    }

    /// Whether `token` proves that Microsoft sends `activity` to this app.
    async fn verify(&self, token: &str, activity: &Value, now: i64) -> Result<(), Refused> {
        let forged = Refused::Forged;
        let mut parts = token.split('.');
        let (Some(head), Some(body), Some(sig), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(forged("not a token"));
        };
        let json = |s: &str| b64(s).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let (Some(h), Some(sig_bytes)) = (json(head), b64(sig)) else {
            return Err(forged("not a token"));
        };
        if h["alg"] != "RS256" {
            return Err(forged("algorithm"));
        }
        let key = self
            .key(h["kid"].as_str().ok_or(forged("no key named"))?)
            .await?;
        RsaPublicKeyComponents {
            n: &key.n,
            e: &key.e,
        }
        .verify(
            &RSA_PKCS1_2048_8192_SHA256,
            format!("{head}.{body}").as_bytes(),
            &sig_bytes,
        )
        .map_err(|_| forged("signature"))?;
        let claims = json(body).ok_or(forged("not a token"))?;
        let channel = activity["channelId"].as_str().unwrap_or_default();
        let time = |k: &str| claims[k].as_i64();
        let service = claims["serviceurl"]
            .as_str()
            .or(claims["serviceUrl"].as_str());
        let checks = [
            (claims["iss"] == ISSUER, "issuer"),
            (
                claims["aud"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&self.app_id)),
                "audience",
            ),
            (time("exp").is_some_and(|t| now < t + SKEW), "expired"),
            (time("nbf").is_none_or(|t| now > t - SKEW), "not valid yet"),
            (channel == "msteams", "channel"),
            (key.endorsed.iter().any(|e| e == channel), "endorsement"),
            (
                service.is_some() && service == activity["serviceUrl"].as_str(),
                "address",
            ),
        ];
        match checks.iter().find(|(ok, _)| !ok) {
            Some((_, why)) => Err(forged(why)),
            None => Ok(()),
        }
    }

    // -------------------------------------------------------------- answering

    async fn bearer(&self) -> Sent<String> {
        if let Some((until, t)) = &*lock(&self.token) {
            if Instant::now() < *until {
                return Ok(t.clone());
            }
        }
        let proof = self.proof(read_secret(&self.home, &self.secret_env))?;
        let (t, life) = self.ask_token(&proof).await.map_err(|(why, status)| {
            let who = match proof {
                Proof::Secret(_) => String::new(),
                Proof::Identity(_) => format!(" to the pod's identity for app {}", self.app_id),
            };
            format!("Microsoft gives no token{who} ({why}, HTTP {status})")
        })?;
        // Renewed five minutes before its end.
        let until = Instant::now() + Duration::from_secs(life.saturating_sub(300).max(30));
        *lock(&self.token) = Some((until, t.clone()));
        Ok(t)
    }

    /// When Microsoft last called this app, since the start.
    pub fn heard(&self) -> Option<i64> {
        Some(self.heard.load(Ordering::Relaxed)).filter(|t| *t > 0)
    }

    /// The secret when there is one, the pod's identity otherwise.
    pub fn proof(&self, secret: Option<String>) -> Result<Proof, String> {
        if let Some(secret) = secret.filter(|s| !s.trim().is_empty()) {
            return Ok(Proof::Secret(secret));
        }
        let Some(file) = &self.identity_file else {
            return Err(format!("{} is not set", self.secret_env));
        };
        // Read at each request: Kubernetes renews it.
        std::fs::read_to_string(file)
            .ok()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .map(Proof::Identity)
            .ok_or_else(|| "the token file of the pod's identity cannot be read".to_owned())
    }

    /// A token and how long it lives, seconds; or why Microsoft gives none, and the HTTP status.
    pub async fn ask_token(&self, proof: &Proof) -> Result<(String, u64), (String, u16)> {
        // In a block: the serializer must be gone before the request is awaited.
        let form = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("grant_type", "client_credentials")
                .append_pair("client_id", &self.app_id)
                .append_pair("scope", SCOPE);
            match proof {
                Proof::Secret(secret) => form.append_pair("client_secret", secret),
                Proof::Identity(assertion) => form
                    .append_pair(
                        "client_assertion_type",
                        "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                    )
                    .append_pair("client_assertion", assertion),
            };
            form.finish()
        };
        let r = self
            .http
            .post(format!(
                "{}/{}/oauth2/v2.0/token",
                self.login_url, self.tenant
            ))
            .timeout(TIMEOUT)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await
            .map_err(|_| ("unreachable".to_owned(), 0))?;
        let status = r.status().as_u16();
        let v: Value = r
            .bytes()
            .await
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let Some(t) = v["access_token"].as_str() else {
            // `error` is a name (`invalid_client`), and the numbers say more; the description may repeat what was sent.
            let why = match v["error_codes"][0].as_u64() {
                Some(n) => format!("AADSTS{n}"),
                None => v["error"].as_str().unwrap_or("no reason").to_owned(),
            };
            return Err((why, status));
        };
        Ok((t.to_owned(), v["expires_in"].as_u64().unwrap_or(3600)))
    }

    /// Sends or changes an activity of the conversation; gives its id. As for Slack, only what was surely not taken is
    /// sent again.
    async fn send(&self, to: &Place, change: Option<&str>, activity: Value) -> Sent<String> {
        let mut url = url::Url::parse(&to.service).map_err(|_| "no address".to_owned())?;
        if self.real && url.scheme() != "https" {
            return Err("the address is not https".into());
        }
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| "no address".to_owned())?;
            path.pop_if_empty();
            path.extend(["v3", "conversations", &to.thread, "activities"]);
            if let Some(id) = change {
                path.push(id);
            }
        }
        let method = if change.is_some() {
            Method::PUT
        } else {
            Method::POST
        };
        for turn in 1..=TRIES {
            let got = self
                .http
                .request(method.clone(), url.clone())
                .timeout(TIMEOUT)
                .bearer_auth(self.bearer().await?)
                .header(header::CONTENT_TYPE, "application/json")
                .body(activity.to_string())
                .send()
                .await;
            let wait = match got {
                Err(e) if e.is_connect() && turn < TRIES => 1 << turn,
                Err(_) => return Err("Teams does not answer".into()),
                Ok(r) if r.status().as_u16() == 429 && turn < TRIES => {
                    let after = r.headers().get(header::RETRY_AFTER);
                    let after = after.and_then(|v| v.to_str().ok()?.parse().ok());
                    after.unwrap_or(1u64 << turn).min(MAX_RETRY_AFTER)
                }
                Ok(r) if r.status().is_success() => {
                    let v: Value = r
                        .bytes()
                        .await
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .unwrap_or_default();
                    return Ok(v["id"].as_str().unwrap_or_default().to_owned());
                }
                Ok(r) => {
                    let status = r.status().as_u16();
                    if status == 401 {
                        *lock(&self.token) = None;
                        if turn == 1 {
                            continue;
                        }
                    }
                    return Err(format!("Teams refused the message (HTTP {status})"));
                }
            };
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
        Err("too many requests".into())
    }

    /// An address of the company's files at Microsoft (OneDrive, SharePoint), which holds its own right to be used.
    fn drive(&self, url: &str) -> Option<url::Url> {
        let u = url::Url::parse(url).ok()?;
        let ok = if self.real {
            let host = u.host_str().unwrap_or_default();
            u.scheme() == "https" && u.port().is_none() && host.ends_with(".sharepoint.com")
        } else {
            url::Url::parse(&self.login_url).is_ok_and(|a| a.origin() == u.origin())
        };
        (ok && u.username().is_empty()).then_some(u)
    }

    /// An address of the service that signed the call: the only one that gets neo's token.
    fn service(&self, at: &Place, url: &str) -> Option<url::Url> {
        let u = url::Url::parse(url).ok()?;
        let same = url::Url::parse(&at.service).is_ok_and(|s| s.origin() == u.origin());
        (same && (!self.real || u.scheme() == "https") && u.username().is_empty()).then_some(u)
    }

    /// Puts an accepted file where Teams said, then shows it in the chat.
    async fn put(&self, to: &Place, info: &Value, name: &str, data: Vec<u8>) -> Sent<()> {
        let word = |k: &str| info[k].as_str().unwrap_or_default();
        let (Some(url), Some(shown)) = (
            self.drive(word("uploadUrl")),
            self.drive(word("contentUrl")),
        ) else {
            return Err("the address of the file is not one of Microsoft".into());
        };
        let n = data.len();
        let r = self
            .http
            .put(url)
            .timeout(TRANSFER)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(
                header::CONTENT_RANGE,
                format!("bytes 0-{}/{n}", n.saturating_sub(1)),
            )
            .body(data)
            .send()
            .await
            .map_err(|_| "Microsoft does not take the file (no answer)".to_owned())?;
        if !r.status().is_success() {
            return Err(format!(
                "Microsoft does not take the file (HTTP {})",
                r.status().as_u16()
            ));
        }
        let card = json!({
            "contentType": FILE_THERE, "contentUrl": shown.as_str(), "name": name,
            "content": {"uniqueId": info["uniqueId"], "fileType": info["fileType"]},
        });
        let activity = json!({"type": "message", "attachments": [card]});
        self.send(to, None, activity).await.map(drop)
    }
}

fn read_key(k: &Value) -> Option<Key> {
    (k["kty"] == "RSA").then_some(())?;
    Some(Key {
        id: k["kid"].as_str()?.to_owned(),
        n: b64(k["n"].as_str()?)?,
        e: b64(k["e"].as_str()?)?,
        endorsed: k["endorsements"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    })
}

fn said(text: &str) -> Value {
    json!({"type": "message", "textFormat": "markdown", "text": text})
}

/// An Adaptive Card holding `parts`.
fn adaptive(parts: Vec<Value>, more: Value) -> Value {
    let mut card = json!({
        "type": "AdaptiveCard", "version": "1.4",
        "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
        "body": parts,
    });
    if let (Some(c), Value::Object(m)) = (card.as_object_mut(), more) {
        c.extend(m);
    }
    card
}

fn block(text: &str, title: bool) -> Value {
    json!({
        "type": "TextBlock", "text": text, "wrap": true,
        "weight": if title { "Bolder" } else { "Default" },
    })
}

/// The action itself, in fixed width: a card reads no code block.
fn detail_blocks(detail: &str) -> Vec<Value> {
    let mut code = false;
    let mut out: Vec<Value> = Vec::new();
    let mut now = String::new();
    let flush = |now: &mut String, code: bool, out: &mut Vec<Value>| {
        if !now.trim().is_empty() {
            let mut b = block(now.trim_end(), false);
            if code {
                // A `RichTextBlock` reads no Markdown: what is shown is what would run.
                b = json!({
                    "type": "RichTextBlock",
                    "inlines": [{"type": "TextRun", "text": now.trim_end(), "fontType": "Monospace"}],
                });
            }
            out.push(b);
        }
        now.clear();
    };
    for line in detail.lines() {
        if line == "```" {
            flush(&mut now, code, &mut out);
            code = !code;
        } else {
            now.push_str(line);
            now.push('\n');
        }
    }
    flush(&mut now, code, &mut out);
    out
}

fn full_card(key: &str, title: &str, detail: &str, yes: &str, no: &str) -> Value {
    let button = |verb: &str, text: &str, style: &str| json!({"type": "Action.Execute", "title": text, "verb": verb, "style": style, "data": {"key": key}});
    let mut parts = vec![block(title, true)];
    parts.extend(detail_blocks(detail));
    adaptive(
        parts,
        json!({"actions": [button("neo_yes", yes, "positive"), button("neo_no", no, "destructive")]}),
    )
}

fn attached(card: Value) -> Value {
    json!({
        "type": "message",
        "attachments": [{"contentType": "application/vnd.microsoft.card.adaptive", "content": card}],
    })
}

#[async_trait::async_trait]
impl Platform for Teams {
    fn max_chars(&self) -> usize {
        MAX_CHARS
    }

    async fn say(&self, to: &Place, text: &str) -> Sent<()> {
        self.send(to, None, said(text)).await.map(drop)
    }

    async fn say_rated(&self, to: &Place, text: &str, key: &str) -> Sent<()> {
        let button = |verb: &str, thumb: &str| json!({"type": "Action.Execute", "title": thumb, "verb": verb, "data": {"key": key}});
        let card = adaptive(
            vec![],
            json!({"actions": [button("neo_good", "👍"), button("neo_bad", "👎")]}),
        );
        let mut answer = said(text);
        answer["attachments"] = attached(card)["attachments"].take();
        self.send(to, None, answer).await.map(drop)
    }

    /// Teams shows it to the whole thread: nothing said this way is private.
    async fn aside(&self, to: &Place, _: &str, text: &str) -> Sent<()> {
        self.say(to, text).await
    }

    async fn card(&self, to: &Place, _: &str, card: &Card) -> Sent<String> {
        let shown = if to.private {
            full_card(&card.key, &card.title, &card.detail, &card.yes, &card.no)
        } else {
            // Teams asks neo for the card of the person who asked; the others see this one.
            adaptive(
                vec![block(&card.public, false)],
                json!({"refresh": {
                    "action": {"type": "Action.Execute", "title": "neo", "verb": "neo_show", "data": {"key": card.key}},
                    "userIds": [to.person],
                }}),
            )
        };
        self.send(to, None, attached(shown)).await
    }

    async fn card_end(&self, to: &Place, posted: &str, text: &str) -> Sent<()> {
        let card = adaptive(detail_blocks(text), json!({}));
        self.send(to, Some(posted), attached(card)).await.map(drop)
    }

    async fn fetch(&self, at: &Place, file: &Incoming, max: usize) -> Result<Vec<u8>, Missed> {
        let ask = if file.signed {
            let url = self.service(at, &file.url).ok_or(Missed::NotGiven)?;
            let token = self.bearer().await.map_err(|_| Missed::Failed)?;
            self.http.get(url).bearer_auth(token)
        } else {
            self.http
                .get(self.drive(&file.url).ok_or(Missed::NotGiven)?)
        };
        let r = ask
            .timeout(TRANSFER)
            .send()
            .await
            .map_err(|_| Missed::Failed)?;
        match r.status().as_u16() {
            200 => capped(r, max).await,
            300..=399 | 401 | 403 | 404 | 410 => Err(Missed::NotGiven),
            _ => Err(Missed::Failed),
        }
    }

    /// Teams keeps the files in the person's own OneDrive: they are asked first ([`consented`]).
    async fn give(&self, to: &Place, file: &Outgoing) -> Result<Given, Missed> {
        let context = json!({"key": file.key});
        let card = json!({
            "contentType": FILE_ASKED, "name": file.name,
            "content": {
                "description": file.name, "sizeInBytes": file.data.len(),
                "acceptContext": context, "declineContext": context,
            },
        });
        self.send(to, None, json!({"type": "message", "attachments": [card]}))
            .await
            .map(|_| Given::Asked)
            .map_err(|_| Missed::Failed)
    }

    async fn working(&self, to: &Place, _: &str, on: bool) {
        if on {
            let _ = self.send(to, None, json!({"type": "typing"})).await;
        }
    }
}

// ------------------------------------------------------------------ what comes in

pub fn routes() -> Router<AppState> {
    Router::new().route(PATH, post(called).layer(DefaultBodyLimit::max(MAX_BODY)))
}

fn refuse(status: StatusCode, why: &str) -> Response {
    (status, Json(json!({"detail": why}))).into_response()
}

async fn called(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(teams) = app.chat.teams.clone() else {
        return refuse(StatusCode::NOT_FOUND, "not found");
    };
    let token = crate::routes_auth::bearer(&headers).filter(|t| t.len() < 16 * 1024);
    let (Some(token), Ok(v)) = (token, serde_json::from_slice::<Value>(&body)) else {
        return refuse(StatusCode::UNAUTHORIZED, "a token of Microsoft is required");
    };
    match teams.verify(token, &v, crate::app::now_secs()).await {
        Ok(()) => {}
        Err(Refused::Unavailable) => {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "try again later")
        }
        Err(Refused::Forged(why)) => {
            app.governance
                .audit("teams", "chat.call", "", "denied", json!({"why": why}));
            return refuse(StatusCode::FORBIDDEN, "this token proves nothing here");
        }
    }
    // Another company may add the app to its own Teams: signed by Microsoft too, and nothing to do here.
    let tenant = v
        .pointer("/channelData/tenant/id")
        .or(v.pointer("/conversation/tenantId"))
        .and_then(Value::as_str);
    if !tenant.is_some_and(|t| t.eq_ignore_ascii_case(&teams.tenant)) {
        return refuse(StatusCode::FORBIDDEN, "not this organization");
    }
    teams.heard.store(crate::app::now_secs(), Ordering::Relaxed);
    match v["type"].as_str() {
        Some("message") => {
            if let Some(m) = message(&v, &teams.tenant) {
                receive(&app, m).await;
            }
            StatusCode::OK.into_response()
        }
        Some("invoke") if v["name"] == "adaptiveCard/action" => {
            Json(pressed(&app, &v, &teams.tenant).await).into_response()
        }
        Some("invoke") if v["name"] == "fileConsent/invoke" => {
            consented(&app, teams, v);
            Json(json!({})).into_response()
        }
        // Another kind of invoke: said so, or Teams shows an error to nobody's benefit.
        Some("invoke") => StatusCode::NOT_IMPLEMENTED.into_response(),
        _ => StatusCode::OK.into_response(),
    }
}

/// Who, and where, by the ids Microsoft vouches for.
fn origin(v: &Value, tenant: &str) -> Option<(ChatAccount, Place)> {
    let word = |p: &str| {
        v.pointer(p)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() < 1000)
    };
    let conversation = word("/conversation/id")?;
    let private = word("/conversation/conversationType") == Some("personal");
    let (channel, thread) = if private {
        (conversation.to_owned(), conversation.to_owned())
    } else {
        let base = conversation.split(";messageid=").next().unwrap_or_default();
        let thread = if conversation.contains(";messageid=") {
            conversation.to_owned()
        } else if word("/conversation/conversationType") == Some("channel") {
            format!("{conversation};messageid={}", word("/id")?)
        } else {
            // A group chat has no threads.
            conversation.to_owned()
        };
        (
            word("/channelData/channel/id").unwrap_or(base).to_owned(),
            thread,
        )
    };
    let who = ChatAccount {
        platform: NAME.into(),
        team: tenant.to_owned(),
        // The id of the person in the directory; a guest of the chat without one is nobody here.
        account: word("/from/aadObjectId")?.to_ascii_lowercase(),
        name: super::clean_name(word("/from/name").unwrap_or_default()),
    };
    let place = Place {
        team: tenant.to_owned(),
        channel,
        thread,
        private,
        service: word("/serviceUrl")?.to_owned(),
        person: word("/from/id")?.to_owned(),
    };
    Some((who, place))
}

fn message(v: &Value, tenant: &str) -> Option<Message> {
    let (from, place) = origin(v, tenant)?;
    let id = v["id"].as_str()?.to_owned();
    let bot = v.pointer("/recipient/id").and_then(Value::as_str);
    let mut text = v["text"].as_str().unwrap_or_default().to_owned();
    // Only the mentions of the bot go: the entities say which they are, the text could say anything.
    for e in v["entities"].as_array().into_iter().flatten() {
        let ours =
            e["type"] == "mention" && e.pointer("/mentioned/id").and_then(Value::as_str) == bot;
        if let Some(t) = e["text"].as_str().filter(|t| ours && !t.is_empty()) {
            text = text.replacen(t, "", 1);
        }
    }
    // The same text again, as HTML, comes as an attachment; so do the cards and the messages someone quotes.
    let files = v["attachments"].as_array().into_iter().flatten();
    let files = files.filter_map(|x| file_of(x, place.private)).collect();
    Some(Message {
        event: format!("{}/{id}", place.thread),
        id,
        from,
        text: text.replace("<br>", "\n").replace("&nbsp;", " "),
        place,
        files,
    })
}

/// The file an attachment is, if it is one. In a channel, Teams gives none to an app: only its name is known.
fn file_of(x: &Value, private: bool) -> Option<Incoming> {
    let word = |p: &str| x.pointer(p).and_then(Value::as_str).unwrap_or_default();
    let kind = word("/contentType");
    let picture = kind.starts_with("image/");
    let url = match kind {
        FILE_HERE => word("/content/downloadUrl"),
        _ if picture => word("/contentUrl"),
        "reference" => "",
        _ => return None,
    };
    let name = match word("/name") {
        "" if picture => "image",
        n => n,
    };
    Some(Incoming {
        name: name.to_owned(),
        mime: if picture {
            kind.to_owned()
        } else {
            String::new()
        },
        size: None,
        url: if private || picture { url } else { "" }.to_owned(),
        signed: picture,
    })
}

/// The person takes a file neo offered, or not. Teams waits a few seconds for the answer: the bytes follow it.
fn consented(app: &AppState, teams: std::sync::Arc<Teams>, v: Value) {
    let app = app.clone();
    tokio::spawn(async move {
        let Some((who, place)) = origin(&v, &teams.tenant) else {
            return;
        };
        let word = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or_default();
        let yes = word("/value/action") == "accept";
        let key = word("/value/context/key");
        let got = super::files::taken(&app, &who, &place, key, yes).await;
        if !yes {
            return;
        }
        let sent = match got {
            Some((name, data)) => {
                teams
                    .put(&place, &v["value"]["uploadInfo"], &name, data)
                    .await
            }
            None => Err(String::new()),
        };
        let Err(why) = sent else { return };
        if !why.is_empty() {
            app.sessions
                .log
                .warn(&format!("teams: a file was not given ({why})"));
        }
        let text = super::t(
            &app.config.chat,
            "This file could not be given here. You find it in neo.",
            "Ce fichier n'a pas pu être donné ici. Vous le trouverez dans neo.",
        );
        let _ = teams.say(&place, text).await;
    });
}

/// A button, or Teams asking for the card of a person.
async fn pressed(app: &AppState, v: &Value, tenant: &str) -> Value {
    let c = &app.config.chat;
    let told = |text: &str| json!({"statusCode": 200, "type": "application/vnd.microsoft.activity.message", "value": text});
    let shown = |card: Value| json!({"statusCode": 200, "type": "application/vnd.microsoft.card.adaptive", "value": card});
    let Some((who, place)) = origin(v, tenant) else {
        return told("?");
    };
    let word = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or_default();
    let key = word("/value/action/data/key");
    match word("/value/action/verb") {
        "neo_show" => match card_for(app, NAME, &place.channel, &who.account, key) {
            Some((title, detail)) => shown(full_card(
                key,
                &title,
                &detail,
                super::t(c, "Approve once", "Approuver une fois"),
                super::t(c, "Refuse", "Refuser"),
            )),
            None => told(super::t(
                c,
                "This card does not wait any more.",
                "Cette carte n'attend plus.",
            )),
        },
        verb @ ("neo_good" | "neo_bad") => {
            let done = rate_click(app, &who, key, verb == "neo_good").await;
            told(&done.unwrap_or_else(|why| why))
        }
        verb @ ("neo_yes" | "neo_no") => {
            let yes = verb == "neo_yes";
            match click(app, &who, &place.channel, key, yes).await {
                Ok(()) => shown(adaptive(
                    vec![block(
                        if yes {
                            super::t(c, "✅ Approved", "✅ Approuvé")
                        } else {
                            super::t(c, "⛔ Refused", "⛔ Refusé")
                        },
                        false,
                    )],
                    json!({}),
                )),
                Err(why) => told(&why),
            }
        }
        _ => told("?"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_message_is_read_by_its_entities() {
        let v = json!({
            "type": "message", "id": "17", "serviceUrl": "https://smba.trafficmanager.net/emea/",
            "from": {"id": "29:abc", "name": "Ann <b>", "aadObjectId": "AAAA-1"},
            "recipient": {"id": "28:bot"},
            "conversation": {"id": "19:c@thread.tacv2;messageid=12", "conversationType": "channel"},
            "channelData": {"channel": {"id": "19:c@thread.tacv2"}},
            "text": "<at>neo</at> ask <at>Bob</at>&nbsp;now",
            "entities": [
                {"type": "mention", "text": "<at>Bob</at>", "mentioned": {"id": "29:bob"}},
                {"type": "mention", "text": "<at>neo</at>", "mentioned": {"id": "28:bot"}},
            ],
            "attachments": [{"contentType": "text/html"}],
        });
        let m = message(&v, "t").unwrap();
        assert_eq!(m.text.trim(), "ask <at>Bob</at> now");
        assert_eq!(m.place.channel, "19:c@thread.tacv2");
        assert_eq!(m.place.thread, "19:c@thread.tacv2;messageid=12");
        assert_eq!(
            (m.from.account.as_str(), m.from.name.as_str()),
            ("aaaa-1", "Ann b")
        );
        assert!(!m.place.private && m.files.is_empty());
        // Nobody of the directory: nobody.
        let mut guest = v.clone();
        guest["from"]["aadObjectId"] = Value::Null;
        assert!(message(&guest, "t").is_none());
    }

    #[test]
    fn a_card_shows_the_action_as_it_is() {
        let card = full_card(
            "k",
            "Run",
            "```\nrm **x** [a](b)\n```\n[See](https://neo)",
            "Yes",
            "No",
        );
        assert_eq!(card["body"][1]["inlines"][0]["text"], "rm **x** [a](b)");
        assert_eq!(card["body"][2]["text"], "[See](https://neo)");
        assert_eq!(card["actions"][0]["data"]["key"], "k");
    }

    #[test]
    fn a_file_comes_from_sharepoint_and_the_token_goes_to_the_service_alone() {
        let t = Teams::new(&TeamsSettings::default(), Path::new("/nowhere"));
        assert!(t
            .drive("https://acme-my.sharepoint.com/personal/ann/_layouts/15/download.aspx?x=1")
            .is_some());
        for bad in [
            "http://acme.sharepoint.com/a",
            "https://sharepoint.com.evil.example/a",
            "https://evilsharepoint.com/a",
            "https://acme.sharepoint.com:444/a",
            "https://169.254.169.254/latest",
        ] {
            assert!(t.drive(bad).is_none(), "{bad}");
        }
        let at = Place {
            team: String::new(),
            channel: String::new(),
            thread: String::new(),
            private: true,
            service: "https://smba.trafficmanager.net/emea/".into(),
            person: String::new(),
        };
        assert!(t
            .service(
                &at,
                "https://smba.trafficmanager.net/emea/v3/attachments/1/views/original"
            )
            .is_some());
        assert!(t
            .service(&at, "https://evil.trafficmanager.net/emea/v3")
            .is_none());
        assert!(t
            .service(&at, "http://smba.trafficmanager.net/emea/v3")
            .is_none());
    }

    #[test]
    fn a_channel_gives_only_the_name_of_a_file() {
        let f = json!({"contentType": FILE_HERE, "name": "a.pdf", "content": {"downloadUrl": "https://x"}});
        assert_eq!(file_of(&f, true).unwrap().url, "https://x");
        assert_eq!(file_of(&f, false).unwrap().url, "");
        for other in [
            "text/html",
            "messageReference",
            "application/vnd.microsoft.card.adaptive",
        ] {
            assert!(file_of(&json!({"contentType": other}), true).is_none());
        }
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[tokio::test]
    async fn without_a_secret_the_pods_identity_is_shown_to_microsoft() {
        let sent = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = sent.clone();
        let app = Router::new().fallback(move |body: String| {
            let kept = kept.clone();
            async move {
                lock(&kept).push(body);
                Json(json!({"access_token": "bot-token", "expires_in": 3600}))
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let login_url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let dir = tempfile::tempdir().unwrap();
        let cfg = TeamsSettings {
            app_id: "bot-app".into(),
            tenant_id: "tenant".into(),
            login_url,
            ..TeamsSettings::default()
        };
        let mut teams = Teams::new(&cfg, dir.path());
        teams.identity_file = None;
        let none = teams.proof(None).err().unwrap();
        assert_eq!(none, "TEAMS_APP_SECRET is not set");

        let file = dir.path().join("token");
        std::fs::write(&file, "projected\n").unwrap();
        teams.identity_file = Some(file.clone());
        // A secret still wins: existing installations do not change.
        assert!(matches!(
            teams.proof(Some("hush".into())),
            Ok(Proof::Secret(_))
        ));
        let proof = teams.proof(None).unwrap();
        assert_eq!(teams.ask_token(&proof).await.unwrap().0, "bot-token");
        let body = lock(&sent).pop().unwrap();
        assert!(body.contains("client_assertion=projected&") || body.ends_with("=projected"));
        assert!(body.contains("client_id=bot-app") && !body.contains("client_secret"));

        std::fs::remove_file(&file).unwrap();
        assert!(teams.proof(None).err().unwrap().contains("cannot be read"));
    }
}
