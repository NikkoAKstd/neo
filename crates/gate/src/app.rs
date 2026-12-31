//! The routes under `/_gate/`: the page, and what it calls. Everything else goes to the server (`proxy`).

use crate::store::{valid_name, Error, Invite, Person, Session, Store};
use crate::webauthn::{registered, signed_in, Site, ALGORITHMS};
use crate::{b64, now, proxy, random, unb64};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Someone on this neo is `name@neo.local`: `config.yaml` admits `*@neo.local`.
pub const DOMAIN: &str = "neo.local";
/// A challenge must be answered within this time.
const FLOW_LIFE: Duration = Duration::from_secs(300);
/// Challenges waiting at once. Beyond, the oldest is dropped.
const FLOWS: usize = 4096;
/// Sign-in attempts per address and per minute.
const ATTEMPTS: u32 = 20;
/// Adding a passkey, inviting or removing someone asks for a passkey used this recently: a page open on an unlocked
/// computer, or a script in it, is not enough.
const FRESH: i64 = 300;

pub struct Config {
    /// `https://neo.example.com`.
    pub origin: String,
    pub upstream: SocketAddr,
}

/// The site of `origin`, or why passkeys cannot work there.
pub fn site(origin: &str) -> Result<Site, String> {
    let bad = |why: &str| Err(format!("NEO_GATE_ORIGIN={origin}: {why}"));
    let Ok(uri) = origin.parse::<Uri>() else {
        return bad("not an address");
    };
    let (Some(scheme), Some(host)) = (uri.scheme_str(), uri.host()) else {
        return bad("expected https://your.domain");
    };
    if host.is_empty() || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
        return bad("a passkey is tied to a domain name, an IP address cannot have one");
    }
    let local = host == "localhost" || host.ends_with(".localhost");
    if scheme != "https" && !(scheme == "http" && local) {
        return bad("browsers only accept passkeys over https (or on localhost)");
    }
    let port = uri.port_u16().map_or(String::new(), |p| format!(":{p}"));
    let clean = format!("{scheme}://{host}{port}");
    if clean != origin.trim_end_matches('/') || host != host.to_ascii_lowercase() {
        return bad("expected https://your.domain, in lowercase, with nothing after it");
    }
    Ok(Site {
        origin: clean,
        rp_id: host.to_owned(),
    })
}

enum Flow {
    /// A first passkey: the code is only used up when it comes back.
    Join {
        code: String,
        name: String,
    },
    /// One more passkey for someone signed in.
    Add,
    SignIn,
}

struct Pending {
    flow: Flow,
    challenge: String,
    handle: Vec<u8>,
    at: Instant,
}

pub struct Inner {
    pub(crate) site: Site,
    pub(crate) store: Store,
    pub(crate) proxy: proxy::Proxy,
    flows: Mutex<HashMap<String, Pending>>,
    attempts: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}
pub type Gate = Arc<Inner>;

impl Inner {
    /// The cookie of a session. `__Host-`: no other host can set it, and only over https.
    pub(crate) fn cookie(&self) -> &'static str {
        if self.site.origin.starts_with("https:") {
            "__Host-neo-gate"
        } else {
            "neo-gate"
        }
    }

    fn set_cookie(&self, value: &str, age: i64) -> HeaderValue {
        let secure = if self.site.origin.starts_with("https:") {
            "; Secure"
        } else {
            ""
        };
        HeaderValue::from_str(&format!(
            "{}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}",
            self.cookie()
        ))
        .unwrap_or_else(|_| HeaderValue::from_static(""))
    }

    pub(crate) fn session(&self, headers: &HeaderMap) -> Result<Option<Session>, Error> {
        let mut found = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('='))
            .filter(|(n, _)| *n == self.cookie())
            .map(|(_, v)| v);
        match (found.next(), found.next()) {
            (Some(secret), None) => self.store.session(secret),
            _ => Ok(None),
        }
    }

    fn begin(&self, flow: Flow, handle: Vec<u8>) -> (String, String) {
        let (id, challenge) = (b64(&random::<18>()), b64(&random::<32>()));
        let mut flows = self.flows.lock().unwrap_or_else(PoisonError::into_inner);
        flows.retain(|_, p| p.at.elapsed() < FLOW_LIFE);
        if flows.len() >= FLOWS {
            if let Some(old) = flows
                .iter()
                .min_by_key(|(_, p)| p.at)
                .map(|(k, _)| k.clone())
            {
                flows.remove(&old);
            }
        }
        let pending = Pending {
            flow,
            challenge: challenge.clone(),
            handle,
            at: Instant::now(),
        };
        flows.insert(id.clone(), pending);
        (id, challenge)
    }

    /// A challenge is answered once, right or wrong.
    fn end(&self, id: &str) -> Result<Pending, Refusal> {
        self.flows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id)
            .filter(|p| p.at.elapsed() < FLOW_LIFE)
            .ok_or(Refusal(StatusCode::BAD_REQUEST, "expired"))
    }

    fn attempt(&self, from: IpAddr) -> Result<(), Refusal> {
        let from = match from.to_canonical() {
            // One subscriber has a whole /64.
            IpAddr::V6(a) => IpAddr::V6((u128::from(a) & !u128::from(u64::MAX)).into()),
            a => a,
        };
        let mut all = self.attempts.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() >= 10_000 {
            all.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(60));
        }
        let (since, n) = all.entry(from).or_insert((Instant::now(), 0));
        if since.elapsed() >= Duration::from_secs(60) {
            (*since, *n) = (Instant::now(), 0);
        }
        *n += 1;
        if *n > ATTEMPTS {
            return Err(Refusal(StatusCode::TOO_MANY_REQUESTS, "slow-down"));
        }
        Ok(())
    }
}

