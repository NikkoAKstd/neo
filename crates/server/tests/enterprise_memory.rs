//! `enterprise` mode: `MEMORY.md` is the team's, `USER.md` is one per person. What the agent keeps about someone never
//! reaches the prompt, the tool, the REST API or the search of somebody else; `personal` mode keeps one of each.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::Engine;
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::deployment_config::DeploymentMode;
use neo_store::SessionId;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const BOB: &str = "bob@example.com";
const BOSS: &str = "boss@example.com";
const USER: &str = "profiles/default/memories/USER.md";
const MEMORY: &str = "profiles/default/memories/MEMORY.md";

async fn srv(
    mode: DeploymentMode,
    routes: Vec<(&str, Vec<neo_testkit::Scripted>)>,
    review: u32,
) -> Srv {
    start_with(routes, |c| {
        c.deployment.mode = mode;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec![BOSS.into()];
        c.memory.review_interval = review;
        // From before the switch to `enterprise`: one file for everybody.
        let dir = c.data_dir.join("memories");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("USER.md"), "Old shared note about Carol").unwrap();
    })
    .await
}

async fn rest(srv: &Srv, login: &str, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    let resp = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = resp.status();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

async fn file(srv: &Srv, login: &str, path: &str) -> String {
    let (st, v) = rest(
        srv,
        login,
        "GET",
        &format!("/api/files/read?path={path}"),
        json!({}),
    )
    .await;
    if st == StatusCode::NOT_FOUND {
        return String::new();
    }
    assert_eq!(st, StatusCode::OK, "{v}");
    let url = v["data_url"].as_str().unwrap_or_default();
    let b64 = url.split_once(',').map_or("", |x| x.1);
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap();
    String::from_utf8(raw).unwrap()
}

async fn add(srv: &Srv, login: &str, target: &str, text: &str) {
    let body = json!({"profile": "default", "target": target, "content": text});
    let (st, v) = rest(srv, login, "POST", "/api/memory/entries", body).await;
    assert!(st.is_success(), "{st} {v}");
}

async fn prompt_of(srv: &Srv, login: Option<&str>) -> String {
    srv.state
        .sessions
        .frozen_for(false, "default", login)
        .await
        .0
}

async fn found(srv: &Srv, login: &str, q: &str) -> usize {
    let (st, v) = rest(srv, login, "GET", &format!("/api/search?q={q}"), json!({})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["memories"].as_array().unwrap().len()
}

#[tokio::test]
async fn what_is_known_of_a_person_only_comes_back_to_them() {
    let srv = srv(DeploymentMode::Enterprise, vec![], 0).await;
    add(&srv, LOGIN, "user", "Works on Thursdays only").await;
    add(&srv, BOB, "user", "Dislikes tables").await;
    add(&srv, LOGIN, "memory", "The deploy branch is trunk").await;

    // REST: each their own file, one team file, and nothing of the old shared profile.
    assert_eq!(file(&srv, LOGIN, USER).await, "Works on Thursdays only");
    assert_eq!(file(&srv, BOB, USER).await, "Dislikes tables");
    assert_eq!(
        file(&srv, BOSS, USER).await,
        "",
        "an administrator has their own too"
    );
    assert_eq!(file(&srv, BOB, MEMORY).await, "The deploy branch is trunk");

    // The prompt of a new conversation; a login is the same whatever its case.
    let alice = prompt_of(&srv, Some(&LOGIN.to_uppercase())).await;
    assert!(
        alice.contains("Thursdays") && alice.contains("trunk"),
        "{alice}"
    );
    assert!(
        !alice.contains("Dislikes") && !alice.contains("Carol"),
        "{alice}"
    );
    // Nobody's: a scheduled task, the board.
    let nobody = prompt_of(&srv, None).await;
    assert!(nobody.contains("trunk"), "{nobody}");
    for one in ["Thursdays", "Dislikes", "Carol"] {
        assert!(!nobody.contains(one), "{one}");
    }

    // The conversation a person really opens.
    let mut bob = connect_as(&srv, BOB).await;
    let (_, stored) = create(&mut bob).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert!(rec.system_prompt.contains("Dislikes tables"));
    assert!(!rec.system_prompt.contains("Thursdays"));

    // The search.
    assert_eq!(found(&srv, LOGIN, "Thursdays").await, 1);
    assert_eq!(found(&srv, BOB, "Thursdays").await, 0);
    assert_eq!(found(&srv, BOB, "trunk").await, 1);
    assert_eq!(found(&srv, BOB, "Carol").await, 0);

    // The old file is left where it was, and no folder names anyone.
    let root = srv._dir.path();
    assert!(root.join("memories/USER.md").exists());
    for e in std::fs::read_dir(root.join("people")).unwrap() {
        let name = e.unwrap().file_name().into_string().unwrap();
        assert!(
            name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit()),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_person_exports_their_profile_and_an_erasure_removes_it() {
    let srv = srv(DeploymentMode::Enterprise, vec![], 0).await;
    add(&srv, LOGIN, "user", "Works on Thursdays only").await;
    add(&srv, BOB, "user", "Dislikes tables").await;
    let uri = format!("/api/users/{LOGIN}/export");
    let (st, v) = rest(&srv, LOGIN, "GET", &uri, json!({})).await;
    assert_eq!(
        (st, &v["memory"]),
        (StatusCode::OK, &json!("Works on Thursdays only"))
    );
    let (st, _) = rest(&srv, BOB, "GET", &uri, json!({})).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, v) = rest(
        &srv,
        BOSS,
        "DELETE",
        &format!("/api/users/{LOGIN}"),
        json!({}),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(file(&srv, LOGIN, USER).await, "");
    assert_eq!(file(&srv, BOB, USER).await, "Dislikes tables");
}

#[tokio::test]
async fn the_tool_and_the_automatic_review_write_to_the_owner_of_the_conversation() {
    let note =
        |t: &str, c: &str| json!({"target": t, "operations": [{"action": "add", "content": c}]});
    let srv = srv(
        DeploymentMode::Enterprise,
        vec![
            (
                "Current memory",
                vec![
                    tool_call("r1", "memory", note("user", "Prefers short answers")),
                    text("saved"),
                ],
            ),
            (
                "go",
                vec![
                    tool_call("t1", "memory", note("user", "Speaks Breton")),
                    text("noted"),
                ],
            ),
        ],
        1,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while !file(&srv, LOGIN, USER)
        .await
        .contains("Prefers short answers")
    {
        assert!(
            tokio::time::Instant::now() < end,
            "the review wrote nothing"
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    assert!(file(&srv, LOGIN, USER).await.contains("Speaks Breton"));
    assert_eq!(file(&srv, BOB, USER).await, "");
    let old = std::fs::read_to_string(srv._dir.path().join("memories/USER.md")).unwrap();
    assert_eq!(old, "Old shared note about Carol");
    let req = &srv.fake.requests_for("Current memory")[0];
    let said = serde_json::to_string(&req["messages"]).unwrap();
    assert!(
        said.contains("shared by the whole team") && !said.contains("Carol"),
        "{said}"
    );
}

#[tokio::test]
async fn a_personal_server_keeps_one_profile() {
    let srv = srv(DeploymentMode::Personal, vec![], 0).await;
    add(&srv, LOGIN, "user", "Works on Thursdays only").await;
    let all = "Old shared note about Carol\n§\nWorks on Thursdays only";
    assert_eq!(file(&srv, LOGIN, USER).await, all);
    assert_eq!(file(&srv, BOB, USER).await, all);
    assert!(prompt_of(&srv, None).await.contains("Thursdays"));
    assert_eq!(found(&srv, BOB, "Thursdays").await, 1);
    assert!(!srv._dir.path().join("people").exists());
}

/// A copy and a question asked in the background are conversations of the person who starts them.
#[tokio::test]
async fn an_imported_or_background_conversation_has_the_owner_of_its_author() {
    let srv = srv(
        DeploymentMode::Enterprise,
        vec![("aside", vec![text("done")])],
        0,
    )
    .await;
    add(&srv, BOB, "user", "Dislikes tables").await;
    let id = "20260101_120000_aaaaaa";
    let copy = json!({"id": id, "messages": [{"role": "user", "content": "hi"}]});
    let body = json!({"sessions": [copy], "profile": "default"});
    let (st, v) = rest(&srv, BOB, "POST", "/api/sessions/import", body).await;
    assert_eq!((st, &v["imported_ids"]), (StatusCode::OK, &json!([id])));

    let mut bob = connect_as(&srv, BOB).await;
    let (rt, _) = create(&mut bob).await;
    let r = call(
        &mut bob,
        5,
        "prompt.background",
        json!({"session_id": rt, "text": "aside"}),
    )
    .await;
    let task = r["result"]["task_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"));

    let store = &srv.state.store;
    for one in [id, task] {
        let one = SessionId(one.to_owned());
        assert_eq!(
            store.session_owner(&one).await.unwrap().as_deref(),
            Some(BOB)
        );
        let rec = store.get_session(&one).await.unwrap();
        assert!(rec.system_prompt.contains("Dislikes tables"), "{}", one.0);
    }
}
