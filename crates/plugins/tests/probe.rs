//! Port des sondes `has_enabled_agent_plugin_mcp` de `test_agent_plugins.py` : la sonde de démarrage
//! partage la collecte de manifests et le gate de la découverte complète, sans rien charger.

mod common;

use common::{world, write_json};
use neo_plugins::{has_enabled_portable_mcp, MCP_SCHEMA_V1, PLUGIN_SCHEMA_V1};
use serde_json::{json, Value};

fn portable(w: &common::World, servers: Value) {
    let dir = w.user().join("portable");
    write_json(
        &dir.join("plugin.json"),
        &json!({"$schema": PLUGIN_SCHEMA_V1, "name": "portable.test"}),
    );
    write_json(
        &dir.join("mcp.json"),
        &json!({"$schema": MCP_SCHEMA_V1, "mcpServers": servers}),
    );
}

fn probe(w: &common::World, cfg: Value) -> bool {
    has_enabled_portable_mcp(&cfg, &w.roots(), &w.home, false)
}

#[test]
fn enabled_portable_mcp_is_found_and_disabled_wins() {
    let w = world();
    portable(
        &w,
        json!({"worker": {"type": "stdio", "command": "python"}}),
    );
    assert!(probe(
        &w,
        json!({"plugins": {"enabled": ["portable.test"]}})
    ));
    assert!(!probe(
        &w,
        json!({"plugins": {"enabled": ["portable.test"], "disabled": ["portable.test"]}})
    ));
    assert!(!probe(&w, json!({"plugins": {"enabled": []}})));
    assert!(!probe(&w, json!({"plugins": {}})));
    assert!(!probe(&w, json!({})));
    assert!(!probe(&w, json!({"plugins": "x"})));
}

#[test]
fn the_probe_creates_no_data_directory() {
    let w = world();
    portable(
        &w,
        json!({"worker": {"type": "stdio", "command": "python", "cwd": "${PLUGIN_DATA}/state"}}),
    );
    assert!(probe(
        &w,
        json!({"plugins": {"enabled": ["portable.test"]}})
    ));
    assert!(!w.home.join("plugin-data").exists());
}

#[test]
fn streamable_http_counts_and_unsupported_only_does_not() {
    let w = world();
    portable(
        &w,
        json!({"remote": {"type": "streamable-http", "url": "https://example.test/mcp"}}),
    );
    assert!(probe(
        &w,
        json!({"plugins": {"enabled": ["portable.test"]}})
    ));
    portable(
        &w,
        json!({"remote": {"type": "sse", "url": "https://example.test/sse"}}),
    );
    assert!(!probe(
        &w,
        json!({"plugins": {"enabled": ["portable.test"]}})
    ));
}

#[test]
fn a_native_manifest_in_the_same_directory_takes_precedence_over_plugin_json() {
    let w = world();
    portable(
        &w,
        json!({"worker": {"type": "stdio", "command": "python"}}),
    );
    std::fs::write(
        w.user().join("portable").join("plugin.yaml"),
        "name: native\n",
    )
    .unwrap();
    assert!(!probe(
        &w,
        json!({"plugins": {"enabled": ["portable.test"]}})
    ));
}

#[test]
fn safe_mode_and_unreadable_packages_fail_closed() {
    let w = world();
    portable(
        &w,
        json!({"worker": {"type": "stdio", "command": "python"}}),
    );
    let cfg = json!({"plugins": {"enabled": ["portable.test"]}});
    assert!(!has_enabled_portable_mcp(&cfg, &w.roots(), &w.home, true));
    std::fs::write(w.user().join("portable").join("mcp.json"), "{broken").unwrap();
    assert!(!probe(&w, cfg));
}
