//! Activation des skills par profil : un skill activé pour un profil n'est vu que de ses sessions.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::Config;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::SessionId;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

fn skill(dir: &std::path::Path, name: &str) {
    let d = dir.join("skills").join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: skill {name}\n---\nBody of {name}\n"),
    )
    .unwrap();
}

/// Profils `coder` et `revue`, skills `demo` et `other`.
fn seeded() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    for n in ["coder", "revue"] {
        reg.create(
            NewProfile {
                name: n.into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    }
    skill(dir.path(), "demo");
    skill(dir.path(), "other");
    dir
}

struct Rest {
    app: axum::Router,
    token: String,
}

async fn rest(srv: &Srv) -> Rest {
    Rest {
        app: router(srv.state.clone()),
        token: srv
            .state
            .auth
            .tokens
            .issue(LOGIN, now())
            .await
            .unwrap()
            .access,
    }
}

impl Rest {
    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token));
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = self
            .app
            .clone()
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
    async fn toggle(&self, name: &str, enabled: bool, profile: Option<&str>) -> StatusCode {
        let mut b = json!({"name": name, "enabled": enabled});
        if let Some(p) = profile {
            b["profile"] = json!(p);
        }
        self.send("PUT", "/api/skills/toggle", Some(b)).await.0
    }
    /// `{name: enabled}` as `profile` sees it (`None`: the global view).
    async fn view(&self, profile: Option<&str>) -> std::collections::BTreeMap<String, bool> {
        let uri = profile.map_or("/api/skills".to_string(), |p| {
            format!("/api/skills?profile={p}")
        });
        let (st, v) = self.send("GET", &uri, None).await;
        assert_eq!(st, StatusCode::OK, "{uri}");
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["name"].as_str().unwrap().to_string(),
                    r["enabled"].as_bool().unwrap(),
                )
            })
            .collect()
    }
}

async fn session_in(c: &mut Client, id: i64, profile: &str) -> (String, String) {
    let r = call(c, id, "session.create", json!({"profile": profile})).await;
    (
        r["result"]["session_id"].as_str().unwrap().into(),
        r["result"]["stored_session_id"].as_str().unwrap().into(),
    )
}

async fn prompt_of(srv: &Srv, stored: &str) -> String {
    srv.state
        .store
        .get_session(&SessionId(stored.into()))
        .await
        .unwrap()
        .system_prompt
}

async fn tools_of(srv: &Srv, stored: &str) -> Vec<String> {
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.into()))
        .await
        .unwrap();
    serde_json::from_str(&rec.tools_json).unwrap()
}

// --- activation et vues ----------------------------------------------------------------------

#[tokio::test]
async fn disabling_for_one_profile_leaves_the_others() {
    let srv = start_in(seeded(), vec![], |_| {}).await;
    let r = rest(&srv).await;
    assert_eq!(r.toggle("demo", false, Some("coder")).await, StatusCode::OK);
    assert!(!r.view(Some("coder")).await["demo"]);
    assert!(r.view(Some("revue")).await["demo"]);
    assert!(r.view(Some("default")).await["demo"]);
    assert!(r.view(None).await["demo"], "the global view is untouched");
    // the other skill of `coder` is unaffected
    assert!(r.view(Some("coder")).await["other"]);
}

#[tokio::test]
async fn a_global_toggle_applies_to_every_profile_without_a_row_of_its_own() {
    let srv = start_in(seeded(), vec![], |_| {}).await;
    let r = rest(&srv).await;
    r.toggle("demo", false, None).await;
    r.toggle("demo", true, Some("coder")).await; // the profile's own row beats the global one
    assert!(r.view(Some("coder")).await["demo"]);
    assert!(!r.view(Some("revue")).await["demo"]);
    assert!(!r.view(Some("default")).await["demo"]);
    assert!(!r.view(None).await["demo"]);
    // `all` is the global scope too
    r.toggle("other", false, Some("all")).await;
    assert!(!r.view(Some("revue")).await["other"]);
}

