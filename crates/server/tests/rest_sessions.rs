//! `GET /api/profiles/sessions` and `GET /api/sessions/{id}/messages`,
//! compared with the recordings of the Python server
//! (`tests/contract/recorded/rest_sessions_list.jsonl`,
//! `rest_session_messages.jsonl`). Data is created straight through the
//! store (and, for the empty-session case, through the public WebSocket).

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
const APP_LIST: &str = "limit=200&offset=0&min_messages=1&archived=exclude&order=recent&exclude_sources=cron,kanban,tool,oneshot&profile=default";
const APP_MSGS: &str =
    "limit=120&offset=0&order=latest&include_compacted=true&inline_images=false&profile=default";

struct Env {
    app: Router,
    state: AppState,
    store: Store,
    token: String,
    _dir: tempfile::TempDir,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn env() -> Env {
    env_with_llm("http://127.0.0.1:9/v1").await
}

async fn env_with_llm(base_url: &str) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = base_url.into();
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    let state = AppState::build(store.clone(), Arc::new(cfg), dir.path());
    let token = state.auth.tokens.issue(LOGIN, now()).await.unwrap().access;
    Env {
        app: router(state.clone()),
        state,
        store,
        token,
        _dir: dir,
    }
}

fn recorded(file: &str, line: usize) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/{file}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(text.lines().nth(line - 1).unwrap()).unwrap();
    v["http"]["response"].clone()
}

struct Reply {
    status: StatusCode,
    www_authenticate: Option<String>,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }
}

