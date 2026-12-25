//! Réglages `skills.{bundled,hub,curator,agent_manage}` (plages, plancher de l'outil
//! `config`), journal d'usage, propositions du curateur. Cas propres à neo (upstream n'a
//! pas de schéma de config comparable).

use std::fs;

use neo_store::config::{Config, CONFIG_FILE};
use neo_store::config_edit::{apply, EditError, EditOp};
use neo_store::skills_config::HUB_FIXED_HOSTS;
use neo_store::{NewSkillProposal, Store, StoreError};
use serde_json::{json, Value};

fn load(yaml: &str) -> Result<Config, String> {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(CONFIG_FILE), yaml).unwrap();
    Config::load(d.path()).map_err(|e| e.to_string())
}

#[test]
fn the_defaults_are_the_prudent_ones() {
    let c = Config::default().skills;
    assert!(!c.hub.enabled && !c.hub.install_enabled && c.hub.sources.is_empty());
    assert!(!c.curator.enabled);
    // The agent writes and improves its own skills by default (autonomy), without a card for the
    // skills it wrote itself, created active; a person's skills always ask for a card.
    assert!(c.agent_manage && c.agent_create && c.agent_created_enabled);
    assert!(!c.agent_create_approval);
    assert_eq!(c.creation_nudge_interval, 6);
    assert!(!c.bundled.enabled, "nothing is copied unless asked");
    assert_eq!(
        c.hub.allowed_hosts(),
        HUB_FIXED_HOSTS
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_valid_hub_loads_and_url_sources_add_their_host_only() {
    let c = load(
        "skills:\n  hub:\n    enabled: true\n    sources:\n      - {id: a, repo: owner/name}\n      - {id: b, url: 'https://Skills.Example.com/i.json', trusted: true}\n",
    )
    .unwrap();
    assert_eq!(c.skills.hub.sources[0].git_ref, "main");
    assert_eq!(c.skills.hub.sources[0].index, "skills-index.json");
    let hosts = c.skills.hub.allowed_hosts();
    assert!(hosts.contains(&"skills.example.com".to_string()));
    assert_eq!(hosts.len(), 4);
}

#[test]
fn bad_hub_values_are_refused() {
    for (what, y) in [
        (
            "both repo and url",
            "{id: a, repo: o/n, url: 'https://x.example/i.json'}",
        ),
        ("neither", "{id: a}"),
        ("bad id", "{id: A_b, repo: o/n}"),
        ("bad repo", "{id: a, repo: 'o/n/x'}"),
        ("dot repo", "{id: a, repo: '../n'}"),
        ("http url", "{id: a, url: 'http://x.example/i.json'}"),
        ("ip url", "{id: a, url: 'https://10.0.0.1/i.json'}"),
        ("port url", "{id: a, url: 'https://x.example:8443/i.json'}"),
        (
            "credentials url",
            "{id: a, url: 'https://u:p@x.example/i.json'}",
        ),
        ("bad ref", "{id: a, repo: o/n, ref: '../x'}"),
        ("bad index", "{id: a, repo: o/n, index: '../x.json'}"),
        ("absolute index", "{id: a, repo: o/n, index: '/x.json'}"),
    ] {
        let r = load(&format!("skills:\n  hub:\n    sources: [{y}]\n"));
        assert!(r.is_err(), "{what} must be refused");
    }
    assert!(
        load("skills:\n  hub:\n    sources: [{id: a, repo: o/n}, {id: a, repo: o/m}]\n").is_err()
    );
    let nine: Vec<String> = (0..9)
        .map(|i| format!("{{id: s{i}, repo: o/n{i}}}"))
        .collect();
    assert!(load(&format!(
        "skills:\n  hub:\n    sources: [{}]\n",
        nine.join(",")
    ))
    .is_err());
}

#[test]
fn ranges_are_enforced() {
    for y in [
        "hub: {timeout_s: 4}",
        "hub: {timeout_s: 121}",
        "hub: {max_files: 0}",
        "hub: {max_files: 51}",
        "hub: {max_file_bytes: 1023}",
        "hub: {max_total_bytes: 1048577}",
        "curator: {interval_days: 0}",
        "curator: {interval_days: 91}",
        "curator: {max_proposals: 21}",
        "curator: {max_output_tokens: 100}",
        "curator: {max_input_bytes: 100}",
        "curator: {proposal_ttl_days: 0}",
        "bundled: {dir: '../x'}",
        "bundled: {dir: 'a/b'}",
        "bundled: {dir: skills}",
        "bundled: {dir: '.hidden'}",
        "bundled: {dir: ''}",
    ] {
        assert!(load(&format!("skills:\n  {y}\n")).is_err(), "{y}");
    }
    assert!(load(
        "skills:\n  hub: {timeout_s: 5, max_files: 50}\n  curator: {interval_days: 90}\n"
    )
    .is_ok());
    assert!(load("skills:\n  hub: {unknown: 1}\n").is_err());
}

#[test]
fn the_new_security_settings_are_at_the_floor_of_the_config_tool() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(CONFIG_FILE), "skills:\n  enabled: true\n").unwrap();
    let cases: [(&str, Value); 8] = [
        ("skills.hub.enabled", json!(true)),
        ("skills.hub.install_enabled", json!(true)),
        ("skills.hub.sources", json!([{"id": "a", "repo": "o/n"}])),
        ("skills.hub", json!({"enabled": true})),
        ("skills.curator.enabled", json!(true)),
        ("skills.bundled.dir", json!("other")),
        ("skills.agent_manage", json!(true)),
        ("skills", json!({"hub": {"install_enabled": true}})),
    ];
    for (k, v) in cases {
        match apply(d.path(), k, &EditOp::Set(v)) {
            Err(EditError::Refused(m)) => assert!(m.contains("protected"), "{k}: {m}"),
            other => panic!("{k}: expected a floor refusal, got {other:?}"),
        }
    }
    // Les réglages inoffensifs de la section restent éditables.
    apply(
        d.path(),
        "skills.index_max_bytes",
        &EditOp::Set(json!(4096)),
    )
    .unwrap();
    let text = fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap();
    assert!(!text.contains("install_enabled"));
}

