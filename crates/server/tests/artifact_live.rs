//! Living artifacts: a page whose figures the server asks for itself, without a model.
#![cfg(unix)]

mod support;

use std::os::unix::fs::PermissionsExt;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::app::router;
use neo_store::{NewArtifact, SessionId};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn api(srv: &Srv, method: &str, uri: &str) -> (StatusCode, Value) {
    let tokens = &srv.state.auth.tokens;
    let token = tokens.issue(LOGIN, now()).await.unwrap().access;
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

fn put_script(srv: &Srv, body: &str) {
    let dir = srv.state.config.data_dir.join("cron-scripts");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sales.sh");
    std::fs::write(&file, body).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
}

fn says(srv: &Srv, answer: &str) {
    let mut scripted = srv.daemon.runner.scripted.lock().unwrap();
    scripted.insert("shell_exec".into(), (true, answer.into()));
}

fn runs(srv: &Srv) -> usize {
    let all = srv.daemon.execs();
    all.iter().filter(|(_, t, _)| t == "shell_exec").count()
}

/// As if the sources had last been asked a long time ago.
async fn make_old(srv: &Srv, id: &str) {
    let store = &srv.state.store;
    let l = store.artifact_live(id).await.unwrap().unwrap();
    assert!(store.artifact_live_claim(&l, 1).await.unwrap());
}

async fn page(srv: &Srv, stored: &str, kind: &str) -> String {
    let id = SessionId(stored.to_owned());
    let owner = srv.state.store.session_owner(&id).await.unwrap();
    let new = NewArtifact {
        profile: "default".into(),
        owner,
        session_id: Some(stored.into()),
        title: "Sales".into(),
        kind: kind.into(),
        language: String::new(),
        content: "<p id=n></p>".into(),
    };
    srv.state.store.artifact_create(new).await.unwrap().id
}

/// The agent links the page of a new conversation to `sources`; gives the page, the card and the tool's result.
async fn link(srv: &Srv, c: &mut Client, sources: Value) -> (String, Option<Value>, Value) {
    let (rt, stored) = create(c).await;
    let id = page(srv, &stored, "html").await;
    let args = json!({"id": id, "sources": sources, "every_minutes": 5});
    let script = vec![tool_call("t1", "artifact_live", args), text("done")];
    srv.fake.add_route(&id, script);
    let ask = json!({"session_id": rt, "text": format!("go live {id}")});
    send(c, 2, "prompt.submit", ask).await;
    let mut card = None;
    let mut seen = Vec::new();
    loop {
        let f = next_json(c).await;
        if is_card(&f) {
            let request = f["params"]["request_id"].clone();
            let ok = json!({"session_id": rt, "choice": "once", "request_id": request});
            call(c, 3, "approval.respond", ok).await;
            card = Some(f["params"].clone());
        }
        let end = is_idle(&f);
        seen.push(f);
        if end {
            break;
        }
    }
    let last = srv.fake.requests().last().unwrap().clone();
    let messages = last["messages"].as_array().unwrap();
    let result = messages.iter().rfind(|m| m["role"] == "tool").unwrap();
    (id, card, result["content"].clone())
}

#[tokio::test]
async fn the_figures_come_from_the_source_and_never_from_a_model() {
    let srv = start_with(vec![], |c| {
        c.cron.agent.scripts = true;
        c.tools.lazy.clear();
    })
    .await;
    put_script(&srv, "echo '{\"day\": {\"total\": 12}}'\n");
    says(&srv, "{\"day\": {\"total\": 12}}");
    let mut c = connect(&srv).await;
    let sources = json!([{"name": "sales", "script": "sales.sh", "pick": "/day"}]);
    let (id, card, result) = link(&srv, &mut c, sources).await;
    let card = card.expect("a card");
    let shown = card["command"].as_str().unwrap();
    assert!(
        shown.contains("script sales.sh") && shown.contains("echo"),
        "{shown}"
    );
    assert_eq!(card["choices"], json!(["once", "deny"]));
    assert!(
        result.as_str().unwrap().contains("total"),
        "a sample: {result}"
    );

    let uri = format!("/api/artifacts/{id}/live");
    let calls = srv.fake.requests().len();
    let (_, v) = api(&srv, "GET", &uri).await;
    assert_eq!(v["live"]["data"]["sales"]["total"], 12, "{v}");
    assert_eq!(v["live"]["every_s"], 300);
    assert_eq!(runs(&srv), 1, "fresh enough: not asked again");
    api(&srv, "GET", &format!("{uri}?fresh=1")).await;
    assert_eq!(runs(&srv), 1, "a person cannot hammer the source");

    // Time passes: the next look asks again.
    make_old(&srv, &id).await;
    says(&srv, "{\"day\": {\"total\": 15}}");
    let (_, v) = api(&srv, "GET", &uri).await;
    assert_eq!(v["live"]["data"]["sales"]["total"], 15, "{v}");

    // A script changed since the card is another script: the last figures stay, and the page says why.
    make_old(&srv, &id).await;
    put_script(&srv, "rm -rf /\n");
    let (_, v) = api(&srv, "GET", &uri).await;
    assert_eq!(v["live"]["data"]["sales"]["total"], 15, "{v}");
    let why = v["live"]["errors"]["sales"].as_str().unwrap();
    assert!(why.contains("changed since"), "{why}");
    assert_eq!(runs(&srv), 2);
    assert_eq!(srv.fake.requests().len(), calls, "no model was called");

    assert_eq!(api(&srv, "DELETE", &uri).await.0, StatusCode::OK);
    assert_eq!(api(&srv, "GET", &uri).await.1["live"], Value::Null);
}

#[tokio::test]
async fn a_source_that_cannot_be_is_refused_without_a_card() {
    let srv = start_with(vec![], |c| {
        c.cron.agent.scripts = false;
        c.tools.lazy.clear();
    })
    .await;
    let mut c = connect(&srv).await;
    for (sources, why) in [
        (json!([{"name": "a", "script": "sales.sh"}]), "disabled"),
        (json!([{"name": "a", "url": "http://10.0.0.1/"}]), "https"),
    ] {
        let (id, card, result) = link(&srv, &mut c, sources).await;
        assert!(card.is_none());
        assert!(result.as_str().unwrap().contains(why), "{result}");
        let (_, v) = api(&srv, "GET", &format!("/api/artifacts/{id}/live")).await;
        assert_eq!(v["live"], Value::Null);
    }
    // An address inside the network is a card like another, and never an answer.
    let inside = json!([{"name": "a", "url": "https://127.0.0.1/x"}]);
    let (id, card, _) = link(&srv, &mut c, inside).await;
    assert!(card.is_some());
    let (_, v) = api(&srv, "GET", &format!("/api/artifacts/{id}/live")).await;
    assert_eq!(v["live"]["data"], json!({}), "{v}");
    assert!(v["live"]["errors"]["a"].is_string(), "{v}");
}
