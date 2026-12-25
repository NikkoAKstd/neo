//! MCP par profil : un profil qui déclare `mcp_servers` dans sa propre `config.yaml` a CES serveurs
//! (nommés `<profil>.<serveur>` dans le pool) à la place de ceux du global ; sans déclaration il
//! garde ceux du global ; `{}` : aucun. Les secrets viennent du `.env` partagé.
#![cfg(unix)]

mod mcp_support;
mod support;

use mcp_support::*;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use serde_json::{json, Value};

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

fn own_server_yaml() -> String {
    format!(
        "mcp_servers:\n  tool:\n    command: \"{}\"\n    args: [\"{}\", \"--stdio\"]\n    env: {{API_KEY: \"${{API_KEY}}\"}}\n",
        python(),
        fake_mcp()
    )
}

fn keys(frozen: &[neo_core::FrozenTool]) -> Vec<String> {
    frozen.iter().map(|t| t.provider_key.clone()).collect()
}

fn setup(cfg: &mut neo_store::config::Config) {
    cfg.mcp_servers.insert("fake".into(), stdio());
    make_profile(&cfg.data_dir, "ops", &own_server_yaml());
    make_profile(&cfg.data_dir, "plain", "default_model: fake-model\n");
    make_profile(&cfg.data_dir, "none", "mcp_servers: {}\n");
}

#[tokio::test]
async fn a_profile_gets_its_own_servers_instead_of_the_global_ones() {
    let srv = start(vec![], setup).await;
    let mcp = srv.state.mcp_service().unwrap();
    // les deux serveurs sont listés, celui du profil sous son nom qualifié
    let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
    let names: Vec<&str> = l["servers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    assert!(
        names.contains(&"fake") && names.contains(&"ops.tool"),
        "{names:?}"
    );

    // un test remplit le cache de chaque serveur ; le secret vient du `.env` partagé
    let (s, r) = srv
        .send("POST", "/api/mcp/servers/ops.tool/test", None)
        .await;
    assert_eq!(s.as_u16(), 200, "{r}");
    assert_eq!(r["ok"], true, "{r}");
    assert!(!r.to_string().contains(API_KEY));
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;

    let ops = keys(&mcp.frozen_tools("ops").await);
    assert!(ops.contains(&"mcp:ops.tool:echo".to_string()), "{ops:?}");
    assert!(
        ops.iter().all(|k| !k.starts_with("mcp:fake:")),
        "le profil remplace les serveurs du global: {ops:?}"
    );

    let default = keys(&mcp.frozen_tools("default").await);
    assert!(
        default.contains(&"mcp:fake:echo".to_string()),
        "{default:?}"
    );
    assert!(
        default.iter().all(|k| !k.contains("ops.tool")),
        "les serveurs d'un profil ne fuient pas vers default: {default:?}"
    );
}

#[tokio::test]
async fn without_a_section_the_global_servers_apply_and_an_empty_one_means_none() {
    let srv = start(vec![], setup).await;
    let mcp = srv.state.mcp_service().unwrap();
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    let plain = keys(&mcp.frozen_tools("plain").await);
    assert!(plain.contains(&"mcp:fake:echo".to_string()), "{plain:?}");
    assert!(
        mcp.frozen_tools("none").await.is_empty(),
        "`mcp_servers: {{}}` : aucun serveur, pas ceux du global"
    );
}

#[tokio::test]
async fn an_unreadable_section_offers_nothing_and_never_falls_back_to_the_global_servers() {
    let srv = start(vec![], |cfg| {
        cfg.mcp_servers.insert("fake".into(), stdio());
        make_profile(&cfg.data_dir, "bad", "mcp_servers: [oops]\n");
    })
    .await;
    let mcp = srv.state.mcp_service().unwrap();
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert!(mcp.frozen_tools("bad").await.is_empty());
    assert!(!keys(&mcp.frozen_tools("default").await).is_empty());
}

#[tokio::test]
async fn a_profile_server_is_resolved_by_its_qualified_key() {
    let srv = start(vec![], setup).await;
    let mcp = srv.state.mcp_service().unwrap();
    srv.send("POST", "/api/mcp/servers/ops.tool/test", None)
        .await;
    let dynamic = mcp.dynamic_tools().unwrap();
    assert!(dynamic.resolve("mcp:ops.tool:echo").is_some());
    assert!(dynamic.resolve("mcp:ops.nope:echo").is_none());
    let _ = json!(Value::Null);
}