#[test]
fn the_floor_is_case_insensitive_on_the_path() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(CONFIG_FILE), "skills:\n  enabled: true\n").unwrap();
    for k in [
        "Skills.Hub.Enabled",
        "SKILLS.CURATOR.ENABLED",
        "skills.Agent_Manage",
    ] {
        assert!(
            matches!(
                apply(d.path(), k, &EditOp::Set(json!(true))),
                Err(EditError::Refused(_))
            ),
            "{k}"
        );
    }
}

// ---------------------------------------------------------------- journal d'usage

async fn open() -> (tempfile::TempDir, Store) {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("neo.db")).unwrap();
    (d, s)
}

#[tokio::test]
async fn usage_counts_loads_uses_and_outcomes_per_skill_and_profile() {
    let (_d, s) = open().await;
    s.skill_usage_record("alpha", "default", "s1", "loaded")
        .await
        .unwrap();
    s.skill_usage_record("alpha", "default", "s1", "used")
        .await
        .unwrap();
    s.skill_usage_record("beta", "bot", "s2", "loaded")
        .await
        .unwrap();
    // Un tour en cours : rien n'est encore ni réussi ni échoué.
    let t = s.skill_usage_totals(None).await.unwrap();
    assert_eq!(t["alpha"].usage(), 2);
    assert_eq!((t["alpha"].success, t["alpha"].failure), (0, 0));
    assert_eq!(s.skill_usage_resolve("s1", true).await.unwrap(), 2);
    assert_eq!(s.skill_usage_resolve("s2", false).await.unwrap(), 1);
    // Une seconde résolution ne change rien.
    assert_eq!(s.skill_usage_resolve("s1", false).await.unwrap(), 0);
    let t = s.skill_usage_totals(None).await.unwrap();
    assert_eq!((t["alpha"].success, t["alpha"].failure), (2, 0));
    assert_eq!((t["beta"].success, t["beta"].failure), (0, 1));
    assert!(t["alpha"].last_at > 0);
    let bot = s.skill_usage_totals(Some("bot")).await.unwrap();
    assert!(bot.contains_key("beta") && !bot.contains_key("alpha"));
    assert_eq!(s.skill_usage_failures_since(0).await.unwrap(), 1);
    assert_eq!(s.skill_usage_failures_since(i64::MAX).await.unwrap(), 0);
    s.skill_usage_forget("alpha").await.unwrap();
    assert!(!s
        .skill_usage_totals(None)
        .await
        .unwrap()
        .contains_key("alpha"));
    assert!(s.skill_usage_record("x", "p", "s", "bogus").await.is_err());
}

