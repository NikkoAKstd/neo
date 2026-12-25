//! `PATCH /api/sessions/{id}` and `DELETE /api/sessions/{id}`, compared with
//! the recordings of the Python server
//! (`tests/contract/recorded/rest_session_patch_delete.jsonl`). The app sends
//! BARE writes (its `mutation-snapshot` read gets a 404 "Not Found"), so the
//! mutation identity is accepted and ignored. Data goes through the store and
//! (for the running-turn case) a real WebSocket turn against a slow fake LLM.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use futures::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use neo_server::auth::Identity;
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::{NewMessage, NewSession, Role, SessionId, SessionPatch, Store};
use neo_testkit::{assert_same_shape, FakeLlm, Scripted};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;

const LOGIN: &str = "alice@example.com";
const REC: &str = "rest_session_patch_delete";

struct Env {
    app: Router,
    state: AppState,
    store: Store,
    token: String,
    _fake: Option<FakeLlm>,
    _dir: tempfile::TempDir,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn env() -> Env {
    env_with(None).await
}

async fn env_with(fake: Option<FakeLlm>) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = match &fake {
        Some(f) => format!("{}/v1", f.base_url),
        None => "http://127.0.0.1:9/v1".into(),
    };
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build(store.clone(), Arc::new(cfg), dir.path());
    let token = state.auth.tokens.issue(LOGIN, now()).await.unwrap().access;
    Env {
        app: router(state.clone()),
        state,
        store,
        token,
        _fake: fake,
        _dir: dir,
    }
}

/// The whole recorded line (`request`, `response`, `status`).
fn rec_line(line: usize) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/{REC}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(text.lines().nth(line - 1).unwrap()).unwrap();
    v["http"].clone()
}

fn recorded(line: usize) -> Value {
    rec_line(line)["response"].clone()
}

struct Reply {
    status: StatusCode,
    www_authenticate: Option<String>,
    content_type: Option<String>,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }
}

