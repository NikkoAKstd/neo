//! `compare.*` : une question à plusieurs modèles côte à côte, puis la conversation continue avec la
//! réponse gardée. L'identifiant du modèle de la requête choisit la réponse du faux fournisseur.
#![cfg(unix)]

mod support;

use neo_store::config::{Config, ModelEntry};
use neo_store::{Role, SessionId};
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

const QUESTION: &str = "Which port does the proxy use?";

fn declare(c: &mut Config) {
    for (alias, id, price) in [
        ("fast", "fast-id", Some(1.0)),
        ("big", "big-id", Some(100.0)),
        ("free", "free-id", None),
    ] {
        c.models.insert(
            alias.into(),
            ModelEntry {
                provider: "default".into(),
                model: id.into(),
                price_input: price,
                price_output: price,
                // Jamais essayé : une comparaison montre le modèle demandé, ou son erreur.
                fallbacks: if alias == "fast" {
                    vec!["free".into()]
                } else {
                    vec![]
                },
                ..Default::default()
            },
        );
    }
}

fn error(r: &Value) -> (i64, String) {
    (
        r["error"]["code"].as_i64().unwrap_or_default(),
        r["error"]["message"].as_str().unwrap_or_default().into(),
    )
}

async fn begin(c: &mut Client, rt: &str, models: &[&str]) -> Value {
    call(
        c,
        10,
        "compare.start",
        json!({"session_id": rt, "text": QUESTION, "models": models}),
    )
    .await
}

/// Lit jusqu'à ce que toutes les réponses soient finies : l'état final, et les morceaux reçus.
async fn finished(c: &mut Client) -> (Value, Vec<Value>) {
    let frames = read_until(c, |f| {
        is_event(f, "compare.update")
            && f["params"]["payload"]["answers"]
                .as_array()
                .is_some_and(|a| a.iter().all(|x| x["status"] != "running"))
    })
    .await;
    let deltas = frames
        .iter()
        .filter(|f| is_event(f, "compare.delta"))
        .map(|f| f["params"]["payload"].clone())
        .collect();
    (frames.last().unwrap()["params"]["payload"].clone(), deltas)
}

async fn rows(srv: &Srv, stored: &str) -> Vec<(Role, String)> {
    srv.state
        .store
        .load_messages(&SessionId(stored.into()))
        .await
        .unwrap()
        .into_iter()
        .map(|m| (m.role, m.content))
        .collect()
}

async fn model_of(srv: &Srv, stored: &str) -> String {
    let id = SessionId(stored.into());
    srv.state.store.get_session(&id).await.unwrap().model
}

