//! Docteur : contrôles du serveur vivant et correctifs d'un clic (liste fermée).

mod support;

use axum::body::Body;
use axum::http::{header, Request};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{ModelEntry, ProviderEntry};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn api(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string())),
        None => b.body(Body::empty()),
    }
    .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_doctor_lists_checks_and_fixes_a_missing_skills_folder() {
    let srv = start(vec![]).await;
    let home = srv._dir.path().to_path_buf();
    let _ = std::fs::remove_dir_all(home.join("skills"));
    let (st, r) = api(&srv, "GET", "/api/doctor", None).await;
    assert_eq!(st, 200, "{r}");
    let checks = r["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|c| c["id"] == "database" && c["level"] == "ok"),
        "{r}"
    );
    let skills = checks.iter().find(|c| c["id"] == "skills").unwrap();
    assert_eq!(skills["fix"][0], "create_skills_dir", "{r}");
    let (st, r) = api(
        &srv,
        "POST",
        "/api/doctor/fix",
        Some(json!({"fix": "create_skills_dir"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert!(home.join("skills").is_dir());
    let (st, _) = api(
        &srv,
        "POST",
        "/api/doctor/fix",
        Some(json!({"fix": "rm -rf /"})),
    )
    .await;
    assert_eq!(st, 400, "only the closed list of fixes runs");
}

#[tokio::test]
async fn starter_projects_are_created_once_and_system_points_at_the_home() {
    let srv = start(vec![]).await;
    let (st, r) = api(&srv, "GET", "/api/projects/starters", None).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["starters"].as_array().unwrap().len(), 4);
    assert!(r["starters"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["created"] == false));
    let body = json!({"ids": ["system", "watch"]});
    let (st, r) = api(&srv, "POST", "/api/projects/starters", Some(body.clone())).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["created"].as_array().unwrap().len(), 2, "{r}");
    let sys = &r["created"][0];
    assert_eq!(sys["name"], "Système");
    assert_eq!(
        sys["folders"][0],
        srv._dir.path().to_string_lossy().as_ref()
    );
    let (_, r) = api(&srv, "POST", "/api/projects/starters", Some(body)).await;
    assert_eq!(r["created"].as_array().unwrap().len(), 0, "{r}");
    let (st, _) = api(
        &srv,
        "POST",
        "/api/projects/starters",
        Some(json!({"ids": ["nope"]})),
    )
    .await;
    assert_eq!(st, 400);
}

#[tokio::test]
async fn the_role_endpoint_names_the_callers_role() {
    let srv = start(vec![]).await;
    let (st, r) = api(&srv, "GET", "/api/role", None).await;
    assert_eq!(st, 200, "{r}");
    assert!(
        ["admin", "operator", "reader"].contains(&r["role"].as_str().unwrap()),
        "{r}"
    );
    let (st, r) = api(&srv, "GET", "/api/automations", None).await;
    assert_eq!(st, 200, "{r}");
    assert!(
        r["events"].as_array().unwrap().len() >= 8 && r["rules"].is_array() && r["jobs"].is_array()
    );
}

#[tokio::test]
async fn an_agents_pixel_avatar_is_saved_listed_and_cleared() {
    let srv = start(vec![]).await;
    let spec = json!({"outfit": "sky", "skin": "tan", "hair": "spiky", "face": "happy"});
    let (st, r) = api(
        &srv,
        "PUT",
        "/api/profiles/default/avatar",
        Some(json!({"avatar": spec})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    let (_, r) = api(&srv, "GET", "/api/profiles", None).await;
    let row = r["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "default")
        .unwrap();
    assert_eq!(row["avatar"], spec, "{r}");
    // Anything but short lowercase words is refused.
    let (st, _) = api(
        &srv,
        "PUT",
        "/api/profiles/default/avatar",
        Some(json!({"avatar": {"hair": "<script>"}})),
    )
    .await;
    assert_eq!(st, 400);
    let (st, _) = api(
        &srv,
        "PUT",
        "/api/profiles/nope/avatar",
        Some(json!({"avatar": spec})),
    )
    .await;
    assert_eq!(st, 404);
    let (st, _) = api(
        &srv,
        "PUT",
        "/api/profiles/default/avatar",
        Some(json!({"avatar": null})),
    )
    .await;
    assert_eq!(st, 200);
    let (_, r) = api(&srv, "GET", "/api/profiles", None).await;
    let row = r["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "default")
        .unwrap();
    assert!(row["avatar"].is_null(), "{r}");
}

#[tokio::test]
async fn voice_config_says_whether_dictation_is_routed() {
    let srv = start(vec![]).await;
    let (st, r) = api(&srv, "GET", "/api/audio/voice-config", None).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["stt_ready"], false);
    assert_eq!(r["tts_ready"], false);
}

#[tokio::test]
async fn feed_accepts_free_lines_and_rejects_bad_ones() {
    let srv = start(vec![]).await;
    let (st, r) = api(
        &srv,
        "POST",
        "/api/feed",
        Some(json!({"title": "Déploiement terminé", "status": "ok", "link": "https://example.org/run/1"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    let (_, list) = api(&srv, "GET", "/api/feed?limit=5", None).await;
    let e = &list["entries"][0];
    assert_eq!(e["event"], "custom");
    assert_eq!(e["title"], "Déploiement terminé");
    assert_eq!(e["data"]["link"], "https://example.org/run/1");
    for bad in [
        json!({"title": "  "}),
        json!({"title": "x", "link": "javascript:alert(1)"}),
        json!({"nope": 1}),
    ] {
        let (st, _) = api(&srv, "POST", "/api/feed", Some(bad)).await;
        assert_eq!(st, 400);
    }
}

#[tokio::test]
async fn the_doctor_finds_a_harness_installed_from_the_interface() {
    let dir = tempfile::tempdir().unwrap();
    // Where the settings page installs it: not on the server's PATH.
    let bin = dir
        .path()
        .join("engines/engine-claude-code/node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("claude"), "#!/bin/sh\n").unwrap();
    let srv = start_in(dir, vec![], |cfg| {
        cfg.providers.insert(
            "claude".into(),
            ProviderEntry {
                kind: "engine-claude-code".into(),
                command: "claude".into(),
                ..ProviderEntry::default()
            },
        );
        cfg.models.insert(
            "haiku".into(),
            ModelEntry {
                provider: "claude".into(),
                model: "haiku".into(),
                fallbacks: vec![],
                ..Default::default()
            },
        );
    })
    .await;
    let (st, r) = api(&srv, "GET", "/api/doctor", None).await;
    assert_eq!(st, 200, "{r}");
    let line = r["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "provider" && c["text"].as_str().unwrap().starts_with("claude:"))
        .unwrap_or_else(|| panic!("no claude line in {r}"));
    assert_eq!(line["level"], "ok", "{r}");
}

#[tokio::test]
async fn the_doctor_warns_about_a_feature_list_naming_a_group_nobody_is_in() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start_in(dir, vec![], |c| {
        c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec![LOGIN.into()];
        c.enterprise.admins = vec![LOGIN.into()];
        c.enterprise.cron_access = Some(vec!["group:Nobody".into()]);
        c.enterprise.room_access = Some(vec![]);
    })
    .await;
    let (st, r) = api(&srv, "GET", "/api/doctor", None).await;
    assert_eq!(st, 200, "{r}");
    let said = r["checks"].to_string();
    assert!(
        said.contains("cron_access: nobody is in the group(s) Nobody"),
        "{said}"
    );
    // An empty list is a choice: administrators only.
    assert!(!said.contains("room_access"), "{said}");
    // The organisation screen says which features are kept, and for whom.
    let (st, d) = api(&srv, "GET", "/api/deployment", None).await;
    assert_eq!(st, 200, "{d}");
    assert_eq!(
        d["feature_access"],
        json!({"cron_access": ["group:Nobody"], "room_access": []}),
        "{d}"
    );
}