/// The address of the browser: what the HTTPS front, the only one that reaches this port, wrote last.
fn client(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(peer.ip())
}

/// A refusal the page turns into a sentence.
pub struct Refusal(StatusCode, &'static str);
impl From<Error> for Refusal {
    fn from(e: Error) -> Self {
        match e {
            Error::Refused(why) => Refusal(StatusCode::BAD_REQUEST, why),
            Error::Sql(e) => {
                eprintln!("neo-gate: {e}");
                Refusal(StatusCode::INTERNAL_SERVER_ERROR, "internal")
            }
        }
    }
}
impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}
type Answer = Result<Response, Refusal>;

const REFUSED: Refusal = Refusal(StatusCode::UNAUTHORIZED, "refused");

pub fn router(config: &Config, store: Store) -> Result<Router, String> {
    let gate: Gate = Arc::new(Inner {
        site: site(&config.origin)?,
        store,
        proxy: proxy::Proxy::new(config.upstream),
        flows: Mutex::default(),
        attempts: Mutex::default(),
    });
    let api = Router::new()
        .route("/_gate/api/state", get(state))
        .route("/_gate/api/code", post(code))
        .route("/_gate/api/register/start", post(register_start))
        .route("/_gate/api/register/finish", post(register_finish))
        .route("/_gate/api/login/start", post(login_start))
        .route("/_gate/api/login/finish", post(login_finish))
        .route("/_gate/api/logout", post(logout))
        .route("/_gate/api/account", get(account))
        .route("/_gate/api/passkeys/remove", post(remove_passkey))
        .route("/_gate/api/sessions/revoke", post(revoke_session))
        .route("/_gate/api/people/invite", post(invite))
        .route("/_gate/api/people/link", post(link))
        .route("/_gate/api/people/remove", post(remove_person))
        .route("/_gate/api/invites/revoke", post(revoke_invite))
        .route("/_gate/", get(|| page("text/html; charset=utf-8", HTML)))
        .route(
            "/_gate/gate.js",
            get(|| page("text/javascript; charset=utf-8", JS)),
        )
        .route(
            "/_gate/gate.css",
            get(|| page("text/css; charset=utf-8", CSS)),
        )
        // Nothing under this prefix ever reaches the server.
        .route(
            "/_gate/{*rest}",
            axum::routing::any(|| async { StatusCode::NOT_FOUND }),
        )
        .layer(DefaultBodyLimit::max(64 * 1024));
    Ok(api
        .fallback(proxy::forward)
        .layer(from_fn_with_state(gate.clone(), same_site))
        // Outside the check above: the container asks itself, under another name.
        .route("/_gate/health", get(|| async { "ok" }))
        .with_state(gate))
}

const HTML: &str = include_str!("../page/index.html");
const JS: &str = include_str!("../page/gate.js");
const CSS: &str = include_str!("../page/gate.css");

async fn page(kind: &'static str, body: &'static str) -> Response {
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "no-cache"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    (headers, body).into_response()
}

