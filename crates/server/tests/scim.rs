//! SCIM 2.0 : l'IdP provisionne les logins et leurs groupes ; le rôle suit les groupes, un login déprovisionné
//! ou non provisionné est refusé (avec `require_provisioned`), le jeton est exigé.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::deployment_config::DeploymentMode;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const TOKEN: &str = "scim-token-0123456789abcdef";
const BOSS: &str = "boss@example.com";

async fn send(
    srv: &Srv,
    method: &str,
    uri: &str,
    auth: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if !auth.is_empty() {
        b = b.header(header::AUTHORIZATION, format!("Bearer {auth}"));
    }
    let req = match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/scim+json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn scim(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    send(srv, method, uri, TOKEN, body).await
}

/// Une requête de l'API par un login (jeton émis pour lui).
async fn as_login(srv: &Srv, login: &str, uri: &str) -> (StatusCode, Value) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(login, now())
        .await
        .unwrap()
        .access;
    send(srv, "GET", uri, &token, None).await
}

async fn enterprise(require: bool) -> Srv {
    start_with(vec![], |c| {
        neo_store::config::write_secret(&c.data_dir, "SCIM_TOKEN", TOKEN).unwrap();
        c.deployment.mode = DeploymentMode::Enterprise;
        c.auth.allowed_logins = vec!["*@example.com".into()];
        c.enterprise.admins = vec![BOSS.into()];
        c.enterprise.default_role = "reader".into();
        c.enterprise.group_roles.operators = vec!["Neo Users".into()];
        c.enterprise.group_roles.admins = vec!["Neo Admins".into()];
        c.enterprise.scim.enabled = true;
        c.enterprise.scim.token_env = Some("SCIM_TOKEN".into());
        c.enterprise.scim.require_provisioned = require;
    })
    .await
}

