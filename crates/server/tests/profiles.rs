//! Profils (« bots ») : sélection par RPC et REST, persistance, compatibilité.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{Config, ModelEntry};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::SessionId;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

/// Deux modèles nommés sur le provider `default` (le faux LLM), pour distinguer les profils.
fn tune(cfg: &mut Config) {
    cfg.models.insert(
        "smart".into(),
        ModelEntry {
            provider: "default".into(),
            model: "smart-id".into(),
            fallbacks: vec![],
            ..Default::default()
        },
    );
    cfg.models.insert(
        "fast".into(),
        ModelEntry {
            provider: "default".into(),
            model: "fast-id".into(),
            fallbacks: vec![],
            ..Default::default()
        },
    );
}

/// Un dossier de données avec le profil `coder` (modèle `smart`, une persona) déjà créé.
fn seeded_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    ProfileRegistry::new(dir.path())
        .create(
            NewProfile {
                name: "coder".into(),
                description: Some("Écrit du code".into()),
                display_name: Some("Le Codeur".into()),
                soul: Some("Tu réponds toujours en vers.".into()),
                default_model: Some("smart".into()),
                description_auto: false,
            },
            &["smart".to_string(), "fast".to_string()],
        )
        .unwrap();
    dir
}

async fn server(routes: Vec<(&str, Vec<Scripted>)>) -> Srv {
    start_in(seeded_dir(), routes, tune).await
}

// --- REST ---------------------------------------------------------------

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
    async fn send(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        auth: bool,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if auth {
            req = req.header(header::AUTHORIZATION, format!("Bearer {}", self.token));
        }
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
    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send("GET", uri, None, true).await
    }
}

fn names(v: &Value) -> Vec<&str> {
    v["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn list_shows_default_then_profiles_with_their_model() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    let (st, v) = r.get("/api/profiles").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(names(&v), ["default", "coder"]);
    let d = &v["profiles"][0];
    assert_eq!(
        (d["is_default"].as_bool(), d["model"].as_str()),
        (Some(true), Some("fake-model"))
    );
    let c = &v["profiles"][1];
    assert_eq!(c["model"], "smart-id");
    assert_eq!(c["provider"], "default");
    assert_eq!(c["description"], "Écrit du code");
    assert_eq!(c["display_name"], "Le Codeur");
    // jamais le chemin absolu de l'hôte
    assert_eq!(c["path"], "profiles/coder");
    assert!(!v.to_string().contains(srv._dir.path().to_str().unwrap()));
}

#[tokio::test]
async fn rest_routes_require_authentication() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    for (m, u) in [
        ("GET", "/api/profiles"),
        ("POST", "/api/profiles"),
        ("DELETE", "/api/profiles/coder"),
    ] {
        let (st, _) = r.send(m, u, Some(json!({"name": "x"})), false).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{m} {u}");
    }
}

