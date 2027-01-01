//! Lot Modèles : routage par usage (`routing`), ordre de résolution et branchement de chaque usage
//! câblé (titres, compression, sous-agents, cron, workers Kanban, orchestrateur).
//!
//! Les alias partagent un seul faux provider : c'est l'identifiant de modèle de la requête
//! (`fast-id`, `big-id`...) qui montre QUEL modèle a servi.
#![cfg(unix)]

mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::aux_model::{
    declared_alias, model_allowed, resolve_model_for, ModelError, ModelQuery, ModelSource,
};
use neo_server::router;
use neo_store::config::{Config, ModelEntry};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{NewCronJob, NewKanbanTask, NewMessage, Role, SessionId, Store};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn declare(c: &mut Config) {
    for (alias, id) in [
        ("default", "fake-model"),
        ("fast", "fast-id"),
        ("big", "big-id"),
        ("cheap", "cheap-id"),
        ("other", "other-id"),
    ] {
        c.models.insert(
            alias.into(),
            ModelEntry {
                provider: "default".into(),
                model: id.into(),
                ..Default::default()
            },
        );
    }
}

fn base() -> Config {
    let mut c = Config::default();
    c.llm.model = "fake-model".into();
    declare(&mut c);
    c
}

/// The models of the triage requests (`specify`) about `needle`, without the later ones (the
/// worker of the promoted task can quote it too).
fn specify_ids(srv: &Srv, needle: &str) -> Vec<String> {
    srv.fake
        .requests_for(needle)
        .iter()
        .filter(|r| r["messages"].to_string().contains("triage specifier"))
        .map(|r| r["model"].as_str().unwrap().to_owned())
        .collect()
}

