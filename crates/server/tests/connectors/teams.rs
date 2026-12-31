//! Teams: the relay between neo and Microsoft, and the scenarios.
//!
//! What a person writes and presses is always simulated here: Microsoft calls a public address, which a test does not
//! have, and no API of theirs acts as a person for a bot. The relay therefore publishes one more key beside those of
//! Microsoft, and signs with it. Everything neo then does in Teams is real, with a real token.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{RawQuery, State};
use axum::http::{header, HeaderMap, Method, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use http_body_util::BodyExt;
use neo_store::chat_config::ChatChannel;
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::bench::{
    check, made_for_tests, settings, tag, wait, wait_for, Call, Calls, Step, Suite,
};
use crate::microsoft::{public_key, token};
use crate::support::{
    self, can_write, now, ran, start_in, text, tool_call, writes_a_file, Srv, LOGIN,
};
use crate::teams_double as double;

const KEYS: &str = "https://login.botframework.com/v1/.well-known/keys";
const LOGIN_URL: &str = "https://login.microsoftonline.com";
const SERVICE: &str = "https://smba.trafficmanager.net/teams";
const SCOPE: &str = "https://api.botframework.com/.default";
/// The key the relay adds.
const OURS: &str = "neo-relay";
const SOON: Duration = Duration::from_secs(30);
const QUIET: Duration = Duration::from_secs(2);

// ------------------------------------------------------------------ the relay

#[derive(Clone, Copy, Debug)]
enum Fault {
    /// Microsoft never sees the call.
    Status(u16, Option<u64>),
    /// Teams does it, and neo never knows.
    AnswerLost,
}

/// Something neo sent to a conversation.
#[derive(Clone)]
struct Sent {
    method: Method,
    /// After `v3/conversations/`, decoded.
    path: String,
    body: Value,
    status: u16,
    got: Value,
}

#[derive(Default)]
struct Seen {
    faults: VecDeque<Fault>,
    sent: Vec<Sent>,
    /// Every activity that is now in Teams because of this run: `(conversation, id)`.
    made: Vec<(String, String)>,
    published: Vec<String>,
}

struct Site {
    keys: String,
    login: String,
    service: String,
    app: String,
    tenant: String,
    secret: String,
    team: String,
    channel: String,
    person: String,
    double: Option<double::Double>,
}

struct Relay {
    addr: SocketAddr,
    keys: String,
    login: String,
    service: String,
    http: reqwest::Client,
    calls: Calls,
    seen: Mutex<Seen>,
}

/// The id of a call, wherever Microsoft puts it.
fn id_of(headers: &HeaderMap, v: &Value) -> String {
    let names = [
        "ms-cv",
        "x-ms-request-id",
        "x-ms-correlation-request-id",
        "request-id",
    ];
    let head = names.iter().find_map(|n| headers.get(*n)?.to_str().ok());
    head.or(v["correlation_id"].as_str())
        .unwrap_or_default()
        .to_owned()
}

fn decoded(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// A path without the ids of the conversation.
fn short(path: &str) -> &'static str {
    if path.contains("/oauth2/") {
        "token"
    } else if path.contains("/pagedmembers") {
        "members"
    } else if path.contains("/activities") {
        "activities"
    } else if path.contains("/teams/") {
        "team"
    } else if path.ends_with("/keys") {
        "keys"
    } else {
        "conversations"
    }
}

impl Relay {
    async fn start(site: &Site, calls: Calls) -> Arc<Relay> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let r = Arc::new(Relay {
            addr: listener.local_addr().unwrap(),
            keys: site.keys.clone(),
            login: site.login.clone(),
            service: site.service.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
            calls,
            seen: Mutex::default(),
        });
        let app = Router::new().fallback(passed_on).with_state(r.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        r
    }

    fn fault(&self, fault: Fault) {
        self.seen.lock().unwrap().faults.push_back(fault);
    }

    /// Asks Microsoft, and notes the call.
    async fn ask(
        &self,
        verb: Method,
        url: &str,
        headers: HeaderMap,
        body: Bytes,
    ) -> Option<(StatusCode, HeaderMap, Value)> {
        let path = url::Url::parse(url).ok()?.path().to_owned();
        let sent = self
            .http
            .request(verb.clone(), url)
            .headers(headers)
            .body(body.clone())
            .send()
            .await;
        let mut call = Call {
            method: format!("{verb}:{}", short(&path)),
            status: 0,
            error: "no_answer".into(),
            id: String::new(),
            provoked: false,
        };
        let Ok(resp) = sent else {
            self.calls.add(call);
            return None;
        };
        let (status, heads) = (resp.status(), resp.headers().clone());
        let v: Value =
            serde_json::from_slice(&resp.bytes().await.unwrap_or_default()).unwrap_or_default();
        call.status = status.as_u16();
        // `error` is a name for the sign-in, an object for the connector.
        call.error = v["error"]
            .as_str()
            .or(v["error"]["code"].as_str())
            .unwrap_or_default()
            .to_owned();
        call.id = id_of(&heads, &v);
        self.calls.add(call);
        if verb == Method::POST && status.is_success() {
            let path = decoded(&path);
            let at = path
                .split_once("v3/conversations")
                .map(|(_, p)| p.trim_matches('/'));
            let made = match at {
                Some("") => v["id"].as_str().zip(v["activityId"].as_str()),
                Some(p) => p.strip_suffix("/activities").zip(v["id"].as_str()),
                None => None,
            };
            let typing =
                serde_json::from_slice::<Value>(&body).is_ok_and(|b| b["type"] == "typing");
            if let Some((c, a)) = made.filter(|(_, a)| !a.is_empty() && !typing) {
                self.seen
                    .lock()
                    .unwrap()
                    .made
                    .push((c.to_owned(), a.to_owned()));
            }
        }
        Some((status, heads, v))
    }

    fn sent(&self, conversation: &str, method: &Method) -> Vec<Sent> {
        let g = self.seen.lock().unwrap();
        let of = |s: &&Sent| {
            s.method == *method && s.path.starts_with(conversation) && s.body["type"] != "typing"
        };
        g.sent.iter().filter(of).cloned().collect()
    }
}

async fn passed_on(
    State(r): State<Arc<Relay>>,
    verb: Method,
    uri: Uri,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path();
    let mut heads = HeaderMap::new();
    for h in [header::AUTHORIZATION, header::CONTENT_TYPE] {
        if let Some(v) = headers.get(&h) {
            heads.insert(h, v.clone());
        }
    }
    if path == "/keys" {
        let Some((_, _, mut v)) = r.ask(verb, &r.keys, heads, body).await else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let Some(all) = v["keys"].as_array_mut() else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        // Of those endorsed for Teams.
        let teams = |k: &&Value| {
            k["endorsements"]
                .as_array()
                .is_some_and(|e| e.iter().any(|x| x == "msteams"))
        };
        let ids = all
            .iter()
            .filter(teams)
            .filter_map(|k| k["kid"].as_str().map(str::to_owned))
            .collect();
        r.seen.lock().unwrap().published = ids;
        all.push(public_key(OURS, "msteams"));
        return Json(v).into_response();
    }
    if path.starts_with("/drive/") {
        // The stand-in only: a program has no OneDrive.
        let base = r.login.trim_end_matches("/login");
        for h in [header::CONTENT_RANGE] {
            if let Some(v) = headers.get(&h) {
                heads.insert(h, v.clone());
            }
        }
        let ask = r.http.request(verb, format!("{base}{path}"));
        return match ask.headers(heads).body(body).send().await {
            Ok(got) => (got.status(), got.bytes().await.unwrap_or_default()).into_response(),
            Err(_) => StatusCode::BAD_GATEWAY.into_response(),
        };
    }
    let query = query.map(|q| format!("?{q}")).unwrap_or_default();
    if let Some(p) = path.strip_prefix("/login") {
        let url = format!("{}{p}{query}", r.login);
        return match r.ask(verb, &url, heads, body).await {
            Some((status, _, v)) => (status, Json(v)).into_response(),
            None => StatusCode::BAD_GATEWAY.into_response(),
        };
    }
    let Some(p) = path.strip_prefix("/service") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let sent: Value = serde_json::from_slice(&body).unwrap_or_default();
    // The sign that neo works is not worth a fault.
    let fault = if sent["type"] == "typing" {
        None
    } else {
        r.seen.lock().unwrap().faults.pop_front()
    };
    let provoked = |status: u16, error: &str| {
        r.calls.add(Call {
            method: format!("{verb}:{}", short(path)),
            status,
            error: error.to_owned(),
            id: String::new(),
            provoked: true,
        });
    };
    if let Some(Fault::Status(status, after)) = fault {
        provoked(status, "");
        let mut resp = StatusCode::from_u16(status).unwrap().into_response();
        if let Some(s) = after {
            resp.headers_mut().insert(header::RETRY_AFTER, s.into());
        }
        return resp;
    }
    let url = format!("{}{p}{query}", r.service);
    let Some((status, answered, v)) = r.ask(verb.clone(), &url, heads, body).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let at = decoded(p)
        .trim_start_matches("/v3/conversations/")
        .to_owned();
    r.seen.lock().unwrap().sent.push(Sent {
        method: verb.clone(),
        path: at,
        body: sent,
        status: status.as_u16(),
        got: v.clone(),
    });
    if matches!(fault, Some(Fault::AnswerLost)) {
        provoked(0, "answer_lost");
        let cut = futures::stream::iter([Err::<Bytes, _>(std::io::Error::other("cut"))]);
        return Body::from_stream(cut).into_response();
    }
    let mut resp = (status, Json(v)).into_response();
    if let Some(after) = answered.get(header::RETRY_AFTER) {
        resp.headers_mut()
            .insert(header::RETRY_AFTER, after.clone());
    }
    resp
}

// ------------------------------------------------------------------ the bench

struct Bench {
    suite: Suite,
    site: Site,
    relay: Arc<Relay>,
    srv: Srv,
    bearer: String,
    /// What Teams calls the person.
    member: String,
    tag: String,
    count: AtomicUsize,
}

/// A token of the app for the connector, or the name of the refusal.
async fn app_token(relay: &Relay, site: &Site, secret: &str) -> Step<String> {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "client_credentials")
        .append_pair("client_id", &site.app)
        .append_pair("client_secret", secret)
        .append_pair("scope", SCOPE)
        .finish();
    let url = format!("{}/{}/oauth2/v2.0/token", site.login, site.tenant);
    let kind = header::HeaderValue::from_static("application/x-www-form-urlencoded");
    let heads = HeaderMap::from_iter([(header::CONTENT_TYPE, kind)]);
    let got = relay.ask(Method::POST, &url, heads, form.into()).await;
    let (_, _, v) = got.ok_or("Microsoft answers")?;
    match v["access_token"].as_str() {
        Some(t) => Ok(t.to_owned()),
        None => Err(crate::bench::plain(
            v["error"].as_str().unwrap_or("no token"),
        )),
    }
}

