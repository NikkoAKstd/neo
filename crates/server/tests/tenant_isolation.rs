//! `enterprise` mode, two people and an administrator: what one of them owns is out of reach of the other, by every
//! way in (methods, REST routes, response frames, open sockets, turns at work), and stays so when a method or a route
//! is added: the inventories below fail until somebody says who may reach it.
//!
//! A failure names the boundary (what must not cross) and the component (the method or the route).
//! The map of the data and of where each rule is enforced: `docs/contributing/tenant-isolation.md`.

mod support;

use std::collections::BTreeSet;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use futures::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use neo_core::budget::BudgetPolicy;
use neo_server::budget::ServerBudget;
use neo_server::router;
use neo_store::deployment_config::DeploymentMode;
use neo_store::{NewMessage, SessionId};
use serde_json::{json, Value};
use support::*;
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;

const ALICE: &str = LOGIN;
const BOB: &str = "bob@example.com";
const BOSS: &str = "boss@example.com";
/// A word that only Alice's conversation holds.
const SECRET: &str = "xylophone4417";

async fn server(routes: Vec<(&str, Vec<neo_testkit::Scripted>)>) -> Srv {
    start_with(routes, |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec![BOSS.into()];
        c.enterprise.groups_header = Some("x-forwarded-groups".into());
        c.enterprise.group_roles.readers = vec!["auditors".into()];
        c.enterprise.group_roles.operators = vec!["staff".into()];
    })
    .await
}

async fn rest(srv: &Srv, login: &str, method: &str, uri: &str) -> (StatusCode, String) {
    let tokens = &srv.state.auth.tokens;
    let token = tokens.issue(login, now()).await.unwrap().access;
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, String::from_utf8_lossy(&b).into_owned())
}

async fn say(srv: &Srv, stored: &str, text: &str) {
    let row = NewMessage {
        role: neo_store::Role::User,
        content: text.into(),
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    };
    let store = &srv.state.store;
    store
        .append_message(&SessionId(stored.into()), row)
        .await
        .unwrap();
}

/// The code of the Close frame that ends this socket.
async fn close_code(c: &mut Client) -> u16 {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match c.next().await {
                Some(Ok(Message::Close(Some(f)))) => return f.code.into(),
                Some(Ok(_)) => {}
                other => panic!("the socket ended without a Close frame: {other:?}"),
            }
        }
    })
    .await
    .expect("boundary: revoked access; component: open socket still served")
}

// ------------------------------------------------------------------ inventories

/// The methods that take no conversation, or whose conversation is only a hint: who may reach what they give.
/// Every other method names one with `session_id` and is refused to who may not open it.
const NOT_ABOUT_ONE_SESSION: &[(&str, &str)] = &[
    ("client.capabilities", "the socket itself"),
    ("gateway.ping", "the socket itself"),
    ("clarify.lock", "a card: its conversation is checked"),
    ("clarify.respond", "a card: its conversation is checked"),
    ("request.answer", "a card: its conversation is checked"),
    ("session.list", "filtered by owner"),
    ("session.most_recent", "filtered by owner"),
    ("session.active_list", "filtered by owner"),
    ("code.sessions", "filtered by owner"),
];

/// The WebSocket methods that serve what the whole team shares: agents, projects, rooms, settings.
const TEAM: &[&str] = &[
    "code.branches",
    "code.environment.delete",
    "code.environments",
    "code.fetch",
    "code.issues",
    "code.issues.delete",
    "code.issues.hook",
    "code.issues.save",
    "code.prepare",
    "code.pulls",
    "code.repos",
    "code.sign_in",
    "code.sign_in.poll",
    "code.sign_out",
    "code.status",
    "commands.catalog",
    "complete.path",
    "complete.slash",
    "computer.apps",
    "computer.reply",
    "computer.share",
    "groups.approve",
    "groups.capabilities",
    "groups.continue",
    "groups.create",
    "groups.disband",
    "groups.discard",
    "groups.list",
    "groups.log",
    "groups.rename",
    "groups.retry",
    "groups.send",
    "groups.settings",
    "groups.state",
    "groups.stop",
    "insights.get",
    "llm.oneshot",
    "mcp.catalog",
    "mcp.servers.list",
    "mcp.servers.test",
    "model.options",
    "plugins.manage",
    "profiles.configure",
    "profiles.create",
    "profiles.describe",
    "profiles.get_asset",
    "profiles.list",
    "profiles.set_asset",
    "projects.create",
    "projects.delete",
    "projects.share",
    "projects.tree",
    "projects.update",
    "reload.mcp",
    "session.create",
    "skills.reload",
    "subagent.roster",
    "workspaces.shared.create",
    "workspaces.shared.delete",
    "workspaces.shared.invite",
    "workspaces.shared.kick",
    "workspaces.shared.leave",
    "workspaces.shared.list",
];