#[tokio::test]
async fn create_persists_and_is_listed() {
    let dir = seeded_dir();
    let path = dir.path().to_path_buf();
    let srv = start_in(dir, vec![], tune).await;
    let r = rest(&srv).await;
    let (st, v) = r
        .send(
            "POST",
            "/api/profiles",
            Some(json!({"name": "Writer", "soul": "Tu écris.", "description": "Rédacteur", "model": "fast", "clone_all": true, "hub_skills": ["x"]})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        (
            v["name"].as_str(),
            v["ok"].as_bool(),
            v["soul_set"].as_bool(),
            v["model_set"].as_bool()
        ),
        (Some("writer"), Some(true), Some(true), Some(true))
    );
    assert_eq!(
        v["warnings"],
        json!([
            "option not supported, ignored: clone_all",
            "option not supported, ignored: hub_skills"
        ])
    );
    let (_, list) = r.get("/api/profiles").await;
    assert_eq!(names(&list), ["default", "coder", "writer"]);
    assert_eq!(list["profiles"][2]["model"], "fast-id");
    // persistant : un registre neuf sur le même dossier le retrouve
    let info = ProfileRegistry::new(&path).get("writer").unwrap();
    assert_eq!(info.default_model.as_deref(), Some("fast"));
    assert_eq!(
        ProfileRegistry::new(&path).soul("writer").as_deref(),
        Some("Tu écris.")
    );
}

#[tokio::test]
async fn create_refusals_are_400_and_leave_nothing() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    for (body, needle) in [
        (json!({"name": "coder"}), "already exists"),
        (json!({"name": "bad name"}), "not a valid profile name"),
        (json!({"name": "root"}), "reserved"),
        (json!({"name": "ok", "model": "ghost"}), "unknown model"),
        (
            json!({"name": "ok", "soul": "x".repeat(40_000)}),
            "too long",
        ),
        (json!({}), "name is required"),
        (json!({"name": 3}), "must be a string"),
    ] {
        let (st, v) = r
            .send("POST", "/api/profiles", Some(body.clone()), true)
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{body}: {v}");
        assert!(
            v["detail"].as_str().unwrap().contains(needle),
            "{body}: {v}"
        );
    }
    let (_, list) = r.get("/api/profiles").await;
    assert_eq!(names(&list), ["default", "coder"]);
}