/// Refuses another name than ours (DNS rebinding), and what another site makes the browser send.
async fn same_site(State(gate): State<Gate>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let one = |name: &str| {
        let mut all = h.get_all(name).iter();
        match (all.next(), all.next()) {
            (None, _) => Ok(None),
            (Some(v), None) => v.to_str().map(Some).map_err(|_| ()),
            _ => Err(()),
        }
    };
    let ours = gate.site.origin.split_once("://").map_or("", |(_, h)| h);
    let named = matches!(one("host"), Ok(Some(host)) if host.eq_ignore_ascii_case(ours))
        && req
            .uri()
            .authority()
            .is_none_or(|a| a.as_str().eq_ignore_ascii_case(ours));
    if !named {
        let body = format!(
            "neo answers at {} only: a passkey is tied to that name.\n",
            gate.site.origin
        );
        return (StatusCode::MISDIRECTED_REQUEST, body).into_response();
    }
    let changes = !req.method().is_safe() || h.contains_key(header::UPGRADE);
    let from_us = match (one("origin"), one("sec-fetch-site")) {
        (Ok(Some(o)), Ok(_)) => o == gate.site.origin,
        // No browser leaves `Origin` out of these requests when they come from another site.
        (Ok(None), Ok(s)) => matches!(s, None | Some("same-origin" | "none")),
        _ => false,
    };
    if changes && !from_us {
        return Refusal(StatusCode::FORBIDDEN, "other-site").into_response();
    }
    next.run(req).await
}

pub fn login(p: &Person) -> String {
    format!("{}@{DOMAIN}", p.name)
}

/// The role goes to the server as a group: `enterprise.group_roles` in config.yaml.
pub fn group(p: &Person) -> &'static str {
    if p.admin {
        "admins"
    } else {
        "members"
    }
}

async fn state(State(gate): State<Gate>, headers: HeaderMap) -> Answer {
    let me = gate.session(&headers)?;
    Ok(Json(json!({
        "gate": "passkeys",
        "empty": gate.store.empty()?,
        "me": me.map(|s| json!({ "name": s.person.name, "admin": s.person.admin })),
    }))
    .into_response())
}

fn signed(gate: &Gate, headers: &HeaderMap) -> Result<Session, Refusal> {
    gate.session(headers)?
        .ok_or(Refusal(StatusCode::UNAUTHORIZED, "sign-in"))
}

fn fresh(gate: &Gate, headers: &HeaderMap) -> Result<Session, Refusal> {
    let s = signed(gate, headers)?;
    if now() - s.proved > FRESH {
        return Err(Refusal(StatusCode::FORBIDDEN, "again"));
    }
    Ok(s)
}

