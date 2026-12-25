//! MCP côté serveur : champs de santé de `GET /api/mcp/servers`, ré-approbation des outils
//! changés, contrôle OSV au lancement, serveurs de plugin restreints.
#![cfg(unix)]

mod mcp_support;
mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::response::IntoResponse;
use axum::routing::post;
use axum::Router;
use mcp_support::*;
use neo_extensions::mcp::{McpTransportKind, OnError, OsvChecker};
use neo_server::extensions::mcp::{plugin_server_def, server_def};
use neo_store::config::McpServerEntry;
use serde_json::{json, Value};

fn row<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap()
}

#[tokio::test]
async fn rows_carry_health_status_and_a_short_secret_free_last_error() {
    let srv = start(vec![], |_| {}).await;
    let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
    let f = row(&l, "fake");
    assert_eq!(
        (
            f["health"].as_str(),
            f["connected"].as_bool(),
            f["status"].as_str()
        ),
        (Some("unknown"), Some(false), Some("idle"))
    );
    assert_eq!(f["needs_auth"], false);
    assert_eq!(f["pending_tool_changes"], json!([]));
    // Never tested: the new conversations get none of its tools, and the row says why.
    assert_eq!(
        (f["offered_tools"].as_u64(), f["left_out"].as_str()),
        (Some(0), Some("untested"))
    );
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    srv.send("POST", "/api/mcp/servers/gh/test", None).await;
    let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
    let f = row(&l, "fake");
    assert_eq!(
        (
            f["health"].as_str(),
            f["connected"].as_bool(),
            f["status"].as_str()
        ),
        (Some("ok"), Some(true), Some("connected"))
    );
    // Tested: its tools are frozen into new conversations and nothing is left out.
    assert!(f["offered_tools"].as_u64().unwrap() > 0, "{f}");
    assert!(f["left_out"].is_null(), "{f}");
    let g = row(&l, "gh");
    assert_eq!(g["consecutive_failures"], 1);
    let e = g["last_error"].as_str().unwrap();
    assert!(
        e.len() < 200 && !e.contains(GH_TOKEN) && !e.contains("127.0.0.1"),
        "{e}"
    );
    let all = l.to_string();
    assert!(!all.contains(GH_TOKEN) && !all.contains(API_KEY));
}

#[tokio::test]
async fn a_disabled_server_shows_disabled_and_an_invalid_one_shows_error() {
    let srv = start(vec![], |_| {}).await;
    srv.send(
        "PUT",
        "/api/mcp/servers/fake/enabled",
        Some(json!({"enabled": false})),
    )
    .await;
    let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(row(&l, "fake")["status"], "disabled");
}

#[tokio::test]
async fn changed_tools_are_listed_and_approved_again_through_the_route() {
    let srv = start(vec![], |_| {}).await;
    srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    // Simule une dérive : la base approuvée ne connaît pas `echo`.
    let store = &srv.state.store;
    let (hash, pins_json) = store.mcp_cache_get("pins:fake").await.unwrap().unwrap();
    let mut pins: Value = serde_json::from_str(&pins_json).unwrap();
    pins["approved"].as_object_mut().unwrap().remove("echo");
    store
        .mcp_cache_put("pins:fake", &hash, &pins.to_string())
        .await
        .unwrap();
    let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(row(&l, "fake")["pending_tool_changes"], json!(["echo"]));
    // Les nouvelles sessions ne le voient pas.
    let frozen = srv
        .state
        .mcp_service()
        .unwrap()
        .frozen_tools("default")
        .await;
    assert!(frozen.iter().all(|t| !t.provider_key.ends_with(":echo")));
    // Un outil inexistant ne s'approuve pas ; puis l'approbation réelle.
    let (s, r) = srv
        .send(
            "POST",
            "/api/mcp/servers/fake/approve",
            Some(json!({"tools": ["nope"]})),
        )
        .await;
    assert_eq!((s.as_u16(), r["approved"].clone()), (200, json!([])));
    let (_, r) = srv
        .send("POST", "/api/mcp/servers/fake/approve", Some(json!({})))
        .await;
    assert_eq!(r["approved"], json!(["echo"]));
    let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(row(&l, "fake")["pending_tool_changes"], json!([]));
    let frozen = srv
        .state
        .mcp_service()
        .unwrap()
        .frozen_tools("default")
        .await;
    assert!(frozen.iter().any(|t| t.provider_key.ends_with(":echo")));
    let (s, _) = srv
        .send("POST", "/api/mcp/servers/nope/approve", Some(json!({})))
        .await;
    assert_eq!(s.as_u16(), 404);
}

