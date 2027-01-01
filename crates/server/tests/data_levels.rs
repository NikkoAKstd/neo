//! A conversation is only offered the models whose provider may receive the data its agent reaches.

mod support;

use neo_store::config::{Config, ModelEntry, ProviderEntry};
use neo_store::data_levels::{level_of, Level};
use neo_store::profiles::ProfileRegistry;
use support::{connect, create, start_with, submit};

fn model(c: &mut Config, provider: &str) {
    c.providers.insert(
        provider.into(),
        ProviderEntry {
            kind: "openai-compatible".into(),
            base_url: "http://127.0.0.1:1/v1".into(),
            ..Default::default()
        },
    );
    let entry = ModelEntry {
        provider: provider.into(),
        model: "m".into(),
        ..ModelEntry::default()
    };
    c.models.insert(provider.into(), entry);
}

#[tokio::test]
async fn only_the_providers_that_reach_the_level_of_the_agent_stay() {
    let srv = start_with(vec![], |c| {
        model(c, "inside");
        model(c, "outside");
        c.data_levels
            .providers
            .insert("inside".into(), Level::Confidential);
        c.data_levels
            .agents
            .insert("default".into(), Level::Confidential);
    })
    .await;
    let allowed = srv.state.sessions.allowed_for_profile("default");
    assert_eq!(allowed, Some(vec!["inside".to_owned()]));
    let chosen = srv.state.sessions.choose_profile(None).unwrap();
    assert_eq!(chosen.model, "inside");
}

#[tokio::test]
async fn a_connector_raises_the_level_and_no_provider_means_no_model() {
    let srv = start_with(vec![], |c| {
        model(c, "outside");
        c.mcp.enabled = true;
        c.mcp_servers.insert("crm".into(), Default::default());
        c.data_levels
            .connectors
            .insert("crm".into(), Level::Internal);
    })
    .await;
    let cfg = neo_store::config::Config::clone(&srv.state.sessions.mcfg());
    let profiles = ProfileRegistry::new(cfg.data_dir.clone());
    assert_eq!(level_of(&cfg, &profiles, "default"), Level::Internal);
    assert_eq!(
        srv.state.sessions.allowed_for_profile("default"),
        Some(Vec::new())
    );
}

#[tokio::test]
async fn without_any_level_nothing_changes() {
    let srv = start_with(vec![], |c| {
        model(c, "outside");
    })
    .await;
    assert_eq!(srv.state.sessions.allowed_for_profile("default"), None);
}

#[tokio::test]
async fn a_turn_is_refused_rather_than_sent_to_a_lower_provider() {
    let srv = start_with(vec![], |c| {
        c.data_levels
            .agents
            .insert("default".into(), Level::Confidential);
        c.audit.enabled = true;
    })
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    assert_eq!(
        support::find(&frames, |f| support::is_event(f, "session.info"))["params"]["payload"]
            ["data_level"],
        "confidential"
    );
    let shown = serde_json::to_string(&frames).unwrap();
    assert!(
        shown.contains("not_allowed") || shown.contains("allowed"),
        "{shown}"
    );
    assert_eq!(
        srv.fake.requests().len(),
        0,
        "nothing left for the provider"
    );
    // The journal is written in the background.
    for _ in 0..200 {
        let entries = srv
            .state
            .store
            .audit_list(neo_store::AuditQuery {
                limit: 100,
                ..Default::default()
            })
            .await
            .unwrap();
        if entries.iter().any(|e| e.action == "data_levels.refused") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the refusal is not in the journal");
}

#[tokio::test]
async fn a_host_folder_raises_the_level_of_the_agents_that_reach_it() {
    let srv = start_with(vec![], |c| {
        model(c, "outside");
        c.tools.roots.push(neo_core::roots::RootSpec {
            name: "hr".into(),
            path: "/srv/hr".into(),
            mode: Default::default(),
        });
        c.data_levels
            .folders
            .insert("hr".into(), Level::Confidential);
    })
    .await;
    let cfg = neo_store::config::Config::clone(&srv.state.sessions.mcfg());
    let dir = cfg.data_dir.join("profiles/closed");
    std::fs::create_dir_all(&dir).unwrap();
    // An agent that lists no folder of its own reaches none of this one.
    std::fs::write(dir.join("config.yaml"), "tools:\n  roots: []\n").unwrap();
    let profiles = ProfileRegistry::new(cfg.data_dir.clone());
    assert_eq!(level_of(&cfg, &profiles, "default"), Level::Confidential);
    assert_eq!(level_of(&cfg, &profiles, "closed"), Level::Public);
}
