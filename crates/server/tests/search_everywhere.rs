//! One search over conversations, artifacts, tasks, memories and documents (`GET /api/search`), and the copies kept to
//! read without a network (`GET /api/offline`).
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request};
use base64::Engine;
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::deployment_config::DeploymentMode;
use neo_store::{NewArtifact, NewKanbanTask, NewMessage, Role, SessionId};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const BOB: &str = "bob@example.com";
const KEY: &str = "sk-proj-Zx81mQpLr7Tn42VbYc9KdWe5HsJu3AfG";

async fn get(srv: &Srv, login: Option<&str>, uri: &str) -> (u16, Value) {
    let mut req = Request::builder().uri(uri);
    if let Some(login) = login {
        let t = srv.state.auth.tokens.issue(login, now()).await.unwrap();
        req = req.header(header::AUTHORIZATION, format!("Bearer {}", t.access));
    }
    let req = req.body(Body::empty()).unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn say(srv: &Srv, id: &str, role: Role, text: &str) {
    let msg = NewMessage {
        role,
        content: text.into(),
        tool_calls_json: None,
        tool_call_id: (role == Role::Tool).then(|| "c1".to_owned()),
        display_kind: None,
        interrupted: false,
    };
    let id = SessionId(id.to_owned());
    srv.state.store.append_message(&id, msg).await.unwrap();
}

async fn artifact(srv: &Srv, owner: &str, title: &str, kind: &str, content: &str) {
    let new = NewArtifact {
        profile: "default".into(),
        owner: Some(owner.into()),
        session_id: None,
        title: title.into(),
        kind: kind.into(),
        language: String::new(),
        content: content.into(),
    };
    srv.state.store.artifact_create(new).await.unwrap();
}

fn titles(v: &Value) -> Vec<&str> {
    let rows = v.as_array().unwrap().iter();
    rows.map(|r| r["title"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn one_search_finds_every_kind_and_marks_the_words() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    say(&srv, &id, Role::User, "Quel préavis pour le bail de Lyon ?").await;
    artifact(&srv, LOGIN, "Lettre", "markdown", "Le PREAVIS du bail").await;
    artifact(&srv, LOGIN, "Bail et préavis", "text", "rien de plus").await;
    artifact(&srv, LOGIN, "Autre", "text", "un bail, sans la suite").await;
    let task = |title: &str, body: &str| NewKanbanTask {
        board: "default".into(),
        title: title.into(),
        body: Some(body.into()),
        ..Default::default()
    };
    let store = &srv.state.store;
    let kept = store.kanban_create_task(task("Résilier", "Préavis du BAIL : trois mois"));
    let kept = kept.await.unwrap();
    let gone = store.kanban_create_task(task("Préavis du bail", "")).await;
    let gone = gone.unwrap().id;
    let archived = vec![gone];
    let r = store.kanban_bulk_status(&archived, "archived", Default::default());
    r.await.unwrap();

    let (st, v) = get(&srv, Some(LOGIN), "/api/search?q=pr%C3%A9avis%20bail").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["conversations"][0]["id"], id.as_str());
    let seen = v["conversations"][0]["snippet"].as_str().unwrap();
    assert!(seen.contains(">>>préavis<<<") && seen.contains(">>>bail<<<"));
    assert_eq!(titles(&v["artifacts"]), ["Bail et préavis"], "{v}");
    assert_eq!(
        v["artifacts"][0]["snippet"], "",
        "only its title holds them"
    );
    assert_eq!(titles(&v["tasks"]), ["Résilier"], "{v}");
    assert_eq!(v["tasks"][0]["id"], kept.id.as_str());
    let age = now() - v["tasks"][0]["at"].as_i64().unwrap();
    assert!((0..60).contains(&age), "seconds, like the other kinds: {v}");
    let age = now() as f64 - v["artifacts"][0]["at"].as_f64().unwrap();
    assert!((-1.0..60.0).contains(&age), "{v}");
    assert_eq!(
        v["tasks"][0]["snippet"],
        ">>>Préavis<<< du >>>BAIL<<< : trois mois"
    );

    let (_, v) = get(&srv, Some(LOGIN), "/api/search?q=bail%20NOT%20pr%C3%A9avis").await;
    let mut both = titles(&v["artifacts"]);
    both.sort_unstable();
    assert_eq!(both, ["Autre", "Lettre"]);
    let (_, v) = get(&srv, Some(LOGIN), "/api/search?q=%25").await;
    assert_eq!(v["artifacts"], json!([]), "a wildcard is a character");

    for bad in ["", "?q=", "?q=x&limit=0", "?q=x&profile=../x"] {
        let (st, _) = get(&srv, Some(LOGIN), &format!("/api/search{bad}")).await;
        assert!((400..500).contains(&st), "{bad}: {st}");
    }
    assert_eq!(get(&srv, None, "/api/search?q=bail").await.0, 401);
    assert_eq!(get(&srv, None, "/api/search/documents?q=bail").await.0, 401);
}

#[tokio::test]
async fn what_the_agent_remembers_is_found_too() {
    let srv = start(vec![]).await;
    let t = srv.state.auth.tokens.issue(LOGIN, now()).await.unwrap();
    let text = "Aime le thé\n§\nSon bail finit en mars";
    let text = base64::engine::general_purpose::STANDARD.encode(text);
    let body = json!({
        "path": "profiles/default/memories/USER.md",
        "overwrite": true,
        "data_url": format!("data:text/plain;base64,{text}"),
    });
    let req = Request::builder()
        .method("POST")
        .uri("/api/files/upload")
        .header(header::AUTHORIZATION, format!("Bearer {}", t.access))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let (_, v) = get(&srv, Some(LOGIN), "/api/search?q=bail").await;
    assert_eq!(
        v["memories"],
        json!([{"file": "USER.md", "profile": "default", "snippet": "Son >>>bail<<< finit en mars"}])
    );
}

#[tokio::test]
async fn the_documents_of_the_projects_answer_with_their_page() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let made = json!({"profile": "default", "name": "bail"});
    call(&mut c, 101, "workspaces.shared.create", made).await;
    for (n, (name, workspace)) in [("Bail", json!("bail")), ("Vide", Value::Null)]
        .into_iter()
        .enumerate()
    {
        let asked = json!({"name": name, "folders": [], "workspace": workspace});
        call(&mut c, 102 + n as i64, "projects.create", asked).await;
    }
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "search_files".into(),
        (
            true,
            "[1 passage found in 1 document; cite]\n\n1. [bail.pdf, p. 3](documents/bail.pdf#page=3) (read_file line 9)\nLe préavis est de trois mois.\n"
                .into(),
        ),
    );
    let (st, v) = get(&srv, Some(LOGIN), "/api/search/documents?q=pr%C3%A9avis").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["late"], 0);
    let found = v["documents"].as_array().unwrap();
    assert_eq!(
        found.len(),
        1,
        "the project without files is not asked: {v}"
    );
    assert_eq!(found[0]["project"], "Bail");
    assert_eq!(found[0]["path"], "documents/bail.pdf");
    assert_eq!(found[0]["page"], 3);
    assert_eq!(found[0]["snippet"], "Le >>>préavis<<< est de trois mois.");
}