/// The connector, called by the app itself.
async fn connector(
    relay: &Relay,
    bearer: &str,
    verb: Method,
    parts: &[&str],
    body: Value,
) -> Step<Value> {
    let mut url = url::Url::parse(&relay.service).map_err(|_| "an address of the service")?;
    url.path_segments_mut()
        .map_err(|()| "an address of the service")?
        .pop_if_empty()
        .push("v3")
        .extend(parts);
    let auth = header::HeaderValue::from_str(&format!("Bearer {bearer}")).map_err(|_| "a token")?;
    let kind = header::HeaderValue::from_static("application/json");
    let heads = HeaderMap::from_iter([(header::AUTHORIZATION, auth), (header::CONTENT_TYPE, kind)]);
    let sent = if body.is_null() {
        Bytes::new()
    } else {
        Bytes::from(body.to_string())
    };
    for turn in 0u32..5 {
        let got = relay
            .ask(verb.clone(), url.as_str(), heads.clone(), sent.clone())
            .await;
        let (status, _, v) = got.ok_or("Teams answers")?;
        if status == StatusCode::TOO_MANY_REQUESTS {
            tokio::time::sleep(Duration::from_secs(1 << turn)).await;
            continue;
        }
        check(
            status.is_success(),
            &format!("Teams accepts {verb} {}", parts[0]),
        )?;
        return Ok(v);
    }
    Err("too many requests".into())
}

