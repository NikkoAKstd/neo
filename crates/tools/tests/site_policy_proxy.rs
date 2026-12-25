//! `web.policy` côté outil proxy `web_fetch` : valeur du modèle jamais gardée, site refusé avant
//! tout envoi au démon, politique vide sans effet.
#![cfg(unix)]

use std::sync::Arc;

use neo_core::site_policy::SitePolicy;
use neo_core::{Tool, ToolCtx};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::proxy::ProxyTool;
use serde_json::json;

fn tool(deny: &[&str], allow: &[&str]) -> ProxyTool {
    let client = Arc::new(ToolClient::connect(
        "/nonexistent/neo-test.sock",
        ClientCaps::default(),
    ));
    let d: Vec<String> = deny.iter().map(|s| s.to_string()).collect();
    let a: Vec<String> = allow.iter().map(|s| s.to_string()).collect();
    ProxyTool::new(client, "web_fetch")
        .unwrap()
        .with_site(Some(Arc::new(SitePolicy::new(&d, &a).unwrap())))
}

fn ctx() -> ToolCtx {
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: tokio_util::sync::CancellationToken::new(),
        progress: tx,
        host: None,
    }
}

#[tokio::test]
async fn the_server_sets_the_policy_and_drops_the_one_the_model_wrote() {
    let t = tool(&["blocked.example"], &[]);
    let out = t.prepare_args(
        "s",
        json!({"url": "https://ok.example/", "site_policy": {"deny": [], "allow": []}}),
    );
    assert_eq!(out["site_policy"]["deny"], json!(["blocked.example"]));
    assert_eq!(out["site_policy"]["allow"], json!([]));
    // No policy configured: nothing is sent, and a model value is removed anyway.
    let plain = ProxyTool::new(
        Arc::new(ToolClient::connect(
            "/nonexistent/x.sock",
            ClientCaps::default(),
        )),
        "web_fetch",
    )
    .unwrap();
    let out = plain.prepare_args(
        "s",
        json!({"url": "https://a/", "site_policy": {"allow": ["evil.example"]}}),
    );
    assert!(out.get("site_policy").is_none(), "{out}");
    // An empty policy is the same as none.
    let empty = tool(&[], &[]);
    assert!(empty
        .prepare_args("s", json!({"url": "https://a/"}))
        .get("site_policy")
        .is_none());
}

#[tokio::test]
async fn a_blocked_site_is_refused_before_the_daemon_is_asked() {
    let t = tool(&["blocked.example"], &[]);
    // The daemon is not there: a call that reached it would say so; the policy answers first.
    for url in [
        "https://blocked.example/x",
        "HTTPS://Sub.BLOCKED.example./x",
        "https://user:pw@blocked.example/x",
        "https://blocked.example:8443/x",
    ] {
        let e = t.call(ctx(), json!({"url": url})).await.unwrap_err();
        assert!(e.contains("web.policy.deny"), "{url}: {e}");
    }
    // Ambiguous authorities cannot be judged: refused when a policy exists.
    for url in [
        "https://blocked.example\\@fine.example/",
        "https://fine.example%40blocked.example/",
        "https://a b.example/",
    ] {
        let e = t.call(ctx(), json!({"url": url})).await.unwrap_err();
        assert!(
            e.contains("domain names only") || e.contains("invalid"),
            "{url}: {e}"
        );
    }
    let e = t
        .call(ctx(), json!({"url": "https://fine.example/"}))
        .await
        .unwrap_err();
    assert!(
        !e.contains("web.policy"),
        "an allowed site goes on to the daemon: {e}"
    );
}
