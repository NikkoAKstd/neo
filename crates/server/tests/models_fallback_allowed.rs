//! Lot Modèles : secours élargi de bout en bout (événement visible par l'app, déclencheurs,
//! fenêtre plus grande, refroidissement, flux commencé) et liste de modèles autorisés par profil
//! (`models.allowed` : sessions, secours, `config.set model`, REST, Kanban, gel avec la session).
#![cfg(unix)]

mod support;

use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{Config, ModelEntry};
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{NewKanbanTask, SessionId};
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

fn model(id: &str, window: Option<u64>, fallbacks: &[&str]) -> ModelEntry {
    ModelEntry {
        provider: "default".into(),
        model: id.into(),
        fallbacks: fallbacks.iter().map(|s| (*s).to_owned()).collect(),
        context_window: window,
        ..Default::default()
    }
}

/// `fast` (secours : `cheap`, `big`), `cheap` (assez grand pour la requête d'un test), `big` (grande fenêtre).
fn declare(c: &mut Config) {
    c.models
        .insert("default".into(), model("fake-model", None, &[]));
    c.models.insert(
        "fast".into(),
        model("fast-id", Some(8_000), &["cheap", "big"]),
    );
    c.models
        .insert("cheap".into(), model("cheap-id", Some(50_000), &[]));
    c.models
        .insert("big".into(), model("big-id", Some(100_000), &[]));
    c.default_model = Some("fast".into());
}

fn ids(srv: &Srv, needle: &str) -> Vec<String> {
    srv.fake
        .requests_for(needle)
        .iter()
        .map(|r| r["model"].as_str().unwrap().to_owned())
        .collect()
}