async fn neo(site: &Site, relay: &Relay, secret: &str) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".env"),
        format!("TEAMS_APP_SECRET={secret}\n"),
    )
    .unwrap();
    let twice = |t: &str| vec![text(&format!("{t} one.")), text(&format!("{t} two."))];
    let routes = vec![
        ("answer", vec![text("Answer.")]),
        ("approve", writes_a_file()),
        ("refuse", writes_a_file()),
        ("repeated", twice("Repeated")),
        ("limit", vec![text("Limited.")]),
        ("expired", vec![text("Renewed.")]),
        ("broken", twice("Broken")),
        ("lost", twice("Lost")),
        ("right", twice("Right")),
        ("secret", twice("Secret")),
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
    let base = format!("http://{}", relay.addr);
    let srv = start_in(dir, routes, |c| {
        let t = &mut c.chat.teams;
        t.enabled = true;
        t.app_id = site.app.clone();
        t.tenant_id = site.tenant.clone();
        t.keys_url = format!("{base}/keys");
        t.login_url = format!("{base}/login");
        t.channels = vec![ChatChannel {
            id: site.channel.clone(),
            agent: "default".into(),
        }];
        c.chat.max_per_minute = 600;
    })
    .await;
    can_write(&srv);
    support::can_keep(&srv);
    support::link(
        &srv,
        "teams",
        &site.tenant.to_lowercase(),
        &site.person.to_lowercase(),
        LOGIN,
    )
    .await;
    srv
}

