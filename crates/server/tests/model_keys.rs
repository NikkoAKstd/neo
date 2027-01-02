//! `providers.<name>.keys` (#167): a person's turns are paid with their own key, and never with another's in its
//! place.

mod support;

use neo_store::config::{ModelEntry, ProviderEntry};
use neo_store::deployment_config::DeploymentMode;
use serde_json::{json, Value};
use support::*;

const ENV: &str = "NEO_TEST_SHARED_MODEL_KEY";

async fn server(keys: &str) -> Srv {
    std::env::set_var(
        "NEO_VAULT_KEY",
        "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
    );
    // The shared key, read where the server reads its variables.
    std::env::set_var(ENV, "shared-key");
    let keys = keys.to_owned();
    let dir = tempfile::tempdir().unwrap();
    let fake = neo_testkit::FakeLlm::start(vec![text("one"), text("two"), text("three")]);
    let base_url = format!("{}/v1", fake.base_url);
    start_in_with(dir, fake, move |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        // Comparing is not open to every role.
        c.enterprise.admins = vec![LOGIN.into()];
        c.providers.insert(
            "team".into(),
            ProviderEntry {
                base_url,
                api_key_env: ENV.into(),
                keys,
                ..ProviderEntry::default()
            },
        );
        c.models.insert(
            "fake-model-2".into(),
            ModelEntry {
                provider: "team".into(),
                model: "fake-model-2".into(),
                ..ModelEntry::default()
            },
        );
        c.models.insert(
            "fake-model".into(),
            ModelEntry {
                provider: "team".into(),
                model: "fake-model".into(),
                ..ModelEntry::default()
            },
        );
    })
    .await
}

async fn turn(srv: &Srv) -> Vec<Value> {
    let mut c = connect(srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await
}

#[tokio::test]
async fn a_required_key_that_is_missing_sends_nothing() {
    let srv = server("personal").await;
    let frames = turn(&srv).await;
    assert!(json!(frames).to_string().contains("your own API key"));
    assert!(!srv.fake.credentials().contains(&"Bearer shared-key".into()));
}

#[tokio::test]
async fn a_saved_key_pays_for_its_owner_s_turns() {
    let srv = server("personal").await;
    let vault = neo_store::secrets::vault_for(&srv.state.sessions.root_config().data_dir).unwrap();
    vault
        .set(&neo_server::model_keys::entry(LOGIN, "team"), "own-key")
        .unwrap();
    turn(&srv).await;
    assert_eq!(srv.fake.credentials().first().unwrap(), "Bearer own-key");
    // What it paid is kept apart, for the budgets of the shared key.
    let own = srv.state.store.own_key_ledger_since(LOGIN, false).await;
    assert_eq!(own.unwrap().len(), 1);
    neo_server::model_keys::forget(&vault, LOGIN).unwrap();
    assert!(vault.names().is_empty());
}

#[tokio::test]
async fn comparing_takes_the_person_s_own_key() {
    let srv = server("personal").await;
    let vault = neo_store::secrets::vault_for(&srv.state.sessions.root_config().data_dir).unwrap();
    vault
        .set(&neo_server::model_keys::entry(LOGIN, "team"), "own-key")
        .unwrap();
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let started = call(
        &mut c,
        9,
        "compare.start",
        json!({"session_id": rt, "text": "hello", "models": ["fake-model", "fake-model-2"]}),
    )
    .await;
    assert!(started.get("error").is_none(), "{started}");
    for _ in 0..200 {
        if srv.fake.credentials().len() >= 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let sent = srv.fake.credentials();
    assert!(sent.iter().all(|k| k == "Bearer own-key"), "{sent:?}");
}
