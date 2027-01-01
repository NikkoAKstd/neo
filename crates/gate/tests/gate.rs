//! The gate from the outside: a passkey made of a real P-256 key, a fake server behind, HTTP and WebSocket.

use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::http::HeaderMap;
use axum::routing::{any, get};
use base64::Engine as _;
use neo_gate::app::{router, Config};
use neo_gate::store::Store;
use reqwest::{Client, Method, StatusCode};
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use ring::{digest, rand::SystemRandom};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}
fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .unwrap()
}

struct Srv {
    origin: String,
    at: SocketAddr,
    db: PathBuf,
    _dir: tempfile::TempDir,
}

impl Srv {
    /// The store, as the commands open it: beside the running gate.
    fn store(&self) -> Store {
        Store::open(&self.db).unwrap()
    }
    fn first_code(&self) -> String {
        self.store().first_code().unwrap().unwrap()
    }
}

/// What the server saw: who it was told, and everything that could say it.
async fn seen(
    h: HeaderMap,
    method: http::Method,
    uri: http::Uri,
    body: String,
) -> axum::Json<Value> {
    let all: Vec<_> = h
        .iter()
        .map(|(k, v)| json!([k.as_str(), v.to_str().unwrap()]))
        .collect();
    axum::Json(
        json!({ "method": method.as_str(), "uri": uri.to_string(), "headers": all, "body": body }),
    )
}

async fn start() -> Srv {
    let upstream = axum::Router::new()
        .route(
            "/api/ws",
            get(|h: HeaderMap, ws: WebSocketUpgrade| async move {
                ws.protocols(["neo-gateway-v1"])
                    .on_upgrade(|mut s| async move {
                        let who = h["x-forwarded-user"].to_str().unwrap().to_owned();
                        s.send(Message::Text(who.into())).await.ok();
                        while let Some(Ok(m)) = s.recv().await {
                            if s.send(m).await.is_err() {
                                return;
                            }
                        }
                    })
            }),
        )
        .route(
            "/stream",
            get(|| async {
                axum::body::Body::from_stream(futures::stream::unfold((), |()| async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Some((Ok::<_, std::io::Error>("tick\n"), ()))
                }))
            }),
        )
        .fallback(any(seen));
    let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_at = up.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(up, upstream).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("gate.db");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    let origin = format!("http://localhost:{}", at.port());
    let config = Config {
        origin: origin.clone(),
        upstream: up_at,
    };
    let app = router(&config, Store::open(&db).unwrap()).unwrap();
    tokio::spawn(async move {
        axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .unwrap();
    });
    Srv {
        origin,
        at,
        db,
        _dir: dir,
    }
}

/// A browser: one cookie jar, and what it sends by itself.
#[derive(Clone)]
struct Browser {
    http: Client,
    origin: String,
    cookie: String,
    from: String,
}

impl Browser {
    fn new(s: &Srv) -> Browser {
        Browser {
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .resolve("localhost", s.at)
                .build()
                .unwrap(),
            origin: s.origin.clone(),
            cookie: String::new(),
            // Each browser its own address: attempts are counted per address.
            from: format!("198.51.100.{}", next_address()),
        }
    }
    fn ask(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let r = self
            .http
            .request(method.clone(), format!("{}{path}", self.origin))
            .header("cookie", &self.cookie)
            .header("x-forwarded-for", &self.from);
        if method == Method::GET {
            r
        } else {
            r.header("origin", &self.origin)
        }
    }
    async fn api(&mut self, path: &str, body: Value) -> (StatusCode, Value) {
        let r = self
            .ask(Method::POST, &format!("/_gate/api/{path}"))
            .json(&body)
            .send()
            .await
            .unwrap();
        if let Some(c) = r.headers().get("set-cookie") {
            let c = c.to_str().unwrap();
            assert!(c.contains("HttpOnly") && c.contains("SameSite=Lax"), "{c}");
            self.cookie = c.split(';').next().unwrap().to_owned();
        }
        (r.status(), r.json().await.unwrap_or_default())
    }
    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let r = self.ask(Method::GET, path).send().await.unwrap();
        (r.status(), r.json().await.unwrap_or_default())
    }

    async fn register(&mut self, key: &mut Key, start: Value) -> (StatusCode, Value) {
        let (status, begun) = self.api("register/start", start).await;
        if status != StatusCode::OK {
            return (status, begun);
        }
        let answer = key.create(&begun, &self.origin);
        self.api("register/finish", answer).await
    }
    async fn sign_in(&mut self, key: &mut Key) -> (StatusCode, Value) {
        let (_, begun) = self.api("login/start", json!({})).await;
        let answer = key.get(&begun, &self.origin);
        self.api("login/finish", answer).await
    }
}

