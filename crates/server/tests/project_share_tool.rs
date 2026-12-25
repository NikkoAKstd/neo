//! `project_share` de bout en bout : opt-in, carte complète, jamais mémorisable, seulement SES projets,
//! des profils qui existent, jamais pour un sous-agent ni un run planifié.

mod support;

use neo_store::config::Config;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{NewProject, SessionId, SHARE_ALL};
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

fn on(cfg: &mut Config) {
    cfg.profiles.agent_create = true;
}

fn make_profile(dir: &std::path::Path, name: &str) {
    ProfileRegistry::new(dir)
        .create(
            NewProfile {
                name: name.into(),
                soul: Some(format!("Persona {name}.")),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
}

async fn answer(c: &mut Client, n: i64, rt: &str, card: &Value, choice: &str) {
    let r = call(
        c,
        100 + n,
        "approval.respond",
        json!({"session_id": rt, "choice": choice, "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

/// Plays a turn to idle, approving every card "once"; returns the cards.
async fn run_turn(c: &mut Client, rt: &str) -> Vec<Value> {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut cards = vec![];
    loop {
        let f = next_json(c).await;
        let idle = is_idle(&f);
        if is_card(&f) {
            answer(c, cards.len() as i64, rt, &f, "once").await;
            cards.push(f.clone());
        }
        if idle {
            break;
        }
    }
    cards
}

async fn names_of(srv: &Srv, stored: &str) -> Vec<String> {
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored.into()))
        .await
        .unwrap();
    serde_json::from_str(&rec.tools_json).unwrap()
}

async fn server(args: Value) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    make_profile(dir.path(), "veille");
    make_profile(dir.path(), "other");
    start_in(
        dir,
        vec![(
            "go",
            vec![tool_call("t1", "project_share", args), text("fait")],
        )],
        on,
    )
    .await
}

async fn own_project(srv: &Srv, owner: &str, name: &str) -> String {
    srv.state
        .store
        .create_project(
            owner,
            NewProject {
                name: name.into(),
                folders: vec![format!("/work/{}", name.to_lowercase())],
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .id
}

async fn shared_with(srv: &Srv, id: &str) -> Vec<String> {
    srv.state
        .store
        .get_project_visible("default", id)
        .await
        .map(|p| p.shared_with)
        .unwrap_or_default()
}

// --- opt-in ---------------------------------------------------------------

#[tokio::test]
async fn off_by_default_and_never_for_a_scheduled_run_or_a_sub_agent() {
    let srv = start_in(
        tempfile::tempdir().unwrap(),
        vec![("go", vec![text("ok")])],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (_, stored) = create(&mut c).await;
    assert!(!names_of(&srv, &stored)
        .await
        .iter()
        .any(|n| n == "project_share"));

    let srv = start_in(
        tempfile::tempdir().unwrap(),
        vec![("go", vec![text("ok")])],
        on,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    assert!(names_of(&srv, &stored)
        .await
        .iter()
        .any(|n| n == "project_share"));
    run_turn(&mut c, &rt).await;
    assert!(srv.fake.requests()[0]["tools"]
        .to_string()
        .contains("project_share"));

    let (_, cron) = srv
        .state
        .sessions
        .frozen_for_new_session(true, "default")
        .await;
    assert!(!cron.iter().any(|n| n == "project_share"), "{cron:?}");
    assert!(neo_core::forbidden_for_child("project_share"));
}

// --- the card and the effect ----------------------------------------------

#[tokio::test]
async fn a_card_shows_the_project_and_the_change_then_the_share_is_applied() {
    let srv = server(json!({"project": "App", "profiles": ["veille"]})).await;
    let id = own_project(&srv, "default", "App").await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt).await;

    assert_eq!(cards.len(), 1);
    let p = &cards[0]["params"];
    let command = p["command"].as_str().unwrap();
    for must in [
        format!("project_share App ({id})"),
        "owner profile: default".to_string(),
        "folder: /work/app".to_string(),
        "shared with now: nobody (private)".to_string(),
        "shared with after: veille".to_string(),
    ] {
        assert!(command.contains(&must), "{must}: {command}");
    }
    assert_eq!(p["pattern_key"], format!("project_share:{id}"));
    assert_eq!(
        (p["allow_session"].as_bool(), p["allow_permanent"].as_bool()),
        (Some(false), Some(false))
    );
    let choices = p["choices"].to_string();
    assert!(
        !choices.contains("session") && !choices.contains("always"),
        "{choices}"
    );

    assert_eq!(shared_with(&srv, &id).await, ["veille"]);
    let told = srv.fake.requests().last().unwrap()["messages"].to_string();
    assert!(
        told.contains("shared_with") && told.contains("veille"),
        "{told}"
    );
}

#[tokio::test]
async fn everyone_and_the_current_state_show_on_the_card() {
    let srv = server(json!({"project": "App", "profiles": ["*"]})).await;
    let id = own_project(&srv, "default", "App").await;
    srv.state
        .store
        .set_project_shares("default", &id, vec!["veille".into()])
        .await
        .unwrap();
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt).await;
    let command = cards[0]["params"]["command"].as_str().unwrap();
    assert!(command.contains("shared with now: veille"), "{command}");
    assert!(
        command.contains("shared with after: EVERY profile"),
        "{command}"
    );
    assert_eq!(shared_with(&srv, &id).await, [SHARE_ALL]);
}

#[tokio::test]
async fn an_empty_list_stops_sharing() {
    let srv = server(json!({"project": "App", "profiles": []})).await;
    let id = own_project(&srv, "default", "App").await;
    srv.state
        .store
        .set_project_shares("default", &id, vec![SHARE_ALL.into()])
        .await
        .unwrap();
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt).await;
    assert!(cards[0]["params"]["command"]
        .as_str()
        .unwrap()
        .contains("shared with after: nobody (private)"));
    assert!(shared_with(&srv, &id).await.is_empty());
}

// --- refusals: no card, nothing written ------------------------------------

async fn refused(args: Value, want: &str) {
    let srv = server(args).await;
    let id = own_project(&srv, "default", "App").await;
    let _theirs = own_project(&srv, "other", "Secret").await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt).await;
    assert!(cards.is_empty(), "a refused call opens no card: {cards:?}");
    let told = srv.fake.requests().last().unwrap()["messages"].to_string();
    assert!(told.contains(want), "{want}: {told}");
    assert!(
        shared_with(&srv, &id).await.is_empty(),
        "nothing was written"
    );
}

#[tokio::test]
async fn only_its_own_projects_can_be_shared() {
    // A project of another profile is neither found by name nor by id.
    refused(
        json!({"project": "Secret", "profiles": ["veille"]}),
        "no project of the profile",
    )
    .await;
    refused(
        json!({"project": "p_000000000000", "profiles": ["veille"]}),
        "no project of the profile",
    )
    .await;
}

#[tokio::test]
async fn the_profiles_must_exist_and_be_names() {
    refused(
        json!({"project": "App", "profiles": ["ghost"]}),
        "does not exist",
    )
    .await;
    refused(
        json!({"project": "App", "profiles": ["Not A Name!"]}),
        "is not a profile name",
    )
    .await;
    refused(json!({"project": "App", "profiles": [3]}), "holds names").await;
}

#[tokio::test]
async fn both_arguments_are_required() {
    refused(
        json!({"profiles": ["veille"]}),
        "missing required argument `project`",
    )
    .await;
    refused(
        json!({"project": "App"}),
        "missing required argument `profiles`",
    )
    .await;
}

#[tokio::test]
async fn an_ambiguous_name_asks_for_the_id() {
    let srv = server(json!({"project": "App", "profiles": ["veille"]})).await;
    let a = own_project(&srv, "default", "App").await;
    let b = own_project(&srv, "default", "App").await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let cards = run_turn(&mut c, &rt).await;
    assert!(cards.is_empty());
    let told = srv.fake.requests().last().unwrap()["messages"].to_string();
    assert!(
        told.contains("2 projects have that name") && told.contains(&a) && told.contains(&b),
        "{told}"
    );
    assert!(shared_with(&srv, &a).await.is_empty() && shared_with(&srv, &b).await.is_empty());
}