// ---------------------------------------------------------------- propositions

fn proposal(id: &str, skill: &str) -> NewSkillProposal {
    NewSkillProposal {
        id: id.into(),
        cycle_id: "c1".into(),
        kind: "patch".into(),
        skill: skill.into(),
        other_skills: vec!["other".into()],
        title: "t".into(),
        rationale: "r".into(),
        base_hash: "h".into(),
        payload: "{}".into(),
        diff: "--- a\n+++ b\n".into(),
    }
}

#[tokio::test]
async fn a_proposal_is_decided_once() {
    let (_d, s) = open().await;
    s.proposal_insert(proposal("p1", "alpha")).await.unwrap();
    assert!(s.proposal_pending_for("alpha").await.unwrap());
    assert!(!s.proposal_pending_for("beta").await.unwrap());
    let p = s.proposal_get("p1").await.unwrap().unwrap();
    assert_eq!(
        (p.status.as_str(), p.other_skills.clone()),
        ("pending", vec!["other".to_string()])
    );
    assert!(s
        .proposal_decide("p1", "applied", Some("b1"), "ok")
        .await
        .unwrap());
    // Deux approbations concurrentes : la seconde perd.
    assert!(!s
        .proposal_decide("p1", "applied", Some("b2"), "again")
        .await
        .unwrap());
    assert!(!s.proposal_decide("p1", "rejected", None, "").await.unwrap());
    let p = s.proposal_get("p1").await.unwrap().unwrap();
    assert_eq!(
        (p.status.as_str(), p.backup_id.as_deref()),
        ("applied", Some("b1"))
    );
    assert!(s
        .proposal_decide("nope", "rejected", None, "")
        .await
        .is_ok());
    assert!(s.proposal_decide("p1", "pending", None, "").await.is_err());
    assert!(!s.proposal_pending_for("alpha").await.unwrap());
}

#[tokio::test]
async fn pending_proposals_expire_and_the_list_filters() {
    let (_d, s) = open().await;
    s.proposal_insert(proposal("p1", "a")).await.unwrap();
    s.proposal_insert(proposal("p2", "b")).await.unwrap();
    s.proposal_decide("p2", "rejected", None, "no")
        .await
        .unwrap();
    assert_eq!(
        s.proposals_list(Some("pending"), 10).await.unwrap().len(),
        1
    );
    assert_eq!(s.proposals_list(None, 10).await.unwrap().len(), 2);
    assert_eq!(s.proposals_expire(0).await.unwrap(), 0);
    assert_eq!(s.proposals_expire(i64::MAX).await.unwrap(), 1);
    assert_eq!(
        s.proposal_get("p1").await.unwrap().unwrap().status,
        "expired"
    );
}

#[tokio::test]
async fn too_many_pending_proposals_are_refused() {
    let (_d, s) = open().await;
    for i in 0..neo_store::MAX_PROPOSALS_KEPT {
        s.proposal_insert(proposal(&format!("p{i}"), &format!("s{i}")))
            .await
            .unwrap();
    }
    let e = s.proposal_insert(proposal("last", "x")).await.unwrap_err();
    assert!(matches!(e, StoreError::Conflict(_)));
}

#[tokio::test]
async fn curator_runs_are_journaled_and_recovered() {
    let (_d, s) = open().await;
    assert!(s.curator_last_run().await.unwrap().is_none());
    s.curator_run_start("r1").await.unwrap();
    let r = s.curator_last_run().await.unwrap().unwrap();
    assert_eq!((r.id.as_str(), r.status.as_str()), ("r1", "running"));
    assert_eq!(s.curator_runs_recover().await.unwrap(), 1);
    assert_eq!(
        s.curator_last_run().await.unwrap().unwrap().status,
        "failed"
    );
    s.curator_run_start("r2").await.unwrap();
    s.curator_run_finish("r2", "done", 3, 2, "").await.unwrap();
    let r = s.curator_last_run().await.unwrap().unwrap();
    assert_eq!((r.status.as_str(), r.reviewed, r.proposed), ("done", 3, 2));
    assert!(r.finished_at.is_some());
}