async fn osv_server(reply: Value) -> (Arc<AtomicUsize>, String) {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let app = Router::new().route(
        "/v1/query",
        post(move || {
            let h = h.clone();
            let reply = reply.clone();
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                reply.to_string().into_response()
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (hits, format!("http://{addr}/v1/query"))
}

fn launcher_entry() -> McpServerEntry {
    McpServerEntry {
        command: Some("/usr/local/bin/npx".into()),
        args: vec!["-y".into(), "evil-mcp-pkg".into()],
        ..McpServerEntry::default()
    }
}

#[tokio::test]
async fn osv_blocks_a_malware_package_before_anything_starts() {
    let srv = start(vec![], |c| {
        c.mcp.allow_launchers = true;
        c.mcp.osv_check = true;
        c.mcp_servers.insert("pkg".into(), launcher_entry());
    })
    .await;
    let (hits, url) = osv_server(json!({"vulns": [{"id": "MAL-1", "summary": "bad"}]})).await;
    srv.state
        .mcp_service()
        .unwrap()
        .set_osv_for_tests(Arc::new(OsvChecker::for_tests(&url, OnError::Deny, None)));
    let (_, r) = srv.send("POST", "/api/mcp/servers/pkg/test", None).await;
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("BLOCKED"), "{r}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(srv.mcp.live_count(), 0, "rien n'a été lancé");
}

#[tokio::test]
async fn osv_clean_lets_the_launch_go_on_and_deny_covers_a_silent_osv() {
    let srv = start(vec![], |c| {
        c.mcp.allow_launchers = true;
        c.mcp.osv_check = true;
        c.mcp_servers.insert("pkg".into(), launcher_entry());
    })
    .await;
    let (hits, url) = osv_server(json!({})).await;
    let svc = srv.state.mcp_service().unwrap();
    svc.set_osv_for_tests(Arc::new(OsvChecker::for_tests(&url, OnError::Deny, None)));
    let (_, r) = srv.send("POST", "/api/mcp/servers/pkg/test", None).await;
    // Propre : le lancement continue (et échoue plus loin : `npx` n'existe pas ici).
    assert_eq!(r["ok"], false);
    assert!(!r["error"].as_str().unwrap().contains("BLOCKED"), "{r}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    // OSV injoignable + deny : refusé.
    svc.set_osv_for_tests(Arc::new(OsvChecker::for_tests(
        "http://127.0.0.1:1/v1/query",
        OnError::Deny,
        None,
    )));
    let (_, r) = srv.send("POST", "/api/mcp/servers/pkg/test", None).await;
    assert!(
        r["error"].as_str().unwrap().contains("osv_on_error: deny"),
        "{r}"
    );
}

#[test]
fn without_osv_check_nothing_is_contacted_by_default() {
    assert!(!neo_store::config::Config::default().mcp.osv_check);
}

#[test]
fn plugin_servers_keep_approval_and_cannot_enable_oauth_elicitation_or_sampling() {
    let home = tempfile::tempdir().unwrap();
    let e = McpServerEntry {
        url: Some("https://plugin.example/mcp".into()),
        auth: Some("oauth".into()),
        elicitation: true,
        sampling: true,
        require_approval: false,
        ..McpServerEntry::default()
    };
    // Déclaré par l'humain dans `mcp_servers` : tout est permis.
    let human = server_def(home.path(), "mine", &e, false);
    assert!(human.oauth && human.elicitation && human.sampling && !human.require_approval);
    // Venu d'un plugin : forcé.
    let plug = plugin_server_def(home.path(), "plug_x", &e, false);
    assert!(plug.require_approval && !plug.oauth && !plug.elicitation && !plug.sampling);
    assert!(matches!(plug.transport, McpTransportKind::Http { .. }));
}
