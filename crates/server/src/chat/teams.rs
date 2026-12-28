//! Microsoft Teams: Microsoft calls `POST /api/chat/teams`, neo answers through its Bot Connector.
//!
//! Every call carries a token Microsoft signs. Checked, in this order, before the body means anything: the signature
//! (RS256, by a key Microsoft publishes and endorses for Teams), the issuer, the audience (this app), the validity, and
//! that the address to answer at is the one that was signed. Then the tenant: the one of the company, no other.

use std::path::{Path, PathBuf};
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

use super::{card_for, click, lock, receive, Card, Message, Place, Platform, Sent};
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

/// A key Microsoft signs with.
#[derive(Clone)]
struct Key {
    id: String,
    n: Vec<u8>,
    e: Vec<u8>,
    /// The channels it signs for.
    endorsed: Vec<String>,
}

pub struct Teams {
    http: reqwest::Client,
    app_id: String,
    tenant: String,
    secret_env: String,
    home: PathBuf,
    keys_url: String,
    login_url: String,
    /// The tests talk to a server of their own.
    real: bool,
    keys: Mutex<Option<(Instant, Vec<Key>)>>,
    /// The token neo answers with, and until when it is good.
    token: Mutex<Option<(Instant, String)>>,
}

#[derive(Debug, PartialEq, Eq)]
enum Refused {
    /// Not Microsoft, or not for this app.
    Forged(&'static str),
    /// The keys cannot be read: nothing can be believed.
    Unavailable,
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
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            app_id: cfg.app_id.to_ascii_lowercase(),
            tenant: cfg.tenant_id.to_ascii_lowercase(),
            secret_env: cfg.secret_env.clone(),
            home: home.to_path_buf(),
            keys_url: or(&cfg.keys_url, KEYS),
            login_url: or(&cfg.login_url, LOGIN),
            real,
            keys: Mutex::new(None),
            token: Mutex::new(None),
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
        let secret = read_secret(&self.home, &self.secret_env)
            .ok_or_else(|| format!("{} is not set", self.secret_env))?;
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "client_credentials")
            .append_pair("client_id", &self.app_id)
            .append_pair("client_secret", &secret)
            .append_pair("scope", SCOPE)
            .finish();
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
            .map_err(|_| "Microsoft gives no token (no answer)".to_owned())?;
        let status = r.status().as_u16();
        let v: Value = r
            .bytes()
            .await
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let Some(t) = v["access_token"].as_str() else {
            // `error` is a name (`invalid_client`); the description may repeat what was sent.
            let why = v["error"].as_str().unwrap_or("no reason").to_owned();
            return Err(format!("Microsoft gives no token ({why}, HTTP {status})"));
        };
        let life = v["expires_in"].as_u64().unwrap_or(3600);
        // Renewed five minutes before its end.
        let until = Instant::now() + Duration::from_secs(life.saturating_sub(300).max(30));
        *lock(&self.token) = Some((until, t.to_owned()));
        Ok(t.to_owned())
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
    let files = v["attachments"].as_array().is_some_and(|a| {
        // The same text again, as HTML, comes as an attachment.
        a.iter().any(|x| x["contentType"] != "text/html")
    });
    Some(Message {
        event: format!("{}/{id}", place.thread),
        id,
        from,
        text: text.replace("<br>", "\n").replace("&nbsp;", " "),
        place,
        files,
    })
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
        assert!(!m.place.private && !m.files);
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
}
