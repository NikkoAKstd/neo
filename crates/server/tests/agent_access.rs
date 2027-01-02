//! `enterprise.agent_access`: an agent with a list is only there for those on it (and the administrators).

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use neo_server::router;

use neo_store::deployment_config::DeploymentMode;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const BOB: &str = "bob@example.com";

async fn srv() -> Srv {
    start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise
            .agent_access
            .insert("hr".into(), vec![LOGIN.into()]);
        std::fs::create_dir_all(c.data_dir.join("profiles/hr")).unwrap();
    })
    .await
}

async fn get(srv: &Srv, login: &str, uri: &str) -> StatusCode {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    router(srv.state.clone())
        .oneshot(
            Request::builder()
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

async fn post(srv: &Srv, login: &str, uri: &str, body: Value) -> StatusCode {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    router(srv.state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

fn names(v: &Value) -> Vec<String> {
    v["result"]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn an_agent_with_a_list_does_not_exist_for_the_others() {
    let srv = srv().await;
    let mut ann = connect(&srv).await;
    let mut bob = connect_as(&srv, BOB).await;

    let v = call(&mut ann, 1, "profiles.list", json!({})).await;
    assert!(names(&v).contains(&"hr".to_owned()), "{v}");
    let v = call(&mut bob, 1, "profiles.list", json!({})).await;
    assert!(!names(&v).contains(&"hr".to_owned()), "{v}");

    let mine = call(&mut ann, 2, "session.create", json!({"profile": "hr"})).await;
    assert!(mine["error"].is_null(), "{mine}");
    let refused = call(&mut bob, 2, "session.create", json!({"profile": "hr"})).await;
    let unknown = call(&mut bob, 3, "session.create", json!({"profile": "nope"})).await;
    assert!(!refused["error"].is_null(), "{refused}");
    assert_eq!(refused["error"]["message"], unknown["error"]["message"]);

    // REST: named in the query or in the path, it is not there.
    for uri in [
        "/api/memory?profile=hr",
        "/api/skills?profile=h%72",
        "/api/profiles/hr/soul",
    ] {
        assert_eq!(get(&srv, BOB, uri).await, StatusCode::NOT_FOUND, "{uri}");
    }
    assert_ne!(
        get(&srv, LOGIN, "/api/skills?profile=hr").await,
        StatusCode::NOT_FOUND
    );

    // Its projects and what it remembers are not found either.
    let project = neo_store::NewProject {
        name: "payroll".into(),
        ..Default::default()
    };
    let project = srv.state.store.create_project("hr", project).await.unwrap();
    for uri in [
        format!("/api/projects/{}/documents", project.id),
        format!("/api/fs/list?path=/project/{}", project.id),
    ] {
        assert_eq!(get(&srv, BOB, &uri).await, StatusCode::NOT_FOUND, "{uri}");
    }
    let body = json!({"profile": "hr", "target": "memory", "content": "x"});
    let post = post(&srv, BOB, "/api/memory/entries", body).await;
    assert_eq!(post, StatusCode::NOT_FOUND);
    let v = call(&mut bob, 5, "projects.tree", json!({"profile": "hr"})).await;
    assert!(!v["error"].is_null(), "{v}");

    // A room with that agent: not for someone who may not use it.
    let members = json!([{"member_id": "hr", "profile": "hr", "handle": "hr"}]);
    let v = call(
        &mut bob,
        4,
        "groups.create",
        json!({"room_id": "r1", "name": "R", "members": members}),
    )
    .await;
    assert!(!v["error"].is_null(), "{v}");
}

#[tokio::test]
async fn an_administrator_sees_which_agents_a_person_may_use() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec!["boss@example.com".into()];
        c.enterprise
            .agent_access
            .insert("hr".into(), vec![LOGIN.into()]);
        std::fs::create_dir_all(c.data_dir.join("profiles/hr")).unwrap();
    })
    .await;
    let token = srv
        .state
        .auth
        .tokens
        .issue("boss@example.com", now())
        .await
        .unwrap()
        .access;
    let response = router(srv.state.clone())
        .oneshot(
            Request::builder()
                .uri(format!("/api/users/{BOB}/access"))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["closed"], serde_json::json!(["hr"]));
    assert!(v["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a == "default"));
}

#[tokio::test]
async fn a_new_conversation_starts_with_the_agent_of_the_group() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.groups_header = Some("x-forwarded-groups".into());
        c.enterprise
            .group_agents
            .insert("support".into(), "helpdesk".into());
        std::fs::create_dir_all(c.data_dir.join("profiles/helpdesk")).unwrap();
    })
    .await;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-forwarded-groups", "support".parse().unwrap());
    srv.state.governance.note_login(BOB, &headers, "web").await;
    assert_eq!(
        srv.state.governance.group_agent(BOB).await.as_deref(),
        Some("helpdesk")
    );
    assert_eq!(srv.state.governance.group_agent(LOGIN).await, None);
}

#[tokio::test]
async fn the_month_spend_adds_up_by_person_and_by_group() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.groups_header = Some("x-forwarded-groups".into());
    })
    .await;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-forwarded-groups", "support,sales".parse().unwrap());
    srv.state.governance.note_login(BOB, &headers, "web").await;
    let store = &srv.state.store;
    let session = store
        .create_session(neo_store::NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    store.session_claim(&session.id, BOB).await.unwrap();
    store
        .record_session_usage(&session.id, 10, 5, 2_000_000_000, 0)
        .await
        .unwrap();
    let first = chrono::Datelike::with_day(&chrono::Utc::now().date_naive(), 1).unwrap();
    let (people, groups) = srv.state.governance.month_spend(first).await.unwrap();
    assert_eq!((people.len(), people[0].usd), (1, 2.0));
    assert_eq!(groups.len(), 2);
    assert!(groups.iter().all(|g| g.usd == 2.0));
}