#[tokio::test]
async fn two_models_answer_and_the_conversation_goes_on_with_the_chosen_one() {
    let srv = start_with(
        vec![
            ("model:fake-model", vec![text("hello you")]),
            (
                "model:fast-id",
                vec![Scripted::Text(vec![
                    "Port é".into(),
                    "😀 80".into(),
                    "80".into(),
                ])],
            ),
            ("model:big-id", vec![text("8080, by default"), text("yes")]),
        ],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hello"}),
    )
    .await;
    read_until(&mut c, is_idle).await;

    let r = begin(&mut c, &rt, &["fast", "big-id"]).await;
    let state = &r["result"];
    assert_eq!(state["question"], QUESTION, "{r}");
    assert_eq!(state["answers"][0]["status"], "running");
    let (end, deltas) = finished(&mut c).await;
    let (a, b) = (&end["answers"][0], &end["answers"][1]);
    assert_eq!(
        (&a["model"], &a["status"]),
        (&json!("fast"), &json!("done"))
    );
    assert_eq!(a["text"], "Port é😀 8080");
    assert_eq!(b["text"], "8080, by default");
    // 10 jetons lus et 3 écrits à 1 $ le million ; 10 et 1 à 100 $.
    assert!(
        (a["cost_usd"].as_f64().unwrap() - 13e-6).abs() < 1e-12,
        "{a}"
    );
    assert!(
        (b["cost_usd"].as_f64().unwrap() - 11e-4).abs() < 1e-12,
        "{b}"
    );
    assert!(a["seconds"].as_f64().unwrap() >= 0.0);
    // Chaque morceau dit où il commence, dans l'unité du navigateur (UTF-16).
    let at: Vec<u64> = deltas
        .iter()
        .filter(|d| d["index"] == 0)
        .map(|d| d["at"].as_u64().unwrap())
        .collect();
    assert_eq!(at, [0, 6, 11]);

    // Les deux ont vu la conversation et la question, sans outil ; rien n'est encore écrit.
    for id in ["fast-id", "big-id"] {
        let reqs = srv.fake.requests();
        let q = reqs.iter().find(|r| r["model"] == id).unwrap();
        let m = q["messages"].as_array().unwrap();
        assert!(q["tools"].is_null(), "{q}");
        assert_eq!(m.last().unwrap()["content"], QUESTION);
        assert!(m[0]["content"].as_str().unwrap().contains("No tool"));
        assert!(q["messages"].to_string().contains("hello you"));
    }
    assert_eq!(rows(&srv, &stored).await.len(), 2);

    // Une page rechargée retrouve l'état.
    let got = call(&mut c, 11, "compare.get", json!({"session_id": rt})).await;
    assert_eq!(got["result"]["compare"], end);

    let id = end["compare_id"].as_str().unwrap();
    let kept = call(
        &mut c,
        12,
        "compare.keep",
        json!({"session_id": rt, "compare_id": id, "index": 1}),
    )
    .await;
    assert_eq!(kept["result"]["model"], "big-id", "{kept}");
    let now = rows(&srv, &stored).await;
    assert_eq!(now[2], (Role::User, QUESTION.to_owned()));
    assert_eq!(now[3], (Role::Assistant, "8080, by default".to_owned()));
    assert_eq!(now.len(), 4);
    assert_eq!(model_of(&srv, &stored).await, "big-id");
    let got = call(&mut c, 13, "compare.get", json!({"session_id": rt})).await;
    assert!(got["result"]["compare"].is_null());

    // Le tour suivant part avec le modèle gardé et relit l'échange.
    call(
        &mut c,
        14,
        "prompt.submit",
        json!({"session_id": rt, "text": "sure?"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    let reqs = srv.fake.requests();
    let last = reqs.last().unwrap();
    assert_eq!(last["model"], "big-id");
    assert!(last["messages"].to_string().contains("8080, by default"));

    // Les deux réponses ont été payées, la réponse écartée aussi.
    let spent = srv.state.store.ledger_today(None).await.unwrap();
    let of = |m: &str| {
        spent
            .iter()
            .find(|r| r.0 == m)
            .map(|r| (r.1.input, r.1.output))
            .unwrap_or_default()
    };
    assert_eq!(of("fast"), (10, 3), "{spent:?}");
    assert_eq!(of("big-id"), (20, 2), "{spent:?}");
}

#[tokio::test]
async fn the_first_question_can_be_a_comparison_and_names_the_conversation() {
    let srv = start_with(
        vec![
            ("model:fast-id", vec![text("8080")]),
            ("model:free-id", vec![text("80")]),
        ],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    begin(&mut c, &rt, &["fast", "free"]).await;
    let (end, _) = finished(&mut c).await;
    // Un modèle sans tarif connu : aucun montant, plutôt que « 0 $ ».
    assert!(end["answers"][1]["cost_usd"].is_null(), "{end}");
    call(
        &mut c,
        12,
        "compare.keep",
        json!({"session_id": rt, "compare_id": end["compare_id"], "index": 0}),
    )
    .await;
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some(QUESTION));
    assert_eq!(rec.model, "fast");
}

#[tokio::test]
async fn a_model_that_fails_says_so_and_no_other_answers_for_it() {
    let srv = start_with(
        vec![
            (
                "model:fast-id",
                vec![Scripted::Error {
                    status: 402,
                    body: r#"{"error":{"message":"no credit left"}}"#.into(),
                }],
            ),
            ("model:big-id", vec![text("8080")]),
            ("model:free-id", vec![text("the fallback")]),
        ],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    begin(&mut c, &rt, &["fast", "big"]).await;
    let (end, _) = finished(&mut c).await;
    let bad = &end["answers"][0];
    assert_eq!(bad["status"], "error", "{end}");
    assert!(bad["error"].as_str().unwrap().contains("no credit left"));
    assert_eq!(end["answers"][1]["status"], "done");
    assert!(srv.fake.requests().iter().all(|r| r["model"] != "free-id"));

    let r = call(
        &mut c,
        12,
        "compare.keep",
        json!({"session_id": rt, "compare_id": end["compare_id"], "index": 0}),
    )
    .await;
    assert!(error(&r).1.contains("not ready"), "{r}");
    assert!(rows(&srv, &stored).await.is_empty());
}

#[tokio::test]
async fn keeping_one_answer_stops_the_others_and_closing_keeps_nothing() {
    let srv = start_with(
        vec![
            ("model:fast-id", vec![text("8080"), text("80")]),
            (
                "model:big-id",
                vec![Scripted::Hang("Well".into()), Scripted::Hang("Hum".into())],
            ),
        ],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let ready = |f: &Value| {
        is_event(f, "compare.update") && f["params"]["payload"]["answers"][0]["status"] == "done"
    };

    // Fermée : la réponse finie n'est pas gardée, l'autre s'arrête.
    begin(&mut c, &rt, &["fast", "big"]).await;
    let f = read_until(&mut c, ready).await;
    let first = f.last().unwrap()["params"]["payload"]["compare_id"].clone();
    let r = call(
        &mut c,
        12,
        "compare.close",
        json!({"session_id": rt, "compare_id": first}),
    )
    .await;
    assert_eq!(r["result"]["closed"], true, "{r}");
    assert!(rows(&srv, &stored).await.is_empty());

    // Gardée pendant que l'autre écrit encore.
    begin(&mut c, &rt, &["fast", "big"]).await;
    let f = read_until(&mut c, ready).await;
    let second = f.last().unwrap()["params"]["payload"]["compare_id"].clone();
    assert_ne!(first, second);
    let old = call(
        &mut c,
        13,
        "compare.keep",
        json!({"session_id": rt, "compare_id": first, "index": 0}),
    )
    .await;
    assert!(error(&old).1.contains("no longer open"), "{old}");
    let slow = call(
        &mut c,
        14,
        "compare.keep",
        json!({"session_id": rt, "compare_id": second, "index": 1}),
    )
    .await;
    assert!(error(&slow).1.contains("not ready"), "{slow}");
    let ok = call(
        &mut c,
        15,
        "compare.keep",
        json!({"session_id": rt, "compare_id": second, "index": 0}),
    )
    .await;
    assert_eq!(ok["result"]["model"], "fast", "{ok}");
    assert_eq!(rows(&srv, &stored).await[1].1, "80");
}

#[tokio::test]
async fn an_answer_is_not_kept_once_the_conversation_has_moved_on() {
    let srv = start_with(
        vec![
            ("model:fast-id", vec![text("8080")]),
            ("model:big-id", vec![text("80")]),
            ("model:fake-model", vec![text("hi")]),
        ],
        declare,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    begin(&mut c, &rt, &["fast", "big"]).await;
    let (end, _) = finished(&mut c).await;
    call(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hello"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    let r = call(
        &mut c,
        12,
        "compare.keep",
        json!({"session_id": rt, "compare_id": end["compare_id"], "index": 0}),
    )
    .await;
    assert!(error(&r).1.contains("moved on"), "{r}");
    assert_eq!(rows(&srv, &stored).await.len(), 2);
    assert_eq!(model_of(&srv, &stored).await, "fake-model");
}

#[tokio::test]
async fn what_cannot_be_compared_is_refused_before_any_request() {
    let srv = start_with(vec![("model:fast-id", vec![text("8080")])], |c| {
        declare(c);
        c.budget.limits.daily_tokens = Some(1_000);
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    for (models, why) in [
        (vec!["fast"], "two or three"),
        (vec!["fast", "big", "free", "fake-model"], "two or three"),
        (vec!["fast", "fast-id"], "different"),
    ] {
        let r = begin(&mut c, &rt, &models).await;
        assert!(error(&r).1.contains(why), "{models:?}: {r}");
    }
    let r = call(
        &mut c,
        11,
        "compare.start",
        json!({"session_id": rt, "text": "  ", "models": ["fast", "big"]}),
    )
    .await;
    assert_eq!(error(&r).0, 4012, "{r}");
    // Le budget du jour est épuisé.
    srv.state
        .store
        .ledger_add("default", "fast", neo_store::Spent::new(1_000, 1, 0))
        .await
        .unwrap();
    let r = begin(&mut c, &rt, &["fast", "big"]).await;
    assert!(error(&r).1.contains("budget"), "{r}");
    assert!(srv.fake.requests().is_empty());
    assert!(rows(&srv, &stored).await.is_empty());
}