#[tokio::test]
async fn scim_provisions_users_and_groups_that_drive_roles() {
    let srv = enterprise(false).await;

    // The token is required.
    let (st, _) = send(&srv, "GET", "/scim/v2/Users", "", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = send(
        &srv,
        "GET",
        "/scim/v2/Users",
        "wrong-token-0123456789",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, cfg) = scim(&srv, "GET", "/scim/v2/ServiceProviderConfig", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cfg["patch"]["supported"], true);

    // Create a user; a second creation conflicts; a login outside allowed_logins is refused.
    let (st, alice) = scim(
        &srv,
        "POST",
        "/scim/v2/Users",
        Some(json!({"schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"], "userName": "alice@example.com",
                    "name": {"givenName": "Alice", "familyName": "Martin"}, "externalId": "00u1", "active": true})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{alice}");
    assert_eq!(alice["displayName"], "Alice Martin");
    let alice_id = alice["id"].as_str().unwrap().to_owned();
    let (st, err) = scim(
        &srv,
        "POST",
        "/scim/v2/Users",
        Some(json!({"userName": "alice@example.com"})),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(err["scimType"], "uniqueness");
    let (st, _) = scim(
        &srv,
        "POST",
        "/scim/v2/Users",
        Some(json!({"userName": "eve@evil.test"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Filter by userName (case ignored).
    let (_, list) = scim(
        &srv,
        "GET",
        "/scim/v2/Users?filter=userName%20eq%20%22ALICE%40example.com%22",
        None,
    )
    .await;
    assert_eq!(list["totalResults"], 1);
    assert_eq!(list["Resources"][0]["id"], alice_id.as_str());

    // Without a group, the default role (reader).
    let (_, me) = as_login(&srv, "alice@example.com", "/api/auth/me").await;
    assert_eq!(me["role"], "reader");
    // Something of theirs is waiting: the administrators are to be told when they are disabled.
    let job = neo_store::NewCronJob {
        name: "weekly".into(),
        prompt: "report".into(),
        schedule: "0 9 * * 1".into(),
        timezone: "UTC".into(),
        deliver: "local".into(),
        model: None,
        provider: None,
        base_url: None,
        next_run_at: None,
    };
    let origin = neo_store::JobOrigin {
        owner: Some("alice@example.com".into()),
        paused: true,
        ..Default::default()
    };
    srv.state.store.create_job_with(job, origin).await.unwrap();

    // A group makes her an operator.
    let (st, group) = scim(
        &srv,
        "POST",
        "/scim/v2/Groups",
        Some(json!({"displayName": "Neo Users", "members": [{"value": alice_id}]})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{group}");
    let gid = group["id"].as_str().unwrap().to_owned();
    let (_, me) = as_login(&srv, "alice@example.com", "/api/auth/me").await;
    assert_eq!(me["role"], "operator");
    let (_, u) = scim(&srv, "GET", &format!("/scim/v2/Users/{alice_id}"), None).await;
    assert_eq!(u["groups"][0]["display"], "Neo Users");

    // Entra-style PATCH: remove her from the group, then deactivate her ("False" as a string).
    let (st, _) = scim(
        &srv,
        "PATCH",
        &format!("/scim/v2/Groups/{gid}"),
        Some(json!({"schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
                    "Operations": [{"op": "Remove", "path": format!("members[value eq \"{alice_id}\"]")}]})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, me) = as_login(&srv, "alice@example.com", "/api/auth/me").await;
    assert_eq!(me["role"], "reader");
    let (st, u) = scim(
        &srv,
        "PATCH",
        &format!("/scim/v2/Users/{alice_id}"),
        Some(
            json!({"schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
                    "Operations": [{"op": "Replace", "path": "active", "value": "False"}]}),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(u["active"], false);
    let (st, _) = as_login(&srv, "alice@example.com", "/api/auth/me").await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // userName cannot change.
    let (st, err) = scim(
        &srv,
        "PUT",
        &format!("/scim/v2/Users/{alice_id}"),
        Some(json!({"userName": "alice2@example.com"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["scimType"], "mutability");

    // Delete: gone from SCIM, still disabled for Neo; the group goes too.
    let (st, _) = scim(&srv, "DELETE", &format!("/scim/v2/Users/{alice_id}"), None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = scim(&srv, "GET", &format!("/scim/v2/Users/{alice_id}"), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = as_login(&srv, "alice@example.com", "/api/auth/me").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = scim(&srv, "DELETE", &format!("/scim/v2/Groups/{gid}"), None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // Every change is audited, under the actor "scim". Entries are written in the background: allow them a moment.
    let expected = [
        "scim.user.create",
        "scim.group.create",
        "scim.group.patch",
        "scim.user.patch",
        "account.work_left",
        "scim.user.delete",
    ];
    let mut actions: Vec<String> = Vec::new();
    for _ in 0..100 {
        let (_, audit) = as_login(&srv, BOSS, "/api/audit?actor=scim&limit=50").await;
        actions = audit["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["action"].as_str().map(str::to_owned))
            .collect();
        if expected.iter().all(|a| actions.iter().any(|x| x == a)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    for a in expected {
        assert!(actions.iter().any(|x| x == a), "{a} not in {actions:?}");
    }
}

#[tokio::test]
async fn require_provisioned_admits_only_provisioned_logins_and_declared_admins() {
    let srv = enterprise(true).await;
    let (st, _) = as_login(&srv, "bob@example.com", "/api/auth/me").await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    // A declared administrator is never locked out.
    let (st, _) = as_login(&srv, BOSS, "/api/auth/me").await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = scim(
        &srv,
        "POST",
        "/scim/v2/Users",
        Some(json!({"userName": "bob@example.com"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _) = as_login(&srv, "bob@example.com", "/api/auth/me").await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn scim_is_off_outside_enterprise_mode() {
    let srv = start_with(vec![], |c| {
        c.enterprise.scim.enabled = true;
        c.enterprise.scim.token_env = Some("SCIM_TOKEN".into());
    })
    .await;
    let (st, _) = scim(&srv, "GET", "/scim/v2/Users", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}