#[tokio::test]
async fn the_company_message_is_given_with_the_contact() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.enterprise.company_message = Some("  Rules: https://example.com/ai  ".into());
        c.auth.contact = Some("it@example.com".into());
    })
    .await;
    let company = srv.state.governance.describe()["company"].clone();
    assert_eq!(company["message"], "Rules: https://example.com/ai");
    assert_eq!(company["contact"], "it@example.com");
}

#[tokio::test]
async fn code_mode_is_only_for_those_on_its_list() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.code_access = Some(vec![LOGIN.into()]);
    })
    .await;
    let mut bob = connect_as(&srv, BOB).await;
    let v = call(&mut bob, 1, "code.sessions", json!({})).await;
    assert!(!v["error"].is_null(), "{v}");
    let v = call(&mut bob, 2, "code.status", json!({})).await;
    assert_eq!(v["result"]["enabled"], false, "{v}");
    let mut ann = connect(&srv).await;
    let refused = call(&mut ann, 1, "code.sessions", json!({})).await;
    assert_ne!(refused["error"]["code"], -32601, "{refused}");
}

#[tokio::test]
async fn task_lists_do_not_name_a_closed_agent() {
    let srv = srv().await;
    let job = neo_store::NewCronJob {
        name: "pay slips".into(),
        prompt: "report".into(),
        schedule: "0 9 * * 1".into(),
        timezone: "UTC".into(),
        deliver: "local".into(),
        model: None,
        provider: None,
        base_url: None,
        next_run_at: None,
    };
    let origin = neo_store::JobOrigin {
        profile: Some("hr".into()),
        paused: true,
        ..Default::default()
    };
    srv.state.store.create_job_with(job, origin).await.unwrap();
    assert!(srv.state.governance.closed_agents(LOGIN).await.is_empty());
    for (login, seen) in [(LOGIN, true), (BOB, false)] {
        let token = srv
            .state
            .auth
            .tokens
            .issue(login, now())
            .await
            .unwrap()
            .access;
        let req = Request::builder()
            .uri("/api/cron/jobs")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = http_body_util::BodyExt::collect(resp.into_body())
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            String::from_utf8_lossy(&bytes).contains("pay slips"),
            seen,
            "{login}"
        );
    }
}

#[tokio::test]
async fn oracle_page_does_not_show_the_work_of_a_closed_agent() {
    let srv = srv().await;
    let session = srv
        .state
        .store
        .create_session_in_profile(
            neo_store::NewSession {
                model: "m".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            },
            "hr",
        )
        .await
        .unwrap();
    let work = neo_store::NewOracleWork {
        session_id: session.id.0,
        title: "pay slips".into(),
        project: None,
        created: true,
    };
    srv.state.store.oracle_work_add(work).await.unwrap();
    for (login, seen) in [(LOGIN, true), (BOB, false)] {
        let token = srv
            .state
            .auth
            .tokens
            .issue(login, now())
            .await
            .unwrap()
            .access;
        let req = Request::builder()
            .uri("/api/oracle")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = http_body_util::BodyExt::collect(resp.into_body())
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            String::from_utf8_lossy(&bytes).contains("pay slips"),
            seen,
            "{login}"
        );
    }
}

#[tokio::test]
async fn only_an_administrator_creates_an_agent_from_a_file() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec![LOGIN.into()];
    })
    .await;
    for (login, refused) in [(BOB, true), (LOGIN, false)] {
        let token = srv
            .state
            .auth
            .tokens
            .issue(login, now())
            .await
            .unwrap()
            .access;
        let req = Request::builder()
            .method("POST")
            .uri("/api/agent-import")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::from("not an archive"))
            .unwrap();
        let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
        assert_eq!(resp.status() == StatusCode::FORBIDDEN, refused, "{login}");
    }
}

