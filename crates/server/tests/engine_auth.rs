//! Connexion d'un harnais à son compte depuis l'interface, avec un faux `claude`.
#![cfg(unix)]

mod support;

use std::os::unix::fs::PermissionsExt;

use axum::body::Body;
use axum::http::{header, Request};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::config::{ProviderEntry, PROVIDER_KIND_ENGINE_CLAUDE};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const FAKE: &str = r#"#!/bin/sh
D="$(dirname "$0")"
case "$1 $2" in
"auth status")
  if [ -n "$CLAUDE_CODE_OAUTH_TOKEN" ]; then echo '{"loggedIn":true,"authMethod":"oauth_token"}'
  elif [ -f "$D/ok" ]; then echo '{"loggedIn":true,"authMethod":"claude.ai"}'
  else echo '{"loggedIn":false}'; exit 1; fi ;;
"auth login")
  echo "If the browser didn't open, visit:"
  echo "https://claude.ai/oauth/authorize?state=abc"
  printf "Paste code here if prompted > "
  read code
  if [ "$code" = "good-code" ]; then touch "$D/ok"; exit 0; fi
  echo "Invalid code: expired or already used" >&2
  exit 1 ;;
"auth logout") rm -f "$D/ok" ;;
esac
"#;

async fn api(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json");
    let req = b
        .body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn sign_in_code_token_and_sign_out_of_a_harness() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("fake-claude");
    std::fs::write(&p, FAKE).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cmd = p.to_string_lossy().into_owned();
    let cmd2 = cmd.clone();
    let srv = start_in(dir, vec![], move |c| {
        use base64::Engine;
        let kd = tempfile::tempdir().unwrap();
        let kp = kd.path().join("vault.key");
        std::fs::write(
            &kp,
            base64::engine::general_purpose::STANDARD.encode([42u8; 32]),
        )
        .unwrap();
        std::fs::set_permissions(&kp, std::fs::Permissions::from_mode(0o600)).unwrap();
        c.vault.key_file = kp.to_string_lossy().into_owned();
        std::mem::forget(kd);
        c.providers.insert(
            "cc".into(),
            ProviderEntry {
                kind: PROVIDER_KIND_ENGINE_CLAUDE.into(),
                command: cmd,
                ..ProviderEntry::default()
            },
        );
    })
    .await;

    let (st, r) = api(&srv, "GET", "/api/engine/auth", None).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["engines"][0]["state"], "disconnected", "{r}");
    assert_eq!(r["engines"][0]["sso"], true);

    // A wrong code is refused, the right one connects.
    let (st, r) = api(
        &srv,
        "POST",
        "/api/engine/login",
        Some(json!({"provider": "cc", "mode": "sso"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["url"], "https://claude.ai/oauth/authorize?state=abc");
    assert_eq!(r["accepts_code"], true);
    let (st, r) = api(
        &srv,
        "POST",
        "/api/engine/login/code",
        Some(json!({"provider": "cc", "code": "bad"})),
    )
    .await;
    assert_eq!(st, 400);
    // The refusal says why: what the CLI printed last, never the code itself.
    let why = r.to_string();
    assert!(
        why.contains("Invalid code: expired or already used"),
        "{why}"
    );
    assert!(!why.contains("\"bad\""), "{why}");
    api(
        &srv,
        "POST",
        "/api/engine/login",
        Some(json!({"provider": "cc"})),
    )
    .await;
    let (st, r) = api(
        &srv,
        "POST",
        "/api/engine/login/code",
        Some(json!({"provider": "cc", "code": "good-code"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["state"], "connected", "{r}");
    assert_eq!(r["method"], "abonnement");

    let (_, r) = api(
        &srv,
        "POST",
        "/api/engine/logout",
        Some(json!({"provider": "cc"})),
    )
    .await;
    assert_eq!(r["state"], "disconnected", "{r}");

    // The long-lived token reaches the CLI as CLAUDE_CODE_OAUTH_TOKEN and is never shown back.
    let secret = "sk-ant-oat01-abcdefghijklmnopqrstuvwxyz";
    let (st, r) = api(
        &srv,
        "PUT",
        "/api/engine/token",
        Some(json!({"provider": "cc", "token": secret})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["state"], "connected", "{r}");
    assert_eq!(r["has_token"], true);
    assert!(!r.to_string().contains(secret));
    let (st, _) = api(
        &srv,
        "PUT",
        "/api/engine/token",
        Some(json!({"provider": "cc", "token": "short"})),
    )
    .await;
    assert_eq!(st, 400);
    let (_, r) = api(
        &srv,
        "DELETE",
        "/api/engine/token",
        Some(json!({"provider": "cc"})),
    )
    .await;
    assert_eq!(r["state"], "disconnected", "{r}");

    let (st, _) = api(
        &srv,
        "POST",
        "/api/engine/login",
        Some(json!({"provider": "nope"})),
    )
    .await;
    assert_eq!(st, 400);

    // Deleting the harness takes its token out of the vault (saved first: the test declared it in memory only).
    let (st, r) = api(
        &srv,
        "POST",
        "/api/provider/save",
        Some(json!({"name": "cc", "provider": {"kind": PROVIDER_KIND_ENGINE_CLAUDE, "base_url": "", "command": cmd2}})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    let (st, _) = api(
        &srv,
        "PUT",
        "/api/engine/token",
        Some(json!({"provider": "cc", "token": secret})),
    )
    .await;
    assert_eq!(st, 200);
    let (st, r) = api(
        &srv,
        "POST",
        "/api/provider/delete",
        Some(json!({"name": "cc"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["token_removed"], true, "{r}");
    assert_eq!(r["uninstalled"], false, "nothing was installed by Neo: {r}");
    assert!(srv
        .state
        .secrets
        .vault
        .get(&neo_server::engines::token_secret("cc"))
        .is_none());
}

#[tokio::test]
async fn limits_are_saved_and_checked_and_the_install_goes_through_npm() {
    let dir = tempfile::tempdir().unwrap();
    // A fake `npm`: creates <prefix>/node_modules/.bin/claude, like the real one would.
    let bin = dir.path().join("fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    let npm = bin.join("npm");
    std::fs::write(
        &npm,
        "#!/bin/sh\nP=\"\"\nwhile [ $# -gt 0 ]; do [ \"$1\" = \"--prefix\" ] && P=\"$2\"; shift; done\nmkdir -p \"$P/node_modules/.bin\" && printf '#!/bin/sh\\n' > \"$P/node_modules/.bin/claude\" && chmod 755 \"$P/node_modules/.bin/claude\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var(
        "PATH",
        format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        ),
    );
    let home = dir.path().to_path_buf();
    let srv = start_in(dir, vec![], |_| {}).await;
    let (st, r) = api(
        &srv,
        "POST",
        "/api/provider/save",
        Some(json!({"name": "cc", "provider": {"kind": PROVIDER_KIND_ENGINE_CLAUDE, "base_url": "", "command": "claude"}})),
    )
    .await;
    assert_eq!(st, 200, "{r}");

    let (_, r) = api(&srv, "GET", "/api/engine/auth", None).await;
    assert_eq!(r["engines"][0]["limits"]["memory_mb"], 256, "{r}");
    assert_eq!(r["engines"][0]["limits"]["nice"], 10, "{r}");
    assert_eq!(r["engines"][0]["install_source"], "npm", "{r}");

    let (st, r) = api(
        &srv,
        "PUT",
        "/api/engine/limits",
        Some(json!({"provider": "cc", "memory_mb": 512, "nice": 5, "timeout_secs": 600})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["limits"]["memory_mb"], 512, "{r}");
    assert_eq!(r["limits"]["timeout_secs"], 600, "{r}");
    // Out of range: refused, nothing written.
    let (st, _) = api(
        &srv,
        "PUT",
        "/api/engine/limits",
        Some(json!({"provider": "cc", "memory_mb": 10})),
    )
    .await;
    assert_eq!(st, 400);
    let (_, r) = api(&srv, "GET", "/api/engine/auth", None).await;
    assert_eq!(r["engines"][0]["limits"]["memory_mb"], 512, "{r}");

    let (st, r) = api(
        &srv,
        "POST",
        "/api/engine/install",
        Some(json!({"provider": "cc"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["installed"], true, "{r}");

    // The local install is shared by the harnesses of one kind: it goes with the last of them.
    let installed = home.join("engines").join(PROVIDER_KIND_ENGINE_CLAUDE);
    assert!(installed.join("node_modules/.bin/claude").is_file());
    let (st, r) = api(
        &srv,
        "POST",
        "/api/provider/save",
        Some(json!({"name": "cc2", "provider": {"kind": PROVIDER_KIND_ENGINE_CLAUDE, "base_url": "", "command": "claude"}})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    let (st, r) = api(
        &srv,
        "POST",
        "/api/provider/delete",
        Some(json!({"name": "cc"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["uninstalled"], false, "cc2 still uses it: {r}");
    assert!(installed.is_dir());
    let (st, r) = api(
        &srv,
        "POST",
        "/api/provider/delete",
        Some(json!({"name": "cc2"})),
    )
    .await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["uninstalled"], true, "{r}");
    assert!(!installed.exists());
}