/// A new one each time: two browsers with the same address would share its attempts.
fn next_address() -> u8 {
    static NEXT: AtomicU8 = AtomicU8::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// An authenticator with one passkey.
struct Key {
    pair: EcdsaKeyPair,
    id: Vec<u8>,
    handle: String,
    count: u32,
    /// Synced passkeys always say 0.
    counts: bool,
    flags: u8,
}

impl Key {
    fn new() -> Key {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, doc.as_ref(), &rng).unwrap();
        let id = pair.public_key().as_ref()[1..17].to_vec();
        Key {
            pair,
            id,
            handle: String::new(),
            count: 0,
            counts: true,
            flags: 0x05,
        }
    }
    fn data(&mut self, rp: &str, flags: u8) -> Vec<u8> {
        self.count += u32::from(self.counts);
        let mut d = digest::digest(&digest::SHA256, rp.as_bytes())
            .as_ref()
            .to_vec();
        d.push(flags);
        d.extend(self.count.to_be_bytes());
        d
    }
    fn create(&mut self, begun: &Value, origin: &str) -> Value {
        let k = &begun["publicKey"];
        self.handle = k["user"]["id"].as_str().unwrap().to_owned();
        let client =
            json!({ "type": "webauthn.create", "challenge": k["challenge"], "origin": origin });
        let mut data = self.data(k["rp"]["id"].as_str().unwrap(), self.flags | 0x40);
        data.extend([0; 16]);
        data.extend(u16::try_from(self.id.len()).unwrap().to_be_bytes());
        data.extend(&self.id);
        let public = self.pair.public_key().as_ref();
        // {1: 2, 3: -7, -1: 1, -2: x, -3: y}
        data.extend([0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32]);
        data.extend(&public[1..33]);
        data.extend([0x22, 0x58, 32]);
        data.extend(&public[33..]);
        // {"fmt": "none", "attStmt": {}, "authData": …}
        let mut object = vec![0xa3, 0x63];
        object.extend(b"fmt\x64none\x67attStmt\xa0\x68authData\x58");
        object.push(u8::try_from(data.len()).unwrap());
        object.extend(data);
        json!({ "flow": begun["flow"], "clientDataJSON": b64(client.to_string().as_bytes()), "attestationObject": b64(&object) })
    }
    fn get(&mut self, begun: &Value, origin: &str) -> Value {
        self.answer(begun, origin, "localhost", self.flags)
    }
    fn answer(&mut self, begun: &Value, origin: &str, rp: &str, flags: u8) -> Value {
        let client = json!({ "type": "webauthn.get", "challenge": begun["publicKey"]["challenge"], "origin": origin })
            .to_string();
        let data = self.data(rp, flags);
        let mut signed = data.clone();
        signed.extend(digest::digest(&digest::SHA256, client.as_bytes()).as_ref());
        let sig = self.pair.sign(&SystemRandom::new(), &signed).unwrap();
        json!({
            "flow": begun["flow"], "id": b64(&self.id), "clientDataJSON": b64(client.as_bytes()),
            "authenticatorData": b64(&data), "signature": b64(sig.as_ref()), "userHandle": self.handle,
        })
    }
}