#[tokio::test]
async fn an_administrator_can_turn_ratings_off() {
    let srv = start_with(vec![], |c| {
        std::fs::write(
            c.data_dir.join("config.yaml"),
            "interface:\n  ratings: false\n",
        )
        .unwrap();
    })
    .await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let req = Request::builder()
        .method("PUT")
        .uri("/api/sessions/x/ratings/1")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{\"good\":true}"))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_person_under_a_hold_is_told_only_when_the_administrator_says_so() {
    for told in [false, true] {
        let srv = start_with(vec![], |c| {
            c.retention.hold = vec![LOGIN.into()];
            c.retention.hold_told = told;
        })
        .await;
        let token = srv
            .state
            .auth
            .tokens
            .issue(LOGIN, now())
            .await
            .unwrap()
            .access;
        let req = Request::builder()
            .uri("/api/maintenance")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
        let bytes = axum::body::to_bytes(resp.into_body(), 100_000)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["retention_held"] == true, told, "{v}");
    }
}

#[tokio::test]
async fn the_shared_workspaces_do_not_name_a_closed_agent() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
        c.enterprise.agent_access.insert("hr".into(), Vec::new());
        for name in ["hr", "helper"] {
            let dir = c.data_dir.join("profiles").join(name);
            std::fs::create_dir_all(dir).unwrap();
        }
    })
    .await;
    let store = &srv.state.store;
    store.create_shared("helper", "team").await.unwrap();
    store.create_shared("hr", "salaries").await.unwrap();
    let mode = neo_store::shared_workspaces::Mode::parse("ro").unwrap();
    store
        .invite_shared("helper", "team", "hr", mode)
        .await
        .unwrap();
    store
        .invite_shared("hr", "salaries", "helper", mode)
        .await
        .unwrap();
    let mut c = connect(&srv).await;
    let reply = call(
        &mut c,
        1,
        "workspaces.shared.list",
        json!({"profile": "helper"}),
    )
    .await;
    let text = reply["result"].to_string();
    assert!(text.contains("team"), "{reply}");
    assert!(
        !text.contains("salaries") && !text.contains("\"hr\""),
        "{reply}"
    );
}

#[tokio::test]
async fn a_person_is_welcomed_once() {
    let srv = start_with(vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    for (method, uri, seen) in [
        ("GET", "/api/deployment", false),
        ("POST", "/api/welcome", false),
        ("GET", "/api/deployment", true),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{method} {uri}");
        let bytes = axum::body::to_bytes(resp.into_body(), 100_000)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        if method == "GET" {
            assert_eq!(v["welcome_seen"], seen, "{v}");
        }
    }
}

#[tokio::test]
async fn rooms_are_only_for_those_on_their_list() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.room_access = Some(vec![LOGIN.into()]);
    })
    .await;
    let mut ann = connect(&srv).await;
    let mut bob = connect_as(&srv, BOB).await;
    let v = call(&mut ann, 1, "groups.list", json!({})).await;
    assert!(v["error"].is_null(), "{v}");
    for (id, method) in [(2, "groups.list"), (3, "groups.create")] {
        let v = call(&mut bob, id, method, json!({"room_id": "r1", "name": "R"})).await;
        let why = v["error"]["message"].as_str().unwrap_or_default();
        assert!(why.contains("enterprise.room_access"), "{method}: {v}");
    }
}

#[tokio::test]
async fn scheduled_tasks_are_only_for_those_on_their_list() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.cron_access = Some(vec![LOGIN.into()]);
    })
    .await;
    assert_eq!(get(&srv, LOGIN, "/api/cron/jobs").await, StatusCode::OK);
    for uri in [
        "/api/cron/jobs",
        "/api/cron/delivery-targets",
        "/api/cron/inbox",
    ] {
        assert_eq!(
            get(&srv, "bob@example.com", uri).await,
            StatusCode::FORBIDDEN,
            "{uri}"
        );
    }
    let body = json!({"name": "n", "prompt": "p", "schedule": "every 1h"});
    assert_eq!(
        post(&srv, "bob@example.com", "/api/cron/jobs", body).await,
        StatusCode::FORBIDDEN
    );
    // The Kanban board, which shares the same sign-in code, stays open.
    assert_eq!(
        get(&srv, "bob@example.com", "/api/plugins/kanban/boards").await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn oracle_is_only_for_those_on_its_list() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.oracle_access = Some(vec![LOGIN.into()]);
    })
    .await;
    let conversation = srv
        .state
        .store
        .create_session_in_profile(
            neo_store::NewSession {
                model: "m".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            },
            "default",
        )
        .await
        .unwrap();
    srv.state
        .store
        .mark_oracle_session(&conversation.id.0)
        .await
        .unwrap();
    let uri = format!("/api/sessions/{}/messages", conversation.id.0);
    assert_eq!(get(&srv, LOGIN, "/api/oracle").await, StatusCode::OK);
    for closed in ["/api/oracle", uri.as_str()] {
        assert_eq!(
            get(&srv, "bob@example.com", closed).await,
            StatusCode::FORBIDDEN,
            "{closed}"
        );
    }
}

#[tokio::test]
async fn the_board_is_only_for_those_on_its_list() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.kanban_access = Some(vec![LOGIN.into()]);
    })
    .await;
    let board = "/api/plugins/kanban/board";
    assert_eq!(get(&srv, LOGIN, board).await, StatusCode::OK);
    assert_eq!(
        get(&srv, "bob@example.com", board).await,
        StatusCode::FORBIDDEN
    );
}
