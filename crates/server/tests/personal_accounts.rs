//! A connector where each person uses their own account: which account a conversation may use.

mod support;

use neo_extensions::mcp::McpGate as _;
use neo_server::extensions::mcp_oauth::{FileTokenStore, OAuthRecord, TokenStore as _};
use neo_store::config::McpServerEntry;
use neo_store::deployment_config::DeploymentMode;
use neo_store::NewSession;
use support::start_with;

const ANN: &str = "ann@example.com";
const BOB: &str = "bob@example.com";
const BOSS: &str = "boss@example.com";

#[tokio::test]
async fn a_conversation_only_uses_the_account_of_the_one_person_behind_it() {
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec![BOSS.into()];
        c.mcp.enabled = true;
        c.mcp_servers.insert(
            "tickets".into(),
            McpServerEntry {
                url: Some("https://tickets.example.com/mcp".into()),
                auth: Some("oauth".into()),
                accounts: Some("personal".into()),
                ..McpServerEntry::default()
            },
        );
    })
    .await;
    let mcp = srv.state.mcp_service().expect("mcp");
    let governance = srv.state.governance.clone();
    let session = |owner: Option<&'static str>| {
        let store = srv.state.store.clone();
        async move {
            let new = NewSession {
                model: "m".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            };
            let id = store.create_session(new).await.unwrap().id;
            if let Some(o) = owner {
                store.session_assign_task(&id, o, false).await.unwrap();
            }
            id.0
        }
    };
    let (anns, bobs, nobodys) = (
        session(Some(ANN)).await,
        session(Some(BOB)).await,
        session(None).await,
    );
    let route = |s: &str| {
        let (mcp, s) = (mcp.clone(), s.to_owned());
        async move { mcp.route("tickets", "list", &s).await }
    };

    // Nobody connected: each is asked to connect their own.
    assert!(route(&anns).await.unwrap_err().contains("My connections"));
    assert!(route(&nobodys).await.unwrap_err().contains("no single"));

    let connected = mcp.connections(ANN);
    assert_eq!(connected, vec![("tickets".to_owned(), false)]);
    // Ann signs in (the tokens land where the sign-in would put them).
    let record = OAuthRecord {
        access_token: "ann-token".into(),
        refresh_token: Some("r".into()),
        expires_at: None,
        token_endpoint: "https://tickets.example.com/token".into(),
        revocation_endpoint: None,
        issuer: "https://tickets.example.com".into(),
        client_id: "c".into(),
        client_secret: None,
        resource: "https://tickets.example.com/mcp".into(),
    };
    // The name of Ann's connection is the one a call is routed to.
    let refused = route(&anns).await.unwrap_err();
    assert!(refused.contains("not connected"), "{refused}");
    let key: String = {
        use sha2::{Digest, Sha256};
        Sha256::digest(ANN.as_bytes())
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let name = format!("tickets@{key}");
    match neo_store::secrets::vault_for(&srv.state.secrets.home).filter(|v| v.is_available()) {
        Some(v) => v
            .set(
                &format!("MCP_OAUTH_TICKETS__{}", key.to_uppercase()),
                &serde_json::to_string(&record).unwrap(),
            )
            .unwrap(),
        None => FileTokenStore::new(&srv.state.config.data_dir)
            .put(&name, &record)
            .unwrap(),
    }
    assert_eq!(route(&anns).await.unwrap(), name);
    // The approval card says whose account will act.
    let said = mcp.account("tickets", &anns).await;
    assert_eq!(said, Some(format!("with the account of {ANN}")));
    // Bob never gets Ann's.
    assert!(route(&bobs).await.unwrap_err().contains("not connected"));

    // An administrator writes in Ann's conversation: her account is set aside until she writes again.
    governance.note_write(BOSS, &anns, false).await;
    assert!(route(&anns).await.unwrap_err().contains("no single"));
    governance.note_write(ANN, &anns, true).await;
    assert_eq!(route(&anns).await.unwrap(), name);

    // A disabled login's accounts are no longer used.
    governance.set_disabled(ANN, true).await.unwrap();
    assert!(route(&anns).await.is_err());
}

#[tokio::test]
async fn each_person_saves_their_own_token_for_a_connector_that_takes_one() {
    let keys = tempfile::tempdir().unwrap();
    let key = keys.path().join("vault.key");
    std::fs::write(&key, "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let srv = start_with(vec![], |c| {
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.mcp.enabled = true;
        c.vault.key_file = key.to_string_lossy().into_owned();
        c.mcp_servers.insert(
            "forge".into(),
            McpServerEntry {
                url: Some("https://forge.example.com/mcp".into()),
                headers: [("Authorization".into(), "Bearer ${PERSONAL_TOKEN}".into())].into(),
                accounts: Some("personal".into()),
                ..McpServerEntry::default()
            },
        );
    })
    .await;
    let mcp = srv.state.mcp_service().expect("mcp");
    let new = NewSession {
        model: "m".into(),
        system_prompt: String::new(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    };
    let anns = srv.state.store.create_session(new).await.unwrap().id;
    srv.state
        .store
        .session_assign_task(&anns, ANN, false)
        .await
        .unwrap();

    let refused = mcp.route("forge", "list", &anns.0).await.unwrap_err();
    assert!(refused.contains("not connected"), "{refused}");
    assert!(mcp.save_token("forge", ANN, "  ").is_err());
    mcp.save_token("forge", ANN, "ann-token").unwrap();
    assert_eq!(mcp.connections(ANN), vec![("forge".to_owned(), true)]);
    assert_eq!(mcp.connections(BOB), vec![("forge".to_owned(), false)]);
    let connection = mcp.route("forge", "list", &anns.0).await.unwrap();
    assert!(connection.starts_with("forge@"), "{connection}");
    // Disconnecting, or erasing the person, removes the token.
    mcp.forget_accounts(ANN).await;
    assert_eq!(mcp.connections(ANN), vec![("forge".to_owned(), false)]);
}

#[tokio::test]
async fn a_saved_token_is_tried_at_once_and_what_went_wrong_is_said_without_it() {
    let keys = tempfile::tempdir().unwrap();
    let key = keys.path().join("vault.key");
    std::fs::write(&key, "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let srv = start_with(vec![], |c| {
        c.mcp.enabled = true;
        c.vault.key_file = key.to_string_lossy().into_owned();
        c.mcp_servers.insert(
            "forge".into(),
            McpServerEntry {
                // Nothing listens there.
                url: Some("http://127.0.0.1:9/mcp".into()),
                headers: [("Authorization".into(), "Bearer ${PERSONAL_TOKEN}".into())].into(),
                accounts: Some("personal".into()),
                ..McpServerEntry::default()
            },
        );
    })
    .await;
    let mcp = srv.state.mcp_service().expect("mcp");
    mcp.save_token("forge", ANN, "very-secret-token").unwrap();
    let problem = mcp.try_token("forge", ANN).await.expect("unreachable");
    assert!(!problem.contains("very-secret-token"), "{problem}");
}