async fn enterprise() -> Srv {
    start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
    })
    .await
}

#[tokio::test]
async fn isolation_holds_in_the_search_and_in_the_copies() {
    let srv = enterprise().await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    say(&srv, &id, Role::User, "le salaire de Claire").await;
    artifact(&srv, LOGIN, "Salaire", "text", "42").await;
    let (_, v) = get(&srv, Some(LOGIN), "/api/search?q=salaire").await;
    assert_eq!(v["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(v["artifacts"].as_array().unwrap().len(), 1);
    let (st, v) = get(&srv, Some(BOB), "/api/search?q=salaire").await;
    assert_eq!(st, 200);
    assert_eq!(v["conversations"], json!([]));
    assert_eq!(v["artifacts"], json!([]));
    let (st, v) = get(&srv, Some(BOB), "/api/offline").await;
    assert_eq!(st, 200);
    assert_eq!(v, json!({"conversations": [], "copies": []}));
}

#[tokio::test]
async fn a_device_gets_only_the_copies_it_does_not_have() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    say(&srv, &id, Role::User, &format!("Use {KEY} please")).await;
    say(&srv, &id, Role::Tool, "content of /etc/hosts").await;
    say(&srv, &id, Role::Assistant, "**Done.**").await;
    let (st, v) = get(&srv, Some(LOGIN), "/api/offline").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["conversations"][0]["id"], id.as_str());
    let said = v["copies"][0]["messages"].as_array().unwrap();
    assert_eq!(said.len(), 2, "neither the tools nor their results");
    assert!(!v.to_string().contains(KEY), "secrets are masked: {v}");

    let at = v["conversations"][0]["at"].as_i64().unwrap();
    let have = format!("/api/offline?have=gone:1,{id}:{at}");
    let (_, same) = get(&srv, Some(LOGIN), &have).await;
    assert_eq!(same["conversations"], v["conversations"]);
    assert_eq!(same["copies"], json!([]));
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    say(&srv, &id, Role::User, "and then?").await;
    let (_, newer) = get(&srv, Some(LOGIN), &have).await;
    assert_eq!(newer["copies"][0]["messages"].as_array().unwrap().len(), 3);

    // A very long conversation keeps its end.
    for n in 0..3 {
        say(
            &srv,
            &id,
            Role::Assistant,
            &format!("{n}{}", "x".repeat(250_000)),
        )
        .await;
    }
    let (_, long) = get(&srv, Some(LOGIN), "/api/offline").await;
    let copy = &long["copies"][0];
    assert_eq!(copy["cut"], true);
    let kept = copy["messages"].as_array().unwrap();
    assert_eq!(kept.len(), 2);
    assert!(kept[1]["text"].as_str().unwrap().starts_with('2'));
    assert_eq!(get(&srv, None, "/api/offline").await.0, 401);
}