async fn first(s: &Srv) -> (Browser, Key) {
    let (mut b, mut k) = (Browser::new(s), Key::new());
    let (status, r) = b
        .register(&mut k, json!({ "code": s.first_code(), "name": "alice" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    (b, k)
}

fn code_of(link: &Value) -> String {
    link["link"]
        .as_str()
        .unwrap()
        .split_once("#code=")
        .unwrap()
        .1
        .to_owned()
}

async fn invited(s: &Srv, by: &mut Browser, name: &str) -> (Browser, Key) {
    let (status, r) = by.api("people/invite", json!({ "name": name })).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let (mut b, mut k) = (Browser::new(s), Key::new());
    let (status, r) = b.register(&mut k, json!({ "code": code_of(&r) })).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    (b, k)
}

fn headers<'a>(seen: &'a Value, name: &str) -> Vec<&'a str> {
    seen["headers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h[0] == name)
        .map(|h| h[1].as_str().unwrap())
        .collect()
}

fn refused(r: &(StatusCode, Value), why: &str) {
    assert!(
        r.0.is_client_error() && r.1["error"] == why,
        "{r:?}, expected {why}"
    );
}

#[tokio::test]
async fn nobody_creates_the_first_account_without_the_code_and_it_works_once() {
    let s = start().await;
    let mut b = Browser::new(&s);
    assert_eq!(b.get("/_gate/api/state").await.1["empty"], true);
    for code in ["", "AAAAA-AAAAA-AAAAA-AAAAA"] {
        let r = b
            .register(&mut Key::new(), json!({ "code": code, "name": "mallory" }))
            .await;
        refused(&r, "bad-code");
    }
    // Neither with nothing at all.
    refused(
        &b.register(&mut Key::new(), json!({ "name": "mallory" }))
            .await,
        "sign-in",
    );

    // Two people hold the same code at the same time: one account comes out of it.
    let old = s.first_code();
    let code = s.first_code();
    refused(&b.api("code", json!({ "code": old })).await, "bad-code");
    let mut c = Browser::new(&s);
    let (mut kb, mut kc) = (Key::new(), Key::new());
    let (_, begun_b) = b
        .api("register/start", json!({ "code": code, "name": "alice" }))
        .await;
    // Typed by hand: in lowercase, without the dashes.
    let typed = code.to_lowercase().replace('-', "");
    let (_, begun_c) = c
        .api(
            "register/start",
            json!({ "code": typed, "name": "mallory" }),
        )
        .await;
    let (ab, ac) = (
        kb.create(&begun_b, &s.origin),
        kc.create(&begun_c, &s.origin),
    );
    let (rb, rc) = tokio::join!(b.api("register/finish", ab), c.api("register/finish", ac));
    let won = [&rb, &rc].iter().filter(|r| r.0 == StatusCode::OK).count();
    assert_eq!(won, 1, "{rb:?} {rc:?}");
    assert_eq!(s.store().people().unwrap().len(), 1);
    assert!(
        s.store().first_code().unwrap().is_none(),
        "no second first account"
    );
}

#[tokio::test]
async fn without_a_session_nothing_reaches_the_server() {
    let s = start().await;
    let b = Browser::new(&s);
    for path in [
        "/api/sessions",
        "/auth/web/session",
        "/v1/models",
        "/_gateway",
    ] {
        let r = b
            .ask(Method::GET, path)
            .header("x-forwarded-user", "alice@neo.local")
            .header("tailscale-user-login", "alice@neo.local")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    // A page goes to the sign-in page, and will come back.
    let r = b
        .ask(Method::GET, "/c/abc?x=1&y=2")
        .header("accept", "text/html,*/*")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        r.headers()["location"],
        "/_gate/?next=/c/abc%3Fx%3D1%26y%3D2"
    );
    // The page itself cannot be framed, and runs its own script only.
    let r = b.ask(Method::GET, "/_gate/").send().await.unwrap();
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(
        csp.contains("frame-ancestors 'none'") && csp.contains("script-src 'self'"),
        "{csp}"
    );
}

#[tokio::test]
async fn the_server_is_told_who_signed_in_and_nothing_the_browser_claims() {
    let s = start().await;
    let (mut b, mut k) = first(&s).await;
    let r = b
        .ask(Method::POST, "/api/x?q=1")
        .header("x-forwarded-user", "boss@neo.local")
        .header("x_forwarded_user", "boss@neo.local")
        .header("x-forwarded-groups", "admins")
        .header("tailscale-user-login", "boss")
        .header("authorization", "Bearer t")
        .body("hello")
        .send()
        .await
        .unwrap();
    let seen: Value = r.json().await.unwrap();
    assert_eq!(headers(&seen, "x-forwarded-user"), ["alice@neo.local"]);
    assert_eq!(headers(&seen, "x-forwarded-groups"), ["admins"]);
    assert!(!seen.to_string().contains("boss"), "{seen}");
    assert!(
        headers(&seen, "cookie").is_empty(),
        "the session stays in the gate: {seen}"
    );
    assert_eq!(headers(&seen, "authorization"), ["Bearer t"]);
    assert_eq!(
        (&seen["uri"], &seen["body"]),
        (&json!("/api/x?q=1"), &json!("hello"))
    );

    // The invited one is a member, whatever they ask for.
    let (m, _) = invited(&s, &mut b, "bob").await;
    let seen = m.get("/api/x").await.1;
    assert_eq!(headers(&seen, "x-forwarded-user"), ["bob@neo.local"]);
    assert_eq!(headers(&seen, "x-forwarded-groups"), ["members"]);

    // Signed out, then in again with the same passkey, in a new browser.
    b.api("logout", json!({})).await;
    assert_eq!(b.get("/api/x").await.0, StatusCode::UNAUTHORIZED);
    let mut other = Browser::new(&s);
    assert_eq!(other.sign_in(&mut k).await.0, StatusCode::OK);
    assert_eq!(other.get("/api/x").await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_passkey_answer_that_is_not_for_here_and_now_is_refused() {
    let s = start().await;
    let (_, mut k) = first(&s).await;
    let mut b = Browser::new(&s);
    let here = s.origin.clone();
    // Another site, another name, no fingerprint nor PIN, nobody present.
    for (origin, rp, flags) in [
        ("https://evil.example", "localhost", 0x05),
        (here.as_str(), "evil.example", 0x05),
        (here.as_str(), "localhost", 0x01),
        (here.as_str(), "localhost", 0x04),
    ] {
        let (_, begun) = b.api("login/start", json!({})).await;
        let a = k.answer(&begun, origin, rp, flags);
        refused(&b.api("login/finish", a).await, "refused");
    }
    // Someone else's key under this passkey's name.
    let (_, begun) = b.api("login/start", json!({})).await;
    let mut thief = Key::new();
    thief.id.clone_from(&k.id);
    thief.handle.clone_from(&k.handle);
    thief.count = 1000;
    let a = thief.get(&begun, &here);
    refused(&b.api("login/finish", a).await, "refused");
    // The right key for another account.
    let (_, begun) = b.api("login/start", json!({})).await;
    let mut a = k.get(&begun, &here);
    a["userHandle"] = json!(b64(&[7; 16]));
    refused(&b.api("login/finish", a).await, "refused");
    // An answer already used, then the same answer to a new question.
    let mut b = Browser::new(&s);
    let (_, begun) = b.api("login/start", json!({})).await;
    let a = k.get(&begun, &here);
    assert_eq!(b.api("login/finish", a.clone()).await.0, StatusCode::OK);
    refused(&b.api("login/finish", a.clone()).await, "expired");
    let (_, begun) = b.api("login/start", json!({})).await;
    let mut again = a;
    again["flow"] = begun["flow"].clone();
    refused(&b.api("login/finish", again).await, "refused");
    // A copy of the key: its counter is behind.
    k.count -= 1;
    refused(&b.sign_in(&mut k).await, "refused");
    assert_eq!(b.sign_in(&mut k).await.0, StatusCode::OK);
    // A registration cannot answer a sign-in, and an edited key is noticed.
    let (_, begun) = b.api("login/start", json!({})).await;
    let mut a = k.get(&begun, &here);
    let mut sig = unb64(a["signature"].as_str().unwrap());
    let last = sig.len() - 1;
    sig[last] ^= 1;
    a["signature"] = json!(b64(&sig));
    refused(&b.api("login/finish", a).await, "refused");
}

#[tokio::test]
async fn a_synced_passkey_that_never_counts_still_works() {
    let s = start().await;
    let (mut b, mut k) = (Browser::new(&s), Key::new());
    k.counts = false;
    let code = s.first_code();
    let r = b
        .register(&mut k, json!({ "code": code, "name": "alice" }))
        .await;
    assert_eq!(r.0, StatusCode::OK);
    for _ in 0..3 {
        assert_eq!(b.sign_in(&mut k).await.0, StatusCode::OK);
    }
}

#[tokio::test]
async fn another_site_cannot_act_through_the_browser() {
    let s = start().await;
    let (b, _) = first(&s).await;
    let evil = |r: reqwest::RequestBuilder| r.header("cookie", &b.cookie);
    let url = format!("{}/api/x", s.origin);
    // From another site, with and without its name; a WebSocket is a GET that changes things.
    for r in [
        evil(b.http.post(&url)).header("origin", "https://evil.example"),
        evil(b.http.post(&url)).header("origin", "null"),
        evil(b.http.post(&url)).header("sec-fetch-site", "cross-site"),
        evil(b.http.post(&url)).header("sec-fetch-site", "same-site"),
        evil(b.http.get(&url))
            .header("origin", "https://evil.example")
            .header("upgrade", "websocket"),
        evil(b.http.post(format!("{}/_gate/api/people/invite", s.origin)))
            .header("origin", "https://evil.example")
            .json(&json!({ "name": "mallory", "admin": true })),
    ] {
        assert_eq!(r.send().await.unwrap().status(), StatusCode::FORBIDDEN);
    }
    // A name that points here but is not ours (DNS rebinding, or the bare address), signed in or not.
    for host in ["evil.example", &s.at.to_string()] {
        let r = evil(b.http.get(&url))
            .header("host", host)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::MISDIRECTED_REQUEST);
        assert!(r.text().await.unwrap().contains(&s.origin));
    }
    // Ours still work.
    assert_eq!(
        b.ask(Method::POST, "/api/x").send().await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn sessions_and_passkeys_are_listed_and_revoked() {
    let s = start().await;
    let (mut b, mut k) = first(&s).await;
    let mut phone = Browser::new(&s);
    assert_eq!(phone.sign_in(&mut k).await.0, StatusCode::OK);
    let list = b.get("/_gate/api/account").await.1;
    let sessions = list["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let other = sessions.iter().find(|s| s["current"] == false).unwrap();
    // Someone else's session is out of reach.
    let (mut bob, mut bobs) = invited(&s, &mut b, "bob").await;
    bob.api("sessions/revoke", json!({ "id": other["id"] }))
        .await;
    assert_eq!(phone.get("/api/x").await.0, StatusCode::OK);
    b.api("sessions/revoke", json!({ "id": other["id"] })).await;
    assert_eq!(phone.get("/api/x").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(b.get("/api/x").await.0, StatusCode::OK);

    // The last passkey stays; with a second one, the first can go, and closes what it opened.
    refused(
        &b.api("passkeys/remove", json!({ "id": b64(&k.id) })).await,
        "last-passkey",
    );
    let mut second = Key::new();
    assert_eq!(b.register(&mut second, json!({})).await.0, StatusCode::OK);
    refused(&b.register(&mut second, json!({})).await, "passkey-known");
    assert_eq!(phone.sign_in(&mut second).await.0, StatusCode::OK);
    // Bob cannot remove it.
    let r = bob
        .api("passkeys/remove", json!({ "id": b64(&k.id) }))
        .await;
    refused(&r, "last-passkey");
    assert_eq!(
        phone
            .api("passkeys/remove", json!({ "id": b64(&k.id) }))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(b.get("/api/x").await.0, StatusCode::UNAUTHORIZED);
    refused(&b.sign_in(&mut k).await, "refused");
    assert_eq!(phone.get("/api/x").await.0, StatusCode::OK);
    assert_eq!(bob.sign_in(&mut bobs).await.0, StatusCode::OK);
}

#[tokio::test]
async fn only_an_administrator_with_a_recent_passkey_manages_people() {
    let s = start().await;
    let (mut b, mut k) = first(&s).await;
    let (mut bob, _) = invited(&s, &mut b, "bob").await;
    for (path, body) in [
        ("people/invite", json!({ "name": "eve", "admin": true })),
        ("people/link", json!({ "name": "alice" })),
        ("people/remove", json!({ "name": "alice" })),
        ("invites/revoke", json!({ "id": "x" })),
    ] {
        refused(&bob.api(path, body.clone()).await, "admin-only");
        refused(&Browser::new(&s).api(path, body).await, "sign-in");
    }
    assert!(bob
        .get("/_gate/api/account")
        .await
        .1
        .get("people")
        .is_none());

    // Ten minutes later: the page must ask for the passkey again before anything that lasts.
    let db = rusqlite::Connection::open(&s.db).unwrap();
    db.execute("UPDATE sessions SET created = created - 600", [])
        .unwrap();
    refused(
        &b.api("people/invite", json!({ "name": "eve" })).await,
        "again",
    );
    refused(
        &b.api("passkeys/remove", json!({ "id": b64(&k.id) })).await,
        "again",
    );
    refused(&b.register(&mut Key::new(), json!({})).await, "again");
    assert_eq!(b.get("/api/x").await.0, StatusCode::OK);
    assert_eq!(b.sign_in(&mut k).await.0, StatusCode::OK);
    assert_eq!(
        b.get("/_gate/api/account").await.1["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    refused(
        &b.api("people/invite", json!({ "name": "bob" })).await,
        "name-taken",
    );
    refused(
        &b.api("people/invite", json!({ "name": "a b,c" })).await,
        "bad-name",
    );
    refused(
        &b.api("people/remove", json!({ "name": "alice" })).await,
        "last-admin",
    );

    // An invitation taken back does not work.
    let (_, r) = b.api("people/invite", json!({ "name": "eve" })).await;
    let invites = b.get("/_gate/api/account").await.1["invites"].clone();
    b.api("invites/revoke", json!({ "id": invites[0]["id"] }))
        .await;
    let mut eve = Browser::new(&s);
    refused(
        &eve.register(&mut Key::new(), json!({ "code": code_of(&r) }))
            .await,
        "bad-code",
    );
    // Nor one that waited too long.
    let (_, r) = b.api("people/invite", json!({ "name": "eve" })).await;
    db.execute("UPDATE invites SET expires = expires - 86400", [])
        .unwrap();
    refused(
        &eve.register(&mut Key::new(), json!({ "code": code_of(&r) }))
            .await,
        "bad-code",
    );
}

#[tokio::test]
async fn a_lost_passkey_is_replaced_from_the_server() {
    let s = start().await;
    let (_, old) = first(&s).await;
    let code = s.store().link("alice").unwrap();
    let (mut b, mut new) = (Browser::new(&s), Key::new());
    assert_eq!(
        b.api("code", json!({ "code": code })).await.1["name"],
        "alice"
    );
    assert_eq!(
        b.register(&mut new, json!({ "code": code })).await.0,
        StatusCode::OK
    );
    let seen = b.get("/api/x").await.1;
    assert_eq!(headers(&seen, "x-forwarded-user"), ["alice@neo.local"]);
    refused(
        &b.register(&mut Key::new(), json!({ "code": code })).await,
        "bad-code",
    );
    // The lost one can now be removed.
    assert_eq!(
        b.api("passkeys/remove", json!({ "id": b64(&old.id) }))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(b.sign_in(&mut new).await.0, StatusCode::OK);
}

#[tokio::test]
async fn attempts_are_limited_for_each_address() {
    let s = start().await;
    let mut b = Browser::new(&s);
    b.from = "10.9.9.9, 203.0.113.5".into();
    for _ in 0..20 {
        refused(&b.api("code", json!({ "code": "nope" })).await, "bad-code");
    }
    // What the browser writes before the front's own word does not change who it is.
    b.from = "10.1.2.3, 203.0.113.5".into();
    refused(&b.api("code", json!({ "code": "nope" })).await, "slow-down");
    refused(&b.api("login/start", json!({})).await, "slow-down");
    b.from = "203.0.113.6".into();
    assert_eq!(b.api("login/start", json!({})).await.0, StatusCode::OK);
}

#[tokio::test]
async fn an_open_connection_ends_with_its_session() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
    let s = start().await;
    let (mut b, _) = first(&s).await;
    let connect = |cookie: String| {
        let mut r = format!("ws://localhost:{}/api/ws", s.at.port())
            .into_client_request()
            .unwrap();
        let h = r.headers_mut();
        h.insert("origin", s.origin.parse().unwrap());
        h.insert("sec-websocket-protocol", "neo-gateway-v1".parse().unwrap());
        h.insert("cookie", cookie.parse().unwrap());
        async move {
            let tcp = tokio::net::TcpStream::connect(s.at).await.unwrap();
            tokio_tungstenite::client_async(r, tcp).await
        }
    };
    assert!(connect("neo-gate=wrong".into()).await.is_err());
    let (mut bob, _) = invited(&s, &mut b, "bob").await;
    let (mut ws, _) = connect(bob.cookie.clone()).await.unwrap();
    assert_eq!(
        ws.next().await.unwrap().unwrap(),
        Message::text("bob@neo.local")
    );
    ws.send(Message::text("ping")).await.unwrap();
    assert_eq!(ws.next().await.unwrap().unwrap(), Message::text("ping"));
    let mut stream = bob.ask(Method::GET, "/stream").send().await.unwrap();
    assert!(stream.chunk().await.unwrap().is_some());

    assert_eq!(
        b.api("people/remove", json!({ "name": "bob" })).await.0,
        StatusCode::OK
    );
    refused(
        &bob.api("passkeys/remove", json!({ "id": "x" })).await,
        "sign-in",
    );
    let ended = async {
        while let Some(Ok(_)) = ws.next().await {}
        while let Ok(Some(_)) = stream.chunk().await {}
    };
    tokio::time::timeout(Duration::from_secs(20), ended)
        .await
        .expect("both end soon after the account is removed");
}

#[tokio::test]
async fn a_removed_administrator_leaves_no_invitation_behind() {
    let s = start().await;
    let (mut alice, _) = first(&s).await;
    let (_, r) = alice
        .api("people/invite", json!({ "name": "carol", "admin": true }))
        .await;
    let (mut carol, mut k) = (Browser::new(&s), Key::new());
    let r = carol.register(&mut k, json!({ "code": code_of(&r) })).await;
    assert_eq!(r.0, StatusCode::OK);
    let (_, later) = carol.api("people/invite", json!({ "name": "eve" })).await;
    let r = alice.api("people/remove", json!({ "name": "carol" })).await;
    assert_eq!(r.0, StatusCode::OK);
    let mut eve = Browser::new(&s);
    let r = eve
        .register(&mut Key::new(), json!({ "code": code_of(&later) }))
        .await;
    refused(&r, "bad-code");
}

#[tokio::test]
async fn nothing_kept_opens_a_session() {
    let s = start().await;
    let (mut b, _) = first(&s).await;
    let (_, r) = b.api("people/invite", json!({ "name": "bob" })).await;
    let secret = b.cookie.split_once('=').unwrap().1;
    let mut kept = std::fs::read(&s.db).unwrap();
    kept.extend(std::fs::read(s.db.with_extension("db-wal")).unwrap_or_default());
    let has = |what: &str| kept.windows(what.len()).any(|w| w == what.as_bytes());
    assert!(has("alice"), "the right files were read");
    let code = code_of(&r);
    assert!(!has(secret) && !has(&code) && !has(&code.replace('-', "")));
}