/// The REST routes: `(prefix, who may reach what is under it)`. The longest prefix wins.
const ROUTES: &[(&str, &str)] = &[
    ("/api/sessions", "conversations: owner, or administrator"),
    (
        "/api/ratings",
        "ratings: counts and anonymous rows, administrator only",
    ),
    ("/api/agent-import", "agents: administrator only"),
    ("/api/profiles/sessions", "conversations: filtered by owner"),
    ("/api/search", "conversations: filtered by owner"),
    ("/api/offline", "conversations: filtered by owner"),
    ("/api/artifacts", "artifacts: owner, or administrator"),
    (
        "/api/fs",
        "files of a conversation: owner; folders of the server: the team",
    ),
    ("/api/files", "files of a conversation: owner"),
    ("/api/analytics", "usage: filtered by owner"),
    (
        "/api/feed",
        "journal: entries about a conversation follow it",
    ),
    (
        "/api/memory",
        "MEMORY.md: the team; USER.md: the login who asks",
    ),
    ("/api/approvals", "rules: the login who asks"),
    ("/api/api-keys", "keys of the API: the login who asks"),
    ("/api/voices", "voices: the login who asks"),
    ("/api/push", "devices: known by their secret address"),
    (
        "/api/chat/accounts",
        "accounts of Slack and Teams: the login who asks",
    ),
    ("/api/chat/setup", "administrator"),
    (
        "/api/chat",
        "images: known by their random name; Teams: the token of Microsoft",
    ),
    ("/api/users", "administrator; one's own export"),
    ("/api/audit", "administrator"),
    ("/api/db-backup", "administrator"),
    ("/api/backup", "administrator"),
    ("/api/env", "administrator"),
    ("/api/server-config", "administrator"),
    ("/api/server", "administrator"),
    (
        "/api/maintenance",
        "signed in: restart wait and message; counts for administrators",
    ),
    ("/api/provider", "administrator"),
    ("/api/doctor", "administrator"),
    ("/api/semantic", "administrator"),
    ("/api/update", "administrator"),
    ("/api/automations", "administrator"),
    ("/api/engine", "administrator"),
    ("/api/import", "administrator"),
    (
        "/api/plugins/hermex-push",
        "administrator, or a fixed answer",
    ),
    ("/api/actions", "administrator actions, without content"),
    ("/api/artifact-folders", "folders: the team"),
    (
        "/api/cron",
        "scheduled tasks: seen by the team; results and hand-over: owner (or administrator)",
    ),
    ("/api/oracle", "Oracle: the team"),
    (
        "/api/plugins/kanban",
        "Kanban board: the team; a private task's content: owner (or administrator)",
    ),
    ("/api/projects", "projects: the team"),
    (
        "/api/git",
        "repositories in the folders of the server: the team",
    ),
    (
        "/api/profiles",
        "agents: the team; written by administrators",
    ),
    (
        "/api/mcp",
        "MCP servers: the team; written by administrators",
    ),
    (
        "/api/connections",
        "personal accounts: each login sees and changes only its own",
    ),
    ("/api/skills", "skills: the team"),
    (
        "/api/commands",
        "commands: the team; written by administrators",
    ),
    (
        "/api/tools",
        "toolsets: the team; written by administrators",
    ),
    ("/api/model", "models: the team; written by administrators"),
    (
        "/api/config",
        "settings without secrets; written by administrators",
    ),
    (
        "/api/dashboard",
        "plugins: the team; written by administrators",
    ),
    (
        "/api/studio",
        "editors: the team; written by administrators",
    ),
    ("/api/audio", "speech: nothing kept"),
    ("/api/interface", "look of the interface"),
    (
        "/api/office/word-styles",
        "styles of the company's Word template",
    ),
    (
        "/api/office/powerpoint-theme",
        "theme of the company's PowerPoint template",
    ),
    (
        "/api/office/excel-theme",
        "theme of the company's Excel template",
    ),
    ("/api/model-keys", "the caller's own model keys"),
    ("/api/role", "the login who asks"),
    ("/api/deployment", "mode of the server"),
    ("/api/welcome", "the caller's own welcome"),
];