impl Bench {
    /// A thread in the test channel, on a message that stands for one of the person.
    async fn thread(&self, what: &str) -> Step<String> {
        let said = json!({"type": "message", "text": format!("[neo test {}] {what}", self.tag)});
        let body = json!({"isGroup": true, "channelData": {"channel": {"id": self.site.channel}}, "activity": said});
        let v = connector(
            &self.relay,
            &self.bearer,
            Method::POST,
            &["conversations"],
            body,
        )
        .await?;
        let id = v["id"].as_str().filter(|i| i.contains(";messageid="));
        id.map(str::to_owned)
            .ok_or_else(|| "Teams gives the id of the thread".into())
    }

    fn activity(&self, kind: &str, id: &str, thread: &str, more: Value) -> Value {
        let mut v = json!({
            "type": kind, "id": id, "channelId": "msteams", "serviceUrl": format!("http://{}/service", self.relay.addr),
            "from": {"id": self.member, "name": "Test Person", "aadObjectId": self.site.person},
            "recipient": {"id": format!("28:{}", self.site.app)},
            "conversation": {"id": thread, "conversationType": "channel"},
            "channelData": {"tenant": {"id": self.site.tenant}, "channel": {"id": self.site.channel}},
        });
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    }

    /// Microsoft calls neo, with a token signed by the key named `key`.
    async fn called(&self, srv: &Srv, key: &str, v: &Value) -> (StatusCode, Value) {
        let claims = json!({
            "iss": "https://api.botframework.com", "aud": self.site.app, "serviceurl": v["serviceUrl"],
            "nbf": now() - 10, "exp": now() + 600,
        });
        let signed = token(json!({"alg": "RS256", "kid": key}), claims);
        let req = Request::post(neo_server::chat::teams::PATH)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {signed}"))
            .body(Body::from(v.to_string()))
            .unwrap();
        let resp = neo_server::router(srv.state.clone())
            .oneshot(req)
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    async fn writes_to(&self, srv: &Srv, thread: &str, what: &str) -> Step<Value> {
        let n = self.count.fetch_add(1, Ordering::SeqCst);
        let v = self.activity(
            "message",
            &format!("relay-{}-{n}", self.tag),
            thread,
            json!({"text": what}),
        );
        check(
            self.called(srv, OURS, &v).await.0 == StatusCode::OK,
            "neo takes the message",
        )?;
        Ok(v)
    }

    async fn writes(&self, thread: &str, what: &str) -> Step<Value> {
        self.writes_to(&self.srv, thread, what).await
    }

    async fn presses(&self, thread: &str, verb: &str, key: &str) -> Step<Value> {
        let value =
            json!({"action": {"type": "Action.Execute", "verb": verb, "data": {"key": key}}});
        let more = json!({"name": "adaptiveCard/action", "value": value});
        let (s, v) = self
            .called(
                &self.srv,
                OURS,
                &self.activity("invoke", "relay-press", thread, more),
            )
            .await;
        check(s == StatusCode::OK, "neo takes the press")?;
        Ok(v)
    }

    async fn post(&self, thread: &str, n: usize, what: &str) -> Step<Sent> {
        let s = wait_for(what, SOON, || {
            self.relay.sent(thread, &Method::POST).get(n - 1).cloned()
        })
        .await?;
        check(
            (200..300).contains(&s.status),
            &format!("Teams takes {what}"),
        )?;
        Ok(s)
    }

    async fn quiet(&self) {
        tokio::time::sleep(QUIET).await;
    }

    async fn keys(&self) -> Step {
        // The first call makes neo read the keys.
        let v = self.activity(
            "message",
            "relay-keys",
            "19:closed;messageid=1",
            json!({"text": ""}),
        );
        let ours = |key: String| {
            let v = v.clone();
            async move { self.called(&self.srv, &key, &v).await.0 }
        };
        check(
            ours("nobody".into()).await == StatusCode::FORBIDDEN,
            "a key Microsoft does not publish is refused",
        )?;
        let published = self.relay.seen.lock().unwrap().published.clone();
        let theirs = published
            .first()
            .cloned()
            .ok_or("Microsoft publishes keys endorsed for Teams")?;
        // The stand-in publishes the key of the tests itself.
        if self.suite.live() {
            check(
                ours(theirs).await == StatusCode::FORBIDDEN,
                "the name of their key is not enough",
            )?;
        }
        Ok(())
    }

    async fn wrong_secret(&self) -> Step {
        let thread = self.thread("secret").await?;
        let relay = Relay::start(&self.site, self.suite.calls.clone()).await;
        let from = self.suite.calls.len();
        let srv = neo(&self.site, &relay, "not-the-secret").await;
        let mut v = self.activity(
            "message",
            &format!("relay-{}-secret", self.tag),
            &thread,
            json!({"text": "secret"}),
        );
        v["serviceUrl"] = json!(format!("http://{}/service", relay.addr));
        check(
            self.called(&srv, OURS, &v).await.0 == StatusCode::OK,
            "neo takes the message",
        )?;
        wait("Microsoft refuses the secret", SOON, || {
            self.suite.calls.all()[from..]
                .iter()
                .any(|c| c.method == "POST:token" && c.error == "invalid_client")
        })
        .await?;
        self.quiet().await;
        check(
            relay.sent(&thread, &Method::POST).is_empty(),
            "nothing is posted without a token",
        )?;
        std::fs::write(
            srv._dir.path().join(".env"),
            format!("TEAMS_APP_SECRET={}\n", self.site.secret),
        )
        .unwrap();
        v["id"] = json!(format!("relay-{}-secret-2", self.tag));
        check(
            self.called(&srv, OURS, &v).await.0 == StatusCode::OK,
            "neo takes the message",
        )?;
        wait("the answer, with the good secret", SOON, || {
            !relay.sent(&thread, &Method::POST).is_empty()
        })
        .await?;
        let made = std::mem::take(&mut relay.seen.lock().unwrap().made);
        self.relay.seen.lock().unwrap().made.extend(made);
        srv.state.shutdown.cancel();
        Ok(())
    }

    async fn answer(&self) -> Step {
        let t = self.thread("answer").await?;
        self.writes(&t, "answer").await?;
        let s = self.post(&t, 1, "the answer").await?;
        check(s.body["text"] == "Answer.", "the answer of the agent")
    }

    /// A card in the channel: everybody sees that something waits, the person sees what.
    async fn card(&self, what: &str, yes: bool) -> Step {
        let before = ran(&self.srv, "write_file");
        let t = self.thread(what).await?;
        self.writes(&t, what).await?;
        let public = self.post(&t, 1, "what everybody sees").await?;
        check(
            !public.body.to_string().contains("a.txt"),
            "the action is not shown to everybody",
        )?;
        let refresh = &public.body["attachments"][0]["content"]["refresh"];
        check(
            refresh["userIds"][0] == self.member.as_str(),
            "Teams will ask for the card of the person",
        )?;
        let key = refresh["action"]["data"]["key"]
            .as_str()
            .ok_or("the key of the card")?;
        let mine = self.presses(&t, "neo_show", key).await?;
        check(
            mine.to_string().contains("a.txt"),
            "the action is shown to the person",
        )?;
        check(
            ran(&self.srv, "write_file") == before,
            "nothing runs before the answer",
        )?;
        let verb = if yes { "neo_yes" } else { "neo_no" };
        self.presses(&t, verb, key).await?;
        self.post(&t, 2, "the end of the turn").await?;
        let id = public.got["id"]
            .as_str()
            .ok_or("the id of the card")?
            .to_owned();
        wait("the card changed in Teams", SOON, || {
            let all = self.relay.sent(&t, &Method::PUT);
            all.iter()
                .any(|s| s.path.ends_with(&id) && (200..300).contains(&s.status))
        })
        .await?;
        let after = before + usize::from(yes);
        check(
            ran(&self.srv, "write_file") == after,
            "the action runs once, or not at all when refused",
        )?;
        self.presses(&t, "neo_yes", key).await?;
        self.quiet().await;
        check(
            ran(&self.srv, "write_file") == after,
            "a later press does nothing",
        )
    }

    /// In a private chat: a file goes to the agent, one is offered, and goes where the person accepts it.
    async fn files(&self, d: &double::Double) -> Step {
        let t = double::PRIVATE;
        let place = |v: &mut Value| {
            v["conversation"] = json!({"id": t, "conversationType": "personal"});
        };
        let file = |n: &str| format!("http://{}/drive/{n}", self.relay.addr);
        let more = json!({"text": "read this file", "attachments": [{
            "contentType": "application/vnd.microsoft.teams.file.download.info", "name": "bill.txt",
            "content": {"downloadUrl": file("bill.txt"), "uniqueId": "u1", "fileType": "txt"},
        }]});
        let mut v = self.activity("message", "relay-files", t, more);
        place(&mut v);
        check(
            self.called(&self.srv, OURS, &v).await.0 == StatusCode::OK,
            "neo takes the message",
        )?;
        self.post(t, 1, "the answer").await?;
        check(ran(&self.srv, "write_bytes") == 1, "the agent has the file")?;
        let card = self.post(t, 2, "the file offered").await?;
        check(d.given().is_none(), "nothing goes before the person agrees")?;
        let context = &card.body["attachments"][0]["content"]["acceptContext"];
        let value = json!({
            "type": "fileUpload", "action": "accept", "context": context,
            "uploadInfo": {"uploadUrl": file("up"), "contentUrl": file("total.txt"),
                "name": "total.txt", "uniqueId": "u2", "fileType": "txt"},
        });
        let more = json!({"name": "fileConsent/invoke", "value": value});
        let mut v = self.activity("invoke", "relay-accept", t, more);
        place(&mut v);
        check(
            self.called(&self.srv, OURS, &v).await.0 == StatusCode::OK,
            "neo takes the agreement",
        )?;
        self.post(t, 3, "where the file is").await?;
        check(d.given().as_deref() == Some(b"42"), "the file arrived")
    }

    async fn repeated(&self) -> Step {
        let t = self.thread("repeated").await?;
        let v = self.writes(&t, "repeated").await?;
        // Microsoft calls again when neo is slow to answer.
        for _ in 0..2 {
            check(
                self.called(&self.srv, OURS, &v).await.0 == StatusCode::OK,
                "neo takes the call again",
            )?;
        }
        self.post(&t, 1, "the answer").await?;
        self.quiet().await;
        check(
            self.relay.sent(&t, &Method::POST).len() == 1,
            "one answer for the same message",
        )
    }

    /// A fault neo gets over by itself: the answer arrives, once.
    async fn gets_over(&self, what: &str, fault: Fault) -> Step {
        let t = self.thread(what).await?;
        self.relay.fault(fault);
        self.writes(&t, what).await?;
        self.post(&t, 1, "the answer, after the fault").await?;
        self.quiet().await;
        check(
            self.relay.sent(&t, &Method::POST).len() == 1,
            "the answer is posted once",
        )
    }

    /// Teams fails on one answer: it is never sent again blindly, and the next one arrives.
    async fn fails_once(&self, what: &str, fault: Fault, arrived: usize) -> Step {
        let t = self.thread(what).await?;
        self.relay.fault(fault);
        let from = self.suite.calls.len();
        self.writes(&t, what).await?;
        wait("the failure", SOON, || {
            self.suite.calls.all()[from..].iter().any(|c| c.provoked)
        })
        .await?;
        self.quiet().await;
        check(
            self.relay.sent(&t, &Method::POST).len() == arrived,
            "nothing is posted twice",
        )?;
        self.writes(&t, "again").await?;
        self.post(&t, arrived + 1, "the next answer")
            .await
            .map(drop)
    }

    async fn cleanup(&self) -> Step {
        self.quiet().await;
        let made = std::mem::take(&mut self.relay.seen.lock().unwrap().made);
        let mut left = 0;
        // The answers before the message that opens the thread.
        for (c, a) in made.iter().rev() {
            let parts = ["conversations", c, "activities", a];
            if connector(
                &self.relay,
                &self.bearer,
                Method::DELETE,
                &parts,
                Value::Null,
            )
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
    let relay = Relay::start(&site, suite.calls.clone()).await;
    let found = Mutex::new((String::new(), String::new()));
    // Before anything else: is this the team that was named, and is it made for tests?
    let ok = suite.run("team", &[], async {
        let bearer = app_token(&relay, &site, &site.secret).await?;
        let v = connector(
            &relay,
            &bearer,
            Method::GET,
            &["teams", &site.team],
            Value::Null,
        )
        .await?;
        check(
            v["name"].as_str().is_some_and(made_for_tests),
            "the name of the team holds the word `test`: these tests never run anywhere else",
        )?;
        let parts = ["conversations", &site.channel, "pagedmembers"];
        let v = connector(&relay, &bearer, Method::GET, &parts, Value::Null).await?;
        let is = |m: &&Value| {
            m["aadObjectId"]
                .as_str()
                .is_some_and(|a| a.eq_ignore_ascii_case(&site.person))
        };
        let member = v["members"].as_array().and_then(|a| a.iter().find(is));
        let member = member
            .and_then(|m| m["id"].as_str())
            .ok_or("NEO_LIVE_TEAMS_PERSON is in the team")?;
        *found.lock().unwrap() = (bearer, member.to_owned());
        Ok(())
    });
    if !ok.await {
        return suite;
    }
    let (bearer, member) = found.into_inner().unwrap();
    let srv = neo(&site, &relay, &site.secret).await;
    let b = Bench {
        suite,
        site,
        relay,
        srv,
        bearer,
        member,
        tag: tag(),
        count: AtomicUsize::new(0),
    };
    let s = &b.suite;
    let (message, both): (&[&str], &[&str]) = (&["message"], &["message", "press"]);
    s.run("keys of Microsoft", message, b.keys()).await;
    s.run("answer", message, b.answer()).await;
    s.run("approval in a channel", both, b.card("approve", true))
        .await;
    s.run("refusal", both, b.card("refuse", false)).await;
    match &b.site.double {
        Some(d) => drop(s.run("files", both, b.files(d)).await),
        None => s.skip("files", "a file of Teams needs the OneDrive of a person"),
    }
    s.run("repeated event", message, b.repeated()).await;
    s.run(
        "rate limit",
        message,
        b.gets_over("limit", Fault::Status(429, Some(1))),
    )
    .await;
    s.run(
        "token expired",
        message,
        b.gets_over("expired", Fault::Status(401, None)),
    )
    .await;
    s.run(
        "service error",
        message,
        b.fails_once("broken", Fault::Status(503, None), 0),
    )
    .await;
    s.run(
        "answer of Teams lost",
        message,
        b.fails_once("lost", Fault::AnswerLost, 1),
    )
    .await;
    s.run(
        "app removed from the team",
        message,
        b.fails_once("right", Fault::Status(403, None), 0),
    )
    .await;
    s.run("wrong secret, then the good one", message, b.wrong_secret())
        .await;
    s.run("cleanup", &[], b.cleanup()).await;
    b.srv.state.shutdown.cancel();
    b.suite
}

pub async fn contract() {
    let d = double::Double::start().await;
    let site = Site {
        keys: format!("{}/keys", d.base),
        login: format!("{}/login", d.base),
        service: format!("{}/service", d.base),
        app: double::APP.into(),
        tenant: double::TENANT.into(),
        secret: double::SECRET.into(),
        team: double::TEAM.into(),
        channel: double::CHANNEL.into(),
        person: double::PERSON.into(),
        double: Some(d),
    };
    run(Suite::new("teams", "contract"), site).await.finish();
}

pub async fn live() {
    let mut suite = Suite::new("teams", "live");
    suite.pause = Duration::from_secs(1);
    let needed = [
        "NEO_LIVE_TEAMS_APP_ID",
        "NEO_LIVE_TEAMS_TENANT",
        "NEO_LIVE_TEAMS_SECRET",
        "NEO_LIVE_TEAMS_TEAM",
        "NEO_LIVE_TEAMS_CHANNEL",
        "NEO_LIVE_TEAMS_PERSON",
    ];
    let Some(s) = settings(&suite, &needed) else {
        return;
    };
    let get = |i: usize| s[needed[i]].trim().to_owned();
    let site = Site {
        keys: KEYS.into(),
        login: LOGIN_URL.into(),
        service: SERVICE.into(),
        app: get(0),
        tenant: get(1),
        secret: get(2),
        team: get(3),
        channel: get(4),
        person: get(5),
        double: None,
    };
    run(suite, site).await.finish();
}