fn ids(srv: &Srv, needle: &str) -> Vec<String> {
    srv.fake
        .requests_for(needle)
        .iter()
        .map(|r| r["model"].as_str().unwrap().to_owned())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Ordre de résolution (résolveur pur sur un vrai store et un vrai registre de profils)

struct World {
    _dir: tempfile::TempDir,
    store: Store,
    profiles: ProfileRegistry,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("s.db")).unwrap();
    let profiles = ProfileRegistry::new(dir.path());
    profiles
        .create(
            NewProfile {
                name: "bot".into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    World {
        _dir: dir,
        store,
        profiles,
    }
}

async fn set_slot(w: &World, slot: &str, alias: &str) {
    let patch = json!({"auxiliary": {slot: {"provider": "default", "model": alias}}});
    let Value::Object(patch) = patch else {
        unreachable!()
    };
    w.store.merge_profile_settings("bot", patch).await.unwrap();
}

async fn pick(
    w: &World,
    c: &Config,
    usage: &str,
    explicit: Option<&str>,
    object: Option<&str>,
) -> (String, ModelSource) {
    let q = ModelQuery {
        usage,
        profile: "bot",
        explicit,
        object,
        ..Default::default()
    };
    let r = resolve_model_for(&w.store, c, &w.profiles, &q)
        .await
        .unwrap();
    (r.model, r.source)
}

#[tokio::test]
async fn resolution_order_explicit_slot_routing_object_profile_global_legacy() {
    // Les sept étages, du plus fort au plus faible ; on retire un étage à la fois.
    let w = world();
    let known: Vec<String> = ["default", "fast", "big", "cheap", "other"]
        .map(String::from)
        .to_vec();
    w.profiles
        .set_default_model("bot", Some("other"), &known)
        .unwrap();
    set_slot(&w, "title_generation", "cheap").await;
    let mut c = base();
    c.routing.title = Some("fast".into());
    c.default_model = Some("big".into());

    // 1. la surcharge de l'objet gagne sur tout
    assert_eq!(
        pick(&w, &c, "title", Some("big"), Some("default")).await,
        ("big".into(), ModelSource::Explicit)
    );
    // l'identifiant fournisseur d'un modèle déclaré désigne son alias
    assert_eq!(
        pick(&w, &c, "title", Some("big-id"), None).await,
        ("big".into(), ModelSource::Explicit)
    );
    // 2. sans surcharge : le créneau auxiliaire du profil
    assert_eq!(
        pick(&w, &c, "title", None, Some("default")).await,
        ("cheap".into(), ModelSource::Slot)
    );
    // 3. sans créneau : routing.<usage>
    w.store
        .merge_profile_settings(
            "bot",
            json!({"auxiliary": {"title_generation": null}})
                .as_object()
                .unwrap()
                .clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        pick(&w, &c, "title", None, Some("default")).await,
        ("fast".into(), ModelSource::Routing)
    );
    // 4. sans routage : le modèle de l'objet (celui de la session)
    c.routing.title = None;
    assert_eq!(
        pick(&w, &c, "title", None, Some("default")).await,
        ("default".into(), ModelSource::Object)
    );
    // 5. sans objet : le default_model du profil
    assert_eq!(
        pick(&w, &c, "title", None, None).await,
        ("other".into(), ModelSource::ProfileDefault)
    );
    // 6. profil sans modèle propre : default_model global
    w.profiles.set_default_model("bot", None, &known).unwrap();
    assert_eq!(
        pick(&w, &c, "title", None, None).await,
        ("big".into(), ModelSource::GlobalDefault)
    );
    // 7. sans default_model : llm.model (alias `default` du même identifiant)
    c.default_model = None;
    assert_eq!(
        pick(&w, &c, "title", None, None).await,
        ("fake-model".into(), ModelSource::GlobalDefault)
    );
}

#[tokio::test]
async fn a_slot_only_counts_for_its_own_usage() {
    let w = world();
    set_slot(&w, "compression", "cheap").await;
    let mut c = base();
    c.routing.title = Some("fast".into());
    // le créneau `compression` ne touche ni `title`, ni `cron`
    assert_eq!(pick(&w, &c, "title", None, None).await.0, "fast");
    assert_eq!(pick(&w, &c, "compression", None, None).await.0, "cheap");
    assert_eq!(pick(&w, &c, "cron", None, None).await.0, "fake-model");
}

#[tokio::test]
async fn routing_default_serves_the_wired_usages_without_a_route_of_their_own() {
    let w = world();
    let mut c = base();
    c.routing.default = Some("cheap".into());
    c.routing.kanban = Some("fast".into());
    // un usage câblé sans route propre : routing.default
    for u in ["title", "compression", "delegation", "cron", "orchestrator"] {
        assert_eq!(
            pick(&w, &c, u, None, None).await,
            ("cheap".into(), ModelSource::RoutingDefault),
            "{u}"
        );
    }
    // sa propre route gagne
    assert_eq!(
        pick(&w, &c, "kanban", None, None).await,
        ("fast".into(), ModelSource::Routing)
    );
    // un usage non câblé (sans effet pour l'instant) ne suit pas routing.default
    for u in [
        "vision",
        "session_search",
        "skills",
        "mcp",
        "approval",
        "voice",
    ] {
        assert_ne!(pick(&w, &c, u, None, None).await.0, "cheap", "{u}");
    }
    // le modèle de l'objet (session) passe APRÈS routing.default : c'est le choix de l'administrateur
    assert_eq!(pick(&w, &c, "title", None, Some("big")).await.0, "cheap");
}

#[tokio::test]
async fn an_explicit_override_that_cannot_be_served_is_an_error_not_a_fallthrough() {
    let w = world();
    let mut c = base();
    c.routing.cron = Some("fast".into());
    let q = |explicit: &'static str, raw_ok: bool, allowed: Option<&'static [String]>| ModelQuery {
        usage: "cron",
        profile: "bot",
        explicit: Some(explicit),
        explicit_raw_ok: raw_ok,
        allowed,
        ..Default::default()
    };
    // non déclaré : refusé (jamais ignoré au profit du routage)
    let e = resolve_model_for(&w.store, &c, &w.profiles, &q("ghost", false, None)).await;
    assert_eq!(e.unwrap_err(), ModelError::Unknown);
    // un job cron hérité garde son identifiant brut
    let r = resolve_model_for(&w.store, &c, &w.profiles, &q("vendor/raw", true, None))
        .await
        .unwrap();
    assert_eq!(
        (r.model.as_str(), r.source),
        ("vendor/raw", ModelSource::Explicit)
    );
    // jamais une URL, même « brute tolérée »
    let list: &'static [String] = Box::leak(Box::new(vec!["fast".to_owned()]));
    let e = resolve_model_for(&w.store, &c, &w.profiles, &q("big", true, Some(list))).await;
    assert_eq!(e.unwrap_err(), ModelError::NotAllowed);
    let e = resolve_model_for(
        &w.store,
        &c,
        &w.profiles,
        &q("vendor/raw", true, Some(list)),
    )
    .await;
    assert_eq!(e.unwrap_err(), ModelError::NotAllowed);
    let e = resolve_model_for(
        &w.store,
        &c,
        &w.profiles,
        &q("https://evil.example/v1", true, Some(list)),
    )
    .await;
    assert_eq!(e.unwrap_err(), ModelError::NotAllowed);
}

#[tokio::test]
async fn a_tier_the_profile_may_not_use_is_skipped_and_the_first_allowed_model_is_the_last_resort()
{
    let w = world();
    let mut c = base();
    c.routing.title = Some("big".into());
    c.default_model = Some("other".into());
    let allowed = ["fast".to_owned(), "cheap".to_owned()];
    let q = |usage: &'static str, object: Option<&'static str>| ModelQuery {
        usage,
        profile: "bot",
        object,
        allowed: Some(Box::leak(Box::new(allowed.clone()))),
        ..Default::default()
    };
    // routing.title = big n'est pas permis : on passe au modèle de l'objet s'il l'est
    let r = resolve_model_for(&w.store, &c, &w.profiles, &q("title", Some("cheap")))
        .await
        .unwrap();
    assert_eq!((r.model.as_str(), r.source), ("cheap", ModelSource::Object));
    // ni l'objet, ni le défaut global ne sont permis : le premier de la liste
    let r = resolve_model_for(&w.store, &c, &w.profiles, &q("title", Some("big")))
        .await
        .unwrap();
    assert_eq!(
        (r.model.as_str(), r.source),
        ("fast", ModelSource::AllowedFirst)
    );
    // un créneau vers un modèle non permis est ignoré aussi
    set_slot(&w, "title_generation", "other").await;
    let r = resolve_model_for(&w.store, &c, &w.profiles, &q("title", None))
        .await
        .unwrap();
    assert_eq!(r.source, ModelSource::AllowedFirst);
}

#[test]
fn allowed_matching_is_exact_on_declared_aliases_and_their_provider_ids() {
    let c = base();
    let list = ["fast".to_owned()];
    assert!(model_allowed(&c, None, "anything"));
    assert!(model_allowed(&c, Some(&list), "fast"));
    // l'identifiant d'un modèle permis (session ancienne) est permis
    assert!(model_allowed(&c, Some(&list), "fast-id"));
    for no in [
        "FAST",
        "big",
        "big-id",
        "vendor/raw",
        "",
        "https://x/fast",
        "fast ",
    ] {
        assert!(!model_allowed(&c, Some(&list), no), "{no:?}");
    }
    assert_eq!(declared_alias(&c, "fast-id", None).as_deref(), Some("fast"));
    assert_eq!(
        declared_alias(&c, "fast", Some("default")).as_deref(),
        Some("fast")
    );
    assert_eq!(declared_alias(&c, "fast", Some("elsewhere")), None);
}

// ---------------------------------------------------------------------------------------------
// Branchement : chaque usage câblé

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
        .uri(uri)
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
    let st = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn say(srv: &Srv, stored: &str, role: Role, text: &str) {
    srv.state
        .store
        .append_message(
            &SessionId(stored.into()),
            NewMessage {
                role,
                content: text.into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
}

async fn prompt(c: &mut Client, rt: &str, text: &str) -> Vec<Value> {
    support::send(
        c,
        50,
        "prompt.submit",
        json!({"session_id": rt, "text": text}),
    )
    .await;
    read_until(c, |f| {
        is_event(f, "message.complete") || is_event(f, "error")
    })
    .await
}

#[tokio::test]
async fn routing_title_names_the_session_with_its_model_and_nothing_without_it() {
    let srv = start_with(
        vec![(
            "recycle",
            vec![
                text("{\"title\": \"Recycle glass jars\"}"),
                text("{\"title\": \"Recycle glass jars\"}"),
            ],
        )],
        |c| {
            declare(c);
            c.routing.title = Some("fast".into());
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    support::send(
        &mut c,
        50,
        "prompt.submit",
        json!({"session_id": rt, "text": "recycle all my glass jars please"}),
    )
    .await;
    read_until(&mut c, |f| {
        is_event(f, "session.title") && f["params"]["payload"]["title"] == "Recycle glass jars"
    })
    .await;
    let m = ids(&srv, "recycle all");
    assert!(m.contains(&"fast-id".to_owned()), "{m:?}");
    assert!(m.contains(&"fake-model".to_owned()), "{m:?}"); // le tour lui-même

    // routing.default seul : pas de titre par modèle (pas de coût caché)
    let srv = start_with(vec![("recycle", vec![text("ok")])], |c| {
        declare(c);
        c.routing.default = Some("cheap".into());
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    prompt(&mut c, &rt, "recycle all my glass jars please").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(srv.fake.requests_for("You name chat sessions").is_empty());
}

#[tokio::test]
async fn routing_compression_summarizes_with_its_model_and_the_slot_beats_it() {
    let routes = || {
        vec![
            ("Conversation to summarize", vec![text("SUMMARY BY AUX")]),
            ("SUMMARY BY AUX", vec![text("final reply")]),
        ]
    };
    let tune = |c: &mut Config| {
        declare(c);
        c.models.get_mut("default").unwrap().context_window = Some(8_000);
        c.routing.compression = Some("cheap".into());
    };
    let srv = start_with(routes(), tune).await;
    let mut c = connect(&srv).await;
    let (rt, _) = long_chat(&srv, &mut c, 8).await;
    prompt(&mut c, &rt, "the real question").await;
    assert_eq!(
        srv.fake.requests_for("Conversation to summarize")[0]["model"],
        "cheap-id"
    );

    // le créneau auxiliaire du profil passe avant routing.compression
    let srv = start_with(routes(), tune).await;
    let r = rest(
        &srv,
        "POST",
        "/api/model/set",
        Some(json!({"scope":"auxiliary","task":"compression","provider":"default","model":"fast"})),
    )
    .await;
    assert_eq!(r.0, StatusCode::OK);
    let mut c = connect(&srv).await;
    let (rt, _) = long_chat(&srv, &mut c, 8).await;
    prompt(&mut c, &rt, "the real question").await;
    assert_eq!(
        srv.fake.requests_for("Conversation to summarize")[0]["model"],
        "fast-id"
    );
}

async fn long_chat(srv: &Srv, c: &mut Client, turns: usize) -> (String, String) {
    let (rt, stored) = create(c).await;
    for i in 0..turns {
        say(
            srv,
            &stored,
            Role::User,
            &format!("question {i} {} TAILMARK{i}", "w".repeat(3000)),
        )
        .await;
        say(srv, &stored, Role::Assistant, &format!("answer {i}")).await;
    }
    (rt, stored)
}

#[tokio::test]
async fn routing_delegation_gives_the_children_their_model() {
    let srv = start_with(
        vec![
            (
                "go",
                vec![delegate(json!([{"goal": "child A"}])), text("parent done")],
            ),
            ("child A", vec![text("child A result")]),
        ],
        |c| {
            declare(c);
            c.routing.delegation = Some("cheap".into());
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let _ = submit(&mut c, &rt).await;
    eventually("the child ran", || {
        !srv.fake.requests_for("child A").is_empty()
    })
    .await;
    // l'enfant tourne sur le modèle de routing.delegation, le parent sur le sien
    assert!(
        ids(&srv, "child A").iter().all(|m| m == "cheap-id"),
        "{:?}",
        ids(&srv, "child A")
    );
    assert_eq!(ids(&srv, "go")[0], "fake-model");
}

#[tokio::test]
async fn without_routing_the_children_keep_the_parents_model() {
    let srv = start_with(
        vec![
            (
                "go",
                vec![delegate(json!([{"goal": "child B"}])), text("parent done")],
            ),
            ("child B", vec![text("child B result")]),
        ],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let _ = submit(&mut c, &rt).await;
    eventually("the child ran", || {
        !srv.fake.requests_for("child B").is_empty()
    })
    .await;
    assert!(ids(&srv, "child B").iter().all(|m| m == "fake-model"));
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

async fn cron_job(srv: &Srv, name: &str, prompt: &str, model: Option<&str>) {
    srv.state
        .store
        .create_job(NewCronJob {
            name: name.into(),
            prompt: prompt.into(),
            schedule: "every 60m".into(),
            timezone: "Europe/Paris".into(),
            deliver: "local".into(),
            model: model.map(str::to_owned),
            provider: None,
            base_url: None,
            next_run_at: Some(now_ms() - 1_000),
        })
        .await
        .unwrap();
    srv.state.cron.wake();
}

#[tokio::test]
async fn routing_cron_serves_the_runs_and_the_jobs_own_model_beats_it() {
    let srv = start_with(
        vec![
            ("job-one", vec![text("one")]),
            ("job-two", vec![text("two")]),
            ("job-three", vec![text("three")]),
        ],
        |c| {
            declare(c);
            c.cron.enabled = true;
            c.routing.cron = Some("cheap".into());
        },
    )
    .await;
    cron_job(&srv, "one", "job-one: hi", None).await;
    cron_job(&srv, "two", "job-two: hi", Some("big")).await;
    // un job hérité avec un identifiant brut le garde tel quel
    cron_job(&srv, "three", "job-three: hi", Some("vendor/raw")).await;
    for n in ["job-one", "job-two", "job-three"] {
        eventually(n, || !srv.fake.requests_for(n).is_empty()).await;
    }
    assert_eq!(ids(&srv, "job-one"), ["cheap-id"]);
    assert_eq!(ids(&srv, "job-two"), ["big-id"]);
    assert_eq!(ids(&srv, "job-three"), ["vendor/raw"]);
}

#[tokio::test]
async fn without_routing_a_cron_run_uses_the_default_model_as_before() {
    let srv = start_with(vec![("job-four", vec![text("four")])], |c| {
        declare(c);
        c.cron.enabled = true;
    })
    .await;
    cron_job(&srv, "four", "job-four: hi", None).await;
    eventually("run", || !srv.fake.requests_for("job-four").is_empty()).await;
    assert_eq!(ids(&srv, "job-four"), ["fake-model"]);
}

// --- Kanban ----------------------------------------------------------------------------------

const K: &str = "/api/plugins/kanban";

async fn kanban_srv(
    routes: Vec<(&str, Vec<neo_testkit::Scripted>)>,
    tune: impl FnOnce(&mut Config),
) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(
        NewProfile {
            name: "coder".into(),
            ..Default::default()
        },
        &[],
    )
    .unwrap();
    let srv = start_in(dir, routes, tune).await;
    srv.state.kanban.set_retry_delay(Duration::ZERO);
    tokio::spawn(srv.state.kanban.clone().run());
    eventually("the dispatcher is active", || srv.state.kanban.active()).await;
    srv
}

/// The loop breaks triage tasks down on its own: it would use the model's only reply first.
async fn leave_triage_to_the_test(srv: &Srv) {
    let (st, r) = rest(
        srv,
        "PUT",
        &format!("{K}/orchestration"),
        Some(json!({"auto_decompose": false})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    // A look at the board that read the former setting may still be going: wait for the next one to begin, or it
    // could break down the task created just after.
    let seen = srv.state.kanban.ticks();
    srv.state.kanban.nudge();
    eventually("the next look has begun", || {
        srv.state.kanban.ticks() > seen
    })
    .await;
}

fn task(title: &str, model: Option<&str>) -> NewKanbanTask {
    NewKanbanTask {
        board: "default".into(),
        title: title.into(),
        assignee: Some("coder".into()),
        model_override: model.map(str::to_owned),
        ..Default::default()
    }
}

async fn done(srv: &Srv, id: &str) -> neo_store::KanbanTask {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let t = srv.state.store.kanban_get_task(id).await.unwrap();
        if t.status == "done" || t.status == "blocked" {
            return t;
        }
        assert!(tokio::time::Instant::now() < deadline, "{t:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn routing_kanban_serves_the_workers_and_the_tasks_override_beats_it() {
    let srv = kanban_srv(
        vec![
            ("work-one", vec![text("one done")]),
            ("work-two", vec![text("two done")]),
            ("work-three", vec![text("three done")]),
        ],
        |c| {
            declare(c);
            c.routing.kanban = Some("cheap".into());
        },
    )
    .await;
    let store = &srv.state.store;
    let a = store
        .kanban_create_task(task("work-one", None))
        .await
        .unwrap();
    let b = store
        .kanban_create_task(task("work-two", Some("big")))
        .await
        .unwrap();
    // l'identifiant fournisseur d'un modèle déclaré désigne son alias
    let c3 = store
        .kanban_create_task(task("work-three", Some("other-id")))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    for id in [&a.id, &b.id, &c3.id] {
        assert_eq!(done(&srv, id).await.status, "done");
    }
    assert_eq!(ids(&srv, "work-one"), ["cheap-id"]);
    assert_eq!(ids(&srv, "work-two"), ["big-id"]);
    assert_eq!(ids(&srv, "work-three"), ["other-id"]);
}

#[tokio::test]
async fn an_undeclared_kanban_override_still_fails_the_run_with_a_clear_reason() {
    let srv = kanban_srv(vec![("work-four", vec![text("never")])], |c| {
        declare(c);
        c.routing.kanban = Some("cheap".into());
    })
    .await;
    let t = srv
        .state
        .store
        .kanban_create_task(task("work-four", Some("ghost-model")))
        .await
        .unwrap();
    srv.state.kanban.nudge();
    let detail = loop {
        let d = srv.state.store.kanban_detail(&t.id).await.unwrap();
        if d.runs.first().is_some_and(|r| r.error.is_some()) {
            break d;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let err = detail.runs[0].error.clone().unwrap();
    assert!(err.contains("not declared"), "{err}");
    // le routage n'a pas pris le relais d'une surcharge refusée
    assert!(srv.fake.requests_for("work-four").is_empty());
}

#[tokio::test]
async fn routing_orchestrator_serves_the_triage_calls() {
    let srv = kanban_srv(
        vec![(
            "rough idea",
            vec![text(
                &json!({"title": "Add a dark mode", "body": "**Goal** dark"}).to_string(),
            )],
        )],
        |c| {
            declare(c);
            c.routing.orchestrator = Some("big".into());
        },
    )
    .await;
    leave_triage_to_the_test(&srv).await;
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "rough idea".into(),
            triage: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let (st, r) = rest(
        &srv,
        "POST",
        &format!("{K}/tasks/{}/specify", t.id),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(specify_ids(&srv, "rough idea"), ["big-id"]);
}

#[tokio::test]
async fn without_routing_the_orchestrator_keeps_the_profile_model() {
    let srv = kanban_srv(
        vec![(
            "rough idea two",
            vec![text(&json!({"title": "T", "body": "B"}).to_string())],
        )],
        declare,
    )
    .await;
    leave_triage_to_the_test(&srv).await;
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "rough idea two".into(),
            triage: true,
            ..Default::default()
        })
        .await
        .unwrap();
    rest(
        &srv,
        "POST",
        &format!("{K}/tasks/{}/specify", t.id),
        Some(json!({})),
    )
    .await;
    assert_eq!(specify_ids(&srv, "rough idea two"), ["fake-model"]);
}

// ---------------------------------------------------------------------------------------------
// API de l'app

#[tokio::test]
async fn model_auxiliary_reports_the_effective_model_per_slot() {
    let srv = start_with(vec![], |c| {
        declare(c);
        c.routing.title = Some("fast".into());
        c.routing.vision = Some("big".into());
        c.default_model = Some("other".into());
    })
    .await;
    let (st, aux) = rest(&srv, "GET", "/api/model/auxiliary", None).await;
    assert_eq!(st, StatusCode::OK);
    let row = |t: &str| {
        aux["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["task"] == t)
            .unwrap()
            .clone()
    };
    // la forme lue par l'app ne change pas
    let title = row("title_generation");
    assert_eq!(title["provider"], "auto");
    assert_eq!(title["model"], "");
    // le modèle effectif vient du routage, puis du défaut
    assert_eq!(title["effective"]["alias"], "fast");
    assert_eq!(title["effective"]["model"], "fast-id");
    assert_eq!(title["effective"]["source"], "routing");
    assert_eq!(row("vision")["effective"]["alias"], "big");
    assert_eq!(row("compression")["effective"]["alias"], "other");
    assert_eq!(row("compression")["effective"]["source"], "default");
    assert_eq!(aux["routing"]["title"], "fast");
    // un créneau réglé passe avant le routage
    let r = rest(
        &srv,
        "POST",
        "/api/model/set",
        Some(json!({"scope":"auxiliary","task":"title_generation","provider":"default","model":"cheap"})),
    )
    .await;
    assert_eq!(r.0, StatusCode::OK);
    let (_, aux) = rest(&srv, "GET", "/api/model/auxiliary", None).await;
    let t = aux["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["task"] == "title_generation")
        .unwrap()
        .clone();
    assert_eq!(t["effective"]["alias"], "cheap");
    assert_eq!(t["effective"]["source"], "slot");
}

#[tokio::test]
async fn a_failed_cheap_child_is_rerun_once_on_the_parents_model() {
    let srv = start_with(
        vec![
            (
                "go",
                vec![delegate(json!([{"goal": "child F"}])), text("parent done")],
            ),
            // The first attempt (cheap model) fails for good; the rerun (parent's model) answers.
            (
                "child F",
                vec![neo_testkit::Scripted::Status(400), text("rescued")],
            ),
        ],
        |c| {
            declare(c);
            c.routing.delegation = Some("cheap".into());
            c.delegation.fallback = true;
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let _ = submit(&mut c, &rt).await;
    eventually("the child was rerun", || {
        srv.fake.requests_for("child F").len() >= 2
    })
    .await;
    assert_eq!(ids(&srv, "child F"), ["cheap-id", "fake-model"]);
}

#[tokio::test]
async fn without_the_fallback_a_failed_child_is_not_rerun() {
    let srv = start_with(
        vec![
            (
                "go",
                vec![delegate(json!([{"goal": "child G"}])), text("parent done")],
            ),
            (
                "child G",
                vec![neo_testkit::Scripted::Status(400), text("never asked")],
            ),
        ],
        |c| {
            declare(c);
            c.routing.delegation = Some("cheap".into());
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let _ = submit(&mut c, &rt).await;
    eventually("the child ran", || {
        !srv.fake.requests_for("child G").is_empty()
    })
    .await;
    assert_eq!(ids(&srv, "child G"), ["cheap-id"]);
}