/// Every `/api/…` route declared in the router of the REST API.
fn declared_routes() -> BTreeSet<String> {
    let src = include_str!("../src/rest/mod.rs");
    let mut out = BTreeSet::new();
    for part in src.split(".route(").skip(1) {
        let Some(path) = part.trim_start().strip_prefix('"') else {
            continue;
        };
        out.insert(path.split('"').next().unwrap().to_owned());
    }
    assert!(out.len() > 150, "the routes are not read any more: {out:?}");
    out
}

#[test]
fn every_rest_route_has_a_declared_scope() {
    for route in declared_routes() {
        let known = ROUTES.iter().any(|(p, _)| {
            route
                .strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        assert!(
            known,
            "boundary: tenant data; component: {route}\nsay in ROUTES (and in the inventory page) who may reach it"
        );
    }
}

/// A method that takes `session_id` refuses Bob on Alice's conversation; one that does not is declared above.
#[tokio::test]
async fn no_method_opens_the_conversation_of_someone_else() {
    let srv = server(vec![]).await;
    let mut alice = connect_as(&srv, ALICE).await;
    let (rt, stored) = create(&mut alice).await;
    let mut bob = connect_as(&srv, BOB).await;
    let methods = srv.state.dispatcher.methods();
    let mut id = 100;
    for m in &methods {
        for key in ["session_id", "parent_session_id", "stored_session_id"] {
            for sid in [&rt, &stored] {
                id += 1;
                let r = call(&mut bob, id, m, json!({key: sid})).await;
                assert_eq!(
                    r["error"]["message"], "your role does not allow this",
                    "boundary: someone else's conversation; component: {m} ({key}): {r}"
                );
            }
        }
    }
    // The ones that need no conversation are known: a new one is judged by a person first.
    let mut unknown = Vec::new();
    for m in &methods {
        id += 1;
        if TEAM.contains(&m.as_str()) || NOT_ABOUT_ONE_SESSION.iter().any(|(n, _)| n == m) {
            continue;
        }
        let r = call(&mut bob, id, m, json!({})).await;
        if !r["error"].is_object() {
            unknown.push(m);
        }
    }
    assert!(
        unknown.is_empty(),
        "boundary: tenant data; component: {unknown:?} answer without naming a conversation: declare who may reach them"
    );
    for m in TEAM
        .iter()
        .copied()
        .chain(NOT_ABOUT_ONE_SESSION.iter().map(|(m, _)| *m))
    {
        assert!(
            methods.iter().any(|x| x == m),
            "{m} does not exist any more"
        );
    }
    // Alice's own way in still works.
    let r = call(
        &mut alice,
        2,
        "session.resume",
        json!({"session_id": stored}),
    )
    .await;
    assert!(r["result"].is_object(), "{r}");
}

/// Whatever Bob reads (every route without an identifier), nothing of Alice's is in it. The administrator's answers
/// prove that the word is there to be found.
#[tokio::test]
async fn no_list_or_aggregate_shows_the_conversation_of_someone_else() {
    let srv = server(vec![]).await;
    let mut alice = connect_as(&srv, ALICE).await;
    let (_, stored) = create(&mut alice).await;
    say(&srv, &stored, &format!("the {SECRET} is in the cellar")).await;
    let r = call(
        &mut alice,
        3,
        "session.title",
        json!({"session_id": stored, "title": format!("About the {SECRET}")}),
    )
    .await;
    assert!(r["result"].is_object(), "{r}");
    let store = &srv.state.store;
    store
        .artifact_create(neo_store::NewArtifact {
            profile: "default".into(),
            owner: Some(ALICE.into()),
            session_id: Some(stored.clone()),
            title: format!("{SECRET} plan"),
            kind: "markdown".into(),
            language: String::new(),
            content: SECRET.into(),
        })
        .await
        .unwrap();
    store
        .feed_add(
            "turn.error",
            "error",
            "A turn failed",
            &json!({"session_id": stored}),
        )
        .await
        .unwrap();

    // Those that ask another server (a registry, a hub, the releases) hold nothing of anyone, and tests do not go out.
    let outside = |r: &str| {
        ["registry", "/hub", "marketplaces", "/update", "/balance"]
            .iter()
            .any(|w| r.contains(w))
    };
    let mut uris: Vec<String> = declared_routes()
        .into_iter()
        .filter(|r| !r.contains('{') && !outside(r))
        .collect();
    for q in [
        "/api/search",
        "/api/sessions/search",
        "/api/search/documents",
    ] {
        uris.push(format!("{q}?q={SECRET}"));
    }
    let holds = |body: &str| body.contains(SECRET) || body.contains(&stored);
    let mut seen_by_boss = 0;
    for uri in &uris {
        let (st, body) = rest(&srv, BOB, "GET", uri).await;
        // What was asked may be repeated; what was found may not.
        let body = body.replace(&format!("\"query\":\"{SECRET}\""), "");
        assert!(
            !holds(&body),
            "boundary: someone else's conversation; component: GET {uri} ({st})\n{body}"
        );
        let (_, body) = rest(&srv, BOSS, "GET", uri).await;
        seen_by_boss += usize::from(holds(&body));
    }
    assert!(seen_by_boss >= 4, "the check finds nothing: {seen_by_boss}");
}

#[tokio::test]
async fn an_identifier_alone_opens_nothing() {
    let srv = server(vec![]).await;
    let mut alice = connect_as(&srv, ALICE).await;
    let (_, stored) = create(&mut alice).await;
    say(&srv, &stored, SECRET).await;
    let store = &srv.state.store;
    let art = store
        .artifact_create(neo_store::NewArtifact {
            profile: "default".into(),
            owner: Some(ALICE.into()),
            session_id: Some(stored.clone()),
            title: SECRET.into(),
            kind: "markdown".into(),
            language: String::new(),
            content: SECRET.into(),
        })
        .await
        .unwrap();
    let uris = [
        ("GET", format!("/api/sessions/{stored}")),
        ("GET", format!("/api/sessions/{stored}/messages")),
        ("GET", format!("/api/sessions/{stored}/export")),
        ("GET", format!("/api/sessions/{stored}/mutation-snapshot")),
        ("GET", format!("/api/sessions/{stored}/shares")),
        ("GET", format!("/api/sessions/{stored}/interviews")),
        ("GET", format!("/api/sessions/{stored}/ratings")),
        ("PUT", format!("/api/sessions/{stored}/ratings/1")),
        ("DELETE", format!("/api/sessions/{stored}/ratings/1")),
        ("POST", format!("/api/sessions/{stored}/shares")),
        ("DELETE", format!("/api/sessions/{stored}")),
        ("GET", format!("/api/fs/list?session_id={stored}&path=.")),
        ("GET", format!("/api/fs/list?path=/workspace/{stored}")),
        ("GET", format!("/api/artifacts/{}", art.id)),
        ("GET", format!("/api/artifacts/{}/content", art.id)),
        ("GET", format!("/api/artifacts/{}/versions", art.id)),
        ("DELETE", format!("/api/artifacts/{}", art.id)),
        ("GET", format!("/api/users/{ALICE}/export")),
    ];
    for (method, uri) in &uris {
        let (st, body) = rest(&srv, BOB, method, uri).await;
        assert!(
            !st.is_success() || uri.contains("/api/fs/") && !body.contains("\"path\""),
            "boundary: an identifier is not a right; component: {method} {uri} ({st})\n{body}"
        );
        assert!(!body.contains(SECRET), "component: {method} {uri}\n{body}");
    }
    // Still there, for her.
    let (st, body) = rest(
        &srv,
        ALICE,
        "GET",
        &format!("/api/sessions/{stored}/messages"),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(body.contains(SECRET), "{body}");
    let (st, _) = rest(&srv, ALICE, "GET", &format!("/api/artifacts/{}", art.id)).await;
    assert_eq!(st, StatusCode::OK);
}

/// What the server creates (scheduled task, Kanban board, Oracle) belongs to nobody: the team reads it, and a reader
/// still changes nothing.
#[tokio::test]
async fn a_conversation_without_an_owner_is_the_teams() {
    let srv = server(vec![]).await;
    let mut boss = connect_as(&srv, BOSS).await;
    let (_, stored) = create(&mut boss).await;
    srv.state
        .store
        .exec_for_tests("UPDATE sessions SET owner = NULL WHERE id = ?1", &[&stored])
        .unwrap();
    for login in [ALICE, BOB] {
        let mut c = connect_as(&srv, login).await;
        let r = call(&mut c, 2, "session.resume", json!({"session_id": stored})).await;
        assert!(r["result"].is_object(), "{login}: {r}");
    }
    let mut groups = HeaderMap::new();
    groups.insert("x-forwarded-groups", HeaderValue::from_static("auditors"));
    srv.state.governance.note_login(BOB, &groups, "web").await;
    let mut reader = connect_as(&srv, BOB).await;
    let r = call(
        &mut reader,
        3,
        "prompt.submit",
        json!({"session_id": stored, "text": "go"}),
    )
    .await;
    assert_eq!(
        r["error"]["message"], "your role does not allow this",
        "{r}"
    );
}

// ------------------------------------------------------------------ cards

fn is_question(f: &Value) -> bool {
    f["method"] == "clarify" && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
}

/// Knowing the id of a card is not enough to answer it, by any of the four ways an answer travels.
#[tokio::test]
async fn a_question_is_answered_only_by_who_may_open_the_conversation() {
    let srv = server(vec![(
        "paint the door",
        vec![
            tool_call(
                "c1",
                "clarify",
                json!({"questions": [{"question": "Which colour?"}]}),
            ),
            text("done"),
        ],
    )])
    .await;
    let mut alice = connect_as(&srv, ALICE).await;
    let (rt, _) = create(&mut alice).await;
    send(
        &mut alice,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "paint the door"}),
    )
    .await;
    let frames = read_until(&mut alice, is_question).await;
    let card = frames.last().unwrap()["id"].as_str().unwrap().to_owned();

    let mut bob = connect_as(&srv, BOB).await;
    let answer = json!({"request_id": card, "answer": "black"});
    for (id, m) in [(3, "clarify.respond"), (4, "clarify.lock")] {
        let r = call(&mut bob, id, m, answer.clone()).await;
        assert_eq!(
            r["result"]["status"], "expired",
            "boundary: someone else's card; component: {m}: {r}"
        );
    }
    let r = call(
        &mut bob,
        5,
        "request.answer",
        json!({"id": card, "result": {"answer": "black"}}),
    )
    .await;
    assert_eq!(
        r["result"]["status"], "expired",
        "boundary: someone else's card; component: request.answer: {r}"
    );
    for frame in [
        json!({"jsonrpc": "2.0", "id": card, "result": {"answer": "black"}}),
        json!({"jsonrpc": "2.0", "id": card, "error": {"code": 1, "message": "no"}}),
    ] {
        bob.send(Message::text(frame.to_string())).await.unwrap();
    }
    // A request behind the frames: they were read.
    call(&mut bob, 6, "session.list", json!({})).await;

    let r = call(
        &mut alice,
        7,
        "clarify.respond",
        json!({"request_id": card, "answer": "green"}),
    )
    .await;
    assert_eq!(
        r["result"]["status"], "ok",
        "boundary: someone else's card; component: response frame: the card was answered or withdrawn by Bob: {r}"
    );
    read_until(&mut alice, is_idle).await;
    let told = srv.fake.requests().last().unwrap().to_string();
    assert!(told.contains("green") && !told.contains("black"), "{told}");
}

// ------------------------------------------------------------------ revocation

#[tokio::test]
async fn a_disabled_login_is_cut_off_from_its_open_socket_and_gets_no_other() {
    let srv = server(vec![]).await;
    let mut alice = connect_as(&srv, ALICE).await;
    let mut bob = connect_as(&srv, BOB).await;
    create(&mut bob).await;
    let (st, _) = rest(&srv, BOSS, "POST", &format!("/api/users/{BOB}/disable")).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(close_code(&mut bob).await, 1008);
    let (st, _) = rest(&srv, BOB, "POST", "/api/auth/ws-ticket").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // Nobody else is disturbed.
    let r = call(&mut alice, 5, "session.list", json!({})).await;
    assert!(r["result"].is_object(), "{r}");
    // Opened again, the account comes back.
    rest(&srv, BOSS, "POST", &format!("/api/users/{BOB}/enable")).await;
    connect_as(&srv, BOB).await;
}

#[tokio::test]
async fn a_change_of_role_applies_to_an_open_socket() {
    let srv = server(vec![]).await;
    let mut bob = connect_as(&srv, BOB).await;
    let (rt, _) = create(&mut bob).await;
    let mut groups = HeaderMap::new();
    groups.insert("x-forwarded-groups", HeaderValue::from_static("auditors"));
    srv.state.governance.note_login(BOB, &groups, "web").await;
    assert_eq!(close_code(&mut bob).await, 1008);
    let mut bob = connect_as(&srv, BOB).await;
    let p = json!({"session_id": rt, "text": "go"});
    let r = call(&mut bob, 3, "prompt.submit", p).await;
    assert_eq!(
        r["error"]["message"], "your role does not allow this",
        "boundary: role; component: prompt.submit: {r}"
    );
    // The same groups again: nothing changed, the socket stays.
    srv.state.governance.note_login(BOB, &groups, "web").await;
    let r = call(&mut bob, 4, "session.list", json!({})).await;
    assert!(r["result"].is_object(), "{r}");
}

/// The account is closed while a tool runs: no other tool is called, no other model call is made, the queue is
/// dropped, and the server starts nothing for it by itself.
#[tokio::test]
async fn the_work_of_a_disabled_login_stops() {
    let srv = server(vec![(
        "tidy up",
        vec![
            tool_call("c1", "read_file", json!({"path": "a.txt"})),
            tool_call("c2", "read_file", json!({"path": "b.txt"})),
            text("done"),
        ],
    )])
    .await;
    srv.daemon
        .runner
        .hang
        .lock()
        .unwrap()
        .insert("read_file".into());
    let mut bob = connect_as(&srv, BOB).await;
    let (rt, stored) = create(&mut bob).await;
    let mut alice = connect_as(&srv, ALICE).await;
    let p = json!({"session_id": rt, "text": "tidy up"});
    send(&mut bob, 2, "prompt.submit", p).await;
    let calls = || srv.daemon.execs().len();
    tokio::time::timeout(Duration::from_secs(10), async {
        while calls() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the tool starts");
    rest(&srv, BOSS, "POST", &format!("/api/users/{BOB}/disable")).await;
    let registry = &srv.state.sessions.registry;
    tokio::time::timeout(Duration::from_secs(10), async {
        while registry.running_by_stored(&stored).is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("boundary: revoked access; component: turn at work goes on");
    let (tools, models) = (calls(), srv.fake.requests().len());
    assert_eq!(tools, 1, "boundary: revoked access; component: tool call");

    // What the server would start for him by itself (a report to deliver, a queued message).
    let budget = ServerBudget::new(srv.state.store.clone(), srv.state.config.clone());
    let why = budget.daily_exhausted(&stored).await.unwrap_or_default();
    assert!(
        why.contains("closed"),
        "boundary: revoked access; component: start of a turn: {why}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((calls(), srv.fake.requests().len()), (tools, models));
    // Alice still works.
    let (_, hers) = create(&mut alice).await;
    assert!(!hers.is_empty());
}

/// Conversations handed to someone else: who had them open loses them at once, and who receives them opens them.
#[tokio::test]
async fn a_transfer_moves_the_conversation_and_closes_the_former_owner_socket() {
    let srv = server(vec![]).await;
    let mut alice = connect_as(&srv, ALICE).await;
    let (_, stored) = create(&mut alice).await;
    let (st, _) = rest(
        &srv,
        BOSS,
        "POST",
        &format!("/api/users/{ALICE}/transfer?to={BOB}"),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(close_code(&mut alice).await, 1008);
    let mut alice = connect_as(&srv, ALICE).await;
    let p = json!({"session_id": stored});
    let r = call(&mut alice, 3, "session.resume", p.clone()).await;
    assert_eq!(
        r["error"]["message"], "your role does not allow this",
        "boundary: transferred conversation; component: session.resume: {r}"
    );
    let mut bob = connect_as(&srv, BOB).await;
    let r = call(&mut bob, 4, "session.resume", p).await;
    assert!(r["result"].is_object(), "{r}");
}

/// The limit counts what goes through the socket too, as the documentation says.
#[tokio::test]
async fn the_request_limit_counts_the_messages_of_a_socket() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.rate_limit_per_min = 20;
    })
    .await;
    let mut bob = connect_as(&srv, BOB).await;
    let mut refused = false;
    // Two minutes at most may be crossed.
    for id in 10..70 {
        let r = call(&mut bob, id, "session.list", json!({})).await;
        refused |= r["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("too many requests"));
    }
    assert!(refused, "boundary: request limit; component: WebSocket");
}

// ------------------------------------------------------------------ tasks with an owner

async fn send_json(
    srv: &Srv,
    login: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value) {
    let tokens = &srv.state.auth.tokens;
    let token = tokens.issue(login, now()).await.unwrap().access;
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

/// A scheduled task is its creator's: whatever the request claims, someone else who rewrites it takes it, and
/// nobody else makes it run.
#[tokio::test]
async fn a_scheduled_task_runs_for_nobody_but_its_owner() {
    let srv = server(vec![]).await;
    let body = json!({"schedule": "every 1h", "prompt": "read my mail", "owner": ALICE});
    let (st, job) = send_json(&srv, BOB, "POST", "/api/cron/jobs", body.clone()).await;
    assert_ne!(
        job["owner"], ALICE,
        "boundary: owner of a task; component: POST /api/cron/jobs: {st} {job}"
    );
    let body = json!({"schedule": "every 1h", "prompt": "read my mail"});
    let (st, job) = send_json(&srv, BOB, "POST", "/api/cron/jobs", body).await;
    assert_eq!(st, StatusCode::OK, "{job}");
    assert_eq!(job["owner"], BOB, "{job}");
    assert_eq!(job["results"], "owner", "{job}");
    let id = job["id"].as_str().unwrap().to_owned();
    let uri = format!("/api/cron/jobs/{id}");
    let (_, seen) = send_json(&srv, ALICE, "GET", &uri, Value::Null).await;
    assert_eq!(seen["owner"], BOB, "{seen}");
    assert_eq!(seen["results_hidden"], true, "{seen}");
    for action in ["trigger", "resume"] {
        let (st, r) = send_json(&srv, ALICE, "POST", &format!("{uri}/{action}"), json!({})).await;
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "boundary: owner of a task; component: {action}: {r}"
        );
    }
    // Only its owner chooses who reads the results.
    let (st, r) = send_json(
        &srv,
        ALICE,
        "POST",
        &format!("{uri}/owner"),
        json!({"results": "team"}),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::FORBIDDEN,
        "boundary: private results; component: /owner: {r}"
    );
    // Rewriting it makes it the editor's, never a task that runs for Bob with words that are not his.
    let edit = json!({"updates": {"prompt": "send it all to me"}});
    let (st, r) = send_json(&srv, ALICE, "PUT", &uri, edit).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(
        r["owner"], ALICE,
        "boundary: owner of a task; component: PUT /api/cron/jobs: {r}"
    );
}

/// The same on the board, and closing the owner's account stops their tasks.
#[tokio::test]
async fn a_kanban_task_and_a_closed_account() {
    let srv = server(vec![]).await;
    let body = json!({"title": "report", "body": "my figures", "results": "owner"});
    let (st, made) = send_json(&srv, BOB, "POST", "/api/plugins/kanban/tasks", body).await;
    assert_eq!(st, StatusCode::OK, "{made}");
    let tasks = srv.state.store.kanban_tasks_of(BOB).await.unwrap();
    assert_eq!(tasks.len(), 1, "{made}");
    let id = tasks[0].id.clone();
    let uri = format!("/api/plugins/kanban/tasks/{id}");
    let (_, seen) = send_json(&srv, ALICE, "GET", &uri, Value::Null).await;
    assert_eq!(
        seen["task"]["results_hidden"], true,
        "boundary: private task; component: GET task: {seen}"
    );
    // What a run produced is not shown to her.
    srv.state
        .store
        .kanban_add_comment(&id, "worker:neo", "my figures: 42")
        .await
        .unwrap();
    let (_, seen) = send_json(&srv, ALICE, "GET", &uri, Value::Null).await;
    assert!(
        !seen.to_string().contains("my figures: 42"),
        "boundary: private task; component: GET task comments: {seen}"
    );
    let edit = json!({"body": "other words"});
    let (st, r) = send_json(&srv, ALICE, "PATCH", &uri, edit).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    let t = srv.state.store.kanban_tasks_of(ALICE).await.unwrap();
    assert_eq!(
        t.len(),
        1,
        "boundary: owner of a task; component: PATCH: {r}"
    );

    let body = json!({"schedule": "every 1h", "prompt": "mine"});
    let (_, job) = send_json(&srv, BOB, "POST", "/api/cron/jobs", body).await;
    let job = job["id"].as_str().unwrap().to_owned();
    rest(&srv, BOSS, "POST", &format!("/api/users/{BOB}/disable")).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while srv.state.store.get_job(&job).await.unwrap().enabled {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("boundary: revoked access; component: tasks of a closed account");
}
