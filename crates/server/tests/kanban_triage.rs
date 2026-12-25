//! Kanban : specify, decompose, describe-auto et estimate par le modèle du profil orchestrateur,
//! et la décomposition automatique des tâches `triage` par la boucle.

mod support;

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::Config;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::NewKanbanTask;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const K: &str = "/api/plugins/kanban";

async fn srv(routes: Vec<(&str, Vec<Scripted>)>, tune: impl FnOnce(&mut Config)) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    for (name, desc) in [("coder", "writes code"), ("writer", "")] {
        reg.create(
            NewProfile {
                name: name.into(),
                description: Some(desc.into()).filter(|d: &String| !d.is_empty()),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    }
    start_in(dir, routes, tune).await
}

async fn rest(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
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

async fn triage_task(srv: &Srv, title: &str, body: Option<&str>) -> String {
    srv.state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: title.into(),
            body: body.map(str::to_owned),
            triage: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .id
}

fn reply(v: Value) -> Vec<Scripted> {
    vec![text(&v.to_string())]
}

#[tokio::test]
async fn specify_tightens_a_triage_task_and_promotes_it() {
    let s = srv(
        vec![(
            "rough idea one",
            reply(json!({"title": "Add a dark mode", "body": "**Goal** dark mode\n**Approach**\n- a"})),
        )],
        |_| {},
    )
    .await;
    let id = triage_task(&s, "rough idea one", Some("make it dark")).await;
    let (st, r) = rest(
        &s,
        "POST",
        &format!("/tasks/{id}/specify"),
        Some(json!({"author": "conduit"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        (
            r["ok"].as_bool(),
            r["task_id"].as_str(),
            r["new_title"].as_str()
        ),
        (Some(true), Some(id.as_str()), Some("Add a dark mode")),
        "{r}"
    );
    let d = s.state.store.kanban_detail(&id).await.unwrap();
    assert_eq!(
        (d.task.status.as_str(), d.task.title.as_str()),
        ("ready", "Add a dark mode")
    );
    assert!(d.task.body.unwrap().starts_with("**Goal**"));
    assert_eq!(d.comments[0].author, "conduit");
    assert!(d.events.iter().any(|e| e.kind == "specified"));
    // the model saw the task, framed as data, with the orchestrator's model
    let req = &s.fake.requests_for("rough idea one")[0];
    assert_eq!(req["model"], "fake-model");
    assert!(req["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("data written by a user"));

    // it is not in triage any more
    let (_, r) = rest(&s, "POST", &format!("/tasks/{id}/specify"), Some(json!({}))).await;
    assert_eq!(r["ok"], false);
    assert!(
        r["reason"].as_str().unwrap().contains("not in triage"),
        "{r}"
    );
    let (_, r) = rest(&s, "POST", "/tasks/t_nope/specify", Some(json!({}))).await;
    assert_eq!(
        (r["ok"].as_bool(), r["reason"].as_str()),
        (Some(false), Some("unknown task id"))
    );
}

#[tokio::test]
async fn specify_tolerates_a_fenced_or_plain_reply_and_reports_failures_inline() {
    let s = srv(
        vec![
            (
                "fenced idea",
                vec![text(
                    "```json\n{\"title\": \"Fenced\", \"body\": \"b\"}\n```",
                )],
            ),
            ("plain idea", vec![text("Just do the thing, in steps.")]),
            ("empty idea", vec![Scripted::Empty]),
            (
                "broken idea",
                vec![
                    Scripted::Status(500),
                    Scripted::Status(500),
                    Scripted::Status(500),
                    Scripted::Status(500),
                ],
            ),
        ],
        |_| {},
    )
    .await;
    let post = |id: String| {
        let s = &s;
        async move {
            rest(s, "POST", &format!("/tasks/{id}/specify"), Some(json!({})))
                .await
                .1
        }
    };
    let fenced = triage_task(&s, "fenced idea", None).await;
    assert_eq!(post(fenced).await["new_title"], "Fenced");
    let plain = triage_task(&s, "plain idea", None).await;
    let r = post(plain.clone()).await;
    assert_eq!(
        (r["ok"].as_bool(), r["new_title"].is_null()),
        (Some(true), true)
    );
    let t = s.state.store.kanban_get_task(&plain).await.unwrap();
    assert_eq!(
        (t.title.as_str(), t.body.as_deref()),
        ("plain idea", Some("Just do the thing, in steps."))
    );
    let empty = triage_task(&s, "empty idea", None).await;
    let r = post(empty.clone()).await;
    assert_eq!(
        (r["ok"].as_bool(), r["reason"].as_str()),
        (Some(false), Some("LLM returned an empty response"))
    );
    assert_eq!(
        s.state.store.kanban_get_task(&empty).await.unwrap().status,
        "triage"
    );
    let broken = triage_task(&s, "broken idea", None).await;
    let r = post(broken).await;
    assert_eq!(r["ok"], false);
    let reason = r["reason"].as_str().unwrap();
    assert!(reason.starts_with("LLM error"), "{reason}");
    assert!(
        !reason.contains("fake error"),
        "the provider's body is never relayed: {reason}"
    );
}

#[tokio::test]
async fn decompose_fans_a_triage_task_out_into_a_routed_graph() {
    let s = srv(
        vec![(
            "Launch the product",
            reply(json!({
                "fanout": true, "rationale": "two streams then a review",
                "tasks": [
                    {"title": "Write the copy", "body": "copy spec", "assignee": "writer", "parents": []},
                    {"title": "Build the page", "body": "page spec", "assignee": "ghost-profile", "parents": []},
                    {"title": "Review both", "body": "review spec", "assignee": null, "parents": [0, 1, 7, 2]}
                ]
            })),
        )],
        |_| {},
    )
    .await;
    s.state
        .store
        .kanban_update_settings(Some("coder".into()), Some("writer".into()), None, None)
        .await
        .unwrap();
    let id = triage_task(&s, "Launch the product", Some("ship it")).await;
    let (_, r) = rest(
        &s,
        "POST",
        &format!("/tasks/{id}/decompose"),
        Some(json!({"author": "conduit"})),
    )
    .await;
    assert_eq!(
        (r["ok"].as_bool(), r["fanout"].as_bool()),
        (Some(true), Some(true)),
        "{r}"
    );
    let ids: Vec<String> = r["child_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids.len(), 3);
    let get = |i: usize| {
        let st = s.state.store.clone();
        let id = ids[i].clone();
        async move { st.kanban_get_task(&id).await.unwrap() }
    };
    let (a, b, c) = (get(0).await, get(1).await, get(2).await);
    assert_eq!(
        (a.assignee.as_deref(), a.status.as_str()),
        (Some("writer"), "ready")
    );
    // an unknown assignee goes to the default assignee: a child never ends up unassigned
    assert_eq!(
        (b.assignee.as_deref(), b.status.as_str()),
        (Some("writer"), "ready")
    );
    assert_eq!(
        (c.assignee.as_deref(), c.status.as_str(), c.parents),
        (Some("writer"), "todo", 2)
    );
    // the root waits for the whole graph and goes to the orchestrator
    let root = s.state.store.kanban_get_task(&id).await.unwrap();
    assert_eq!(
        (root.status.as_str(), root.assignee.as_deref(), root.parents),
        ("todo", Some("coder"), 3)
    );
    let d = s.state.store.kanban_detail(&id).await.unwrap();
    assert!(d.events.iter().any(|e| e.kind == "decomposed"));
    assert_eq!(d.comments[0].author, "conduit");
}

#[tokio::test]
async fn decompose_single_task_and_refusals() {
    let s = srv(
        vec![
            ("Tiny chore", reply(json!({"fanout": false, "title": "Do the tiny chore", "body": "spec", "assignee": "coder"}))),
            ("Cyclic chore", reply(json!({"fanout": true, "tasks": [
                {"title": "a", "parents": [1]}, {"title": "b", "parents": [0]}]}))),
            ("Garbled chore", vec![text("sorry, no")]),
            ("Empty chore", reply(json!({"fanout": true, "tasks": []}))),
        ],
        |_| {},
    )
    .await;
    let id = triage_task(&s, "Tiny chore", None).await;
    let (_, r) = rest(
        &s,
        "POST",
        &format!("/tasks/{id}/decompose"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (
            r["ok"].as_bool(),
            r["fanout"].as_bool(),
            r["new_title"].as_str()
        ),
        (Some(true), Some(false), Some("Do the tiny chore")),
        "{r}"
    );
    assert_eq!(r["child_ids"], json!([]));
    let t = s.state.store.kanban_get_task(&id).await.unwrap();
    assert_eq!(
        (t.status.as_str(), t.assignee.as_deref()),
        ("ready", Some("coder"))
    );

    for (title, want) in [
        ("Cyclic chore", "DB rejected graph"),
        ("Garbled chore", "malformed JSON"),
        ("Empty chore", "empty tasks list"),
    ] {
        let id = triage_task(&s, title, None).await;
        let (_, r) = rest(
            &s,
            "POST",
            &format!("/tasks/{id}/decompose"),
            Some(json!({})),
        )
        .await;
        assert_eq!(r["ok"], false, "{title}: {r}");
        assert!(r["reason"].as_str().unwrap().contains(want), "{title}: {r}");
        assert_eq!(
            s.state.store.kanban_get_task(&id).await.unwrap().status,
            "triage"
        );
        assert_eq!(
            s.state
                .store
                .kanban_list_tasks("default", false, None)
                .await
                .unwrap()
                .iter()
                .filter(|t| t.created_by.as_deref() == Some("decomposer"))
                .count(),
            0
        );
    }
}

#[tokio::test]
async fn describe_auto_writes_a_reviewable_description() {
    let s = srv(
        vec![
            (
                "Profile name: coder",
                reply(json!({"description": "Reads and edits code, runs tests."})),
            ),
            (
                "Profile name: writer",
                reply(json!({"description": "Drafts and edits prose."})),
            ),
        ],
        |_| {},
    )
    .await;
    // `coder` has a description written by a person: refused without `overwrite`
    let (st, r) = rest(&s, "POST", "/profiles/coder/describe-auto", Some(json!({}))).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r["ok"], false);
    assert!(
        r["reason"].as_str().unwrap().contains("user-authored"),
        "{r}"
    );
    // `writer` has none
    let (_, r) = rest(
        &s,
        "POST",
        "/profiles/writer/describe-auto",
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (r["ok"].as_bool(), r["description"].as_str()),
        (Some(true), Some("Drafts and edits prose.")),
        "{r}"
    );
    let (_, list) = rest(&s, "GET", "/profiles", None).await;
    let w = list["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "writer")
        .unwrap();
    assert_eq!(
        (w["description"].as_str(), w["description_auto"].as_bool()),
        (Some("Drafts and edits prose."), Some(true))
    );
    // an auto description is replaceable, and so is a user one with `overwrite`
    let (_, r) = rest(
        &s,
        "POST",
        "/profiles/coder/describe-auto",
        Some(json!({"overwrite": true})),
    )
    .await;
    assert_eq!(r["ok"], true, "{r}");
    let (_, r) = rest(&s, "POST", "/profiles/ghost/describe-auto", Some(json!({}))).await;
    assert_eq!(
        (r["ok"].as_bool(), r["reason"].as_str()),
        (Some(false), Some("profile not found"))
    );
}

#[tokio::test]
async fn estimate_reads_the_models_json_and_reports_problems_inline() {
    let s = srv(
        vec![
            (
                "Title: Refactor the parser",
                (0..2).map(|_| text(&json!({"est_tokens": "120000", "complexity": "m", "rationale": "multi-file"}).to_string())).collect(),
            ),
            ("Title: Odd one", reply(json!({"est_tokens": 5, "complexity": "XXL"}))),
            ("Title: Unreadable", vec![text("no idea")]),
        ],
        |_| {},
    )
    .await;
    let (_, r) = rest(
        &s,
        "POST",
        "/estimate",
        Some(json!({"title": "Refactor the parser", "body": "b"})),
    )
    .await;
    assert_eq!(
        (
            r["ok"].as_bool(),
            r["est_tokens"].as_i64(),
            r["complexity"].as_str(),
            r["rationale"].as_str(),
            r["model"].as_str()
        ),
        (
            Some(true),
            Some(120_000),
            Some("M"),
            Some("multi-file"),
            Some("fake-model")
        ),
        "{r}"
    );
    let (_, r) = rest(&s, "POST", "/estimate", Some(json!({"title": "Odd one"}))).await;
    assert_eq!(
        (
            r["ok"].as_bool(),
            r["complexity"].is_null(),
            r["rationale"].is_null()
        ),
        (Some(true), true, true)
    );
    let (_, r) = rest(
        &s,
        "POST",
        "/estimate",
        Some(json!({"title": "Unreadable"})),
    )
    .await;
    assert_eq!(
        (r["ok"].as_bool(), r["reason"].as_str()),
        (
            Some(false),
            Some("could not parse an estimate from the model")
        )
    );
    let (_, r) = rest(&s, "POST", "/estimate", Some(json!({"title": "  "}))).await;
    assert_eq!(r["ok"], false);
    // for a task
    let t = s
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "Refactor the parser".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let (_, r) = rest(&s, "POST", &format!("/tasks/{}/estimate", t.id), None).await;
    assert_eq!(r["est_tokens"], 120_000);
    let (st, _) = rest(&s, "POST", "/tasks/t_nope/estimate", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_loop_decomposes_triage_tasks_when_auto_decompose_is_on() {
    let s = srv(
        vec![
            (
                "Plan the launch",
                reply(json!({"fanout": true, "tasks": [
                {"title": "Draft copy", "body": "copy", "assignee": "writer"},
                {"title": "Check links", "body": "links", "assignee": "coder", "parents": [0]}]})),
            ),
            // the second child quotes the first one's result: its route goes first
            ("Check links", vec![text("links checked")]),
            ("Draft copy", vec![text("copy drafted")]),
        ],
        |_| {},
    )
    .await;
    tokio::spawn(s.state.kanban.clone().run());
    eventually("active", || s.state.kanban.active()).await;
    let id = triage_task(&s, "Plan the launch", None).await;
    s.state.kanban.nudge();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let d = s.state.store.kanban_detail(&id).await.unwrap();
        if d.events.iter().any(|e| e.kind == "decomposed") {
            assert_eq!(d.children.len(), 0);
            assert_eq!(d.parents.len(), 2);
            assert_eq!(d.comments[0].author, "auto-decomposer");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not decomposed: {:?}",
            d.task
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    // the children are worked by the loop, then the root wakes up
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let root = s.state.store.kanban_get_task(&id).await.unwrap();
        if root.status == "ready" || root.status == "running" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "root never woke: {root:?}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test]
async fn auto_decompose_off_leaves_triage_alone() {
    let s = srv(
        vec![(
            "Leave me",
            reply(json!({"fanout": false, "title": "x", "body": "y"})),
        )],
        |_| {},
    )
    .await;
    let (st, _) = rest(
        &s,
        "PUT",
        "/orchestration",
        Some(json!({"auto_decompose": false})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    tokio::spawn(s.state.kanban.clone().run());
    eventually("active", || s.state.kanban.active()).await;
    let id = triage_task(&s, "Leave me", None).await;
    s.state.kanban.nudge();
    let before = s.state.kanban.ticks();
    eventually("a tick passed", || s.state.kanban.ticks() > before).await;
    assert_eq!(
        s.state.store.kanban_get_task(&id).await.unwrap().status,
        "triage"
    );
    assert!(s.fake.requests_for("Leave me").is_empty());
}
