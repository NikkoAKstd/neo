//! `/api/plugins/kanban/*` : ce que l'écran « Tâches » de hermes-conduit lit et écrit.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use futures::StreamExt;
use http_body_util::BodyExt;
use neo_server::auth::Identity;
use neo_server::router;
use neo_store::config::Config;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use serde_json::{json, Value};
use support::*;
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;

const K: &str = "/api/plugins/kanban";

async fn server() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    ProfileRegistry::new(dir.path())
        .create(
            NewProfile {
                name: "coder".into(),
                description: Some("writes code".into()),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    start_in(dir, vec![], |_: &mut Config| {}).await
}

async fn send(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(format!("{K}{uri}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn new_task(srv: &Srv, body: Value) -> Value {
    let (st, r) = send(srv, "POST", "/tasks", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    r["task"].clone()
}

fn column<'a>(board: &'a Value, name: &str) -> &'a Vec<Value> {
    board["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no column {name}"))["tasks"]
        .as_array()
        .unwrap()
}

#[tokio::test]
async fn the_board_has_a_column_per_status_with_the_task_fields_the_app_reads() {
    let srv = server().await;
    let (st, boards) = send(&srv, "GET", "/boards", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(boards["current"], "default");
    assert_eq!(boards["boards"][0]["slug"], "default");
    assert_eq!(boards["boards"][0]["is_current"], true);

    let t = new_task(&srv, json!({"title": "Write docs", "body": "b", "assignee": "coder", "priority": 3, "tenant": "acme"})).await;
    assert!(t["id"].as_str().unwrap().starts_with("t_"));
    assert_eq!(
        (
            t["status"].as_str(),
            t["assignee"].as_str(),
            t["priority"].as_i64()
        ),
        (Some("ready"), Some("coder"), Some(3))
    );
    // no dispatcher yet: the app is told
    let (_, again) = send(
        &srv,
        "POST",
        "/tasks",
        Some(json!({"title": "x", "assignee": "coder"})),
    )
    .await;
    assert!(again["warning"].as_str().unwrap().contains("dispatcher"));

    let (_, board) = send(&srv, "GET", "/board", None).await;
    for name in [
        "triage", "todo", "ready", "running", "blocked", "review", "done",
    ] {
        assert!(
            board["columns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == name),
            "{name}"
        );
    }
    assert!(!board["columns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "archived"));
    assert_eq!(column(&board, "ready").len(), 2);
    let row = &column(&board, "ready")[0];
    assert_eq!(row["link_counts"], json!({"parents": 0, "children": 0}));
    assert!(row["created_at"].is_i64() && row["comment_count"].is_i64());
    assert_eq!(board["assignees"], json!(["coder"]));
    assert_eq!(board["tenants"], json!(["acme"]));
    assert!(board["latest_event_id"].as_i64().unwrap() > 0);
    let (st, _) = send(&srv, "GET", "/board?board=ghost", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn statuses_move_through_patch_and_refusals_name_the_blocking_parent() {
    let srv = server().await;
    let a = new_task(&srv, json!({"title": "A"})).await;
    let b = new_task(&srv, json!({"title": "B", "parents": [a["id"]]})).await;
    assert_eq!(b["status"], "todo");

    let (st, r) = send(
        &srv,
        "PATCH",
        &format!("/tasks/{}", b["id"].as_str().unwrap()),
        Some(json!({"status": "ready"})),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(
        r["detail"]
            .as_str()
            .unwrap()
            .contains(a["id"].as_str().unwrap()),
        "{r}"
    );
    let (st, _) = send(
        &srv,
        "PATCH",
        &format!("/tasks/{}", a["id"].as_str().unwrap()),
        Some(json!({"status": "running"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send(
        &srv,
        "PATCH",
        &format!("/tasks/{}", a["id"].as_str().unwrap()),
        Some(json!({"status": "wat"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, r) = send(
        &srv,
        "PATCH",
        &format!("/tasks/{}", a["id"].as_str().unwrap()),
        Some(json!({"status": "done", "result": "shipped", "summary": "all good"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(
        (
            r["task"]["status"].as_str(),
            r["task"]["result"].as_str(),
            r["task"]["latest_summary"].as_str()
        ),
        (Some("done"), Some("shipped"), Some("all good"))
    );
    assert!(r["task"]["completed_at"].is_i64());
    // B was promoted
    let (_, d) = send(
        &srv,
        "GET",
        &format!("/tasks/{}", b["id"].as_str().unwrap()),
        None,
    )
    .await;
    assert_eq!(d["task"]["status"], "ready");

    let (_, r) = send(&srv, "PATCH", &format!("/tasks/{}", b["id"].as_str().unwrap()), Some(json!({"status": "blocked", "block_reason": "waiting", "title": "B2", "priority": 9, "assignee": "coder"}))).await;
    assert_eq!(
        (
            r["task"]["status"].as_str(),
            r["task"]["title"].as_str(),
            r["task"]["priority"].as_i64(),
            r["task"]["assignee"].as_str()
        ),
        (Some("blocked"), Some("B2"), Some(9), Some("coder"))
    );
}

#[tokio::test]
async fn the_detail_carries_comments_events_links_and_child_results() {
    let srv = server().await;
    let a = new_task(&srv, json!({"title": "A"})).await;
    let aid = a["id"].as_str().unwrap();
    let b = new_task(&srv, json!({"title": "B", "parents": [aid]})).await;
    let (st, _) = send(
        &srv,
        "POST",
        &format!("/tasks/{aid}/comments"),
        Some(json!({"author": "conduit", "body": "hi"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send(
        &srv,
        "POST",
        &format!("/tasks/{aid}/comments"),
        Some(json!({"body": " "})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, d) = send(&srv, "GET", &format!("/tasks/{aid}"), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(d["comments"][0]["body"], "hi");
    assert_eq!(d["comments"][0]["author"], "conduit");
    assert_eq!(d["links"], json!({"parents": [], "children": [b["id"]]}));
    assert_eq!(d["child_results"][0]["id"], b["id"]);
    assert_eq!(d["task"]["progress"], json!({"done": 0, "total": 1}));
    assert!(d["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "created"));
    assert_eq!(d["attachments"], json!([]));
    assert_eq!(d["runs"], json!([]));

    let (_, log) = send(&srv, "GET", &format!("/tasks/{aid}/log?tail=1000"), None).await;
    assert_eq!(
        log,
        json!({"exists": false, "size_bytes": 0, "content": "", "truncated": false})
    );
    let (st, _) = send(&srv, "GET", "/tasks/t_nope", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn reassign_reclaim_bulk_and_delete() {
    let srv = server().await;
    let a = new_task(&srv, json!({"title": "A"})).await;
    let b = new_task(&srv, json!({"title": "B"})).await;
    let (aid, bid) = (a["id"].as_str().unwrap(), b["id"].as_str().unwrap());

    let (st, r) = send(
        &srv,
        "POST",
        &format!("/tasks/{aid}/reassign"),
        Some(json!({"profile": "coder", "reclaim_first": true})),
    )
    .await;
    assert_eq!(
        (st, r["task"]["assignee"].as_str()),
        (StatusCode::OK, Some("coder"))
    );
    let (st, _) = send(
        &srv,
        "POST",
        &format!("/tasks/{aid}/reassign"),
        Some(json!({"profile": "ghost"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send(
        &srv,
        "POST",
        &format!("/tasks/{aid}/reclaim"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "only a running task can be reclaimed"
    );

    let (st, r) = send(
        &srv,
        "POST",
        "/tasks/bulk",
        Some(json!({"ids": [aid, bid, "t_nope"], "status": "blocked"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let results = r["results"].as_array().unwrap();
    assert_eq!(
        (
            results[0]["ok"].as_bool(),
            results[1]["ok"].as_bool(),
            results[2]["ok"].as_bool()
        ),
        (Some(true), Some(true), Some(false))
    );
    assert_eq!(results[2]["id"], "t_nope");
    let (_, r) = send(
        &srv,
        "POST",
        "/tasks/bulk",
        Some(json!({"ids": [aid], "archive": true})),
    )
    .await;
    assert_eq!(r["results"][0]["ok"], true);
    let (_, board) = send(&srv, "GET", "/board", None).await;
    assert_eq!(column(&board, "blocked").len(), 1);
    let (_, board) = send(&srv, "GET", "/board?include_archived=true", None).await;
    assert_eq!(column(&board, "archived").len(), 1);
    let (st, _) = send(&srv, "POST", "/tasks/bulk", Some(json!({"ids": []}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, r) = send(&srv, "DELETE", &format!("/tasks/{bid}"), None).await;
    assert_eq!(
        (st, r["deleted"].as_bool(), r["task_id"].as_str()),
        (StatusCode::OK, Some(true), Some(bid))
    );
    let (st, _) = send(&srv, "DELETE", &format!("/tasks/{bid}"), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn boards_are_managed_and_switched() {
    let srv = server().await;
    let (st, r) = send(
        &srv,
        "POST",
        "/boards",
        Some(json!({"slug": "work", "name": "Work", "icon": "🛠", "switch": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["board"]["name"], "Work");
    let (_, boards) = send(&srv, "GET", "/boards", None).await;
    assert_eq!(boards["current"], "work");
    // a task lands on the current board unless one is named
    let t = new_task(&srv, json!({"title": "W1"})).await;
    let (_, w) = send(&srv, "GET", "/board", None).await;
    assert_eq!(column(&w, "ready")[0]["id"], t["id"]);
    let (_, d) = send(&srv, "GET", "/board?board=default", None).await;
    assert_eq!(column(&d, "ready").len(), 0);

    let (st, _) = send(&srv, "POST", "/boards", Some(json!({"slug": "work"}))).await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = send(&srv, "POST", "/boards", Some(json!({"slug": "Bad Slug"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (_, r) = send(
        &srv,
        "PATCH",
        "/boards/work",
        Some(json!({"description": "my work"})),
    )
    .await;
    assert_eq!(r["board"]["description"], "my work");
    let (_, r) = send(&srv, "DELETE", "/boards/work", None).await;
    assert_eq!(
        (r["action"].as_str(), r["slug"].as_str()),
        (Some("archived"), Some("work"))
    );
    let (_, boards) = send(&srv, "GET", "/boards", None).await;
    assert_eq!(
        (
            boards["current"].as_str(),
            boards["boards"].as_array().unwrap().len()
        ),
        (Some("default"), 1)
    );
    let (st, _) = send(&srv, "DELETE", "/boards/default", None).await;
    assert_eq!(st, StatusCode::CONFLICT);
}

#[tokio::test]
async fn profiles_projects_orchestration_and_model_options() {
    let srv = server().await;
    let (_, p) = send(&srv, "GET", "/profiles", None).await;
    let rows = p["profiles"].as_array().unwrap();
    let coder = rows.iter().find(|r| r["name"] == "coder").unwrap();
    assert_eq!(
        (
            coder["description"].as_str(),
            coder["is_default"].as_bool(),
            coder["description_auto"].as_bool()
        ),
        (Some("writes code"), Some(false), Some(false))
    );
    assert!(rows
        .iter()
        .any(|r| r["name"] == "default" && r["is_default"] == true));
    let (st, _) = send(
        &srv,
        "PATCH",
        "/profiles/coder",
        Some(json!({"description": "reviews code"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, p) = send(&srv, "GET", "/profiles", None).await;
    assert_eq!(p["profiles"][1]["description"], "reviews code");
    let (st, _) = send(
        &srv,
        "PATCH",
        "/profiles/ghost",
        Some(json!({"description": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let mut c = connect(&srv).await;
    call(
        &mut c,
        1,
        "projects.create",
        json!({"name": "App", "folders": ["/work/app"]}),
    )
    .await;
    let (_, pr) = send(&srv, "GET", "/projects", None).await;
    let proj = &pr["projects"][0];
    assert_eq!(
        (proj["name"].as_str(), proj["primary_path"].as_str()),
        (Some("App"), Some("/work/app"))
    );
    assert!(proj["id"].as_str().unwrap().starts_with("p_") && proj["slug"].is_string());

    let (_, o) = send(&srv, "GET", "/orchestration", None).await;
    assert_eq!(
        (
            o["auto_decompose"].as_bool(),
            o["auto_promote_children"].as_bool(),
            o["resolved_orchestrator_profile"].as_str()
        ),
        (Some(true), Some(true), Some("default"))
    );
    let (st, o) = send(
        &srv,
        "PUT",
        "/orchestration",
        Some(json!({"orchestrator_profile": "coder", "auto_decompose": false})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        (
            o["orchestrator_profile"].as_str(),
            o["resolved_orchestrator_profile"].as_str(),
            o["auto_decompose"].as_bool()
        ),
        (Some("coder"), Some("coder"), Some(false))
    );
    let (st, _) = send(
        &srv,
        "PUT",
        "/orchestration",
        Some(json!({"default_assignee": "ghost"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // the default assignee fills in unassigned tasks
    send(
        &srv,
        "PUT",
        "/orchestration",
        Some(json!({"default_assignee": "coder"})),
    )
    .await;
    assert_eq!(
        new_task(&srv, json!({"title": "auto"})).await["assignee"],
        "coder"
    );

    let (_, m) = send(&srv, "GET", "/model-options", None).await;
    assert!(m["providers"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == "fake-model"));
}

#[tokio::test]
async fn dispatch_and_unavailable_helpers_answer_in_shape() {
    let srv = server().await;
    let (st, r) = send(&srv, "POST", "/dispatch", Some(json!({}))).await;
    assert_eq!((st, r["ok"].as_bool()), (StatusCode::OK, Some(true)));
    assert_eq!(srv.state.kanban.nudges(), 1);
    let t = new_task(&srv, json!({"title": "T"})).await;
    let (_, r) = send(
        &srv,
        "POST",
        &format!("/tasks/{}/specify", t["id"].as_str().unwrap()),
        Some(json!({})),
    )
    .await;
    assert_eq!(r["ok"], false);
    assert!(r["reason"].is_string());
    let (_, r) = send(
        &srv,
        "POST",
        &format!("/tasks/{}/decompose", t["id"].as_str().unwrap()),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (
            r["ok"].as_bool(),
            r["fanout"].as_bool(),
            r["child_ids"].clone()
        ),
        (Some(false), Some(false), json!([]))
    );
}

#[tokio::test]
async fn every_route_needs_a_token() {
    let srv = server().await;
    for (m, uri) in [
        ("GET", "/boards"),
        ("GET", "/board"),
        ("POST", "/tasks"),
        ("GET", "/tasks/t_1"),
        ("GET", "/profiles"),
        ("PUT", "/orchestration"),
    ] {
        let resp = router(srv.state.clone())
            .oneshot(
                Request::builder()
                    .method(m)
                    .uri(format!("{K}{uri}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }
}

fn ticket(srv: &Srv) -> String {
    srv.state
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
        .to_owned()
}

#[tokio::test]
async fn the_event_stream_delivers_what_happens_after_the_cursor() {
    let srv = server().await;
    let url = format!(
        "ws://{}{K}/events?ticket={}&board=default",
        srv.addr,
        ticket(&srv)
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let t = new_task(&srv, json!({"title": "live"})).await;
    let frame = loop {
        let m = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
            .await
            .expect("a frame")
            .unwrap()
            .unwrap();
        if let Message::Text(txt) = m {
            break serde_json::from_str::<Value>(txt.as_str()).unwrap();
        }
    };
    assert!(frame["cursor"].as_i64().unwrap() > 0);
    let ev = &frame["events"][0];
    assert_eq!(
        (ev["kind"].as_str(), ev["task_id"].as_str()),
        (Some("created"), t["id"].as_str())
    );

    // `since` replays from a cursor
    let url = format!(
        "ws://{}{K}/events?ticket={}&board=default&since=0",
        srv.addr,
        ticket(&srv)
    );
    let (mut ws2, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let m = tokio::time::timeout(std::time::Duration::from_secs(5), ws2.next())
        .await
        .expect("a frame")
        .unwrap()
        .unwrap();
    assert!(matches!(m, Message::Text(_)));

    // an unknown board is closed with 1008; a bad ticket is refused before the upgrade
    let url = format!(
        "ws://{}{K}/events?ticket={}&board=ghost",
        srv.addr,
        ticket(&srv)
    );
    let (mut ws3, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let m = tokio::time::timeout(std::time::Duration::from_secs(5), ws3.next())
        .await
        .expect("closed")
        .unwrap()
        .unwrap();
    match m {
        Message::Close(Some(f)) => assert_eq!(u16::from(f.code), 1008),
        other => panic!("{other:?}"),
    }
    let bad =
        tokio_tungstenite::connect_async(format!("ws://{}{K}/events?ticket=nope", srv.addr)).await;
    assert!(bad.is_err());
}

#[tokio::test]
async fn a_task_carries_a_due_date_and_labels() {
    let srv = server().await;
    let t = new_task(
        &srv,
        json!({"title": "Écrire la doc", "due": 1_900_000_000, "labels": ["#Doc", "doc", "web ui", ""]}),
    )
    .await;
    assert_eq!(t["due"], 1_900_000_000);
    assert_eq!(
        t["labels"],
        json!(["doc", "webui"]),
        "cleaned, deduplicated"
    );
    let id = t["id"].as_str().unwrap().to_owned();

    let (_, board) = send(&srv, "GET", "/board", None).await;
    let seen: Vec<&Value> = board["columns"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["tasks"].as_array().unwrap())
        .filter(|x| x["id"] == id.as_str())
        .collect();
    assert_eq!(seen[0]["due"], 1_900_000_000);

    let (st, r) = send(
        &srv,
        "PATCH",
        &format!("/tasks/{id}"),
        Some(json!({"due": null, "labels": []})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["task"]["due"], Value::Null);
    assert_eq!(r["task"]["labels"], json!([]));

    let plain = new_task(&srv, json!({"title": "Sans rien"})).await;
    assert_eq!(plain["due"], Value::Null);
    assert_eq!(plain["labels"], json!([]));

    let (st, _) = send(
        &srv,
        "PATCH",
        &format!("/tasks/{id}"),
        Some(json!({"due": "demain"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}