fn admin(gate: &Gate, headers: &HeaderMap) -> Result<Session, Refusal> {
    let s = signed(gate, headers)?;
    if !s.person.admin {
        return Err(Refusal(StatusCode::FORBIDDEN, "admin-only"));
    }
    fresh(gate, headers)
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

/// What a code opens, so that the page can say it before the passkey is made.
async fn code(
    State(gate): State<Gate>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<Code>,
) -> Answer {
    gate.attempt(client(&headers, peer))?;
    Ok(Json(match gate.store.read_code(&b.code)? {
        Invite::First => json!({ "kind": "first" }),
        Invite::New { name, admin } => json!({ "kind": "new", "name": name, "admin": admin }),
        Invite::Known(p) => json!({ "kind": "known", "name": p.name }),
    })
    .into_response())
}

#[derive(Deserialize)]
struct RegisterStart {
    code: Option<String>,
    name: Option<String>,
}

async fn register_start(
    State(gate): State<Gate>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<RegisterStart>,
) -> Answer {
    gate.attempt(client(&headers, peer))?;
    let (flow, handle, name) = match b.code {
        Some(code) => {
            let (handle, name) = match gate.store.read_code(&code)? {
                Invite::First => (random::<16>().to_vec(), b.name.unwrap_or_default()),
                Invite::New { name, .. } => (random::<16>().to_vec(), name),
                Invite::Known(p) => (p.id, p.name),
            };
            if !valid_name(&name) {
                return Err(Refusal(StatusCode::BAD_REQUEST, "bad-name"));
            }
            let flow = Flow::Join {
                code,
                name: name.clone(),
            };
            (flow, handle, name)
        }
        None => {
            let s = fresh(&gate, &headers)?;
            (Flow::Add, s.person.id, s.person.name)
        }
    };
    let known = gate.store.passkey_ids(&handle)?;
    let (id, challenge) = gate.begin(flow, handle.clone());
    let list: Vec<Value> = known
        .iter()
        .map(|k| json!({ "type": "public-key", "id": b64(k) }))
        .collect();
    let params: Vec<Value> = ALGORITHMS
        .iter()
        .map(|a| json!({ "type": "public-key", "alg": a }))
        .collect();
    Ok(Json(json!({
        "flow": id,
        "publicKey": {
            "rp": { "id": gate.site.rp_id, "name": "neo" },
            "user": { "id": b64(&handle), "name": name, "displayName": name },
            "challenge": challenge,
            "pubKeyCredParams": params,
            "timeout": FLOW_LIFE.as_millis() as u64,
            "excludeCredentials": list,
            "authenticatorSelection": {
                "residentKey": "required", "requireResidentKey": true, "userVerification": "required"
            },
            "attestation": "none",
        }
    }))
    .into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterFinish {
    flow: String,
    #[serde(rename = "clientDataJSON")]
    client_data: String,
    attestation_object: String,
}

async fn register_finish(
    State(gate): State<Gate>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<RegisterFinish>,
) -> Answer {
    gate.attempt(client(&headers, peer))?;
    let pending = gate.end(&b.flow)?;
    let (Some(client_data), Some(attestation)) =
        (unb64(&b.client_data), unb64(&b.attestation_object))
    else {
        return Err(REFUSED);
    };
    let key = registered(&client_data, &attestation, &pending.challenge, &gate.site)
        .map_err(|r| refused("a new passkey", r.0))?;
    let browser = browser(&headers);
    match pending.flow {
        Flow::Join { code, name } => {
            let p = gate
                .store
                .join(&code, &pending.handle, &name, &key, &browser)?;
            println!("neo-gate: {} made a passkey ({})", p.name, group(&p));
            open(&gate, &headers, &p, &key.id, None, &browser)
        }
        Flow::Add => {
            let s = signed(&gate, &headers)?;
            if s.person.id != pending.handle {
                return Err(REFUSED);
            }
            gate.store.add_passkey(&s.person.id, &key, &browser)?;
            println!("neo-gate: {} added a passkey", s.person.name);
            Ok(done())
        }
        Flow::SignIn => Err(REFUSED),
    }
}

async fn login_start(
    State(gate): State<Gate>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Answer {
    gate.attempt(client(&headers, peer))?;
    // No list of accepted keys: the browser offers those it has for this site, and nobody learns who has an account.
    let (id, challenge) = gate.begin(Flow::SignIn, Vec::new());
    Ok(Json(json!({
        "flow": id,
        "publicKey": {
            "rpId": gate.site.rp_id,
            "challenge": challenge,
            "timeout": FLOW_LIFE.as_millis() as u64,
            "userVerification": "required",
        }
    }))
    .into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginFinish {
    flow: String,
    id: String,
    #[serde(rename = "clientDataJSON")]
    client_data: String,
    authenticator_data: String,
    signature: String,
    user_handle: Option<String>,
}

async fn login_finish(
    State(gate): State<Gate>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<LoginFinish>,
) -> Answer {
    gate.attempt(client(&headers, peer))?;
    let pending = gate.end(&b.flow)?;
    if !matches!(pending.flow, Flow::SignIn) {
        return Err(REFUSED);
    }
    let (Some(id), Some(client_data), Some(data), Some(sig)) = (
        unb64(&b.id),
        unb64(&b.client_data),
        unb64(&b.authenticator_data),
        unb64(&b.signature),
    ) else {
        return Err(REFUSED);
    };
    let Some(key) = gate.store.passkey(&id)? else {
        return Err(refused("a sign-in", "unknown passkey"));
    };
    // Without a list of accepted keys, the browser must say whose key it is (WebAuthn §7.2, step 6).
    if b.user_handle.as_deref().and_then(unb64) != Some(key.person.id.clone()) {
        return Err(refused("a sign-in", "user handle"));
    }
    let count = signed_in(
        &client_data,
        &data,
        &sig,
        &pending.challenge,
        &gate.site,
        &key.cose,
        key.count,
    )
    .map_err(|r| refused("a sign-in", r.0))?;
    let browser = browser(&headers);
    open(&gate, &headers, &key.person, &id, Some(count), &browser)
}

/// The reason goes to the log; the browser only learns that it was refused.
fn refused(what: &str, why: &str) -> Refusal {
    println!("neo-gate: refused {what}: {why}");
    REFUSED
}

fn open(
    gate: &Gate,
    headers: &HeaderMap,
    p: &Person,
    passkey: &[u8],
    count: Option<u32>,
    browser: &str,
) -> Answer {
    let before = gate.session(headers)?;
    let secret = gate.store.open_session(
        &p.id,
        passkey,
        count,
        browser,
        before.as_ref().map(|s| s.hash.as_slice()),
    )?;
    let cookie = gate.set_cookie(&secret, crate::store::SESSION_MAX);
    Ok(([(header::SET_COOKIE, cookie)], done()).into_response())
}

fn done() -> Response {
    Json(json!({ "ok": true })).into_response()
}

/// « Firefox, Android »: enough to recognize a session in a list.
fn browser(headers: &HeaderMap) -> String {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let first = |names: &[(&str, &'static str)]| {
        names
            .iter()
            .find(|(mark, _)| ua.contains(mark))
            .map(|(_, name)| *name)
    };
    let app = first(&[
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("CriOS/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let system = first(&[
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Mac OS X", "Mac"),
        ("Linux", "Linux"),
    ]);
    match (app, system) {
        (Some(a), Some(s)) => format!("{a}, {s}"),
        (Some(x), None) | (None, Some(x)) => x.to_owned(),
        (None, None) => "?".to_owned(),
    }
}

async fn logout(State(gate): State<Gate>, headers: HeaderMap) -> Answer {
    if let Some(s) = gate.session(&headers)? {
        gate.store.close(&s.hash)?;
    }
    Ok(([(header::SET_COOKIE, gate.set_cookie("", 0))], done()).into_response())
}

async fn account(State(gate): State<Gate>, headers: HeaderMap) -> Answer {
    let s = signed(&gate, &headers)?;
    let mut out = json!({
        "name": s.person.name,
        "admin": s.person.admin,
        "passkeys": gate.store.passkeys(&s.person.id, &s.hash)?,
        "sessions": gate.store.sessions(&s.person.id, &s.hash)?,
    });
    if s.person.admin {
        out["people"] = json!(gate.store.people()?);
        out["invites"] = json!(gate.store.invites()?);
    }
    Ok(Json(out).into_response())
}

#[derive(Deserialize)]
struct Id {
    id: Option<String>,
}

async fn remove_passkey(State(gate): State<Gate>, headers: HeaderMap, Json(b): Json<Id>) -> Answer {
    let s = fresh(&gate, &headers)?;
    let id = b.id.as_deref().and_then(unb64).ok_or(REFUSED)?;
    gate.store.remove_passkey(&s.person.id, &id)?;
    println!("neo-gate: {} removed a passkey", s.person.name);
    Ok(done())
}

/// Without `id`: every session of this person but this one.
async fn revoke_session(State(gate): State<Gate>, headers: HeaderMap, Json(b): Json<Id>) -> Answer {
    let s = signed(&gate, &headers)?;
    gate.store.revoke(&s.person.id, b.id.as_deref(), &s.hash)?;
    Ok(done())
}

#[derive(Deserialize)]
struct Someone {
    name: String,
    #[serde(default)]
    admin: bool,
}

async fn invite(State(gate): State<Gate>, headers: HeaderMap, Json(b): Json<Someone>) -> Answer {
    let s = admin(&gate, &headers)?;
    let code = gate.store.invite(&b.name, b.admin)?;
    println!("neo-gate: {} invited {}", s.person.name, b.name);
    Ok(Json(json!({ "link": code_link(&gate.site, &code) })).into_response())
}

async fn link(State(gate): State<Gate>, headers: HeaderMap, Json(b): Json<Someone>) -> Answer {
    let s = admin(&gate, &headers)?;
    let code = gate.store.link(&b.name)?;
    println!("neo-gate: {} made a link for {}", s.person.name, b.name);
    Ok(Json(json!({ "link": code_link(&gate.site, &code) })).into_response())
}

async fn remove_person(
    State(gate): State<Gate>,
    headers: HeaderMap,
    Json(b): Json<Someone>,
) -> Answer {
    let s = admin(&gate, &headers)?;
    gate.store.remove_person(&b.name)?;
    println!("neo-gate: {} removed {}", s.person.name, b.name);
    Ok(done())
}

async fn revoke_invite(State(gate): State<Gate>, headers: HeaderMap, Json(b): Json<Id>) -> Answer {
    admin(&gate, &headers)?;
    gate.store.revoke_invite(b.id.as_deref().unwrap_or(""))?;
    Ok(done())
}

/// After `#`: the code never reaches a server log or a `Referer`.
pub fn code_link(site: &Site, code: &str) -> String {
    format!("{}/_gate/#code={code}", site.origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_without_a_domain_name_or_https_is_refused() {
        for (origin, why) in [
            ("https://203.0.113.7", "domain name"),
            ("https://[2001:db8::1]", "domain name"),
            ("http://neo.example.com", "https"),
            ("https://neo.example.com/x", "nothing after"),
            ("https://Neo.example.com", "lowercase"),
            ("neo.example.com", "https://"),
            ("", "NEO_GATE_ORIGIN"),
        ] {
            let e = site(origin).unwrap_err();
            assert!(e.contains(why), "{origin}: {e}");
        }
        let s = site("https://neo.example.com").unwrap();
        assert_eq!(s.rp_id, "neo.example.com");
        assert_eq!(site("http://localhost:8080").unwrap().rp_id, "localhost");
    }
}
