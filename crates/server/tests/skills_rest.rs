//! `/api/skills*` and the `skills.reload` method, compared with the recordings of the Python
//! server (`tests/contract/recorded/skills.jsonl`, line numbers in the comments).
#![cfg(unix)]

mod support;

use std::path::Path;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_store::{ExtKind, Store};
use neo_testkit::assert_same_shape;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn recorded(line: usize) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/skills.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(text.lines().nth(line - 1).unwrap()).unwrap();
    v.get("http")
        .map(|h| h["response"].clone())
        .unwrap_or_else(|| v["frame"]["result"].clone())
}

fn write_skill(home: &Path, rel: &str, name: &str, desc: &str) {
    let d = home.join("skills").join(rel);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {desc}\n---\n# {name}\nbody\n"),
    )
    .unwrap();
}

fn prepared() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write_skill(dir.path(), "demo", "demo", "A demo skill.");
    write_skill(dir.path(), "research/notes", "notes", "Take notes.");
    dir
}

struct Api {
    srv: Srv,
    token: String,
}

async fn api(dir: tempfile::TempDir) -> Api {
    let srv = start_in(dir, vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    Api { srv, token }
}

impl Api {
    fn home(&self) -> &Path {
        self.srv._dir.path()
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.raw(method, uri, body, Some(&self.token)).await
    }

    async fn raw(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> (StatusCode, Value) {
        let (s, bytes) = self.bytes(method, uri, body, token).await;
        let v = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (s, v)
    }

    async fn bytes(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> (StatusCode, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = neo_server::router(self.srv.state.clone())
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, bytes.to_vec())
    }
}

#[tokio::test]
async fn every_route_requires_a_bearer() {
    let a = api(prepared()).await;
    for (m, uri) in [
        ("GET", "/api/skills"),
        ("POST", "/api/skills"),
        ("PUT", "/api/skills/toggle"),
        ("PUT", "/api/skills/lock"),
        ("GET", "/api/skills/content?name=demo"),
        ("GET", "/api/skills/hub/official"),
        ("GET", "/api/skills/hub/sources"),
        ("POST", "/api/skills/hub/install"),
    ] {
        let (s, _) = a.raw(m, uri, Some(json!({})), None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
        let (s, _) = a.raw(m, uri, Some(json!({})), Some("nope")).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
    }
}

#[tokio::test]
async fn the_list_matches_the_recording_and_toggle_persists() {
    let a = api(prepared()).await;
    // 1: bare array, one row per skill of the catalogue, category then name.
    let (s, list) = a.send("GET", "/api/skills?profile=default", None).await;
    assert_eq!(s, StatusCode::OK);
    let rows = list.as_array().expect("bare array");
    assert_eq!(rows.len(), 2);
    let rec = recorded(1);
    assert_same_shape(&rows[0], &rec[1], &[]); // no category (null)
    assert_same_shape(&rows[1], &rec[0], &[]); // a category (string)
    assert_eq!(rows[0]["name"], "demo");
    assert_eq!(rows[1]["name"], "notes");
    assert_eq!(rows[1]["category"], "research");
    assert_eq!(rows[0]["enabled"], true);
    assert_eq!(rows[0]["usage"], 0);
    assert_eq!(rows[0]["locked"], true);
    assert_eq!(rows[0]["provenance"], "agent");

    // 3: toggle.
    let (s, v) = a
        .send(
            "PUT",
            "/api/skills/toggle",
            Some(json!({"name": "demo", "enabled": false, "profile": "default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_same_shape(&v, &recorded(3), &[]);
    assert_eq!(v, json!({"ok": true, "name": "demo", "enabled": false}));
    // The toggle named a profile (`default`): it is that profile's state, not every profile's.
    let (_, list) = a.send("GET", "/api/skills?profile=default", None).await;
    assert_eq!(list[0]["enabled"], false);
    assert_eq!(list[1]["enabled"], true);
    let (_, global) = a.send("GET", "/api/skills", None).await;
    assert_eq!(global[0]["enabled"], true, "the global view is untouched");

    // Stored in SQLite, scoped to the profile: a fresh `Store` on the same file sees it.
    let again = Store::open(&a.home().join("neo.db")).unwrap();
    let over = again
        .extension_overrides_scoped(ExtKind::Skill)
        .await
        .unwrap();
    assert_eq!(
        over.get(&("default".to_string(), "demo".to_string())),
        Some(&false)
    );
    assert!(again
        .extension_overrides(ExtKind::Skill)
        .await
        .unwrap()
        .is_empty());

    // 5: back on.
    let (_, v) = a
        .send(
            "PUT",
            "/api/skills/toggle",
            Some(json!({"name": "demo", "enabled": true, "profile": "default"})),
        )
        .await;
    assert_eq!(v["enabled"], true);
    let (_, list) = a.send("GET", "/api/skills?profile=default", None).await;
    assert_eq!(list[0]["enabled"], true);
}

#[tokio::test]
async fn toggle_of_an_unknown_name_is_ok_and_stores_nothing() {
    let a = api(prepared()).await;
    // 6: accepted, same body.
    let (s, v) = a
        .send(
            "PUT",
            "/api/skills/toggle",
            Some(json!({"name": "no-such-skill", "enabled": false})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!({"ok": true, "name": "no-such-skill", "enabled": false})
    );
    for hostile in ["../../etc/passwd", &"x".repeat(5000), "a\nb"] {
        let (s, v) = a
            .send(
                "PUT",
                "/api/skills/toggle",
                Some(json!({"name": hostile, "enabled": false})),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["ok"], true);
    }
    let over = a
        .srv
        .state
        .store
        .extension_overrides(ExtKind::Skill)
        .await
        .unwrap();
    assert!(over.is_empty(), "{over:?}");
}

#[tokio::test]
async fn toggle_validates_its_body_like_the_recording() {
    let a = api(prepared()).await;
    // 8-9: 422 with the field's location.
    let (s, v) = a
        .send("PUT", "/api/skills/toggle", Some(json!({"enabled": true})))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_same_shape(&v, &recorded(8), &["input"]);
    assert_eq!(v["detail"][0]["loc"], json!(["body", "name"]));
    let (s, v) = a
        .send("PUT", "/api/skills/toggle", Some(json!({"name": "demo"})))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["detail"][0]["loc"], json!(["body", "enabled"]));
    let (s, _) = a
        .send(
            "PUT",
            "/api/skills/toggle",
            Some(json!({"name": 3, "enabled": "yes"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // An unknown profile is refused like on the other routes.
    let (s, _) = a
        .send(
            "PUT",
            "/api/skills/toggle?profile=other",
            Some(json!({"name": "demo", "enabled": true})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // A body over 64 KiB is refused.
    let big = json!({"name": "x".repeat(70_000), "enabled": true});
    let (s, _) = a.send("PUT", "/api/skills/toggle", Some(big)).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn content_serves_skill_md_with_a_relative_path() {
    let a = api(prepared()).await;
    let (s, v) = a
        .send("GET", "/api/skills/content?name=demo&profile=default", None)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_same_shape(&v, &recorded(11), &[]);
    assert_eq!(v["name"], "demo");
    assert_eq!(v["path"], "skills/demo/SKILL.md");
    assert!(v["content"].as_str().unwrap().contains("# demo"));
    let (_, v) = a.send("GET", "/api/skills/content?name=notes", None).await;
    assert_eq!(v["path"], "skills/research/notes/SKILL.md");

    // A disabled skill stays readable by the app.
    a.send(
        "PUT",
        "/api/skills/toggle",
        Some(json!({"name": "demo", "enabled": false})),
    )
    .await;
    let (s, _) = a.send("GET", "/api/skills/content?name=demo", None).await;
    assert_eq!(s, StatusCode::OK);

    // 13: unknown -> 404 with the recorded detail; 14: missing name -> 422.
    let (s, v) = a
        .send("GET", "/api/skills/content?name=no-such-skill", None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(v, recorded(13));
    let (s, v) = a.send("GET", "/api/skills/content", None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_same_shape(&v, &recorded(14), &[]);
}

#[tokio::test]
async fn content_refuses_hostile_names() {
    let dir = prepared();
    std::fs::write(dir.path().join("secret.md"), "top secret").unwrap();
    std::fs::create_dir_all(dir.path().join("skills/x")).unwrap();
    let a = api(dir).await;
    for name in [
        "../x",
        "..%2Fsecret.md",
        "../../secret",
        "demo/../demo",
        "demo/SKILL.md",
        "%2e%2e",
        "..",
        ".",
        "demo%00",
        "research/notes",
        "",
        "/etc/passwd",
    ] {
        let (s, v) = a
            .send("GET", &format!("/api/skills/content?name={name}"), None)
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{name}: {v}");
        let text = v.to_string();
        assert!(
            !text.contains("top secret") && !text.contains("passwd"),
            "{text}"
        );
    }
    let (s, _) = a
        .send(
            "GET",
            &format!("/api/skills/content?name={}", "a".repeat(4000)),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn hub_and_write_routes_answer_like_a_host_managed_catalogue() {
    let a = api(prepared()).await;
    // `official` is empty, the other hub routes are absent (empty 404 body).
    let (s, v) = a.send("GET", "/api/skills/hub/official", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"skills": []}));
    for (m, uri) in [
        ("GET", "/api/skills/hub/sources"),
        ("GET", "/api/skills/hub/nope/deeper"),
        ("POST", "/api/skills/hub/install"),
        ("POST", "/api/skills/hub/official"),
    ] {
        let (s, bytes) = a.bytes(m, uri, Some(json!({})), Some(&a.token)).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{m} {uri}");
        assert!(bytes.is_empty(), "{m} {uri}");
    }
    // Skills are installed on the host.
    for (m, uri) in [("POST", "/api/skills"), ("PUT", "/api/skills/lock")] {
        let (s, v) = a.send(m, uri, Some(json!({"name": "demo"}))).await;
        assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED, "{m} {uri}");
        assert_eq!(
            v,
            json!({"detail": "skills are installed on the host (<home>/skills)"})
        );
    }
}

#[tokio::test]
async fn no_route_writes_the_configuration_file() {
    let dir = prepared();
    let cfg = dir.path().join("config.yaml");
    std::fs::write(&cfg, "skills:\n  disabled: []\n").unwrap();
    let before = std::fs::read(&cfg).unwrap();
    let a = api(dir).await;
    for (m, uri, body) in [
        (
            "PUT",
            "/api/skills/toggle",
            Some(json!({"name": "demo", "enabled": false})),
        ),
        ("POST", "/api/skills", Some(json!({}))),
        ("PUT", "/api/skills/lock", Some(json!({}))),
        ("GET", "/api/skills", None),
    ] {
        a.send(m, uri, body).await;
    }
    assert_eq!(std::fs::read(&cfg).unwrap(), before);
}

#[tokio::test]
async fn skills_reload_is_a_real_delta_and_leaves_open_sessions_alone() {
    let a = api(prepared()).await;
    let mut c = connect(&a.srv).await;
    let (_, sid) = create(&mut c).await;
    let before = a
        .srv
        .state
        .store
        .get_session(&neo_store::SessionId(sid.clone()))
        .await
        .unwrap();

    // Nothing changed: nothing added, `commands` is the total.
    let r = call(&mut c, 1, "skills.reload", json!({"session_id": sid})).await;
    let res = &r["result"];
    assert_same_shape(&res["result"], &recorded(43)["result"], &[]);
    assert_eq!(res["result"]["added"], json!([]));
    assert_eq!(res["result"]["removed"], json!([]));
    assert_eq!(res["result"]["unchanged"], json!(["demo", "notes"]));
    assert_eq!(res["result"]["total"], 2);
    assert_eq!(res["result"]["commands"], 2);
    let out = res["output"].as_str().unwrap();
    assert!(out.starts_with("Reloading skills...\nNo new skills detected.\n2 skill(s) available"));
    assert!(out.ends_with("Changes apply to new sessions."), "{out}");

    // A skill appears on disk.
    write_skill(
        a.home(),
        "added-later",
        "added-later",
        "Added while running.",
    );
    let r = call(&mut c, 2, "skills.reload", json!({})).await;
    let res = &r["result"];
    assert_eq!(
        res["result"]["added"],
        json!([{"name": "added-later", "description": "Added while running."}])
    );
    assert_eq!(res["result"]["unchanged"], json!(["demo", "notes"]));
    assert_eq!(res["result"]["total"], 3);
    assert!(res["output"]
        .as_str()
        .unwrap()
        .contains("Added skills:\n  - added-later\n3 skill(s) available"));
    let (_, list) = a.send("GET", "/api/skills", None).await;
    assert_eq!(list.as_array().unwrap().len(), 3);

    // The session already open keeps its prompt; the next one has the skill.
    let after = a
        .srv
        .state
        .store
        .get_session(&neo_store::SessionId(sid))
        .await
        .unwrap();
    assert_eq!(after.system_prompt, before.system_prompt);
    let (_, next) = create(&mut c).await;
    let next = a
        .srv
        .state
        .store
        .get_session(&neo_store::SessionId(next))
        .await
        .unwrap();
    assert!(next.system_prompt.contains("added-later"));

    // Removal.
    std::fs::remove_dir_all(a.home().join("skills/added-later")).unwrap();
    let r = call(&mut c, 3, "skills.reload", json!({})).await;
    let res = &r["result"];
    assert_eq!(
        res["result"]["removed"],
        json!([{"name": "added-later", "description": "Added while running."}])
    );
    assert!(res["output"]
        .as_str()
        .unwrap()
        .contains("Removed skills:\n  - added-later\n2 skill(s) available"));

    // Bad parameters.
    let r = call(&mut c, 4, "skills.reload", json!({"session_id": 3})).await;
    assert!(r.get("error").is_some(), "{r}");
    let r = call(&mut c, 5, "skills.reload", json!({"profile": "other"})).await;
    assert!(r.get("error").is_some(), "{r}");
}

#[tokio::test]
async fn delete_removes_a_skill_after_a_backup_and_refuses_unknown_or_hostile_names() {
    let a = api(prepared()).await;
    let (st, v) = a
        .send("POST", "/api/skills/delete", Some(json!({"name": "notes"})))
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(!a.home().join("skills/research/notes").exists());
    // the empty category goes too, and a backup of the skill is kept
    assert!(!a.home().join("skills/research").exists());
    assert!(a.home().join("skills/.backups/notes").is_dir());
    // the other skill is untouched and the catalogue no longer lists the deleted one
    let (_, list) = a.send("GET", "/api/skills", None).await;
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    assert_eq!(names, vec!["demo"]);
    for bad in ["notes", "../demo", "nope"] {
        let (st, _) = a
            .send("POST", "/api/skills/delete", Some(json!({"name": bad})))
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert!(a.home().join("skills/demo/SKILL.md").exists());
}