#[tokio::test]
async fn create_rejects_a_non_object_body_and_a_huge_one() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    let (st, _) = r
        .send("POST", "/api/profiles", Some(json!([1])), true)
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = r
        .send(
            "POST",
            "/api/profiles",
            Some(json!({"name": "a", "x": "y".repeat(100_000)})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn delete_rules() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    assert_eq!(
        r.send("DELETE", "/api/profiles/ghost", None, true).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        r.send("DELETE", "/api/profiles/default", None, true)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    // sans session : supprimé
    let (st, v) = r.send("DELETE", "/api/profiles/coder", None, true).await;
    assert_eq!((st, v["ok"].as_bool()), (StatusCode::OK, Some(true)));
    assert!(!srv.state.sessions.profiles.exists("coder"));
}

fn new_session() -> neo_store::NewSession {
    neo_store::NewSession {
        model: "m".into(),
        system_prompt: "s".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

#[tokio::test]
async fn deleting_a_profile_removes_its_sessions_and_only_its_own() {
    // « Delete bot » de l'app est une suppression permanente : le profil part avec ses conversations
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    let store = &srv.state.store;
    let mine: Vec<_> = futures::future::join_all(
        (0..3).map(|_| store.create_session_in_profile(new_session(), "coder")),
    )
    .await;
    let other = store
        .create_session_in_profile(new_session(), "default")
        .await
        .unwrap();
    let msg = neo_store::NewMessage {
        role: neo_store::Role::User,
        content: "salut".into(),
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    };
    for m in &mine {
        store
            .append_message(&m.as_ref().unwrap().id, msg.clone())
            .await
            .unwrap();
    }
    let (st, v) = r.send("DELETE", "/api/profiles/coder", None, true).await;
    assert_eq!((st, v["ok"].as_bool()), (StatusCode::OK, Some(true)), "{v}");
    assert!(!srv.state.sessions.profiles.exists("coder"));
    for m in &mine {
        let id = &m.as_ref().unwrap().id;
        assert!(store.get_session(id).await.is_err(), "{id:?} must be gone");
        assert_eq!(
            store
                .messages_page(id, 10, 0, neo_store::MessageOrder::Oldest)
                .await
                .map(|p| p.total)
                .unwrap_or(0),
            0
        );
    }
    assert!(
        store.get_session(&other.id).await.is_ok(),
        "another profile's session is untouched"
    );
    assert_eq!(store.count_profile_sessions("coder").await.unwrap(), 0);
    // its roster entry is gone too
    let (_, list) = r.get("/api/profiles").await;
    assert_eq!(names(&list), ["default"]);
}

/// What was allowed to a profile must not wait for the next one of that name.
#[tokio::test]
async fn a_profile_stays_when_its_approvals_cannot_be_forgotten() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    srv.state
        .store
        .exec_for_tests("ALTER TABLE approval_rules RENAME TO away", &[])
        .unwrap();
    let (st, _) = r.send("DELETE", "/api/profiles/coder", None, true).await;
    assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(srv.state.sessions.profiles.exists("coder"));
    srv.state
        .store
        .exec_for_tests("ALTER TABLE away RENAME TO approval_rules", &[])
        .unwrap();
    let (st, v) = r.send("DELETE", "/api/profiles/coder", None, true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(!srv.state.sessions.profiles.exists("coder"));
}

#[tokio::test]
async fn a_running_session_stops_the_deletion_and_nothing_is_deleted() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    let store = &srv.state.store;
    let a = store
        .create_session_in_profile(new_session(), "coder")
        .await
        .unwrap();
    let b = store
        .create_session_in_profile(new_session(), "coder")
        .await
        .unwrap();
    // `b` has a turn running: its deletion is claimed by someone else
    let _busy = srv.state.sessions.registry.begin_delete(&b.id.0).unwrap();
    let (st, v) = r.send("DELETE", "/api/profiles/coder", None, true).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["detail"].as_str().unwrap().contains("running"), "{v}");
    // all or none: the profile and BOTH sessions are intact
    assert!(srv.state.sessions.profiles.exists("coder"));
    assert!(store.get_session(&a.id).await.is_ok() && store.get_session(&b.id).await.is_ok());
}

// --- RPC : sessions associées à un profil -------------------------------

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

#[tokio::test]
async fn default_session_is_exactly_what_it_was_before_profiles() {
    let srv = server(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rec.profile, "default");
    assert_eq!(rec.model, "fake-model");
    assert!(
        !rec.system_prompt.contains("Persona"),
        "{}",
        rec.system_prompt
    );
    // `default` explicite : pareil
    let r = call(&mut c, 2, "session.create", json!({"profile": "default"})).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(
            r["result"]["stored_session_id"].as_str().unwrap().into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        (rec.profile.as_str(), rec.model.as_str()),
        ("default", "fake-model")
    );
}

#[tokio::test]
async fn session_created_in_a_profile_gets_its_model_and_persona() {
    let srv = server(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 2, "session.create", json!({"profile": "Coder"})).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(
            r["result"]["stored_session_id"].as_str().unwrap().into(),
        ))
        .await
        .unwrap();
    assert_eq!(rec.profile, "coder");
    assert_eq!(rec.model, "smart");
    assert!(
        rec.system_prompt.starts_with("You are Neo"),
        "{}",
        rec.system_prompt
    );
    assert!(
        rec.system_prompt
            .ends_with("# Persona\nTu réponds toujours en vers."),
        "{}",
        rec.system_prompt
    );
}

#[tokio::test]
async fn unknown_profile_is_refused_and_creates_no_session() {
    let srv = server(vec![]).await;
    let mut c = connect(&srv).await;
    for bad in ["ghost", "bad name"] {
        let r = call(&mut c, 2, "session.create", json!({"profile": bad})).await;
        assert_eq!(r["error"]["code"], -32602, "{bad}: {r}");
    }
    assert_eq!(
        srv.state
            .store
            .session_page(everything())
            .await
            .unwrap()
            .total,
        0
    );
}

fn everything() -> neo_store::SessionQuery {
    neo_store::SessionQuery {
        limit: 100,
        offset: 0,
        min_messages: 0,
        archived: neo_store::ArchivedFilter::Include,
        order: neo_store::SessionOrder::Recent,
    }
}

#[tokio::test]
async fn session_list_selects_by_profile() {
    let srv = server(vec![]).await;
    let mut c = connect(&srv).await;
    let (_, d) = create(&mut c).await;
    let r = call(&mut c, 2, "session.create", json!({"profile": "coder"})).await;
    let k = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_string();
    let ids = |v: &Value| -> Vec<String> {
        let mut x: Vec<String> = v["result"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().into())
            .collect();
        x.sort();
        x
    };
    let mut both = vec![d.clone(), k.clone()];
    both.sort();
    assert_eq!(ids(&call(&mut c, 3, "session.list", json!({})).await), both);
    assert_eq!(
        ids(&call(&mut c, 4, "session.list", json!({"profile": "all"})).await),
        both
    );
    assert_eq!(
        ids(&call(&mut c, 5, "session.list", json!({"profile": "coder"})).await),
        [k]
    );
    assert_eq!(
        ids(&call(&mut c, 6, "session.list", json!({"profile": "default"})).await),
        [d]
    );
    assert_eq!(
        call(&mut c, 7, "session.list", json!({"profile": "ghost"})).await["error"]["code"],
        -32602
    );
}

#[tokio::test]
async fn a_turn_in_a_profile_reaches_the_provider_with_the_profile_model() {
    let srv = server(vec![
        ("go", vec![text("en vers")]),
        ("go2", vec![text("normal")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 2, "session.create", json!({"profile": "coder"})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_string();
    send(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    let reqs = srv.fake.requests();
    assert_eq!(reqs.len(), 1);
    // l'alias du profil est réécrit en identifiant du provider
    assert_eq!(reqs[0]["model"], "smart-id");
    // et la persona fait partie du message système envoyé
    let system = reqs[0]["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("Tu réponds toujours en vers."), "{system}");
    // une session `default` continue d'utiliser le modèle historique, sans persona
    let (rt2, _) = create(&mut c).await;
    send(
        &mut c,
        4,
        "prompt.submit",
        json!({"session_id": rt2, "text": "go2"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    let reqs = srv.fake.requests();
    assert_eq!(reqs[1]["model"], "fake-model");
    assert!(!reqs[1]["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("Persona"));
}

#[tokio::test]
async fn profile_model_falls_back_to_the_root_when_it_is_no_longer_declared() {
    // le profil désigne un modèle que la config racine ne déclare plus (config modifiée depuis)
    let dir = seeded_dir();
    std::fs::write(
        dir.path().join("profiles/coder/config.yaml"),
        "default_model: vanished\n",
    )
    .unwrap();
    let srv = start_in(dir, vec![], tune).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 2, "session.create", json!({"profile": "coder"})).await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(
            r["result"]["stored_session_id"].as_str().unwrap().into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        (rec.profile.as_str(), rec.model.as_str()),
        ("coder", "fake-model")
    );
}

// --- REST : sessions par profil -----------------------------------------

async fn session_with_message(srv: &Srv, profile: &str) -> String {
    let rec = srv
        .state
        .store
        .create_session_in_profile(
            neo_store::NewSession {
                model: "m".into(),
                system_prompt: "s".into(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            },
            profile,
        )
        .await
        .unwrap();
    srv.state
        .store
        .append_message(
            &rec.id,
            neo_store::NewMessage {
                role: neo_store::Role::User,
                content: format!("hello from {profile}"),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    rec.id.0
}

#[tokio::test]
async fn rest_session_list_selects_by_profile_and_totals_per_profile() {
    let srv = server(vec![]).await;
    let (d, k) = (
        session_with_message(&srv, "default").await,
        session_with_message(&srv, "coder").await,
    );
    let r = rest(&srv).await;
    let ids = |v: &Value| -> Vec<String> {
        v["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().into())
            .collect()
    };
    let (_, all) = r.get("/api/profiles/sessions?limit=50").await;
    assert_eq!(all["total"], 2);
    assert_eq!(all["profile_totals"], json!({"coder": 1, "default": 1}));
    let (_, all2) = r.get("/api/profiles/sessions?profile=all").await;
    assert_eq!(all2["total"], 2);
    let (_, one) = r.get("/api/profiles/sessions?profile=coder").await;
    assert_eq!(ids(&one), [k]);
    assert_eq!(one["profile_totals"], json!({"coder": 1}));
    let row = &one["sessions"][0];
    assert_eq!(
        (
            row["profile"].as_str(),
            row["profile_name"].as_str(),
            row["is_default_profile"].as_bool()
        ),
        (Some("coder"), Some("coder"), Some(false))
    );
    let (_, def) = r.get("/api/profiles/sessions?profile=default").await;
    assert_eq!(ids(&def), [d]);
    assert_eq!(def["sessions"][0]["is_default_profile"], true);
    // inconnu : 404 comme avant
    let (st, v) = r.get("/api/profiles/sessions?profile=does-not-exist").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(v["detail"], "Profile 'does-not-exist' does not exist.");
}

#[tokio::test]
async fn rest_messages_are_scoped_to_the_profile() {
    let srv = server(vec![]).await;
    let k = session_with_message(&srv, "coder").await;
    let r = rest(&srv).await;
    let (st, v) = r
        .get(&format!("/api/sessions/{k}/messages?profile=coder"))
        .await;
    assert_eq!((st, v["profile"].as_str()), (StatusCode::OK, Some("coder")));
    // sans profil ou `all` : la session est trouvée, son profil réel est rendu
    let (st, v) = r.get(&format!("/api/sessions/{k}/messages")).await;
    assert_eq!((st, v["profile"].as_str()), (StatusCode::OK, Some("coder")));
    // un autre profil (existant) : la session n'existe pas pour lui
    let (st, v) = r
        .get(&format!("/api/sessions/{k}/messages?profile=default"))
        .await;
    assert_eq!(
        (st, v["detail"].as_str()),
        (StatusCode::NOT_FOUND, Some("Session not found"))
    );
    let (st, _) = r
        .get(&format!("/api/sessions/{k}/messages?profile=ghost"))
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn skills_know_the_profiles_but_tools_and_mcp_still_only_know_default() {
    // Skills sont par profil (activation) : un profil existant est accepté, un inconnu est un 404.
    // Outils et MCP ne le sont pas encore : un profil nommé y reste inconnu (404), jamais un
    // réglage global appliqué en silence. Le cron l'est depuis que chaque job porte son profil
    // (voir `cron_profiles.rs`).
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    for (uri, want) in [
        ("/api/skills?profile=coder", StatusCode::OK),
        ("/api/skills?profile=default", StatusCode::OK),
        ("/api/skills?profile=ghost", StatusCode::NOT_FOUND),
        ("/api/tools/toolsets?profile=coder", StatusCode::NOT_FOUND),
    ] {
        let (st, _) = r.get(uri).await;
        assert_eq!(st, want, "{uri}");
    }
}

// --- éditeur d'agent (canevas) -----------------------------------------------

#[tokio::test]
async fn the_agent_builder_reads_and_writes_an_agent() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    let (st, v) = r.get("/api/profiles/coder/builder").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["soul"], "Tu réponds toujours en vers.");
    assert_eq!(v["model"], "smart");
    assert_eq!(v["subagents"], json!([]));
    assert!(v["choices"]["models"].as_array().unwrap().len() >= 2);
    assert_eq!(
        r.get("/api/profiles/ghost/builder").await.0,
        StatusCode::NOT_FOUND
    );

    // un sous-agent : validé puis écrit ; refusé s'il est invalide
    let ok = "---\ndescription: Relit\ntools: [file]\n---\nTu relis.\n";
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/subagents/reviewer",
            Some(json!({"text": ok})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let bad = json!({"text": "---\ntools: [nope]\n---\nx"});
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/subagents/other",
            Some(bad),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (_, v) = r.get("/api/profiles/coder/builder").await;
    assert_eq!(v["subagents"][0]["name"], "reviewer");
    assert_eq!(v["subagents"][0]["text"], ok);
    let (st, v) = r
        .send(
            "POST",
            "/api/profiles/coder/builder/validate",
            Some(json!({"subagent": {"name": "x", "text": "---\ndescription: x\n---\n"}})),
            true,
        )
        .await;
    assert_eq!((st, v["ok"].as_bool()), (StatusCode::OK, Some(false)));

    // droits : un essai à blanc n'écrit rien ; l'écriture se relit
    let doc = json!({"yaml": "approvals:\n  mode: smart\n", "dry_run": true});
    let (st, _) = r
        .send("PUT", "/api/profiles/coder/policy", Some(doc), true)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r.get("/api/profiles/coder/builder").await.1["policy"],
        json!({})
    );
    // `smart` is wider than the global `manual`: the dry run says so and the write needs a
    // confirmation (`confirm_widen`), then it is audited as a widening.
    let wide = json!({"policy": {"approvals": {"mode": "smart"}}});
    let (st, dry) = r
        .send(
            "PUT",
            "/api/profiles/coder/policy",
            Some(json!({"policy": {"approvals": {"mode": "smart"}}, "dry_run": true})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dry["widens"].as_array().map(Vec::len), Some(1), "{dry}");
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/policy",
            Some(wide.clone()),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        r.get("/api/profiles/coder/builder").await.1["policy"],
        json!({})
    );
    let mut confirmed = wide;
    confirmed["confirm_widen"] = json!(true);
    let (st, _) = r
        .send("PUT", "/api/profiles/coder/policy", Some(confirmed), true)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        r.get("/api/profiles/coder/builder").await.1["policy"]["approvals"]["mode"],
        "smart"
    );
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/policy",
            Some(json!({"yaml": "bogus: 1\n"})),
            true,
        )
        .await;
    assert!(st == StatusCode::OK || st == StatusCode::BAD_REQUEST);

    // modèle et description
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/builder",
            Some(json!({"model": "fast", "description": "Neuf"})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (_, v) = r.get("/api/profiles/coder/builder").await;
    assert_eq!(
        (v["model"].as_str(), v["description"].as_str()),
        (Some("fast"), Some("Neuf"))
    );

    // suppression
    assert_eq!(
        r.send(
            "DELETE",
            "/api/profiles/coder/subagents/reviewer",
            None,
            true
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        r.send(
            "DELETE",
            "/api/profiles/coder/subagents/reviewer",
            None,
            true
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        r.send("PUT", "/api/profiles/coder/builder", Some(json!({})), false)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn the_builder_restricts_tool_groups_picks_skills_and_mcp_servers_per_agent() {
    // The builder lists the global MCP servers as the FILE holds them now (the WebUI adds servers while
    // the server runs), so the server is declared there as well as in the in-memory config.
    let dir = seeded_dir();
    std::fs::write(
        dir.path().join("config.yaml"),
        "mcp_servers:\n  docs: {command: echo, args: [x]}\n",
    )
    .unwrap();
    let srv = start_in(dir, vec![], |cfg| {
        tune(cfg);
        cfg.mcp_servers.insert(
            "docs".into(),
            serde_json::from_value(json!({"command": "echo", "args": ["x"]})).unwrap(),
        );
    })
    .await;
    let r = rest(&srv).await;
    let (_, v) = r.get("/api/profiles/coder/builder").await;
    let groups: Vec<&str> = v["toolsets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["name"].as_str().unwrap())
        .collect();
    assert!(
        groups.contains(&"file") && groups.contains(&"memory"),
        "{groups:?}"
    );
    assert_eq!(v["mcp"]["global"], json!(["docs"]));
    assert_eq!(v["mcp"]["own"], Value::Null);
    assert!(v["memory"]["memory_limit"].as_u64().unwrap() >= 200);

    // tool groups: the new session of the agent no longer has `memory`; another agent's still does
    let tools_of = |profile: &'static str| {
        let srv = &srv;
        async move {
            let mut c = connect(srv).await;
            let s = call(&mut c, 2, "session.create", json!({"profile": profile})).await;
            let rec = srv
                .state
                .store
                .get_session(&SessionId(
                    s["result"]["stored_session_id"].as_str().unwrap().into(),
                ))
                .await
                .unwrap();
            rec.tools_json
        }
    };
    assert!(tools_of("coder").await.contains("\"memory\""));
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/policy",
            Some(json!({"policy": {"tools": {"toolsets": ["file"]}}})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!tools_of("coder").await.contains("\"memory\""));
    // invalid names are refused
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/policy",
            Some(json!({"policy": {"tools": {"toolsets": ["Bad Name"]}}})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // MCP: picked among the global ones; unknown names refused; null goes back to the global list
    let put = |body: Value| r.send("PUT", "/api/profiles/coder/mcp", Some(body), true);
    assert_eq!(
        put(json!({"servers": ["nope"]})).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(put(json!({"servers": ["docs"]})).await.0, StatusCode::OK);
    assert_eq!(
        r.get("/api/profiles/coder/builder").await.1["mcp"]["own"],
        json!(["docs"])
    );
    assert_eq!(put(json!({"servers": null})).await.0, StatusCode::OK);
    assert_eq!(
        r.get("/api/profiles/coder/builder").await.1["mcp"]["own"],
        Value::Null
    );
    // the policy keys written meanwhile are still there
    assert_eq!(
        r.get("/api/profiles/coder/builder").await.1["policy"]["tools"]["toolsets"],
        json!(["file"])
    );

    // skills: the route exists and accepts a list
    let (st, _) = r
        .send(
            "PUT",
            "/api/profiles/coder/skills",
            Some(json!({"disabled": []})),
            true,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn a_file_saved_by_someone_else_in_the_meantime_is_not_overwritten() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    let (_, before) = r.get("/api/profiles/coder/builder").await;
    for (uri, field) in [
        ("/api/profiles/coder/soul", "content"),
        ("/api/profiles/coder/tests", "text"),
    ] {
        let started_from = if field == "content" {
            before["soul"].clone()
        } else {
            before["tests"].clone()
        };
        let valid = |t: &str| format!("cases:\n  - id: a\n    prompt: {t}\n");
        let mine = json!({ field: valid("mine"), "base": started_from });
        let theirs = json!({ field: valid("theirs") });
        let put = |b: Value| r.send("PUT", uri, Some(b), true);
        assert_eq!(put(theirs).await.0, StatusCode::OK, "{uri}");
        assert_eq!(put(mine).await.0, StatusCode::CONFLICT, "{uri}");
        // From what is there now, the write goes through.
        let (_, now) = r.get("/api/profiles/coder/builder").await;
        let read = if field == "content" {
            &now["soul"]
        } else {
            &now["tests"]
        };
        let again = json!({ field: valid("mine"), "base": read });
        assert_eq!(put(again).await.0, StatusCode::OK, "{uri}");
    }
}

#[tokio::test]
async fn a_form_filled_before_someone_else_saved_is_refused() {
    let srv = server(vec![]).await;
    let r = rest(&srv).await;
    let (_, b) = r.get("/api/profiles/coder/builder").await;
    // What the canvas sends: its change, and what it started from.
    let forms = [
        (
            "/api/profiles/coder/builder",
            json!({"model": "fast", "base": {"description": b["description"], "model": b["model"]}}),
        ),
        (
            "/api/profiles/coder/policy",
            json!({"yaml": "approvals:\n  mode: manual\n", "base": b["policy_yaml"]}),
        ),
        (
            "/api/profiles/coder/mcp",
            json!({"servers": [], "base": b["mcp"]["own"]}),
        ),
        (
            "/api/profiles/coder/http-tools",
            json!({"tools": {"ping": {"description": "Ping", "url": "https://e.example/"}}, "base": b["http_tools"]}),
        ),
    ];
    for (uri, body) in &forms {
        let put = || r.send("PUT", uri, Some(body.clone()), true);
        assert_eq!(put().await.0, StatusCode::OK, "{uri}");
        assert_eq!(put().await.0, StatusCode::CONFLICT, "{uri}");
    }
}