async fn get_raw(app: &Router, uri: &str, auth: Option<&str>) -> Reply {
    let mut req = Request::builder().method("GET").uri(uri);
    if let Some(a) = auth {
        req = req.header(header::AUTHORIZATION, a);
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let www_authenticate = resp
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        www_authenticate,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn get(env: &Env, uri: &str) -> Reply {
    get_raw(&env.app, uri, Some(&format!("Bearer {}", env.token))).await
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

async fn add(store: &Store, s: &SessionId, role: Role, text: &str, kind: Option<&str>) -> i64 {
    store
        .append_message(
            s,
            NewMessage {
                role,
                content: text.into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: kind.map(str::to_owned),
            },
        )
        .await
        .unwrap()
        .id
}

async fn exchange(store: &Store, s: &SessionId, q: &str) {
    add(store, s, Role::User, q, None).await;
    add(
        store,
        s,
        Role::Assistant,
        "Hello from the fake model.",
        None,
    )
    .await;
}

/// Timestamps are in milliseconds and bump by one per write: keep sessions
/// apart so that their recency order is the creation order.
async fn pause() {
    tokio::time::sleep(Duration::from_millis(20)).await;
}

struct Seed {
    pinned: SessionId,
    archived: SessionId,
    hidden_msg: SessionId,
    empty: SessionId,
}

/// Same population as the recording: a pinned session (2 messages), an
/// archived one (4), one starting with a hidden message (4, one hidden), and
/// an empty one. Creation order: archived, pinned, hidden_msg, empty.
async fn seed(store: &Store) -> Seed {
    let archived = store.create_session(new_session()).await.unwrap().id;
    exchange(store, &archived, "First question").await;
    exchange(store, &archived, "Second question").await;
    store.set_title(&archived, "Fake Title #2").await.unwrap();
    store
        .update_session_flags(
            &archived,
            SessionPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    pause().await;
    let pinned = store.create_session(new_session()).await.unwrap().id;
    exchange(store, &pinned, "Say hello").await;
    store.set_title(&pinned, "Fake Title").await.unwrap();
    store
        .update_session_flags(
            &pinned,
            SessionPatch {
                pinned: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    pause().await;
    let hidden_msg = store.create_session(new_session()).await.unwrap().id;
    add(
        store,
        &hidden_msg,
        Role::User,
        "HIDDEN nudge text",
        Some("hidden"),
    )
    .await;
    add(
        store,
        &hidden_msg,
        Role::Assistant,
        "Hello from the fake model.",
        None,
    )
    .await;
    exchange(store, &hidden_msg, "After the hidden one").await;
    store.set_title(&hidden_msg, "Fake Title #3").await.unwrap();
    pause().await;
    let empty = store.create_session(new_session()).await.unwrap().id;
    Seed {
        pinned,
        archived,
        hidden_msg,
        empty,
    }
}

fn ids(v: &Value) -> Vec<String> {
    v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect()
}

// ---------------------------------------------------------------- shapes

#[tokio::test]
async fn sessions_list_shape_matches_recording() {
    let env = env().await;
    seed(&env.store).await;
    let r = get(&env, &format!("/api/profiles/sessions?{APP_LIST}")).await;
    assert_eq!(r.status, StatusCode::OK);
    let body = r.json();
    let rec = recorded("rest_sessions_list", 2);
    // Only genuinely volatile scalars are ignored: ids, timestamps and the
    // texts produced by the (fake) LLM; every key and every type is compared.
    assert_same_shape(
        &body,
        &rec,
        &[
            "id",
            "started_at",
            "last_active",
            "last_activity_at",
            "title",
            "preview",
        ],
    );
    // The volatile keys still have the recorded types.
    for s in body["sessions"].as_array().unwrap() {
        assert!(s["started_at"].is_f64() && s["last_active"].is_f64());
        assert!(s["last_activity_at"].is_f64());
        assert!(s["id"].is_string() && s["title"].is_string() && s["preview"].is_string());
    }
    // values of the envelope and of the fixed fields
    assert_eq!(body["total"], 2);
    assert_eq!(body["profile_totals"], json!({"default": 2}));
    assert_eq!(
        (body["limit"].clone(), body["offset"].clone()),
        (json!(200), json!(0))
    );
    assert_eq!(body["errors"], json!([]));
    assert_eq!(body["storage"], json!({}));
    let row = &body["sessions"][0];
    assert_eq!(row["profile"], "default");
    assert_eq!(row["profile_name"], "default");
    assert_eq!(row["is_default_profile"], true);
    assert_eq!(row["source"], "desktop");
    assert_eq!(row["model"], "fake-model");
    assert_eq!(row["hidden"], 0);
    assert_eq!(row["archived"], false);
    // recorded limit/offset echo and the unfiltered form of the same route
    let plain = get(&env, "/api/profiles/sessions").await.json();
    assert_eq!(plain["limit"], 20);
    assert_same_shape(
        &plain,
        &recorded("rest_sessions_list", 1),
        &[
            "id",
            "started_at",
            "last_active",
            "last_activity_at",
            "title",
            "preview",
        ],
    );
}

#[tokio::test]
async fn messages_shape_matches_recording() {
    let env = env().await;
    let seed = seed(&env.store).await;
    let r = get(
        &env,
        &format!("/api/sessions/{}/messages?{APP_MSGS}", seed.archived.0),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let body = r.json();
    // `finish_reason` is "stop" on assistant rows and null on user rows, so
    // the one-row-against-all-rows comparison cannot cover it: checked below.
    assert_same_shape(
        &body,
        &recorded("rest_session_messages", 2),
        &["finish_reason"],
    );
    assert_eq!(body["session_id"], seed.archived.0.as_str());
    assert_eq!(body["profile"], "default");
    assert_eq!(
        body["pagination"],
        json!({"limit": 120, "offset": 0, "order": "latest", "returned": 4})
    );
    let rows = body["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for (row, (role, text)) in rows.iter().zip([
        ("user", "First question"),
        ("assistant", "Hello from the fake model."),
        ("user", "Second question"),
        ("assistant", "Hello from the fake model."),
    ]) {
        assert_eq!(row["role"], role);
        assert_eq!(row["content"], text);
        assert_eq!(row["session_id"], seed.archived.0.as_str());
        assert_eq!(
            row["finish_reason"],
            if role == "user" {
                json!(null)
            } else {
                json!("stop")
            }
        );
        assert!(row["timestamp"].is_f64());
        assert!(
            row.get("row_id").is_none(),
            "upstream rows carry `id`, not `row_id`"
        );
        assert_eq!(
            (&row["observed"], &row["active"], &row["compacted"]),
            (&json!(0), &json!(1), &json!(0))
        );
    }
    // `message_uid` is a stable per-message 32-hex string
    let uid = rows[0]["message_uid"].as_str().unwrap();
    assert_eq!(uid.len(), 32);
    assert!(uid.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(uid, rows[1]["message_uid"].as_str().unwrap());
    let again = get(&env, &format!("/api/sessions/{}/messages", seed.archived.0))
        .await
        .json();
    assert_eq!(again["messages"][0]["message_uid"], rows[0]["message_uid"]);
    // Plain rows have a null `tool_call_id` and `tool_calls`.
    assert!(rows
        .iter()
        .all(|r| r["tool_call_id"].is_null() && r["tool_calls"].is_null()));
}

#[tokio::test]
async fn tool_rows_expose_tool_call_id_and_tool_calls() {
    let env = env().await;
    let s = env.store.create_session(new_session()).await.unwrap().id;
    env.store
        .append_message(
            &s,
            NewMessage {
                role: Role::Assistant,
                content: String::new(),
                tool_calls_json: Some(r#"[{"id":"c1"}]"#.into()),
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    env.store
        .append_message(
            &s,
            NewMessage {
                role: Role::Tool,
                content: "ok".into(),
                tool_calls_json: None,
                tool_call_id: Some("c1".into()),
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    let body = get(&env, &format!("/api/sessions/{}/messages", s.0))
        .await
        .json();
    let rows = body["messages"].as_array().unwrap();
    assert_eq!(rows[0]["tool_calls"], json!([{"id":"c1"}]));
    assert!(rows[0]["tool_call_id"].is_null());
    assert_eq!(rows[1]["tool_call_id"], "c1");
}

#[tokio::test]
async fn error_bodies_match_recordings() {
    let env = env().await;
    let seed = seed(&env.store).await;
    let list = |q: &str| format!("/api/profiles/sessions?{q}");
    let cases: Vec<(String, StatusCode, Value)> = vec![
        (
            list("limit=501"),
            StatusCode::UNPROCESSABLE_ENTITY,
            recorded("rest_sessions_list", 9),
        ),
        (
            list("limit=-1"),
            StatusCode::UNPROCESSABLE_ENTITY,
            recorded("rest_sessions_list", 10),
        ),
        (
            list("archived=bogus"),
            StatusCode::BAD_REQUEST,
            recorded("rest_sessions_list", 12),
        ),
        (
            list("order=bogus"),
            StatusCode::BAD_REQUEST,
            recorded("rest_sessions_list", 13),
        ),
        (
            list("profile=does-not-exist"),
            StatusCode::NOT_FOUND,
            recorded("rest_sessions_list", 15),
        ),
    ];
    for (uri, status, body) in cases {
        let r = get(&env, &uri).await;
        assert_eq!(r.status, status, "{uri}");
        assert_eq!(r.json(), body, "{uri}");
    }
    let id = &seed.archived.0;
    let msgs = |q: &str| format!("/api/sessions/{id}/messages?{q}");
    let cases: Vec<(String, StatusCode, Value)> = vec![
        (
            msgs("order=bogus"),
            StatusCode::BAD_REQUEST,
            recorded("rest_session_messages", 10),
        ),
        (
            msgs("limit=-1"),
            StatusCode::UNPROCESSABLE_ENTITY,
            recorded("rest_session_messages", 12),
        ),
        (
            msgs("offset=-1"),
            StatusCode::UNPROCESSABLE_ENTITY,
            recorded("rest_session_messages", 16),
        ),
        (
            msgs("include_compacted=bogus"),
            StatusCode::UNPROCESSABLE_ENTITY,
            recorded("rest_session_messages", 17),
        ),
        (
            msgs("profile=does-not-exist"),
            StatusCode::NOT_FOUND,
            recorded("rest_session_messages", 20),
        ),
        (
            "/api/sessions/no-such-session/messages".into(),
            StatusCode::NOT_FOUND,
            recorded("rest_session_messages", 19),
        ),
    ];
    for (uri, status, body) in cases {
        let r = get(&env, &uri).await;
        assert_eq!(r.status, status, "{uri}");
        assert_eq!(r.json(), body, "{uri}");
    }
}

// ------------------------------------------------------------------ auth

#[tokio::test]
async fn rest_requires_valid_bearer() {
    let env = env().await;
    let seed = seed(&env.store).await;
    let routes = [
        "/api/profiles/sessions".to_owned(),
        format!("/api/sessions/{}/messages", seed.pinned.0),
    ];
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
    for uri in &routes {
        // sanity: the valid token works on the same route
        let ok = get(&env, uri).await;
        assert_eq!(ok.status, StatusCode::OK, "{uri}");
        for (what, h) in &headers {
            let r = get_raw(&env.app, uri, h.as_deref()).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{what} on {uri}");
            assert_eq!(
                r.json(),
                json!({"detail": "invalid or expired token"}),
                "{what} on {uri}"
            );
            assert_eq!(r.www_authenticate.as_deref(), Some("Bearer"), "{what}");
            assert!(!r.body.contains(&env.token));
        }
    }
    // authentication comes before the session lookup: no oracle on ids
    let r = get_raw(&env.app, "/api/sessions/no-such-session/messages", None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // same answer as the other Bearer route
    let ws = Request::builder()
        .method("POST")
        .uri("/api/auth/ws-ticket")
        .body(Body::empty())
        .unwrap();
    let ws = env.app.clone().oneshot(ws).await.unwrap();
    let ws_body = ws.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<Value>(&ws_body).unwrap(),
        json!({"detail": "invalid or expired token"})
    );
}

// ----------------------------------------------------------------- list

#[tokio::test]
async fn list_pagination_and_filters() {
    let env = env().await;
    let s = seed(&env.store).await;
    let (a, p, h) = (
        s.archived.0.clone(),
        s.pinned.0.clone(),
        s.hidden_msg.0.clone(),
    );
    let list = |q: &'static str| {
        let env = &env;
        async move {
            get(env, &format!("/api/profiles/sessions?{q}"))
                .await
                .json()
        }
    };

    // default: archived excluded; most recently active first; the empty
    // session never appears, even with min_messages=0 (as recorded)
    let v = list("min_messages=0").await;
    assert_eq!(ids(&v), [h.clone(), p.clone()]);
    assert_eq!(v["total"], 2);
    assert_eq!(v["profile_totals"], json!({"default": 2}));
    assert!(!ids(&v).contains(&s.empty.0));

    // archived
    assert_eq!(ids(&list("archived=only").await), vec![a.clone()]);
    assert_eq!(
        ids(&list("archived=include").await),
        [h.clone(), p.clone(), a.clone()]
    );
    let only = list("archived=only").await;
    assert_eq!(only["total"], 1);
    assert_eq!(only["sessions"][0]["archived"], true);

    // order=created: newest creation first (hidden_msg, pinned, archived)
    assert_eq!(
        ids(&list("archived=include&order=created").await),
        [h.clone(), p.clone(), a.clone()]
    );
    // a new message re-orders `recent` but not `created`
    add(&env.store, &s.pinned, Role::User, "again", None).await;
    assert_eq!(
        ids(&list("archived=include").await),
        [p.clone(), h.clone(), a.clone()]
    );
    assert_eq!(
        ids(&list("archived=include&order=created").await),
        [h.clone(), p.clone(), a.clone()]
    );

    // limit / offset; `total` ignores the window; echoed as requested
    let v = list("archived=include&limit=2&offset=1").await;
    assert_eq!(ids(&v), [h.clone(), a.clone()]);
    assert_eq!(
        (v["total"].clone(), v["limit"].clone(), v["offset"].clone()),
        (json!(3), json!(2), json!(1))
    );
    let v = list("archived=include&offset=100").await;
    assert_eq!((ids(&v).len(), v["total"].clone()), (0, json!(3)));
    // limit=0: no rows, no pinned-session quirk; limit=500 accepted
    let v = list("archived=include&limit=0").await;
    assert_eq!(
        (ids(&v).len(), v["total"].clone(), v["limit"].clone()),
        (0, json!(3), json!(0))
    );
    assert_eq!(list("limit=500").await["limit"], 500);

    // min_messages counts every message, hidden ones included (4 here)
    assert_eq!(
        ids(&list("archived=include&min_messages=4").await),
        [h.clone(), a.clone()]
    );
    assert_eq!(ids(&list("archived=include&min_messages=5").await).len(), 0);
    let row = &list("archived=include").await["sessions"][1];
    assert_eq!(row["id"], h.as_str());
    assert_eq!(row["message_count"], 4);
    assert_eq!(row["preview"], "After the hidden one");

    // profile: single profile `default`; `all` is the same list
    let all = list("profile=all").await;
    assert_eq!(ids(&all), ids(&list("profile=default").await));
    assert_eq!(ids(&all), ids(&list("min_messages=1").await));

    // sources: our only source is `desktop`
    assert_eq!(
        ids(&list("exclude_sources=cron,kanban,tool,oneshot").await).len(),
        2
    );
    assert_eq!(ids(&list("exclude_sources=").await).len(), 2);
    assert_eq!(ids(&list("source=desktop").await).len(), 2);
    assert_eq!(ids(&list("sources=cron,desktop").await).len(), 2);
    let none = list("exclude_sources=cron,desktop").await;
    assert_eq!((ids(&none).len(), none["total"].clone()), (0, json!(0)));
    assert_eq!(ids(&list("source=cron").await).len(), 0);
    assert_eq!(ids(&list("sources=cron,tool").await).len(), 0);

    // `full` is accepted (booleans in the FastAPI spelling), unknown params ignored
    assert_eq!(ids(&list("full=true").await).len(), 2);
    assert_eq!(ids(&list("full=0&whatever=1").await).len(), 2);
    // last value wins for a repeated parameter
    assert_eq!(list("limit=1&limit=2").await["limit"], 2);
}

#[tokio::test]
async fn hidden_session_flag_is_not_listed_but_messages_remain_readable() {
    let env = env().await;
    let s = seed(&env.store).await;
    env.store
        .update_session_flags(
            &s.pinned,
            SessionPatch {
                hidden: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let v = get(&env, "/api/profiles/sessions?archived=include")
        .await
        .json();
    assert!(!ids(&v).contains(&s.pinned.0));
    assert_eq!(v["total"], ids(&v).len());
    let r = get(&env, &format!("/api/sessions/{}/messages", s.pinned.0)).await;
    assert_eq!(r.status, StatusCode::OK);
}

// ------------------------------------------------------------- messages

#[tokio::test]
async fn messages_latest_page_is_chronological() {
    let env = env().await;
    let sid = env.store.create_session(new_session()).await.unwrap().id;
    let mut gids = Vec::new();
    for i in 0..6 {
        gids.push(add(&env.store, &sid, Role::User, &format!("m{i}"), None).await);
    }
    let page = |q: &'static str| {
        let (env, sid) = (&env, &sid);
        async move {
            let v = get(env, &format!("/api/sessions/{}/messages?{q}", sid.0)).await;
            assert_eq!(v.status, StatusCode::OK, "{q}");
            v.json()
        }
    };
    let texts = |v: &Value| -> Vec<String> {
        v["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap().to_owned())
            .collect()
    };

    // no parameter: everything (<= 500), order=latest, ascending
    let v = page("").await;
    assert_eq!(texts(&v), ["m0", "m1", "m2", "m3", "m4", "m5"]);
    assert_eq!(
        v["pagination"],
        json!({"limit": 500, "offset": 0, "order": "latest", "returned": 6})
    );
    // latest window, still ascending
    let v = page("limit=2&order=latest").await;
    assert_eq!(texts(&v), ["m4", "m5"]);
    assert_eq!(v["pagination"]["order"], "latest");
    let v = page("limit=2&offset=1&order=latest").await;
    assert_eq!(texts(&v), ["m3", "m4"]);
    assert_eq!(
        v["pagination"],
        json!({"limit": 2, "offset": 1, "order": "latest", "returned": 2})
    );
    // oldest window; `order` absent with a limit means oldest
    assert_eq!(
        texts(&page("limit=2&offset=1&order=oldest").await),
        ["m1", "m2"]
    );
    let v = page("limit=2&offset=1").await;
    assert_eq!(texts(&v), ["m1", "m2"]);
    assert_eq!(v["pagination"]["order"], "oldest");
    // limit=0, offset past the end
    let v = page("limit=0").await;
    assert_eq!(
        (v["messages"].clone(), v["pagination"].clone()),
        (
            json!([]),
            json!({"limit": 0, "offset": 0, "order": "oldest", "returned": 0})
        )
    );
    let v = page("limit=120&offset=1000&order=latest").await;
    assert_eq!(
        v["pagination"],
        json!({"limit": 120, "offset": 1000, "order": "latest", "returned": 0})
    );
    // the ids are the global message ids, increasing along the page
    let v = page("").await;
    let got: Vec<i64> = v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_i64().unwrap())
        .collect();
    assert_eq!(got, gids);
    assert!(v["messages"][0].get("row_id").is_none());
}

#[tokio::test]
async fn messages_limit_is_silently_capped_at_500() {
    let env = env().await;
    let sid = env.store.create_session(new_session()).await.unwrap().id;
    for i in 0..505 {
        add(&env.store, &sid, Role::User, &format!("m{i}"), None).await;
    }
    let get_page = |q: &'static str| {
        let (env, sid) = (&env, &sid);
        async move {
            let r = get(env, &format!("/api/sessions/{}/messages?{q}", sid.0)).await;
            assert_eq!(r.status, StatusCode::OK, "{q}");
            r.json()
        }
    };
    let first = |v: &Value| v["messages"][0]["content"].as_str().unwrap().to_owned();
    // oldest: the first 500
    let v = get_page("limit=100000&order=oldest").await;
    assert_eq!(v["messages"].as_array().unwrap().len(), 500);
    assert_eq!(
        v["pagination"],
        json!({"limit": 500, "offset": 0, "order": "oldest", "returned": 500})
    );
    assert_eq!(first(&v), "m0");
    // no limit: the LAST 500, chronological
    let v = get_page("").await;
    assert_eq!(v["messages"].as_array().unwrap().len(), 500);
    assert_eq!(first(&v), "m5");
    assert_eq!(v["messages"][499]["content"], "m504");
    assert_eq!(v["pagination"]["order"], "latest");
    // the cap applies to a huge but valid number too
    let v = get_page("limit=9999999999").await;
    assert_eq!(v["pagination"]["limit"], 500);
}

#[tokio::test]
async fn hidden_message_rows_carry_display_kind_and_are_counted_but_not_previewed() {
    let env = env().await;
    let s = seed(&env.store).await;
    let v = get(
        &env,
        &format!("/api/sessions/{}/messages?{APP_MSGS}", s.hidden_msg.0),
    )
    .await
    .json();
    let kinds: Vec<Value> = v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["display_kind"].clone())
        .collect();
    assert_eq!(
        kinds,
        [json!("hidden"), json!(null), json!(null), json!(null)]
    );
    assert_eq!(v["messages"][0]["content"], "HIDDEN nudge text");
    assert_eq!(v["pagination"]["returned"], 4);
    // shape of the recorded hidden transcript (recorded line 3); the
    // `display_kind`/`finish_reason` of a single row vs all rows are checked above
    assert_same_shape(
        &v,
        &recorded("rest_session_messages", 3),
        &["display_kind", "finish_reason"],
    );

    let l = get(&env, &format!("/api/profiles/sessions?{APP_LIST}"))
        .await
        .json();
    let row = l["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == s.hidden_msg.0.as_str())
        .unwrap();
    assert_eq!(row["message_count"], 4, "hidden messages are counted");
    assert_eq!(
        row["preview"], "After the hidden one",
        "but never previewed"
    );
}

// ---------------------------------------------------------- not found

#[tokio::test]
async fn unknown_session_is_404() {
    let env = env().await;
    seed(&env.store).await;
    for id in [
        "no-such-session",
        "20261112_165745_4bb693",
        "%00",
        "%FF%FE",
        "..%2F..%2Fetc%2Fpasswd",
        "a'%20OR%201=1--",
    ] {
        let r = get(&env, &format!("/api/sessions/{id}/messages?{APP_MSGS}")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{id}");
        assert_eq!(r.json(), json!({"detail": "Session not found"}), "{id}");
    }
    let long = "a".repeat(5000);
    let r = get(&env, &format!("/api/sessions/{long}/messages")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json(), json!({"detail": "Session not found"}));
}

#[tokio::test]
async fn unknown_profile_is_404() {
    let env = env().await;
    let s = seed(&env.store).await;
    let r = get(&env, "/api/profiles/sessions?profile=does-not-exist").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        r.json(),
        json!({"detail": "Profile 'does-not-exist' does not exist."})
    );
    let r = get(
        &env,
        &format!(
            "/api/sessions/{}/messages?profile=does-not-exist",
            s.pinned.0
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        r.json(),
        json!({"detail": "Profile 'does-not-exist' does not exist."})
    );
    // `all` and `default` both name our single profile
    for p in ["default", "all"] {
        let r = get(
            &env,
            &format!("/api/sessions/{}/messages?profile={p}", s.pinned.0),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{p}");
    }
    // an unusual name is not echoed back
    let r = get(
        &env,
        "/api/profiles/sessions?profile=%3Cscript%3Ealert(1)%3C%2Fscript%3E",
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(!r.body.contains("script"), "{}", r.body);
}

// ------------------------------------------------------------- hostile

#[tokio::test]
async fn hostile_params_get_4xx_not_500() {
    let env = env().await;
    let s = seed(&env.store).await;
    let long = "a".repeat(10_000);
    // (query string, fragment that must NOT appear in the response body)
    let mut hostile: Vec<(String, &str)> = vec![
        ("limit=abc".into(), "NEVERPRESENT"),
        ("limit=-1".into(), "NEVERPRESENT"),
        ("limit=1.5".into(), "NEVERPRESENT"),
        ("limit=".into(), "NEVERPRESENT"),
        ("limit=%00".into(), "NEVERPRESENT"),
        ("limit=1;DROP%20TABLE%20sessions".into(), "DROP"),
        ("limit=1&limit=abc".into(), "NEVERPRESENT"),
        ("offset=-5".into(), "NEVERPRESENT"),
        ("offset=abc".into(), "NEVERPRESENT"),
        ("offset=1%00".into(), "NEVERPRESENT"),
        ("min_messages=-1".into(), "NEVERPRESENT"),
        ("min_messages=x".into(), "NEVERPRESENT"),
        ("order=%00".into(), "NEVERPRESENT"),
        ("order=%27;DROP%20TABLE%20sessions;--".into(), "DROP"),
        ("order=%FF%FE".into(), "NEVERPRESENT"),
        ("order=%ZZ".into(), "%ZZ"),
        ("archived=%27%20OR%201%3D1".into(), "OR 1"),
        (
            "archived=%3Cscript%3Ealert(1)%3C/script%3E".into(),
            "script",
        ),
        ("archived=%00".into(), "NEVERPRESENT"),
        ("profile=%00".into(), "NEVERPRESENT"),
        ("profile=%27%3BDROP%20TABLE%20sessions%3B--".into(), "DROP"),
        ("full=maybe".into(), "NEVERPRESENT"),
        (format!("order={long}"), "aaaaaaaaaa"),
        (format!("archived={long}"), "aaaaaaaaaa"),
        (format!("profile={long}"), "aaaaaaaaaa"),
        (format!("limit={long}"), "aaaaaaaaaa"),
        (format!("x={long}&limit=abc"), "aaaaaaaaaa"),
        (format!("{}limit=abc", "p=1&".repeat(5000)), "NEVERPRESENT"),
    ];
    let route_sessions: Vec<(String, &str)> = hostile.clone();
    hostile.push(("include_compacted=bogus".into(), "NEVERPRESENT"));
    hostile.push(("inline_images=%00".into(), "NEVERPRESENT"));
    let id = &s.archived.0;
    let msgs: Vec<(String, &str)> = hostile
        .into_iter()
        .filter(|(q, _)| {
            !q.starts_with("min_messages") && !q.starts_with("full") && !q.starts_with("archived")
        })
        .collect();

    let check = |uri: String, bad: &str| {
        let env = &env;
        let bad = bad.to_owned();
        async move {
            let r = get(env, &uri).await;
            let short = &uri[..uri.len().min(80)];
            assert!(
                [400, 404, 422].contains(&r.status.as_u16()),
                "{short}: status {}",
                r.status
            );
            let v: Value =
                serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("{short}: not JSON"));
            assert!(v.get("detail").is_some(), "{short}");
            assert!(
                !r.body.contains(&bad),
                "{short}: echoes the input: {}",
                r.body
            );
            assert!(
                !r.body.contains('\0') && !r.body.contains("\\u0000"),
                "{short}"
            );
            assert!(
                r.body.len() < 1024,
                "{short}: body of {} bytes",
                r.body.len()
            );
        }
    };
    for (q, bad) in &route_sessions {
        check(format!("/api/profiles/sessions?{q}"), bad).await;
    }
    for (q, bad) in &msgs {
        check(format!("/api/sessions/{id}/messages?{q}"), bad).await;
    }

    // still fine afterwards: nothing was executed, nothing broke
    let v = get(&env, "/api/profiles/sessions?archived=include")
        .await
        .json();
    assert_eq!(v["total"], 3);
    // huge values that are valid numbers are not errors
    let r = get(&env, "/api/profiles/sessions?offset=99999999999").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["sessions"], json!([]));
    let r = get(
        &env,
        &format!("/api/sessions/{id}/messages?offset=99999999999&limit=99999999999"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // numbers beyond i64 saturate: 422 `le` on the list, silent cap on messages
    // (and an empty page past the end), never a 500
    let huge = "99999999999999999999999999";
    let r = get(&env, &format!("/api/profiles/sessions?limit={huge}")).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.json()["detail"][0]["type"], "less_than_equal");
    assert!(!r.body.contains(huge));
    let r = get(&env, &format!("/api/profiles/sessions?offset={huge}")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["sessions"], json!([]));
    assert_eq!(r.json()["total"], 2);
    let r = get(
        &env,
        &format!("/api/sessions/{id}/messages?limit={huge}&order=oldest"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let v = r.json();
    assert_eq!(v["pagination"]["limit"], 500);
    assert_eq!(v["pagination"]["returned"], 4);
    let r = get(
        &env,
        &format!("/api/sessions/{id}/messages?offset={huge}&limit=5"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["messages"], json!([]));
    // negative beyond i64 is still a lower-bound error
    let r = get(&env, &format!("/api/sessions/{id}/messages?limit=-{huge}")).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    // methods other than GET are not served here
    let post = Request::builder()
        .method("POST")
        .uri("/api/profiles/sessions")
        .header(header::AUTHORIZATION, format!("Bearer {}", env.token))
        .body(Body::empty())
        .unwrap();
    let st = env.app.clone().oneshot(post).await.unwrap().status();
    assert!(st.is_client_error(), "{st}");
}

// ------------------------------------------------------- empty session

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

#[tokio::test]
async fn empty_session_messages_is_404_but_resume_still_works() {
    let env = env().await;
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
    let created = call(
        &mut c,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    let stored = created["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // recorded: a session without message answers 404 on `messages` ...
    let r = get(&env, &format!("/api/sessions/{stored}/messages?{APP_MSGS}")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json(), recorded("rest_session_messages", 18));
    // ... is absent from the list, even with min_messages=0 ...
    for q in [
        "min_messages=0",
        "min_messages=1",
        "min_messages=0&archived=include",
    ] {
        let l = get(&env, &format!("/api/profiles/sessions?{q}"))
            .await
            .json();
        assert!(!ids(&l).contains(&stored), "{q}");
        assert_eq!(l["total"], 0, "{q}");
    }
    // ... and the app falls back to session.resume, which works
    let resumed = call(&mut c, 2, "session.resume", json!({"session_id": stored})).await;
    assert!(resumed.get("error").is_none(), "{resumed}");
    assert_eq!(resumed["result"]["message_count"], 0);
    // once it has a message it shows up
    add(
        &env.store,
        &SessionId(stored.clone()),
        Role::User,
        "hi",
        None,
    )
    .await;
    let r = get(&env, &format!("/api/sessions/{stored}/messages")).await;
    assert_eq!(r.status, StatusCode::OK);
    let l = get(&env, &format!("/api/profiles/sessions?{APP_LIST}"))
        .await
        .json();
    assert_eq!(ids(&l), [stored]);
}

#[tokio::test]
async fn messages_use_global_ids_matching_resume_rows() {
    // The `id` of every REST row is the `row_id` of the same row in
    // `session.resume` and in the turn's events. Other sessions are seeded
    // first, so that a per-session position (1, 2) cannot pass.
    let reply = || Scripted::Text(vec!["Hello ".to_owned(), "there. ".to_owned()]);
    let fake = FakeLlm::start(vec![reply(), reply()]);
    let env = env_with_llm(&format!("{}/v1", fake.base_url)).await;
    let _seeded = seed(&env.store).await;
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
    let created = call(&mut c, 1, "session.create", json!({"cols": 96})).await;
    let rt = created["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = created["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Two turns; for each, collect the events up to the idle `session.info`
    // and compare REST, resume and the terminal event.
    let mut previous_max = 4;
    for turn in 0..2_usize {
        let req_id = 2 + 2 * turn as i64;
        let f = json!({"jsonrpc":"2.0","id":req_id,"method":"prompt.submit",
            "params":{"session_id": rt, "text": format!("Say hello {turn}")}});
        c.send(Message::text(f.to_string())).await.unwrap();
        let mut user_row_id = None;
        let mut persisted = None;
        loop {
            let f = next_json(&mut c).await;
            if f.get("id") == Some(&json!(req_id)) {
                user_row_id = f["result"]["user_row_id"].as_i64();
            }
            if f["params"]["type"] == "message.complete" {
                persisted = Some(f["params"]["payload"]["persisted_turn"].clone());
            }
            if f["params"]["type"] == "session.info" && f["params"]["payload"]["running"] == false {
                break;
            }
        }
        let user_row_id = user_row_id.expect("prompt.submit response");
        let persisted = persisted.expect("message.complete");

        let rest = get(&env, &format!("/api/sessions/{stored}/messages?{APP_MSGS}"))
            .await
            .json();
        let rest_ids: Vec<i64> = rest["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_i64().unwrap())
            .collect();
        assert_eq!(rest_ids.len(), 2 * (turn + 1));
        assert!(
            rest_ids[0] > 4,
            "ids are global, not positions: {rest_ids:?}"
        );
        assert!(
            rest_ids.windows(2).all(|w| w[0] < w[1]),
            "ids increase across turns: {rest_ids:?}"
        );
        let mine = &rest_ids[2 * turn..];
        assert!(mine[0] > previous_max, "{rest_ids:?} after {previous_max}");
        previous_max = mine[1];

        let resumed = call(
            &mut c,
            3 + 2 * turn as i64,
            "session.resume",
            json!({"session_id": stored}),
        )
        .await;
        let resume_ids: Vec<i64> = resumed["result"]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["row_id"].as_i64().unwrap())
            .collect();
        assert_eq!(resume_ids, rest_ids, "same ids, same order");
        assert_eq!(user_row_id, mine[0]);
        assert_eq!(persisted["user_row_id"], mine[0]);
        assert_eq!(persisted["row_ids"], json!(mine));
        assert_eq!(persisted["final_assistant_row_id"], mine[1]);
    }
}

#[tokio::test]
async fn transcript_page_is_truncated_to_the_byte_budget_and_reports_truthful_limit() {
    const MIB: usize = 1024 * 1024;
    let env = env().await;
    let sid = env.store.create_session(new_session()).await.unwrap().id;
    // ten messages of the maximum size (1 MiB): 10 MiB against an 8 MiB budget
    for tag in "abcdefghij".chars() {
        let text = format!("{tag}{}", "x".repeat(MIB - 1));
        add(&env.store, &sid, Role::User, &text, None).await;
    }
    let uri = |q: &str| format!("/api/sessions/{}/messages?{q}", sid.0);
    let tags = |v: &Value| -> String {
        v["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap()[..1].to_owned())
            .collect()
    };
    // latest (the app's query): the OLDEST rows are dropped, order stays chronological
    let r = get(&env, &uri("limit=120&order=latest")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.len() < 9 * MIB, "body of {} bytes", r.body.len());
    let v = r.json();
    assert_eq!(tags(&v), "cdefghij");
    // truthful: limit == returned == kept count (< the requested 120), so the
    // app's `fetched >= limit` test still sees older rows
    assert_eq!(
        v["pagination"],
        json!({"limit": 8, "offset": 0, "order": "latest", "returned": 8})
    );
    // oldest: the NEWEST rows are dropped
    let v = get(&env, &uri("limit=120&order=oldest")).await.json();
    assert_eq!(tags(&v), "abcdefgh");
    assert_eq!(v["pagination"]["limit"], 8);
    assert_eq!(v["pagination"]["returned"], 8);
    // no parameter: same as latest
    assert_eq!(tags(&get(&env, &uri("")).await.json()), "cdefghij");
    // a window that fits is untouched and keeps the requested limit
    let v = get(&env, &uri("limit=3&order=latest")).await.json();
    assert_eq!(tags(&v), "hij");
    assert_eq!(v["pagination"]["limit"], 3);
}

/// A cron run's session carries its real source: the app's chat list
/// (`exclude_sources=cron,…`) hides it, `source=cron` lists it alone, with
/// `source`/`created_source` "cron" (recorded, `cron.jsonl:19`).
#[tokio::test]
async fn cron_sessions_carry_their_source() {
    let env = env().await;
    let desk = env.store.create_session(new_session()).await.unwrap().id;
    add(&env.store, &desk, Role::User, "chat", None).await;
    let job = env
        .store
        .create_job(neo_store::NewCronJob {
            name: "Rapport".into(),
            prompt: "Say hello".into(),
            schedule: "every 60m".into(),
            timezone: "UTC".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            next_run_at: None,
        })
        .await
        .unwrap();
    let run = env
        .store
        .begin_run(&job.id, new_session(), 1)
        .await
        .unwrap();
    let cron = SessionId(run.session_id.unwrap());
    add(&env.store, &cron, Role::User, "[IMPORTANT: cron", None).await;

    let list = |q: &'static str| {
        let env = &env;
        async move {
            let r = get(env, &format!("/api/profiles/sessions?{q}")).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.body);
            r.json()
        }
    };
    let ids = |v: &Value| -> Vec<String> {
        v["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let app = list(APP_LIST).await;
    assert_eq!(ids(&app), std::slice::from_ref(&desk.0));
    assert_eq!(app["total"], 1);
    let only = list("source=cron").await;
    assert_eq!(ids(&only), std::slice::from_ref(&cron.0));
    assert_eq!(only["sessions"][0]["source"], "cron");
    assert_eq!(only["sessions"][0]["created_source"], "cron");
    assert_eq!(only["total"], 1);
    assert_eq!(ids(&list("sources=cron,desktop").await).len(), 2);
    assert_eq!(
        ids(&list("source=desktop").await),
        std::slice::from_ref(&desk.0)
    );
    assert_eq!(ids(&list("source=cron&sources=desktop").await).len(), 0);
    let both = list("min_messages=1").await;
    assert_eq!(both["total"], 2);
    // `session.list` reports it too (no filter there).
    let rows = env.store.session_summaries(10, 0).await.unwrap();
    assert!(rows.iter().any(|r| r.id == cron && r.source == "cron"));
}
