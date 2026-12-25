//! Outils MCP par outil et par agent : `mcp_servers.<n>.tools.exclude` (interrupteur global),
//! `mcp.agent_tools.<agent>` (liste de l'administrateur pour un agent) et `tools.mcp_tools` de la
//! `config.yaml` du profil (l'agent ne fait que restreindre encore).
#![cfg(unix)]

mod mcp_support;
mod support;

use axum::http::StatusCode;
use mcp_support::*;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use serde_json::json;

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

fn keys(frozen: &[neo_core::FrozenTool]) -> Vec<String> {
    frozen.iter().map(|t| t.provider_key.clone()).collect()
}

fn setup(cfg: &mut neo_store::config::Config) {
    cfg.mcp_servers.insert("fake".into(), stdio());
    make_profile(&cfg.data_dir, "plain", "default_model: fake-model\n");
}

#[tokio::test]
async fn a_tool_switched_off_is_offered_to_nobody_and_the_rest_of_the_entry_is_kept() {
    let srv = start(vec![], setup).await;
    let mcp = srv.state.mcp_service().unwrap();
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    let all = keys(&mcp.frozen_tools("plain").await);
    assert!(all.contains(&"mcp:fake:echo".to_string()), "{all:?}");

    let (s, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/tools",
            Some(json!({"exclude": ["echo"]})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(text.contains("exclude") && text.contains("echo"), "{text}");
    assert!(
        text.contains("command"),
        "the entry keeps its program: {text}"
    );

    let now = keys(&mcp.frozen_tools("plain").await);
    assert!(!now.contains(&"mcp:fake:echo".to_string()), "{now:?}");
    assert_eq!(now.len(), all.len() - 1, "only that tool is gone");

    let (_, list) = srv.send("GET", "/api/mcp/tools", None).await;
    let fake = list["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "fake")
        .unwrap();
    let echo = fake["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "echo")
        .unwrap();
    assert_eq!(echo["enabled"], false);

    // Switching it back on.
    let (s, _) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/tools",
            Some(json!({"exclude": []})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(keys(&mcp.frozen_tools("plain").await).contains(&"mcp:fake:echo".to_string()));
}

#[tokio::test]
async fn the_administrator_limits_the_tools_of_one_agent_only() {
    let srv = start(vec![], setup).await;
    let mcp = srv.state.mcp_service().unwrap();
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    let all = keys(&mcp.frozen_tools("default").await);

    let (s, r) = srv
        .send(
            "PUT",
            "/api/mcp/agent-tools/plain",
            Some(json!({"tools": ["fake/echo"]})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(
        keys(&mcp.frozen_tools("plain").await),
        vec!["mcp:fake:echo"]
    );
    assert_eq!(
        keys(&mcp.frozen_tools("default").await),
        all,
        "others keep all"
    );

    // `server/*` lets a whole server through; an empty list offers nothing.
    srv.send(
        "PUT",
        "/api/mcp/agent-tools/plain",
        Some(json!({"tools": ["fake/*"]})),
    )
    .await;
    assert_eq!(keys(&mcp.frozen_tools("plain").await), all);
    srv.send(
        "PUT",
        "/api/mcp/agent-tools/plain",
        Some(json!({"tools": []})),
    )
    .await;
    assert!(mcp.frozen_tools("plain").await.is_empty());
    // `null` lifts the limit.
    srv.send(
        "PUT",
        "/api/mcp/agent-tools/plain",
        Some(json!({"tools": null})),
    )
    .await;
    assert_eq!(keys(&mcp.frozen_tools("plain").await), all);

    // Refusals: bad pattern, unknown agent.
    let (s, _) = srv
        .send(
            "PUT",
            "/api/mcp/agent-tools/plain",
            Some(json!({"tools": ["echo"]})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = srv
        .send(
            "PUT",
            "/api/mcp/agent-tools/ghost",
            Some(json!({"tools": []})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_agent_can_only_narrow_what_the_administrator_gave_it() {
    let srv = start(vec![], |cfg| {
        cfg.mcp_servers.insert("fake".into(), stdio());
        cfg.mcp
            .agent_tools
            .insert("narrow".into(), vec!["fake/echo".into()]);
        make_profile(
            &cfg.data_dir,
            "narrow",
            "tools:\n  mcp_tools: [\"fake/echo\", \"fake/not_given_by_the_admin\"]\n",
        );
        make_profile(&cfg.data_dir, "off", "tools:\n  mcp_tools: []\n");
        make_profile(&cfg.data_dir, "broken", "tools:\n  mcp_tools: [\"nope\"]\n");
    })
    .await;
    let mcp = srv.state.mcp_service().unwrap();
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    // Its own list names a tool the administrator did not give: still only `echo`.
    assert_eq!(
        keys(&mcp.frozen_tools("narrow").await),
        vec!["mcp:fake:echo"]
    );
    assert!(mcp.frozen_tools("off").await.is_empty());
    // An unreadable policy offers nothing, never everything.
    assert!(mcp.frozen_tools("broken").await.is_empty());
}