async fn ask(c: &mut Client, rt: &str, text: &str) -> Vec<Value> {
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

fn fallback_events(frames: &[Value]) -> Vec<Value> {
    frames
        .iter()
        .filter(|f| is_event(f, "status.update") && f["params"]["payload"]["kind"] == "fallback")
        .map(|f| f["params"]["payload"].clone())
        .collect()
}

fn final_text(frames: &[Value]) -> String {
    find(frames, |f| is_event(f, "message.complete"))["params"]["payload"]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

fn too_long() -> Scripted {
    Scripted::Error {
        status: 400,
        body: r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#.into(),
    }
}

// ---------------------------------------------------------------------------------------------
// Secours de bout en bout

#[tokio::test]
async fn a_500_falls_back_and_the_app_is_told_why() {
    let srv = start_with(
        vec![("ask-a", vec![Scripted::Status(500), text("spare answer")])],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-a").await;
    assert_eq!(final_text(&frames), "spare answer");
    assert_eq!(ids(&srv, "ask-a"), ["fast-id", "cheap-id"]);
    // `status.update` de type `other` (kind fallback) : le format de l'événement garde ses noms de
    // modèles déclarés, plus la raison.
    let ev = fallback_events(&frames);
    assert_eq!(ev.len(), 1, "{frames:#?}");
    assert_eq!(
        (
            ev[0]["from"].as_str(),
            ev[0]["to"].as_str(),
            ev[0]["reason"].as_str()
        ),
        (Some("fast"), Some("cheap"), Some("server_error"))
    );
    let shown = ev[0]["text"].as_str().unwrap();
    assert!(shown.contains("fast") && shown.contains("cheap") && shown.contains("server_error"));
    // ni identifiant fournisseur, ni URL, ni clé
    assert!(!shown.contains("-id") && !shown.contains("http"));
}

#[tokio::test]
async fn a_fallback_too_small_for_the_request_is_skipped() {
    let srv = start_with(
        vec![("ask-small", vec![Scripted::Status(500), text("from big")])],
        |c| {
            declare(c);
            c.models.get_mut("cheap").unwrap().context_window = Some(2_000);
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert_eq!(final_text(&ask(&mut c, &rt, "ask-small").await), "from big");
    assert_eq!(ids(&srv, "ask-small"), ["fast-id", "big-id"]);
}

#[tokio::test]
async fn what_a_fallback_answers_is_counted_under_its_name() {
    let srv = start_with(
        vec![(
            "ask-count",
            vec![Scripted::Status(500), text("one"), text("two")],
        )],
        |c| {
            declare(c);
            c.fallback.cooldown_secs = 0;
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    ask(&mut c, &rt, "ask-count").await;
    let used = |srv: &Srv| {
        let (store, id) = (srv.state.store.clone(), SessionId(stored.clone()));
        async move {
            let by_model = store.session_models_usage(&id).await.unwrap();
            by_model.into_iter().map(|(m, _)| m).collect::<Vec<_>>()
        }
    };
    // The failed call reported nothing; the one that answered is not put on the model asked for.
    assert_eq!(used(&srv).await, ["cheap"]);
    ask(&mut c, &rt, "ask-count").await;
    let mut both = used(&srv).await;
    both.sort();
    assert_eq!(both, ["cheap", "fast"]);
}

#[tokio::test]
async fn the_429_behaviour_is_unchanged_and_names_its_reason() {
    let srv = start_with(
        vec![("ask-b", vec![Scripted::Status(429), text("after 429")])],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-b").await;
    assert_eq!(final_text(&frames), "after 429");
    assert_eq!(fallback_events(&frames)[0]["reason"], "rate_limit");
}

#[tokio::test]
async fn auth_does_not_fall_back_by_default_but_does_when_asked() {
    // 401 : par défaut une clé périmée n'est pas masquée par un secours.
    let srv = start_with(
        vec![("ask-c", vec![Scripted::Status(401), text("never")])],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-c").await;
    assert!(frames.iter().any(|f| is_event(f, "error")), "{frames:#?}");
    assert_eq!(ids(&srv, "ask-c"), ["fast-id"]);
    assert!(fallback_events(&frames).is_empty());
    // avec `auth` dans `fallback.on` : bascule.
    let srv = start_with(
        vec![("ask-d", vec![Scripted::Status(401), text("spare")])],
        |c| {
            declare(c);
            c.fallback.on = vec!["rate_limit".into(), "auth".into()];
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-d").await;
    assert_eq!(final_text(&frames), "spare");
    assert_eq!(fallback_events(&frames)[0]["reason"], "auth");
}

#[tokio::test]
async fn a_model_with_its_own_triggers_ignores_the_global_ones() {
    let srv = start_with(
        vec![("ask-e", vec![Scripted::Status(500), text("never")])],
        |c| {
            declare(c);
            // Sinon le 500 serait retenté sur `fast` lui-même.
            c.fallback.transient_retries = 0;
            c.models.get_mut("fast").unwrap().fallback_on = Some(vec!["auth".into()]);
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-e").await;
    assert!(frames.iter().any(|f| is_event(f, "error")));
    assert_eq!(ids(&srv, "ask-e"), ["fast-id"]);
}

#[tokio::test]
async fn context_exceeded_goes_to_the_first_model_with_a_larger_window() {
    let srv = start_with(vec![("ask-f", vec![too_long(), text("big answer")])], |c| {
        declare(c);
        c.fallback.on = vec!["context_exceeded".into()];
        // le premier secours est plus petit : sauté
        c.models.get_mut("cheap").unwrap().context_window = Some(4_000);
        c.compression.enabled = false;
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-f").await;
    assert_eq!(final_text(&frames), "big answer");
    assert_eq!(ids(&srv, "ask-f"), ["fast-id", "big-id"]);
    assert_eq!(fallback_events(&frames)[0]["to"], "big");
    assert_eq!(fallback_events(&frames)[0]["reason"], "context_exceeded");
}

#[tokio::test]
async fn a_failing_model_is_left_alone_for_the_cooldown_then_the_chain_is_not_replayed() {
    let srv = start_with(
        vec![(
            "ask-g",
            vec![Scripted::Status(500), text("one"), text("two")],
        )],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert_eq!(final_text(&ask(&mut c, &rt, "ask-g").await), "one");
    assert_eq!(final_text(&ask(&mut c, &rt, "again").await), "two");
    // le second tour part directement au secours : fast n'est pas retapé
    assert_eq!(ids(&srv, "ask-g"), ["fast-id", "cheap-id", "cheap-id"]);
}

#[tokio::test]
async fn a_stream_that_started_is_not_replayed_on_another_model() {
    let srv = start_with(
        vec![(
            "ask-h",
            vec![
                Scripted::Cut {
                    after_chunks: 1,
                    chunks: vec!["part".into(), "ial".into()],
                },
                text("must not be asked"),
            ],
        )],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-h").await;
    // une réponse partielle est une erreur normale : un seul appel, aucun événement de bascule
    assert_eq!(ids(&srv, "ask-h"), ["fast-id"]);
    assert!(fallback_events(&frames).is_empty());
    assert!(!final_text_or_empty(&frames).contains("must not"));
}

fn final_text_or_empty(frames: &[Value]) -> String {
    frames
        .iter()
        .find(|f| is_event(f, "message.complete"))
        .and_then(|f| f["params"]["payload"]["text"].as_str())
        .unwrap_or("")
        .to_owned()
}

// ---------------------------------------------------------------------------------------------
// Liste de modèles autorisés par profil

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

fn make_profile(dir: &std::path::Path, name: &str, yaml: &str) {
    let reg = ProfileRegistry::new(dir);
    reg.create(
        NewProfile {
            name: name.into(),
            ..Default::default()
        },
        &[],
    )
    .unwrap();
    std::fs::write(reg.dir(name).join("config.yaml"), yaml).unwrap();
}

/// Un profil `bot` limité à `fast` et `cheap`, sous le global de `declare`.
async fn restricted(routes: Vec<(&str, Vec<Scripted>)>, tune: impl FnOnce(&mut Config)) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    make_profile(
        dir.path(),
        "bot",
        "default_model: fast\nmodels:\n  allowed: [fast, cheap]\n",
    );
    start_in(dir, routes, |c| {
        declare(c);
        tune(c);
    })
    .await
}

async fn create_in(c: &mut Client, profile: &str) -> (String, String) {
    let r = call(
        c,
        1,
        "session.create",
        json!({"cols": 96, "profile": profile}),
    )
    .await;
    (
        r["result"]["session_id"].as_str().unwrap().to_owned(),
        r["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

async fn set_model(c: &mut Client, rt: &str, model: &str) -> Value {
    call(
        c,
        7,
        "config.set",
        json!({"session_id": rt, "key": "model", "value": model}),
    )
    .await
}

#[tokio::test]
async fn config_set_model_and_session_mutate_refuse_a_model_outside_the_list() {
    let srv = restricted(vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create_in(&mut c, "bot").await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.clone()))
        .await
        .unwrap();
    assert_eq!(rec.model, "fast");

    // refus clair, rien n'est changé
    for bad in [
        "big",
        "big-id",
        "vendor/raw",
        "default",
        "FAST",
        "https://evil.example/v1",
    ] {
        let r = set_model(&mut c, &rt, bad).await;
        assert_eq!(r["error"]["code"], 4002, "{bad}: {r}");
        let m = r["error"]["message"].as_str().unwrap();
        assert!(
            m.contains("not allowed") || m.contains("not declared"),
            "{bad}: {m}"
        );
    }
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.clone()))
        .await
        .unwrap();
    assert_eq!(rec.model, "fast");

    // permis : l'alias, ou l'identifiant d'un alias permis (qui s'enregistre sous son alias)
    assert_eq!(
        set_model(&mut c, &rt, "cheap").await["result"]["value"],
        "cheap"
    );
    assert_eq!(
        set_model(&mut c, &rt, "fast-id").await["result"]["value"],
        "fast"
    );
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.clone()))
        .await
        .unwrap();
    assert_eq!(rec.model, "fast");

    // session.mutate model passe par le même contrôle
    let r = call(
        &mut c,
        8,
        "session.mutate",
        json!({"session_id": stored, "operation": "model", "payload": {"model": "big"}}),
    )
    .await;
    assert!(r["error"].is_object(), "{r}");
    let r = call(
        &mut c,
        9,
        "session.mutate",
        json!({"session_id": stored, "operation": "model", "payload": {"model": "cheap"}}),
    )
    .await;
    assert_eq!(r["result"]["model"], "cheap", "{r}");
}

#[tokio::test]
async fn a_profile_without_a_list_and_the_default_profile_behave_as_before() {
    let srv = restricted(vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await; // profil `default`
    for m in ["big", "vendor/raw", "cheap"] {
        let r = set_model(&mut c, &rt, m).await;
        assert_eq!(r["result"]["value"], m, "{r}");
    }
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rec.model, "cheap");
    // un profil sans surcharge : session sans politique gelée, tout est permis
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "plain", "default_model: fast\n");
    let srv = start_in(dir, vec![], declare).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create_in(&mut c, "plain").await;
    assert_eq!(
        set_model(&mut c, &rt, "big").await["result"]["value"],
        "big"
    );
    assert!(srv
        .state
        .store
        .session_policy(&SessionId(stored))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn the_default_model_of_a_profile_outside_its_list_gives_way_to_the_first_allowed() {
    let dir = tempfile::tempdir().unwrap();
    // la liste est écrite à la main sans `default_model` : le modèle global (`fast`) est permis
    make_profile(dir.path(), "a", "models:\n  allowed: [cheap, fast]\n");
    // modèle global NON permis : le premier de la liste
    make_profile(dir.path(), "b", "models:\n  allowed: [big, cheap]\n");
    let srv = start_in(dir, vec![], declare).await;
    let mut c = connect(&srv).await;
    let (_, a) = create_in(&mut c, "a").await;
    let (_, b) = create_in(&mut c, "b").await;
    let model = |id: String| {
        let s = srv.state.store.clone();
        async move { s.get_session(&SessionId(id)).await.unwrap().model }
    };
    assert_eq!(model(a).await, "fast");
    assert_eq!(model(b).await, "big");
}

#[tokio::test]
async fn the_fallbacks_of_a_restricted_profile_stay_inside_its_list() {
    // `fast` a pour secours `cheap` puis `big` ; le profil n'a pas `big`.
    let srv = restricted(
        vec![(
            "ask-i",
            vec![Scripted::Status(500), Scripted::Status(500), text("never")],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create_in(&mut c, "bot").await;
    let frames = ask(&mut c, &rt, "ask-i").await;
    // fast puis cheap, jamais big
    assert_eq!(ids(&srv, "ask-i"), ["fast-id", "cheap-id"]);
    assert!(frames.iter().any(|f| is_event(f, "error")));
    assert!(!ids(&srv, "ask-i").contains(&"big-id".to_owned()));
    // le profil `default` garde toute la chaîne
    let srv = start_with(
        vec![(
            "ask-j",
            vec![
                Scripted::Status(500),
                Scripted::Status(500),
                text("big served"),
            ],
        )],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = ask(&mut c, &rt, "ask-j").await;
    assert_eq!(final_text(&frames), "big served");
    assert_eq!(ids(&srv, "ask-j"), ["fast-id", "cheap-id", "big-id"]);
}

#[tokio::test]
async fn a_session_whose_model_is_not_allowed_is_refused_before_any_request() {
    let srv = restricted(vec![("ask-k", vec![text("never")])], |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create_in(&mut c, "bot").await;
    // le modèle est changé hors du chemin contrôlé (base de données)
    srv.state
        .store
        .set_session_model(&SessionId(stored), "big")
        .await
        .unwrap();
    let frames = ask(&mut c, &rt, "ask-k").await;
    let err = find(&frames, |f| is_event(f, "error"));
    assert!(
        err["params"]["payload"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("not allowed"),
        "{err}"
    );
    assert!(srv.fake.requests_for("ask-k").is_empty());
}

#[tokio::test]
async fn the_list_is_frozen_with_the_session() {
    let srv = restricted(vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create_in(&mut c, "bot").await;
    // la liste du profil est ensuite ÉLARGIE à la main : la session déjà ouverte garde la sienne
    std::fs::write(
        srv._dir.path().join("profiles/bot/config.yaml"),
        "default_model: fast\nmodels:\n  allowed: [fast, cheap, big]\n",
    )
    .unwrap();
    let r = set_model(&mut c, &rt, "big").await;
    assert_eq!(r["error"]["code"], 4002, "{r}");
    // ... ou SUPPRIMÉE : toujours gelée
    std::fs::write(
        srv._dir.path().join("profiles/bot/config.yaml"),
        "default_model: fast\n",
    )
    .unwrap();
    assert_eq!(set_model(&mut c, &rt, "big").await["error"]["code"], 4002);
    // une nouvelle session suit le fichier
    let (rt2, _) = create_in(&mut c, "bot").await;
    assert_eq!(
        set_model(&mut c, &rt2, "big").await["result"]["value"],
        "big"
    );
    // la politique gelée contient la liste
    let json = srv
        .state
        .store
        .session_policy(&SessionId(stored))
        .await
        .unwrap()
        .unwrap();
    assert!(
        json.contains("\"allowed_models\":[\"fast\",\"cheap\"]"),
        "{json}"
    );
}

#[tokio::test]
async fn model_options_lists_only_the_allowed_models_of_the_profile() {
    let srv = restricted(vec![], |_| {}).await;
    let listed = |v: &Value| -> Vec<String> {
        let mut out: Vec<String> = v["providers"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|p| p["models"].as_array().unwrap().iter())
            .map(|m| m.as_str().unwrap().to_owned())
            .collect();
        out.sort();
        out
    };
    let (st, bot) = rest(&srv, "GET", "/api/model/options?profile=bot", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(listed(&bot), ["cheap-id", "fast-id"]);
    assert_eq!(bot["model"], "fast-id");
    // le profil par défaut voit tout, et la forme n'a pas changé
    let (_, all) = rest(&srv, "GET", "/api/model/options", None).await;
    assert_eq!(
        listed(&all),
        ["big-id", "cheap-id", "fake-model", "fast-id"]
    );
    for k in [
        "slug",
        "name",
        "is_current",
        "models",
        "total_models",
        "authenticated",
    ] {
        assert!(all["providers"][0].get(k).is_some(), "{k}");
    }
}

#[tokio::test]
async fn model_set_refuses_a_model_outside_the_list_for_main_and_auxiliary() {
    let srv = restricted(vec![], |_| {}).await;
    let set = |b: Value| rest(&srv, "POST", "/api/model/set", Some(b));
    // principal
    let r =
        set(json!({"profile":"bot","scope":"main","provider":"default","model":"big-id"})).await;
    assert_eq!(r.0, StatusCode::BAD_REQUEST, "{}", r.1);
    assert!(r.1.to_string().contains("not allowed"), "{}", r.1);
    let r =
        set(json!({"profile":"bot","scope":"main","provider":"default","model":"cheap-id"})).await;
    assert_eq!(r.0, StatusCode::OK, "{}", r.1);
    // créneau auxiliaire
    for task in ["compression", "title_generation"] {
        let r = set(json!({"profile":"bot","scope":"auxiliary","task":task,"provider":"default","model":"big"})).await;
        assert_eq!(r.0, StatusCode::BAD_REQUEST, "{task}: {}", r.1);
        let r = set(json!({"profile":"bot","scope":"auxiliary","task":task,"provider":"default","model":"fast"})).await;
        assert_eq!(r.0, StatusCode::OK, "{task}: {}", r.1);
    }
    // « auto » (suit le modèle principal) reste permis ; le profil par défaut n'est pas limité
    let r = set(
        json!({"profile":"bot","scope":"auxiliary","task":"vision","provider":"auto","model":""}),
    )
    .await;
    assert_eq!(r.0, StatusCode::OK);
    let r =
        set(json!({"scope":"auxiliary","task":"compression","provider":"default","model":"big"}))
            .await;
    assert_eq!(r.0, StatusCode::OK);
}

#[tokio::test]
async fn a_slot_set_before_the_list_is_ignored_when_it_is_not_allowed() {
    let srv = restricted(vec![], |c| c.routing.title = Some("big".into())).await;
    // le créneau est écrit directement (avant qu'une liste existe) : il désigne `big`, non permis
    srv.state
        .store
        .merge_profile_settings(
            "bot",
            json!({"auxiliary": {"compression": {"provider": "default", "model": "big"}}})
                .as_object()
                .unwrap()
                .clone(),
        )
        .await
        .unwrap();
    let (_, aux) = rest(&srv, "GET", "/api/model/auxiliary?profile=bot", None).await;
    let row = |t: &str| {
        aux["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["task"] == t)
            .unwrap()
            .clone()
    };
    // ni le créneau ni routing.title ne sortent de la liste du profil : retombée sur `fast`
    assert_eq!(row("compression")["effective"]["alias"], "fast");
    assert_eq!(row("title_generation")["effective"]["alias"], "fast");
}

const K: &str = "/api/plugins/kanban";

#[tokio::test]
async fn a_kanban_override_outside_the_list_is_refused_at_creation_and_at_the_run() {
    let srv = restricted(vec![("task-x", vec![text("done x")])], |_| {}).await;
    let (st, r) = rest(
        &srv,
        "POST",
        &format!("{K}/tasks"),
        Some(json!({"title": "task-bad", "assignee": "bot", "model_override": "big"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{r}");
    assert!(r.to_string().contains("not allowed"), "{r}");
    let (st, _) = rest(
        &srv,
        "POST",
        &format!("{K}/tasks"),
        Some(json!({"title": "task-ok", "assignee": "bot", "model_override": "cheap", "triage": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    // un `model_override` posé hors REST (outil, base) est refusé au démarrage du worker
    tokio::spawn(srv.state.kanban.clone().run());
    eventually("dispatcher", || srv.state.kanban.active()).await;
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "task-x".into(),
            assignee: Some("bot".into()),
            model_override: Some("big".into()),
            ..Default::default()
        })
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
    assert!(err.contains("not allowed"), "{err}");
    assert!(srv.fake.requests_for("task-x").is_empty());
}

#[tokio::test]
async fn a_kanban_worker_of_a_restricted_profile_never_leaves_the_list() {
    // routing.kanban désigne `big`, que `bot` ne peut pas utiliser : le worker prend le modèle du profil
    let srv = restricted(vec![("task-y", vec![text("done y")])], |c| {
        c.routing.kanban = Some("big".into());
    })
    .await;
    tokio::spawn(srv.state.kanban.clone().run());
    eventually("dispatcher", || srv.state.kanban.active()).await;
    let t = srv
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "task-y".into(),
            assignee: Some("bot".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    srv.state.kanban.nudge();
    eventually("the worker ran", || {
        !srv.fake.requests_for("task-y").is_empty()
    })
    .await;
    assert_eq!(ids(&srv, "task-y"), ["fast-id"]);
    let _ = t;
}

#[tokio::test]
async fn profiles_configure_accepts_models_allowed_and_session_info_says_it() {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "bot", "default_model: fast\n");
    let srv = start_in(dir, vec![], declare).await;
    let mut c = connect(&srv).await;
    // refus d'un alias inconnu : raison donnée, rien n'est écrit
    let r = call(
        &mut c,
        3,
        "profiles.configure",
        json!({"name": "bot", "permissions": {"models": {"allowed": ["fast", "ghost"]}}}),
    )
    .await;
    assert_eq!(r["result"]["applied"]["permissions"], false, "{r}");
    assert!(r["result"]["permissions_error"]
        .as_str()
        .unwrap()
        .contains("ghost"));
    // une liste valide s'écrit et se lit
    let r = call(
        &mut c,
        4,
        "profiles.configure",
        json!({"name": "bot", "permissions": {"models": {"allowed": ["fast", "cheap"]}}}),
    )
    .await;
    assert_eq!(r["result"]["applied"]["permissions"], true, "{r}");
    let d = call(&mut c, 5, "profiles.describe", json!({"name": "bot"})).await;
    assert_eq!(
        d["result"]["permissions"]["effective"]["models"]["allowed"],
        json!(["fast", "cheap"]),
        "{d}"
    );
    // un modèle par défaut qui sortirait de la liste est refusé aussi
    let r = call(
        &mut c,
        6,
        "profiles.configure",
        json!({"name": "bot", "permissions": {"models": {"allowed": ["cheap"]}}}),
    )
    .await;
    assert_eq!(r["result"]["applied"]["permissions"], false, "{r}");
    // session.info annonce la liste, seulement pour ce profil
    let (_, stored) = create_in(&mut c, "bot").await;
    let info = info_of(&mut c, &stored).await;
    assert_eq!(
        info["permissions"]["models"]["allowed"],
        json!(["fast", "cheap"])
    );
    assert_eq!(info["model"], "fast");
    let (_, stored0) = create(&mut c).await;
    let info0 = info_of(&mut c, &stored0).await;
    assert!(info0.get("permissions").is_none(), "{info0}");
}

async fn info_of(c: &mut Client, stored: &str) -> Value {
    let r = call(
        c,
        9,
        "session.resume",
        json!({"session_id": stored, "cols": 96}),
    )
    .await;
    r["result"]["info"].clone()
}
