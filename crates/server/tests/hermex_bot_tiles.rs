//! La tuile d'un bot dans hermex (aperçu, dernière activité) vient de `canonical_session` de
//! `profiles.list`, c'est-à-dire de sa conversation cachée « Bot Chat ».
#![cfg(unix)]

mod support;

use neo_testkit::Scripted;
use serde_json::json;
use support::*;

#[tokio::test]
async fn a_bots_tile_reads_its_hidden_bot_chat() {
    let srv = start(vec![("go", vec![Scripted::Text(vec!["the reply".into()])])]).await;
    let mut c = connect(&srv).await;
    let made = call(
        &mut c,
        1,
        "session.create",
        json!({"cols": 96, "hidden": true, "title": "Bot Chat", "profile": "default"}),
    )
    .await;
    let (rt, stored) = (
        made["result"]["session_id"].as_str().unwrap().to_owned(),
        made["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    read_until(&mut c, is_idle).await;

    let r = call(&mut c, 3, "profiles.list", json!({})).await;
    let default = r["result"]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "default")
        .unwrap();
    let canonical = &default["canonical_session"];
    assert_eq!(canonical["id"], stored, "{default}");
    assert_eq!(canonical["resolved_id"], stored);
    assert!(
        canonical["last_active"].as_f64().unwrap() > 0.0,
        "{canonical}"
    );
    assert!(
        canonical["preview"].as_str().is_some_and(|p| !p.is_empty()),
        "{canonical}"
    );
}