#[tokio::test]
async fn the_bodys_profile_wins_over_the_querys_and_unknown_profiles_are_404() {
    let srv = start_in(seeded(), vec![], |_| {}).await;
    let r = rest(&srv).await;
    let (st, _) = r
        .send(
            "PUT",
            "/api/skills/toggle?profile=revue",
            Some(json!({"name": "demo", "enabled": false, "profile": "coder"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!r.view(Some("coder")).await["demo"]);
    assert!(r.view(Some("revue")).await["demo"]);
    // the query alone scopes too
    r.send(
        "PUT",
        "/api/skills/toggle?profile=revue",
        Some(json!({"name": "other", "enabled": false})),
    )
    .await;
    assert!(!r.view(Some("revue")).await["other"]);
    assert!(r.view(Some("coder")).await["other"]);
    // unknown profile: 404 everywhere, and nothing is stored
    assert_eq!(
        r.toggle("demo", false, Some("ghost")).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        r.send("GET", "/api/skills?profile=ghost", None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        r.send("GET", "/api/skills/content?name=demo&profile=ghost", None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        srv.state
            .store
            .extension_overrides_scoped(neo_store::ExtKind::Skill)
            .await
            .unwrap()
            .len(),
        2
    );
}

// --- sessions ---------------------------------------------------------------------------------

#[tokio::test]
async fn a_session_prompt_lists_only_the_skills_enabled_for_its_profile() {
    let srv = start_in(seeded(), vec![], |_| {}).await;
    let r = rest(&srv).await;
    r.toggle("demo", false, Some("coder")).await;
    let mut c = connect(&srv).await;
    let (_, coder) = session_in(&mut c, 1, "coder").await;
    let (_, revue) = session_in(&mut c, 2, "revue").await;
    let (_, default) = session_in(&mut c, 3, "default").await;
    let p = prompt_of(&srv, &coder).await;
    assert!(
        !p.contains("skill demo") && p.contains("skill other"),
        "{p}"
    );
    for s in [&revue, &default] {
        let p = prompt_of(&srv, s).await;
        assert!(p.contains("skill demo") && p.contains("skill other"), "{p}");
    }
}

#[tokio::test]
async fn skills_tools_are_frozen_only_where_a_skill_is_enabled() {
    let srv = start_in(seeded(), vec![], |_| {}).await;
    let r = rest(&srv).await;
    r.toggle("demo", false, Some("coder")).await;
    r.toggle("other", false, Some("coder")).await;
    let mut c = connect(&srv).await;
    let (_, coder) = session_in(&mut c, 1, "coder").await;
    let (_, revue) = session_in(&mut c, 2, "revue").await;
    assert!(!tools_of(&srv, &coder)
        .await
        .iter()
        .any(|n| n == "skills_list" || n == "skill_view"));
    assert!(tools_of(&srv, &revue)
        .await
        .iter()
        .any(|n| n == "skills_list"));
}

#[tokio::test]
async fn the_live_tools_follow_the_profile_of_the_session() {
    // `coder` keeps `other` (so it has the tools) but not `demo`; `revue` has both
    let srv = start_in(
        seeded(),
        vec![(
            "go",
            vec![
                tool_call("t1", "skill_view", json!({"name": "demo"})),
                text("ok"),
            ],
        )],
        |_| {},
    )
    .await;
    let r = rest(&srv).await;
    r.toggle("demo", false, Some("coder")).await;
    let mut c = connect(&srv).await;
    let (rt, _) = session_in(&mut c, 1, "coder").await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    let told = srv.fake.requests()[1]["messages"].to_string();
    assert!(
        told.contains("is disabled") && !told.contains("Body of demo"),
        "{told}"
    );

    let srv2 = start_in(
        seeded(),
        vec![(
            "go",
            vec![
                tool_call("t1", "skill_view", json!({"name": "demo"})),
                text("ok"),
            ],
        )],
        |_| {},
    )
    .await;
    rest(&srv2).await.toggle("demo", false, Some("coder")).await;
    let mut c2 = connect(&srv2).await;
    let (rt2, _) = session_in(&mut c2, 1, "revue").await;
    send(
        &mut c2,
        2,
        "prompt.submit",
        json!({"session_id": rt2, "text": "go"}),
    )
    .await;
    read_until(&mut c2, is_idle).await;
    assert!(srv2.fake.requests()[1]["messages"]
        .to_string()
        .contains("Body of demo"));
}

#[tokio::test]
async fn an_open_session_follows_a_change_made_for_its_profile_in_the_live_tools_only() {
    // le prompt est figé à la création ; `skill_view` lit l'état courant du profil de la session
    let srv = start_in(
        seeded(),
        vec![(
            "go",
            vec![
                tool_call("t1", "skill_view", json!({"name": "demo"})),
                text("ok"),
            ],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = session_in(&mut c, 1, "revue").await;
    rest(&srv).await.toggle("demo", false, Some("revue")).await; // after creation
    assert!(
        prompt_of(&srv, &stored).await.contains("skill demo"),
        "prompt frozen"
    );
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    assert!(srv.fake.requests()[1]["messages"]
        .to_string()
        .contains("is disabled"));
}

// --- skill créé par l'agent -------------------------------------------------------------------

#[tokio::test]
async fn an_agent_skill_is_enabled_for_one_profile_and_stays_off_for_the_others() {
    let srv = start_in(
        seeded(),
        vec![(
            "go",
            vec![
                tool_call(
                    "t1",
                    "skill_create",
                    json!({"name": "review-pr", "description": "Relire une PR", "content": "1. Lire le diff.\n2. Lancer les tests."}),
                ),
                text("fait"),
            ],
        )],
        |c: &mut Config| {
            c.skills.agent_create = true;
            c.skills.agent_create_approval = true;
            c.skills.agent_created_enabled = false;
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = session_in(&mut c, 1, "coder").await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    loop {
        let f = next_json(&mut c).await;
        if is_card(&f) {
            let r = call(&mut c, 50, "approval.respond", json!({"session_id": rt, "choice": "once", "request_id": f["params"]["request_id"]})).await;
            assert_eq!(r["result"]["resolved"], 1);
        }
        if is_idle(&f) {
            break;
        }
    }
    let r = rest(&srv).await;
    // created: off for everyone
    for p in [Some("coder"), Some("revue"), Some("default"), None] {
        assert!(!r.view(p).await["review-pr"], "{p:?}");
    }
    // a person enables it for `coder` only
    assert_eq!(
        r.toggle("review-pr", true, Some("coder")).await,
        StatusCode::OK
    );
    assert!(r.view(Some("coder")).await["review-pr"]);
    for p in [Some("revue"), Some("default"), None] {
        assert!(!r.view(p).await["review-pr"], "{p:?}");
    }
    // new sessions: only `coder` sees it
    let (_, in_coder) = session_in(&mut c, 3, "coder").await;
    let (_, in_revue) = session_in(&mut c, 4, "revue").await;
    let (_, in_default) = session_in(&mut c, 5, "default").await;
    assert!(prompt_of(&srv, &in_coder).await.contains("review-pr"));
    assert!(!prompt_of(&srv, &in_revue).await.contains("review-pr"));
    assert!(!prompt_of(&srv, &in_default).await.contains("review-pr"));
}

// --- suppression d'un profil ------------------------------------------------------------------

#[tokio::test]
async fn deleting_a_profile_removes_its_activations_and_a_new_one_starts_clean() {
    let srv = start_in(seeded(), vec![], |_| {}).await;
    let r = rest(&srv).await;
    r.toggle("demo", false, Some("coder")).await;
    r.toggle("demo", false, Some("revue")).await;
    assert_eq!(
        r.send("DELETE", "/api/profiles/coder", None).await.0,
        StatusCode::OK
    );
    let rows = srv
        .state
        .store
        .extension_overrides_scoped(neo_store::ExtKind::Skill)
        .await
        .unwrap();
    assert_eq!(
        rows.keys().map(|k| k.0.as_str()).collect::<Vec<_>>(),
        ["revue"],
        "{rows:?}"
    );
    // a profile created later under the same name does not inherit the old state
    let (st, _) = r
        .send("POST", "/api/profiles", Some(json!({"name": "coder"})))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(r.view(Some("coder")).await["demo"]);
    assert!(
        !r.view(Some("revue")).await["demo"],
        "the other profile keeps its state"
    );
}