async fn send_raw(
    app: &Router,
    method: &str,
    uri: &str,
    auth: Option<&str>,
    body: Option<Vec<u8>>,
    content_type: Option<&str>,
) -> Reply {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(a) = auth {
        req = req.header(header::AUTHORIZATION, a);
    }
    if let Some(c) = content_type {
        req = req.header(header::CONTENT_TYPE, c);
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(body.unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let h = |n| {
        resp.headers()
            .get(n)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    let www_authenticate = h(header::WWW_AUTHENTICATE);
    let content_type = h(header::CONTENT_TYPE);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        www_authenticate,
        content_type,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn request(env: &Env, method: &str, uri: &str, body: Option<Vec<u8>>) -> Reply {
    send_raw(
        &env.app,
        method,
        uri,
        Some(&format!("Bearer {}", env.token)),
        body,
        Some("application/json"),
    )
    .await
}

async fn get(env: &Env, uri: &str) -> Reply {
    request(env, "GET", uri, None).await
}

async fn patch(env: &Env, id: &str, body: Value) -> Reply {
    request(
        env,
        "PATCH",
        &format!("/api/sessions/{id}?profile=default"),
        Some(body.to_string().into_bytes()),
    )
    .await
}

async fn delete(env: &Env, id: &str, query: &str) -> Reply {
    request(env, "DELETE", &format!("/api/sessions/{id}{query}"), None).await
}

fn new_session() -> NewSession {
    NewSession {
        model: "fake-model".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

async fn add(store: &Store, s: &SessionId, role: Role, text: &str) {
    store
        .append_message(
            s,
            NewMessage {
                role,
                content: text.into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
}

/// A session with one exchange.
async fn session(store: &Store, q: &str) -> String {
    let s = store.create_session(new_session()).await.unwrap().id;
    add(store, &s, Role::User, q).await;
    add(store, &s, Role::Assistant, "answer").await;
    tokio::time::sleep(Duration::from_millis(3)).await;
    s.0
}

fn rows(list: &Value) -> Vec<Value> {
    list["sessions"].as_array().unwrap().clone()
}

fn row<'a>(rows: &'a [Value], id: &str) -> &'a Value {
    rows.iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("{id} not listed"))
}

async fn list(env: &Env, query: &str) -> Vec<Value> {
    let r = get(env, &format!("/api/profiles/sessions?{query}")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    rows(&r.json())
}

const IDENT: fn() -> Value =
    || json!({"request_id": "r1", "expected_revision": 1, "expected_generation": 0});

fn with_identity(mut body: Value) -> Value {
    for (k, v) in IDENT().as_object().unwrap() {
        if body.get(k).is_none() {
            body[k] = v.clone();
        }
    }
    body
}

// ------------------------------------------------------------- PATCH

#[tokio::test]
async fn patch_updates_flags_and_title_and_matches_recording() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    let b = session(&env.store, "beta").await;

    // title (recorded line 2): shape, and effect in the list
    let r = patch(
        &env,
        &a,
        with_identity(json!({"title": "Renamed by PATCH"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_same_shape(&r.json(), &recorded(2), &[]);
    assert_eq!(r.json()["session_id"], a.as_str());
    assert_eq!(r.json()["title"], "Renamed by PATCH");
    assert_eq!(r.json()["operation"], "sidebar");
    assert_eq!(r.content_type.as_deref(), Some("application/json"));
    let l = list(&env, "archived=include").await;
    assert_eq!(row(&l, &a)["title"], "Renamed by PATCH");

    // pinned (line 4), unread (line 8)
    let r = patch(&env, &a, with_identity(json!({"pinned": true}))).await;
    assert_same_shape(&r.json(), &recorded(4), &[]);
    assert_eq!(r.json()["pinned"], true);
    let r = patch(&env, &a, with_identity(json!({"unread": true}))).await;
    assert_same_shape(&r.json(), &recorded(8), &[]);
    let l = list(&env, "archived=include").await;
    assert_eq!(row(&l, &a)["pinned"], true);
    assert_eq!(row(&l, &a)["unread"], true);
    assert_eq!(row(&l, &b)["pinned"], false);
    assert_eq!(row(&l, &b)["unread"], false);

    // two fields at once (line 11): only the changed fields come back
    let r = patch(
        &env,
        &a,
        with_identity(json!({"unread": false, "pinned": false})),
    )
    .await;
    assert_same_shape(&r.json(), &recorded(11), &[]);
    assert_eq!(r.json()["pinned"], false);
    assert_eq!(r.json()["unread"], false);
    let l = list(&env, "archived=include").await;
    assert_eq!(row(&l, &a)["pinned"], false);
    assert_eq!(row(&l, &a)["unread"], false);

    // archived (lines 15-16): exclude / only / include follow
    let r = patch(&env, &a, json!({"archived": true})).await;
    assert_same_shape(&r.json(), &recorded(15), &[]);
    let ids = |l: &[Value]| -> Vec<String> {
        l.iter().map(|r| r["id"].as_str().unwrap().into()).collect()
    };
    assert_eq!(ids(&list(&env, "archived=exclude").await), vec![b.clone()]);
    assert_eq!(ids(&list(&env, "archived=only").await), vec![a.clone()]);
    assert_eq!(list(&env, "archived=include").await.len(), 2);
    let r = patch(&env, &a, json!({"archived": false, "profile": "default"})).await;
    assert_same_shape(&r.json(), &recorded(16), &[]);
    assert_eq!(list(&env, "archived=exclude").await.len(), 2);
    assert!(list(&env, "archived=only").await.is_empty());

    // hidden (lines 29, 31) and the unknown key ignored (line 32)
    let r = patch(&env, &b, json!({"hidden": true})).await;
    assert_same_shape(&r.json(), &recorded(29), &[]);
    assert_eq!(ids(&list(&env, "archived=include").await), vec![a.clone()]);
    let r = patch(&env, &b, json!({"hidden": false})).await;
    assert_same_shape(&r.json(), &recorded(31), &[]);
    assert_eq!(list(&env, "archived=include").await.len(), 2);
    let r = patch(&env, &b, json!({"bogus_key": 1, "pinned": true})).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_same_shape(&r.json(), &recorded(32), &[]);
    assert!(r.json().get("bogus_key").is_none());
    assert_eq!(
        row(&list(&env, "archived=include").await, &b)["pinned"],
        true
    );
    // the untouched session `a` kept its own state throughout
    assert_eq!(
        row(&list(&env, "archived=include").await, &a)["title"],
        "Renamed by PATCH"
    );
    // the exact reply of a PATCH is the recorded one up to the counters
    let want = recorded(33);
    let r = patch(&env, &b, json!({"pinned": false})).await;
    let got = r.json();
    assert_eq!(got["ok"], want["ok"]);
    assert_eq!(got["operation"], want["operation"]);
    assert_eq!(got["pinned"], false);
}

#[tokio::test]
async fn patch_title_rules() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    let title = |l: Vec<Value>| l.iter().find(|r| r["id"] == a.as_str()).unwrap()["title"].clone();

    // trimmed (line 20)
    let r = patch(&env, &a, json!({"title": "  Trim me  "})).await;
    assert_eq!(r.json()["title"], "Trim me");
    assert_eq!(title(list(&env, "").await), "Trim me");
    // blank clears, "" (line 18) and whitespace only (line 19): NULL, key present
    for blank in ["", "   ", "\t\n "] {
        patch(&env, &a, json!({"title": "something"})).await;
        let r = patch(&env, &a, json!({"title": blank})).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_same_shape(&r.json(), &recorded(18), &[]);
        assert_eq!(r.json()["title"], Value::Null, "{blank:?}");
        assert_eq!(title(list(&env, "").await), Value::Null);
        assert_eq!(
            env.store
                .get_session(&SessionId(a.clone()))
                .await
                .unwrap()
                .title,
            None
        );
    }
    // exactly 100 characters pass, 101 fail (lines 25-26 for the text)
    let ok = "x".repeat(100);
    let r = patch(&env, &a, json!({"title": ok})).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = patch(&env, &a, json!({"title": "x".repeat(101)})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        r.json(),
        json!({"detail": "Title too long (101 chars, max 100)"})
    );
    let r = patch(&env, &a, json!({"title": "x".repeat(200)})).await;
    assert_eq!(r.json(), recorded(25));
    assert_eq!(rec_line(25)["status"], 400);
    // the failed attempts changed nothing
    assert_eq!(title(list(&env, "").await), "x".repeat(100).as_str());
    // the limit is on the trimmed text
    let padded = format!("  {}  ", "y".repeat(100));
    assert_eq!(
        patch(&env, &a, json!({"title": padded})).await.status,
        StatusCode::OK
    );
    // Unicode counts in characters, not bytes: 100 emoji (400 bytes) pass,
    // 101 are refused with the character count
    let r = patch(&env, &a, json!({"title": "😀".repeat(100)})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(title(list(&env, "").await), "😀".repeat(100).as_str());
    let r = patch(&env, &a, json!({"title": "é".repeat(101)})).await;
    assert_eq!(
        r.json(),
        json!({"detail": "Title too long (101 chars, max 100)"})
    );
    // NUL is refused (and not echoed)
    let r = patch(&env, &a, json!({"title": "a\u{0}b"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(!r.body.contains('\0') && !r.body.contains("u0000"));
    assert_eq!(title(list(&env, "").await), "😀".repeat(100).as_str());
    // duplicates are NOT refused (deliberate deviation from line 28)
    let b = session(&env.store, "beta").await;
    assert_eq!(
        patch(&env, &a, json!({"title": "Dup title"})).await.status,
        StatusCode::OK
    );
    let r = patch(&env, &b, json!({"title": "Dup title"})).await;
    assert_eq!(rec_line(28)["status"], 400);
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let l = list(&env, "").await;
    assert_eq!(row(&l, &a)["title"], "Dup title");
    assert_eq!(row(&l, &b)["title"], "Dup title");
}

#[tokio::test]
async fn patch_rejects_invalid_types_empty_body_unknown_keys_as_recorded() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    patch(&env, &a, json!({"title": "keep", "pinned": true})).await;

    // wrong types: FastAPI 422 arrays (lines 21-23, 36)
    for (body, line) in [
        (json!({"title": 123}), 21),
        (json!({"pinned": "yes"}), 22),
        (json!({"archived": 1}), 23),
        (json!({"title": "x", "expected_revision": "1"}), 36),
    ] {
        let r = patch(&env, &a, with_identity(body.clone())).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(rec_line(line)["status"], 422);
        let want = recorded(line);
        assert_eq!(r.json()["detail"][0]["type"], want["detail"][0]["type"]);
        assert_eq!(r.json()["detail"][0]["loc"], want["detail"][0]["loc"]);
        assert_eq!(r.json()["detail"][0]["msg"], want["detail"][0]["msg"]);
        assert_same_shape(&r.json(), &want, &[]);
    }
    // identity keys only (line 17), explicit null (line 24), nothing, only
    // unknown keys: 400 invalid_params, nothing changed
    for body in [
        with_identity(json!({})),
        with_identity(json!({"unread": null})),
        with_identity(json!({"title": null})),
        json!({}),
        json!({"bogus_key": 1}),
        json!({"profile": "default"}),
    ] {
        let r = patch(&env, &a, body.clone()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(r.json(), recorded(17), "{body}");
    }
    // malformed JSON, not an object, empty body: 4xx FastAPI-style, never 500
    for raw in ["{", "not json", "[1,2]", "\"str\"", "42", "null", ""] {
        let r = request(
            &env,
            "PATCH",
            &format!("/api/sessions/{a}"),
            Some(raw.as_bytes().to_vec()),
        )
        .await;
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{raw:?}: {}",
            r.body
        );
        assert!(r.json()["detail"].is_array(), "{raw:?}");
        assert!(!r.body.contains("not json"), "input echoed: {}", r.body);
    }
    // a non-JSON content type does not change that: the body is JSON or not
    let r = send_raw(
        &env.app,
        "PATCH",
        &format!("/api/sessions/{a}"),
        Some(&format!("Bearer {}", env.token)),
        Some(b"{\"pinned\":false}".to_vec()),
        Some("text/plain"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // an invalid body of a known session left the data untouched
    let rec = env.store.get_session(&SessionId(a.clone())).await.unwrap();
    assert_eq!(rec.title.as_deref(), Some("keep"));
    // an echoed `input` is short and harmless only
    let r = patch(&env, &a, json!({"pinned": "<script>alert(1)</script>"})).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!r.body.contains("script"), "{}", r.body);
}

#[tokio::test]
async fn patch_oversized_body_is_413() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    // a valid JSON object over 16 KiB
    let big = json!({"title": "t", "pad": "p".repeat(17 * 1024)}).to_string();
    let r = request(
        &env,
        "PATCH",
        &format!("/api/sessions/{a}"),
        Some(big.into_bytes()),
    )
    .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(r.json(), json!({"detail": "request body too large"}));
    // just under the limit still works
    let ok = json!({"title": "t", "pad": "p".repeat(15 * 1024)}).to_string();
    let r = request(
        &env,
        "PATCH",
        &format!("/api/sessions/{a}"),
        Some(ok.into_bytes()),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // unauthenticated: 401 wins over 413
    let big = vec![b'x'; 100 * 1024];
    let r = send_raw(
        &env.app,
        "PATCH",
        &format!("/api/sessions/{a}"),
        None,
        Some(big),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // the title of the first (refused) call was not applied
    let rec = env.store.get_session(&SessionId(a)).await.unwrap();
    assert_eq!(rec.title.as_deref(), Some("t"));
}

#[tokio::test]
async fn patch_unknown_and_empty_sessions_are_404_as_recorded() {
    let env = env().await;
    // line 41: unknown id
    let r = patch(
        &env,
        "no-such-session",
        with_identity(json!({"title": "ghost"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(rec_line(41)["status"], 404);
    assert_eq!(r.json(), recorded(41));
    // line 42: a session that exists but has no message
    let empty = env.store.create_session(new_session()).await.unwrap().id.0;
    let r = patch(&env, &empty, json!({"title": "never persisted"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json(), recorded(42));
    assert_eq!(
        env.store
            .get_session(&SessionId(empty.clone()))
            .await
            .unwrap()
            .title,
        None
    );
    // the 404 does not echo the id, and is not the word "session" for the app
    assert!(!r.body.contains(&empty));
    // once it has a message it can be renamed
    add(&env.store, &SessionId(empty.clone()), Role::User, "hi").await;
    assert_eq!(
        patch(&env, &empty, json!({"title": "now"})).await.status,
        StatusCode::OK
    );
    // an over-long id cannot exist
    let r = patch(&env, &"a".repeat(5000), json!({"title": "x"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn patch_unknown_profile_is_404() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    // line 44: the profile is read from the BODY
    let r = patch(
        &env,
        &a,
        with_identity(json!({"title": "Body profile wins?", "profile": "does-not-exist"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json(), recorded(44));
    assert_eq!(
        env.store
            .get_session(&SessionId(a.clone()))
            .await
            .unwrap()
            .title,
        None
    );
    // line 43: the query profile is ignored
    let r = request(
        &env,
        "PATCH",
        &format!("/api/sessions/{a}?profile=does-not-exist"),
        Some(json!({"title": "ghost profile"}).to_string().into_bytes()),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // `default` and `all` name our only profile; hostile names are not echoed
    for p in ["default", "all"] {
        let r = patch(&env, &a, json!({"pinned": true, "profile": p})).await;
        assert_eq!(r.status, StatusCode::OK, "{p}");
    }
    let r = patch(&env, &a, json!({"pinned": true, "profile": "<b>x</b>"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(!r.body.contains("<b>"));
    // a non-string profile is a type error
    let r = patch(&env, &a, json!({"pinned": true, "profile": 5})).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn bare_write_without_request_id_is_accepted() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    // lines 12-14 / 50 / 53 / 57: Python refuses bare writes with a 409; the
    // app only sends them to a host without `mutation-snapshot`, so we take them
    for line in [12, 50] {
        assert_eq!(rec_line(line)["status"], 409);
    }
    let r = patch(&env, &a, json!({"title": "Bare rename"})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["title"], "Bare rename");
    // a stale revision / wrong generation / replayed request id (lines 34,
    // 37, 40) are not conflicts here: the identity is ignored
    let r = patch(
        &env,
        &a,
        json!({"title": "Stale", "request_id": "r-stale", "expected_revision": 99999, "expected_generation": 99}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    for _ in 0..2 {
        let r = patch(
            &env,
            &a,
            json!({"title": "Replayed", "request_id": "req-019"}),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
    }
    let r = patch(
        &env,
        &a,
        json!({"title": "Replayed, other body", "request_id": "req-019"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // identity without a revision (line 35) is accepted too
    let r = patch(
        &env,
        &a,
        json!({"title": "Identity w/o rev", "request_id": "r-norev"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // bare DELETE (line 50), query parameters ignored
    let b = session(&env.store, "beta").await;
    let r = delete(&env, &b, "").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["deleted_ids"], json!([b]));
    let c = session(&env.store, "gamma").await;
    let r = delete(&env, &c, "?request_id=zz&whatever=1&expected_revision=abc").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

#[tokio::test]
async fn hidden_true_removes_session_from_list_but_messages_still_readable() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    let b = session(&env.store, "beta").await;
    let r = patch(&env, &a, json!({"hidden": true})).await;
    assert_eq!(r.status, StatusCode::OK);
    for q in ["archived=include", "archived=exclude", "archived=only"] {
        let l = list(&env, q).await;
        assert!(l.iter().all(|r| r["id"] != a.as_str()), "{q}");
    }
    assert_eq!(list(&env, "archived=include").await.len(), 1);
    // still readable by id, with its messages
    let r = get(&env, &format!("/api/sessions/{a}/messages")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["messages"].as_array().unwrap().len(), 2);
    // and can still be renamed, then un-hidden
    assert_eq!(
        patch(&env, &a, json!({"title": "still here"})).await.status,
        StatusCode::OK
    );
    patch(&env, &a, json!({"hidden": false})).await;
    let l = list(&env, "archived=include").await;
    assert_eq!(l.len(), 2);
    assert_eq!(row(&l, &a)["title"], "still here");
    let _ = b;
}

// ------------------------------------------------------------ DELETE

#[tokio::test]
async fn delete_removes_session_and_messages_and_matches_recording() {
    let env = env().await;
    let keep = session(&env.store, "keep").await;
    let doomed = session(&env.store, "doomed").await;
    let q =
        "?profile=default&expected_generation=0&expected_revision=0&request_id=4e5eb08a4ca7dd52";
    let r = delete(&env, &doomed, q).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_same_shape(&r.json(), &recorded(47), &[]);
    assert_eq!(
        r.json(),
        json!({"ok": true, "session_id": doomed, "revision": r.json()["revision"],
               "execution_generation": r.json()["execution_generation"],
               "operation": "delete", "deleted_ids": [doomed]})
    );
    assert_eq!(r.content_type.as_deref(), Some("application/json"));
    // gone from the list, its messages are gone (line 51), the other is intact
    let l = list(&env, "archived=include").await;
    assert_eq!(l.len(), 1);
    assert_eq!(l[0]["id"], keep.as_str());
    let m = get(&env, &format!("/api/sessions/{doomed}/messages")).await;
    assert_eq!(m.status, StatusCode::NOT_FOUND);
    assert_eq!(m.json(), recorded(51));
    assert_eq!(
        env.store
            .message_count(&SessionId(doomed.clone()))
            .await
            .unwrap(),
        0
    );
    assert!(env
        .store
        .get_session(&SessionId(doomed.clone()))
        .await
        .is_err());
    assert_eq!(
        env.store
            .message_count(&SessionId(keep.clone()))
            .await
            .unwrap(),
        2
    );
    // pinned / archived / hidden sessions are deleted too
    let p = session(&env.store, "pinned").await;
    patch(
        &env,
        &p,
        json!({"pinned": true, "archived": true, "hidden": true}),
    )
    .await;
    assert_eq!(delete(&env, &p, q).await.status, StatusCode::OK);
    assert!(env.store.get_session(&SessionId(p)).await.is_err());
    // an unknown profile is refused first and deletes nothing (line 62)
    let r = delete(
        &env,
        &keep,
        "?profile=does-not-exist&request_id=r&expected_revision=0",
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        r.json()["detail"],
        "Profile 'does-not-exist' does not exist."
    );
    assert_eq!(env.store.message_count(&SessionId(keep)).await.unwrap(), 2);
}

#[tokio::test]
async fn delete_unknown_id_without_expected_generation_is_400_with_is_200_already_absent() {
    let env = env().await;
    // lines 56 / 49 / 60: no expected_generation: invalid_params
    for q in [
        "?profile=default&expected_revision=0&request_id=req-027",
        "?profile=default&request_id=r-empty&expected_revision=99999",
        "",
        "?profile=default",
    ] {
        let r = delete(&env, "no-such-session", q).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
        assert_eq!(r.json(), recorded(56), "{q}");
    }
    // lines 58-59: with expected_generation, whatever its value
    for q in [
        "?profile=default&expected_generation=0&expected_revision=0&request_id=req-gen1",
        "?expected_generation=7",
        "?expected_generation=",
        "?expected_generation=abc",
    ] {
        let r = delete(&env, "no-such-session", q).await;
        assert_eq!(r.status, StatusCode::OK, "{q}: {}", r.body);
        assert_eq!(r.json(), recorded(58), "{q}");
    }
    // a known session is never reported as absent
    let a = session(&env.store, "alpha").await;
    let r = delete(&env, &a, "").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.json().get("already_absent").is_none());
}

#[tokio::test]
async fn delete_twice_behaves_like_unknown_id() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    let b = session(&env.store, "beta").await;
    let q = "?expected_generation=0&expected_revision=0&request_id=x";
    assert_eq!(delete(&env, &a, q).await.status, StatusCode::OK);
    // line 59: the second time, with expected_generation: already_absent
    let r = delete(&env, &a, q).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), recorded(59));
    // line 55: without it: 400 invalid_params
    let r = delete(&env, &a, "?expected_revision=0&request_id=req-026").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json(), recorded(55));
    // PATCH of the deleted id: 404; the other session is untouched
    assert_eq!(
        patch(&env, &a, json!({"pinned": true})).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(env.store.message_count(&SessionId(b)).await.unwrap(), 2);
}

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next_json(c: &mut Client) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), c.next())
            .await
            .expect("timed out")
            .expect("connection ended")
            .expect("ws error");
        match m {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message {other:?}"),
        }
    }
}

async fn call(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

async fn serve_env(env: &Env) -> Client {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = env.app.clone();
    tokio::spawn(env.state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    let ticket = env
        .state
        .auth
        .tokens
        .mint_ticket(
            &Identity {
                login: LOGIN.into(),
            },
            now(),
        )
        .unwrap()
        .as_str()
        .to_owned();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws?ticket={ticket}"))
            .await
            .unwrap();
    assert_eq!(next_json(&mut c).await["params"]["type"], "gateway.ready");
    c
}

#[tokio::test]
async fn delete_while_turn_running_is_409_and_keeps_data() {
    let chunks: Vec<String> = vec!["slow ".to_owned(); 20];
    let fake = FakeLlm::start_with_delay(vec![Scripted::Text(chunks)], Duration::from_millis(100));
    let env = env_with(Some(fake)).await;
    let mut c = serve_env(&env).await;
    let created = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = created["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = created["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    assert_eq!(r["result"]["status"], "streaming");
    // wait for the first delta: the turn is really running
    loop {
        let f = next_json(&mut c).await;
        if f["params"]["type"] == "message.delta" {
            break;
        }
    }
    assert_eq!(env.state.sessions.registry.running_count(), 1);
    let before = env
        .store
        .message_count(&SessionId(stored.clone()))
        .await
        .unwrap();

    for q in [
        "",
        "?expected_generation=0&expected_revision=0&request_id=x",
    ] {
        let r = delete(&env, &stored, q).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{q}: {}", r.body);
        assert_eq!(r.json(), json!({"detail": "session busy"}));
    }
    // nothing was deleted: store, registry and the running turn are intact
    assert!(env
        .store
        .get_session(&SessionId(stored.clone()))
        .await
        .is_ok());
    assert_eq!(env.state.sessions.registry.running_count(), 1);
    assert!(env.state.sessions.registry.get_runtime(&rt).is_some());
    assert!(
        env.store
            .message_count(&SessionId(stored.clone()))
            .await
            .unwrap()
            >= before
    );
    // the app's busy notice must not be mistaken for a retryable conflict
    let body = delete(&env, &stored, "").await.body;
    for w in [
        "revision_conflict",
        "stale_generation",
        "mutation_identity_required",
    ] {
        assert!(!body.contains(w));
    }
    // the turn completes with both messages stored ...
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if env.state.sessions.registry.running_count() == 0
                && env
                    .store
                    .message_count(&SessionId(stored.clone()))
                    .await
                    .unwrap()
                    == 2
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("turn ended");
    // ... and once idle the delete goes through
    let r = delete(&env, &stored, "").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(env.store.get_session(&SessionId(stored)).await.is_err());
}

#[tokio::test]
async fn delete_removes_registry_entry() {
    let env = env().await;
    let mut c = serve_env(&env).await;
    let created = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = created["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = created["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    add(&env.store, &SessionId(stored.clone()), Role::User, "hi").await;
    let reg = &env.state.sessions.registry;
    assert_eq!(reg.len(), 1);
    assert!(reg.get_runtime(&rt).is_some());
    let other = session(&env.store, "other").await;
    let r = delete(&env, &stored, "").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(reg.len(), 0);
    assert!(reg.get_runtime(&rt).is_none());
    // the stored id registers afresh under a new runtime id if it ever came
    // back; the other session is unaffected
    assert!(env.store.get_session(&SessionId(other)).await.is_ok());
    // deleting an idle session that never was registered leaves the registry alone
    let reg_other = session(&env.store, "unregistered").await;
    reg.ensure("keep-me").unwrap();
    assert_eq!(delete(&env, &reg_other, "").await.status, StatusCode::OK);
    assert_eq!(reg.len(), 1);
}

// -------------------------------------------------------------- auth

#[tokio::test]
async fn mutations_require_bearer_and_allowlist() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    let t = &env.state.auth.tokens;
    let pair = t.issue(LOGIN, now()).await.unwrap();
    let expired = t.issue(LOGIN, now() - 10_000_000).await.unwrap().access;
    let stranger = t.issue("mallory@example.com", now()).await.unwrap().access;
    let headers: Vec<(&str, Option<String>)> = vec![
        ("absent", None),
        ("scheme only", Some("Bearer".into())),
        ("empty token", Some("Bearer ".into())),
        ("basic", Some(format!("Basic {}", env.token))),
        ("unknown token", Some("Bearer not-a-token".into())),
        ("refresh token", Some(format!("Bearer {}", pair.refresh))),
        ("expired", Some(format!("Bearer {expired}"))),
        (
            "login removed from the allowlist",
            Some(format!("Bearer {stranger}")),
        ),
    ];
    // even an invalid body gets 401: authentication comes before parsing
    let bodies: [&[u8]; 3] = [
        b"{\"title\":\"hacked\"}",
        b"{ not json",
        &[0xff, 0xfe, 0x00],
    ];
    for (what, h) in &headers {
        for body in bodies {
            let r = send_raw(
                &env.app,
                "PATCH",
                &format!("/api/sessions/{a}"),
                h.as_deref(),
                Some(body.to_vec()),
                Some("application/json"),
            )
            .await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "PATCH {what}");
            assert_eq!(
                r.json(),
                json!({"detail": "invalid or expired token"}),
                "{what}"
            );
            assert_eq!(r.www_authenticate.as_deref(), Some("Bearer"), "{what}");
            assert!(!r.body.contains(&env.token));
        }
        let r = send_raw(
            &env.app,
            "DELETE",
            &format!("/api/sessions/{a}"),
            h.as_deref(),
            None,
            None,
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "DELETE {what}");
        assert_eq!(r.www_authenticate.as_deref(), Some("Bearer"), "{what}");
        let r = send_raw(
            &env.app,
            "DELETE",
            "/api/sessions/no-such",
            h.as_deref(),
            None,
            None,
        )
        .await;
        assert_eq!(
            r.status,
            StatusCode::UNAUTHORIZED,
            "no oracle on ids: {what}"
        );
    }
    // nothing changed, the valid token works
    let rec = env.store.get_session(&SessionId(a.clone())).await.unwrap();
    assert_eq!(rec.title, None);
    assert_eq!(
        patch(&env, &a, json!({"title": "ok"})).await.status,
        StatusCode::OK
    );
    assert_eq!(delete(&env, &a, "").await.status, StatusCode::OK);
}

// ------------------------------------------------- unknown routes

#[tokio::test]
async fn mutation_snapshot_route_is_a_missing_route_both_apps_recognise() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    for uri in [
        format!("/api/sessions/{a}/mutation-snapshot?profile=default"),
        "/api/sessions/no-such-session/mutation-snapshot?profile=default".into(),
    ] {
        let r = get(&env, &uri).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(r.content_type.as_deref(), Some("application/json"));
        let detail = r.json()["detail"].as_str().unwrap().to_owned();
        // hermes-conduit, `SessionMutationIdentity.isMissingRoute`: contains "not found" and not
        // "session" (case-insensitive).
        let lower = detail.to_lowercase();
        assert!(
            lower.contains("not found") && !lower.contains("session"),
            "{detail}"
        );
        // hermex, `writeIdentity`: a 404 whose detail starts with this means "no identity here".
        assert!(detail.starts_with("No such API endpoint"), "{detail}");
        // Either way the answer is the same for a session that exists and one that does not.
        assert_eq!(
            r.json(),
            json!({"detail": "No such API endpoint (Not Found)"})
        );
    }
    // same without a token: no oracle, still the fixed JSON body
    let r = send_raw(
        &env.app,
        "GET",
        &format!("/api/sessions/{a}/mutation-snapshot"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        r.json(),
        json!({"detail": "No such API endpoint (Not Found)"})
    );
    // the per-session 404 of the write routes DOES say the word the app
    // treats as "this session is gone" (not a missing route)
    let r = patch(&env, "no-such-session", json!({"title": "x"})).await;
    assert_eq!(r.json(), json!({"detail": "not_found"}));
}

#[tokio::test]
async fn unknown_api_route_is_json_404_and_wrong_method_is_json_405() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    for (method, uri) in [
        ("GET", "/api/nope".to_owned()),
        ("POST", "/api/nope/deeper".to_owned()),
        ("GET", "/api/".to_owned()),
        ("GET", format!("/api/sessions/{a}/nope")),
        ("DELETE", format!("/api/sessions/{a}/messages/extra")),
        ("GET", "/".to_owned()),
    ] {
        for auth in [true, false] {
            let r = if auth {
                request(&env, method, &uri, None).await
            } else {
                send_raw(&env.app, method, &uri, None, None, None).await
            };
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(r.json(), json!({"detail": "Not Found"}), "{method} {uri}");
            assert_eq!(r.content_type.as_deref(), Some("application/json"));
        }
    }
    // known path, wrong method
    for (method, uri) in [
        ("POST", format!("/api/sessions/{a}")),
        ("PUT", format!("/api/sessions/{a}")),
        ("POST", "/api/sessions".to_owned()),
        ("PATCH", "/api/sessions".to_owned()),
        ("POST", "/api/profiles/sessions".to_owned()),
        ("DELETE", format!("/api/sessions/{a}/messages")),
        ("PATCH", "/api/status".to_owned()),
    ] {
        let r = request(&env, method, &uri, None).await;
        assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {uri}");
        assert_eq!(
            r.json(),
            json!({"detail": "Method Not Allowed"}),
            "{method} {uri}"
        );
        assert_eq!(r.content_type.as_deref(), Some("application/json"));
    }
    // and nothing was modified by the wrong-method calls
    assert_eq!(env.store.message_count(&SessionId(a)).await.unwrap(), 2);
}

// ----------------------------------------------------------- hostile

#[tokio::test]
async fn hostile_ids_and_bodies_get_4xx_not_500() {
    let env = env().await;
    let a = session(&env.store, "alpha").await;
    let b = session(&env.store, "beta").await;
    let pct = |s: &str| -> String { s.bytes().map(|b| format!("%{b:02X}")).collect::<String>() };
    let ids = [
        "..".to_owned(),
        ".".to_owned(),
        pct("a/b"),
        pct("../../etc/passwd"),
        pct("a\u{0}b"),
        "%00".to_owned(),
        pct("é😀"),
        pct("日本語"),
        "%ff%fe".to_owned(), // invalid UTF-8
        pct("' OR 1=1 --"),
        pct("<script>"),
        "x".repeat(10_000),
        "%".to_owned(),
        "%zz".to_owned(),
    ];
    for id in &ids {
        for (method, body) in [
            (
                "PATCH",
                Some(
                    json!({"title": "x", "pinned": true})
                        .to_string()
                        .into_bytes(),
                ),
            ),
            ("DELETE", None),
            ("DELETE", Some(Vec::new())),
        ] {
            let uri = format!("/api/sessions/{id}?profile=default&expected_generation=0");
            let r = request(&env, method, &uri, body).await;
            let short = &uri[..uri.len().min(60)];
            assert!(
                r.status.is_client_error() || r.status == StatusCode::OK,
                "{method} {short}: {}",
                r.status
            );
            assert!(
                r.body.len() < 1024,
                "{method} {short}: {} bytes",
                r.body.len()
            );
            let v = r.json();
            assert!(
                v.get("detail").is_some() || v["already_absent"] == true,
                "{short}: {v}"
            );
            assert!(
                !r.body.contains("passwd") && !r.body.contains("script"),
                "{short}"
            );
        }
    }
    // a literal slash (no percent-encoding) is another path: JSON 404
    let r = request(&env, "DELETE", "/api/sessions/a/b", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = request(&env, "PATCH", "/api/sessions/../etc", Some(b"{}".to_vec())).await;
    assert!(r.status.is_client_error());

    // hostile bodies
    let big_title = "t".repeat(15_000);
    let deep = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
    let deep_obj = format!("{}1{}", "{\"a\":".repeat(3000), "}".repeat(3000));
    let many_keys = format!(
        "{{{}}}",
        (0..2500)
            .map(|i| format!("\"k{i}\":1"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let many_known = format!(
        "{{{}\"pinned\":true}}",
        (0..2000).map(|_| "\"pinned\":false,").collect::<String>()
    );
    let bodies: Vec<(&str, Vec<u8>)> = vec![
        (
            "huge title",
            json!({"title": big_title}).to_string().into_bytes(),
        ),
        ("nul title", b"{\"title\":\"a\\u0000b\"}".to_vec()),
        ("raw nul byte", b"{\"title\":\"a\0b\"}".to_vec()),
        ("deep array", deep.into_bytes()),
        ("deep object", deep_obj.into_bytes()),
        (
            "deep value",
            format!("{{\"title\":{}1{}}}", "[".repeat(2000), "]".repeat(2000)).into_bytes(),
        ),
        ("2500 keys", many_keys.into_bytes()),
        ("duplicate known keys", many_known.into_bytes()),
        ("invalid utf-8", vec![b'{', 0xff, 0xfe, b'}']),
        ("lone surrogate", b"{\"title\":\"\\ud800\"}".to_vec()),
        ("bom", b"\xef\xbb\xbf{\"pinned\":true}".to_vec()),
        ("float", b"{\"pinned\":1e999}".to_vec()),
        (
            "huge int",
            b"{\"expected_revision\":999999999999999999999999999,\"pinned\":true}".to_vec(),
        ),
        ("sql", br#"{"title":"'; DROP TABLE sessions; --"}"#.to_vec()),
    ];
    for (what, body) in bodies {
        let r = patch_raw(&env, &a, body).await;
        assert!(
            r.status.is_client_error() || r.status == StatusCode::OK,
            "{what}: {}",
            r.status
        );
        assert!(r.body.len() < 1024, "{what}: {} bytes", r.body.len());
        // a valid title is stored and answered literally; refusals echo nothing
        assert!(
            r.status == StatusCode::OK || !r.body.contains("DROP"),
            "{what}: {}",
            r.body
        );
        assert!(!r.body.contains("\\u0000"), "{what}: {}", r.body);
        r.json();
    }
    // the server is alive and the data is sane
    let l = list(&env, "archived=include").await;
    assert_eq!(l.len(), 2);
    assert!(l.iter().any(|r| r["id"] == b.as_str()));
    assert_eq!(env.store.message_count(&SessionId(a)).await.unwrap(), 2);
    // `SessionPatch` is still usable (the SQL text above did not run)
    env.store
        .update_session_flags(
            &SessionId(b),
            SessionPatch {
                pinned: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
}

async fn patch_raw(env: &Env, id: &str, body: Vec<u8>) -> Reply {
    request(env, "PATCH", &format!("/api/sessions/{id}"), Some(body)).await
}

#[tokio::test]
async fn submit_on_ghost_entry_after_delete_ends_cleanly_without_stuck_running() {
    let env = env().await;
    let mut c = serve_env(&env).await;
    let created = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = created["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = created["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    add(&env.store, &SessionId(stored.clone()), Role::User, "hi").await;
    // the accepted race: a resolve preceded the delete, the entry survives
    // the commit (here: the rows are removed behind the registry's back)
    env.store
        .delete_session(&SessionId(stored.clone()))
        .await
        .unwrap();
    let reg = &env.state.sessions.registry;
    assert_eq!(reg.len(), 1);
    for id in [2, 3] {
        let r = call(
            &mut c,
            id,
            "prompt.submit",
            json!({"session_id": rt, "text": "go"}),
        )
        .await;
        assert_eq!(r["error"]["code"], 4001, "{r}");
        assert_eq!(r["error"]["message"], "session not found");
        // nothing stuck: no running turn, no permit held, entry forgotten
        assert_eq!(reg.running_count(), 0);
        assert_eq!(env.state.sessions.limiter.available(), 2);
        assert!(reg.is_empty());
    }
    // and nothing was resurrected in the store
    assert_eq!(
        env.store.message_count(&SessionId(stored)).await.unwrap(),
        0
    );
}
