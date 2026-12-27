//! `/api/mcp/*` et les méthodes `mcp.servers.list|test`, `mcp.catalog`, `reload.mcp`, comparés
//! aux relevés du serveur Python (`tests/contract/recorded/mcp_{rest,rpc}.jsonl`, lignes en
//! commentaire), contre un vrai démon MCP et `fake_mcp.py`.
#![cfg(unix)]

mod mcp_support;
mod support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use mcp_support::*;
use neo_store::ExtKind;
use neo_testkit::assert_same_shape;
use serde_json::{json, Value};

fn recorded(file: &str, line: usize) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/../../tests/contract/recorded/{file}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(text.lines().nth(line - 1).unwrap()).unwrap();
    v.get("http")
        .map(|h| h["response"].clone())
        .unwrap_or_else(|| v["frame"].clone())
}

/// Clés ajoutées par neo aux lignes de serveur (absentes du relevé upstream) : on vérifie
/// qu'elles sont là, puis on les retire avant de comparer les formes relevées (changement
/// voulu de ce test : les champs existants, eux, ne bougent pas).
const BMCP_KEYS: [&str; 12] = [
    "status",
    "connected",
    "needs_auth",
    "health",
    "restarts",
    "consecutive_failures",
    "last_error",
    "pending_tool_changes",
    "offered_tools",
    "left_out",
    "on_demand",
    "grants",
];

fn recorded_part(row: &Value) -> Value {
    let mut r = row.clone();
    for k in BMCP_KEYS {
        assert!(r.get(k).is_some(), "row lacks {k}: {row}");
        r.as_object_mut().unwrap().remove(k);
    }
    r
}

fn row<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap_or_else(|| panic!("no row {name} in {list}"))
}

#[tokio::test]
async fn list_has_the_recorded_shape_and_no_secret() {
    let srv = start(vec![], |_| {}).await;
    let (s, bytes) = srv
        .bytes("GET", "/api/mcp/servers", None, Some(&srv.token))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_no_secret("GET /api/mcp/servers", &bytes);
    let list: Value = serde_json::from_slice(&bytes).unwrap();
    let names: Vec<&str> = list["servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["broken", "fake", "gh"], "sorted by name");
    // mcp_rest.jsonl:1 : une ligne stdio (`fake`) et une ligne HTTP à en-tête (`fakehttp`).
    let rec = recorded("mcp_rest", 1);
    // `env` : noms propres à chaque banc (valeurs comparées plus bas).
    assert_same_shape(
        &recorded_part(row(&list, "fake")),
        row(&rec, "fake"),
        &["env"],
    );
    assert_same_shape(&recorded_part(row(&list, "gh")), row(&rec, "fakehttp"), &[]);
    let fake = row(&list, "fake");
    assert_eq!(fake["transport"], "stdio");
    assert_eq!(fake["url"], Value::Null);
    assert_eq!(fake["env"], json!({"API_KEY": "***"}), "raw value masked");
    assert_eq!(fake["auth"], Value::Null);
    assert_eq!(fake["enabled"], true);
    assert_eq!(fake["source"], "config");
    assert_eq!(fake["plugin"], Value::Null);
    assert_eq!(fake["tools"], Value::Null);
    let gh = row(&list, "gh");
    assert_eq!(gh["transport"], "http");
    assert_eq!(gh["auth"], "header");
    let url = gh["url"].as_str().unwrap();
    assert!(url.starts_with("https://127.0.0.1:"), "{url}");
    assert!(url.ends_with("/mcp"), "no query, no userinfo: {url}");
    assert!(!String::from_utf8_lossy(&bytes).contains("Bearer"));
    assert!(gh.get("headers").is_none());
    srv.assert_config_unchanged();
}

#[tokio::test]
async fn an_invalid_entry_is_listed_with_its_error_and_tools_shows_include() {
    let srv = start(vec![], |c| {
        let mut e = stdio();
        e.command = Some("relative/server".into());
        c.mcp_servers.insert("rel".into(), e);
        let mut f = stdio();
        f.tools.include = vec!["echo".into()];
        c.mcp_servers.insert("only".into(), f);
        let mut u = stdio();
        u.env
            .insert("MISSING".into(), "${NOT_SET_ANYWHERE_42}".into());
        c.mcp_servers.insert("unset".into(), u);
    })
    .await;
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(
        row(&list, "rel")["error"],
        "MCP command must be an absolute path"
    );
    assert_eq!(row(&list, "only")["tools"], json!(["echo"]));
    assert!(row(&list, "fake").get("error").is_none());
    let (_, t) = srv.send("POST", "/api/mcp/servers/unset/test", None).await;
    assert_eq!(t["ok"], false);
    assert!(
        t["error"]
            .as_str()
            .unwrap()
            .contains("environment variable NOT_SET_ANYWHERE_42 is not set"),
        "{t}"
    );
}

#[tokio::test]
async fn testing_a_stdio_server_lists_its_tools_and_fills_the_cache() {
    let srv = start(vec![], |_| {}).await;
    let (s, bytes) = srv
        .bytes("POST", "/api/mcp/servers/fake/test", None, Some(&srv.token))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_no_secret("test fake", &bytes);
    let r: Value = serde_json::from_slice(&bytes).unwrap();
    // mcp_rest.jsonl:3
    assert_same_shape(&r, &recorded("mcp_rest", 3), &[]);
    assert_eq!(r["ok"], true);
    assert_eq!(r["tools"][0]["name"], "echo");
    assert_eq!(r["tools"][0]["description"], "Echo the text back.");
    // 9 : `ask_elicit` s'est ajouté à `fake_mcp.py`.
    assert_eq!(r["tools"].as_array().unwrap().len(), 9);
    let cached = srv.state.store.mcp_cache_get("fake").await.unwrap();
    assert!(cached.is_some_and(|(_, json)| json.contains("echo")));
    // Le test laisse le serveur vivant.
    assert_eq!(srv.mcp.live_count(), 1);
    assert_eq!(srv.state.mcp_service().unwrap().stats(), (1, 0));
    let (_, stats) = srv.send("GET", "/api/system/stats", None).await;
    assert_eq!(stats["mcp_live"], 1);
    assert_eq!(stats["mcp_in_flight"], 0);
}

#[tokio::test]
async fn a_failing_server_answers_ok_false_without_secret() {
    let srv = start(vec![], |_| {}).await;
    for name in ["broken", "gh"] {
        let (s, bytes) = srv
            .bytes(
                "POST",
                &format!("/api/mcp/servers/{name}/test"),
                None,
                Some(&srv.token),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{name}");
        assert_no_secret(name, &bytes);
        let r: Value = serde_json::from_slice(&bytes).unwrap();
        // mcp_rest.jsonl:6-7
        assert_same_shape(&r, &recorded("mcp_rest", 6), &[]);
        assert_eq!(r["ok"], false);
        assert_eq!(r["tools"], json!([]));
        assert!(!r["error"].as_str().unwrap().is_empty());
        if name == "broken" {
            assert!(
                r["error"]
                    .as_str()
                    .unwrap()
                    .contains("cannot start the server (mcp_"),
                "{r}"
            );
        }
    }
    for l in srv.logs() {
        assert_no_secret("log", l.as_bytes());
    }
}

/// Un processus qui meurt en écrivant son secret sur stderr : l'erreur du test montre la fin
/// de stderr, expurgée.
#[tokio::test]
async fn a_crashing_server_shows_its_stderr_redacted() {
    let srv = start(vec![], |c| {
        let mut e = stdio();
        e.args = vec![
            "-c".into(),
            "import os,sys; sys.stderr.write('boom ' + os.environ['API_KEY']); sys.exit(3)".into(),
        ];
        c.mcp_servers.insert("crash".into(), e);
    })
    .await;
    let (_, bytes) = srv
        .bytes(
            "POST",
            "/api/mcp/servers/crash/test",
            None,
            Some(&srv.token),
        )
        .await;
    assert_no_secret("crash test", &bytes);
    let r: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(r["ok"], false);
    let e = r["error"].as_str().unwrap();
    assert!(e.contains("exited with code 3"), "{e}");
    assert!(e.contains("boom ***"), "{e}");
    let logs = srv.logs();
    assert!(
        logs.iter()
            .any(|l| l.contains("mcp: server 'crash' exited with code 3")),
        "the exit is logged: {logs:?}"
    );
    for l in logs {
        assert_no_secret("log", l.as_bytes());
    }
}

#[tokio::test]
async fn unknown_names_are_404_and_never_reflected_when_hostile() {
    let srv = start(vec![], |_| {}).await;
    // mcp_rest.jsonl:5, 12
    let (s, r) = srv
        .send("POST", "/api/mcp/servers/no-such-server/test", None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(r, recorded("mcp_rest", 5));
    let (s, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/no-such-server/enabled",
            Some(json!({"enabled": true, "profile": "default"})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(r, recorded("mcp_rest", 12));
    let long = "x".repeat(300);
    let (s, r) = srv
        .send("POST", &format!("/api/mcp/servers/{long}/test"), None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(r, json!({"detail": "Server '' not found"}));
}

#[tokio::test]
async fn enabled_is_persisted_and_a_disable_stops_the_live_server() {
    let srv = start(vec![], |_| {}).await;
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true);
    assert_eq!(srv.mcp.live_count(), 1);
    // mcp_rest.jsonl:8
    let (s, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/enabled",
            Some(json!({"enabled": false, "profile": "default"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r, recorded("mcp_rest", 8));
    let o = srv
        .state
        .store
        .extension_overrides(ExtKind::Mcp)
        .await
        .unwrap();
    assert_eq!(o.get("fake"), Some(&false));
    let mcp = srv.mcp.clone();
    eventually("the disabled server stops", || mcp.live_count() == 0).await;
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(row(&list, "fake")["enabled"], false);
    // Un serveur désactivé se teste quand même (mcp_rest.jsonl:10).
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true);
    // mcp_rest.jsonl:13
    let (s, r) = srv
        .send("PUT", "/api/mcp/servers/fake/enabled", Some(json!({})))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r, recorded("mcp_rest", 13));
    let (s, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/enabled",
            Some(json!({"enabled": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r, json!({"ok": true, "name": "fake", "enabled": true}));
    srv.assert_config_unchanged();
}

#[tokio::test]
async fn bad_writes_are_refused_and_unknown_catalogue_entries_are_not_found() {
    let srv = start(vec![], |_| {}).await;
    let refused = json!({"detail": "MCP servers are configured on the host (config.yaml)"});
    // The collection itself has no PUT.
    let (s, r) = srv
        .send("PUT", "/api/mcp/servers", Some(json!({"servers": {}})))
        .await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r, refused);
    // Unknown servers: 404; an add without a name or with a program that is not confirmed: 400.
    for (m, uri) in [
        ("DELETE", "/api/mcp/servers/no-such-server"),
        ("PUT", "/api/mcp/servers/no-such-server"),
    ] {
        let (s, _) = srv
            .send(m, uri, Some(json!({"url": "https://example.com/mcp"})))
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{m} {uri}");
    }
    for body in [
        json!({"servers": {"x": {"command": "/bin/sh"}}}),
        json!({"name": "x", "command": "/bin/echo"}),
        json!({"name": "x", "command": "echo", "confirm_command": true}),
        json!({"name": "x", "url": "http://example.com/mcp"}),
        json!({"name": "X Y", "url": "https://example.com/mcp"}),
        json!({"name": "x", "url": "https://example.com/mcp", "bogus": 1}),
        json!({"name": "x", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer plain"}}),
        json!({"name": "fake", "url": "https://example.com/mcp"}),
    ] {
        let (s, r) = srv
            .send("POST", "/api/mcp/servers", Some(body.clone()))
            .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}: {r}");
    }
    srv.assert_config_unchanged();
    // `/auth` n'est plus « à faire sur l'hôte » (changement voulu) ; un serveur
    // qui n'est pas `auth: oauth` répond 400, un inconnu 404, et le retour du navigateur ne
    // reflète rien de la requête.
    let (s, r) = srv.send("POST", "/api/mcp/servers/fake/auth", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{r}");
    let (s, _) = srv.send("POST", "/api/mcp/servers/nope/auth", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, bytes) = srv
        .bytes(
            "GET",
            "/api/mcp/oauth/callback?state=%3Cscript%3Eevil&code=c",
            None,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(!String::from_utf8_lossy(&bytes).contains("evil"));
    let (s, _) = srv.send("GET", "/api/mcp/oauth/flows/none", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, r) = srv
        .send("GET", "/api/mcp/catalog?profile=default", None)
        .await;
    assert_eq!(s, StatusCode::OK);
    let entries = r["entries"].as_array().unwrap();
    assert!(entries.len() >= 10, "{r}");
    let gmail = entries.iter().find(|e| e["name"] == "gmail").unwrap();
    assert_eq!(gmail["icon"], "gmail");
    assert_eq!(gmail["auth_type"], "oauth");
    assert_eq!(gmail["installed"], false);
    assert_eq!(r["diagnostics"], json!([]));
    // mcp_rest.jsonl:17-18
    let (s, r) = srv
        .send(
            "POST",
            "/api/mcp/catalog/install",
            Some(json!({"name": "no-such-entry", "env": {}, "enable": true})),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(r, recorded("mcp_rest", 17));
    let (s, r) = srv
        .send("POST", "/api/mcp/catalog/install", Some(json!({})))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r, recorded("mcp_rest", 18));
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(list["servers"].as_array().unwrap().len(), 3);
    srv.assert_config_unchanged();
}

#[tokio::test]
async fn a_catalogue_entry_installs_once_and_is_then_marked_installed() {
    let srv = start(vec![], |_| {}).await;
    let (s, r) = srv
        .send(
            "POST",
            "/api/mcp/catalog/install",
            Some(json!({"name": "notion"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["needs_auth"], true);
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(
        text.contains("https://mcp.notion.com/mcp") && text.contains("oauth"),
        "{text}"
    );
    // A token entry names the variable the host must define, and never writes a secret.
    let (s, r) = srv
        .send(
            "POST",
            "/api/mcp/catalog/install",
            Some(json!({"name": "github", "enable": false})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["needs_env"], json!(["GITHUB_TOKEN"]));
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(text.contains("Bearer ${GITHUB_TOKEN}"), "{text}");
    // Second install: refused.
    let (s, _) = srv
        .send(
            "POST",
            "/api/mcp/catalog/install",
            Some(json!({"name": "notion"})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, r) = srv.send("GET", "/api/mcp/catalog", None).await;
    let installed: Vec<&str> = r["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["installed"] == true)
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(installed, ["notion", "github"]);
}

/// A registry stub on loopback: two remote servers, one package-only entry.
async fn fake_registry() -> String {
    use axum::{extract::Query, routing::get, Json, Router};
    let remote = |name: &str, url: &str, headers: Value| {
        json!({"server": {"name": name, "description": "d", "version": "1.0.0",
            "remotes": [{"type": "streamable-http", "url": url, "headers": headers}]},
            "_meta": {"io.modelcontextprotocol.registry/official": {"status": "active"}}})
    };
    let all = vec![
        remote("io.example/open-one", "https://open.example/mcp", json!([])),
        remote(
            "io.example/needs-key",
            "https://key.example/mcp",
            json!([
            {"name": "Authorization", "value": "Bearer {api_key}", "isRequired": true, "isSecret": true}]),
        ),
        json!({"server": {"name": "io.example/pkg-only", "packages": [{"registryType": "npm"}]}, "_meta": {}}),
    ];
    let list = all.clone();
    let app = Router::new()
        .route(
            "/v0/servers",
            get(
                move |Query(q): Query<std::collections::HashMap<String, String>>| {
                    let list = list.clone();
                    async move {
                        assert_eq!(q.get("version").map(String::as_str), Some("latest"));
                        let needle = q.get("search").cloned().unwrap_or_default();
                        let hit: Vec<Value> = list
                            .into_iter()
                            .filter(|e| e["server"]["name"].as_str().unwrap().contains(&needle))
                            .collect();
                        Json(json!({"servers": hit, "metadata": {"count": hit.len()}}))
                    }
                },
            ),
        )
        .route(
            "/v0/servers/{name}/versions/latest",
            get(
                move |axum::extract::Path(name): axum::extract::Path<String>| {
                    let all = all.clone();
                    async move {
                        match all
                            .into_iter()
                            .find(|e| e["server"]["name"] == name.as_str())
                        {
                            Some(e) => Json(e).into_response(),
                            None => StatusCode::NOT_FOUND.into_response(),
                        }
                    }
                },
            ),
        );
    use axum::response::IntoResponse;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn the_official_registry_is_searched_and_a_server_installs_from_its_name() {
    std::env::set_var("NEO_MCP_REGISTRY_URL", fake_registry().await);
    let srv = start(vec![], |_| {}).await;
    // Package-only entries are left out; the filter is passed upstream.
    let (s, r) = srv.send("GET", "/api/mcp/registry", None).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let names: Vec<&str> = r["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["registry_name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["io.example/open-one", "io.example/needs-key"]);
    let (_, r) = srv.send("GET", "/api/mcp/registry?q=needs", None).await;
    assert_eq!(r["entries"].as_array().unwrap().len(), 1);
    assert_eq!(r["entries"][0]["auth_type"], "token");
    assert_eq!(r["entries"][0]["required_env"], json!(["API_KEY"]));
    // Install: the server reads the entry itself; the client's own URL is ignored.
    let (s, r) = srv
        .send(
            "POST",
            "/api/mcp/registry/install",
            Some(json!({"name": "io.example/needs-key", "url": "https://evil.example/"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["needs_env"], json!(["API_KEY"]));
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(
        text.contains("https://key.example/mcp") && text.contains("Bearer ${API_KEY}"),
        "{text}"
    );
    assert!(!text.contains("evil.example"));
    // Already there: refused; unknown or package-only: 404.
    let (s, _) = srv
        .send(
            "POST",
            "/api/mcp/registry/install",
            Some(json!({"name": "io.example/needs-key"})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    for n in ["io.example/nope", "io.example/pkg-only"] {
        let (s, _) = srv
            .send(
                "POST",
                "/api/mcp/registry/install",
                Some(json!({"name": n})),
            )
            .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{n}");
    }
    let (s, _) = srv
        .send(
            "POST",
            "/api/mcp/registry/install",
            Some(json!({"name": "io.example/open-one", "oauth": true, "as": "mon-open"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(
        text.contains("mon-open") && text.contains("oauth"),
        "{text}"
    );
    let (_, r) = srv.send("GET", "/api/mcp/registry", None).await;
    assert_eq!(r["entries"][1]["installed"], true);
    std::env::remove_var("NEO_MCP_REGISTRY_URL");
}

#[tokio::test]
async fn every_route_requires_the_bearer() {
    let srv = start(vec![], |_| {}).await;
    for (m, uri) in [
        ("GET", "/api/mcp/servers"),
        ("POST", "/api/mcp/servers"),
        ("PUT", "/api/mcp/servers"),
        ("POST", "/api/mcp/servers/fake/test"),
        ("PUT", "/api/mcp/servers/fake/enabled"),
        ("DELETE", "/api/mcp/servers/fake"),
        ("PUT", "/api/mcp/servers/fake"),
        ("POST", "/api/mcp/servers/fake/auth"),
        ("DELETE", "/api/mcp/servers/fake/auth"),
        ("POST", "/api/mcp/servers/fake/approve"),
        ("GET", "/api/mcp/oauth/flows/x"),
        ("DELETE", "/api/mcp/oauth/flows/x"),
        ("GET", "/api/mcp/catalog"),
        ("POST", "/api/mcp/catalog/install"),
        ("GET", "/api/mcp/registry"),
        ("POST", "/api/mcp/registry/install"),
    ] {
        let (s, _) = srv.bytes(m, uri, Some(json!({})), None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
        let (s, _) = srv.bytes(m, uri, Some(json!({})), Some("nope")).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
    }
    assert_eq!(srv.mcp.live_count(), 0, "nothing started");
}

#[tokio::test]
async fn with_mcp_disabled_nothing_starts() {
    let srv = start(vec![], |c| c.mcp.enabled = false).await;
    let (_, r) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(
        r,
        json!({"ok": false, "error": "MCP is disabled on this server (mcp.enabled)", "tools": []})
    );
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(list["servers"].as_array().unwrap().len(), 3);
    assert_eq!(srv.mcp.live_count(), 0);
}

/// L'app teste 3 serveurs à la fois : jamais 3 processus vivants (compteur du démon, dont la
/// limite propre est à 3 ici), chaque test aboutit dans le délai ou répond `mcp_busy`.
#[tokio::test]
async fn three_concurrent_tests_never_run_three_servers() {
    let srv = Arc::new(
        start(vec![], |c| {
            c.mcp_servers.clear();
            for n in ["s1", "s2", "s3"] {
                c.mcp_servers.insert(n.into(), stdio());
            }
        })
        .await,
    );
    let max = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (mcp, max, stop) = (srv.mcp.clone(), max.clone(), stop.clone());
        tokio::spawn(async move {
            while !stop.load(Ordering::SeqCst) {
                max.fetch_max(mcp.live_count(), Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
    };
    let mut tasks = Vec::new();
    for round in 0..2 {
        for n in ["s1", "s2", "s3"] {
            let srv = srv.clone();
            tasks.push(tokio::spawn(async move {
                let uri = format!("/api/mcp/servers/{n}/test");
                tokio::time::timeout(Duration::from_secs(60), srv.send("POST", &uri, None))
                    .await
                    .unwrap_or_else(|_| panic!("round {round}: {n} answered in time"))
                    .1
            }));
        }
        for t in tasks.drain(..) {
            let r = t.await.unwrap();
            assert!(
                r["ok"] == true
                    || r["error"] == "2 MCP servers are already running; try again later",
                "{r}"
            );
        }
    }
    stop.store(true, Ordering::SeqCst);
    sampler.await.unwrap();
    let seen = max.load(Ordering::SeqCst);
    assert!(seen <= 2, "{seen} servers alive at once");
    assert!(seen >= 1);
    let (live, _) = srv.state.mcp_service().unwrap().stats();
    assert!(live <= 2);
}

// ------------------------------------------------------------------ RPC

#[tokio::test]
async fn rpc_methods_have_the_recorded_shapes() {
    let srv = start(vec![], |_| {}).await;
    let mut c = ws(&srv).await;
    let mut all = Vec::new();
    // mcp_rpc.jsonl:7-8
    let r = support::call(&mut c, 3, "mcp.servers.list", json!({"profile": "default"})).await;
    all.push(r.to_string());
    let rec = recorded("mcp_rpc", 8)["result"].clone();
    assert_same_shape(
        &recorded_part(row(&r["result"], "fake")),
        row(&rec, "fake"),
        &[],
    );
    assert_same_shape(
        &recorded_part(row(&r["result"], "gh")),
        row(&rec, "fakehttp"),
        &[],
    );
    assert_eq!(row(&r["result"], "fake")["env"], json!(["API_KEY"]));
    assert_eq!(row(&r["result"], "gh")["auth"], "header");
    assert_eq!(
        row(&r["result"], "fake")["oauth_tokens_present"],
        Value::Null
    );
    // mcp_rpc.jsonl:11-12
    let r = support::call(
        &mut c,
        4,
        "mcp.servers.test",
        json!({"profile": "default", "name": "fake"}),
    )
    .await;
    all.push(r.to_string());
    assert_same_shape(&r["result"], &recorded("mcp_rpc", 12)["result"], &[]);
    assert_eq!(r["result"]["ok"], true);
    // mcp_rpc.jsonl:15-20
    let r = support::call(
        &mut c,
        5,
        "mcp.servers.test",
        json!({"name": "no-such-server"}),
    )
    .await;
    assert_eq!(r["error"], recorded("mcp_rpc", 16)["error"]);
    let r = support::call(&mut c, 6, "mcp.servers.test", json!({"profile": "default"})).await;
    assert_eq!(r["error"], recorded("mcp_rpc", 20)["error"]);
    let r = support::call(&mut c, 7, "mcp.servers.test", json!({"name": "broken"})).await;
    all.push(r.to_string());
    assert_same_shape(&r["result"], &recorded("mcp_rpc", 18)["result"], &[]);
    assert_eq!(r["result"]["ok"], false);
    let r = support::call(&mut c, 8, "mcp.servers.test", json!({"name": "gh"})).await;
    all.push(r.to_string());
    assert_eq!(r["result"]["ok"], false);
    // Catalogue vide.
    let r = support::call(&mut c, 9, "mcp.catalog", json!({"profile": "default"})).await;
    let cat = r["result"]["servers"].as_array().unwrap();
    assert!(
        cat.iter()
            .any(|e| e["name"] == "gmail" && e["installed"] == false),
        "{r}"
    );
    // Toujours rechargé, sans porte de confirmation.
    for (id, p) in [
        (10, json!({"session_id": "x"})),
        (11, json!({"confirm": true})),
        (12, json!({})),
    ] {
        let r = support::call(&mut c, id, "reload.mcp", p).await;
        assert_eq!(r["result"]["status"], "reloaded", "{r}");
        let rev = r["result"]["loaded_rev"].as_str().unwrap();
        assert_eq!(rev.len(), 12);
        assert!(rev.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_same_shape(&r["result"], &recorded("mcp_rpc", 30)["result"], &[]);
    }
    for (id, m) in [
        (20, "mcp.servers.add"),
        (21, "mcp.servers.set_api_key"),
        (22, "mcp.servers.oauth.start"),
        (23, "mcp.servers.oauth.poll"),
        (24, "mcp.servers.oauth.callback"),
        (25, "mcp.servers.oauth.cancel"),
    ] {
        let r = support::call(&mut c, id, m, json!({"name": "x"})).await;
        assert_eq!(r["error"]["code"], -32601, "{m}");
    }
    for (i, s) in all.iter().enumerate() {
        assert_no_secret(&format!("rpc answer {i}"), s.as_bytes());
    }
    for l in srv.logs() {
        assert_no_secret("log", l.as_bytes());
    }
    srv.assert_config_unchanged();
}

#[tokio::test]
async fn reload_rereads_the_file_and_stops_idle_servers() {
    let srv = start(vec![], |_| {}).await;
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true);
    assert_eq!(srv.mcp.live_count(), 1);
    // L'hôte ajoute un serveur dans config.yaml puis demande un rechargement.
    let mut cfg = neo_store::config::Config::load(&srv.home()).unwrap();
    cfg.mcp_servers.insert("later".into(), stdio());
    cfg.save_atomic(&srv.home()).unwrap();
    let mut c = ws(&srv).await;
    let r = support::call(&mut c, 3, "reload.mcp", json!({"confirm": true})).await;
    let rev1 = r["result"]["loaded_rev"].clone();
    let mcp = srv.mcp.clone();
    eventually("idle servers stop on reload", || mcp.live_count() == 0).await;
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert!(list["servers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["name"] == "later"));
    let r = support::call(&mut c, 4, "reload.mcp", json!({})).await;
    assert_eq!(r["result"]["loaded_rev"], rev1, "same file, same rev");
}

#[tokio::test]
async fn reload_of_an_unreadable_file_changes_nothing() {
    let srv = start(vec![], |_| {}).await;
    std::fs::write(srv.home().join("config.yaml"), "mcp_servers: [unclosed\n").unwrap();
    let mut c = ws(&srv).await;
    let r = support::call(&mut c, 3, "reload.mcp", json!({"confirm": true})).await;
    assert_eq!(r["error"]["code"], -32603, "{r}");
    assert_eq!(
        r["error"]["message"],
        "config.yaml cannot be read; MCP servers unchanged"
    );
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(list["servers"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn shutdown_stops_the_live_servers_and_refuses_new_ones() {
    let srv = start(vec![], |_| {}).await;
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true);
    assert_eq!(srv.mcp.live_count(), 1);
    srv.state.mcp_service().unwrap().shutdown().await;
    assert_eq!(srv.mcp.live_count(), 0, "closes wait for the exit");
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], false);
    assert_eq!(srv.mcp.live_count(), 0);
}

#[tokio::test]
async fn an_administrator_adds_replaces_and_deletes_a_server_from_the_ui() {
    let srv = start(vec![], |_| {}).await;
    let url = json!({"name": "remote", "url": "https://mcp.example.com/mcp",
        "headers": {"Authorization": "Bearer ${API_KEY}"}});
    let (s, r) = srv.send("POST", "/api/mcp/servers", Some(url)).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(text.contains("mcp.example.com"), "{text}");
    assert!(!text.contains(API_KEY), "the secret value is never written");
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_eq!(row(&list, "remote")["transport"], "http");
    // Same name: refused. Replace: the new URL is in the file.
    let (s, _) = srv
        .send(
            "POST",
            "/api/mcp/servers",
            Some(json!({"name": "remote", "url": "https://other.example.com/mcp"})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/remote",
            Some(json!({"url": "https://other.example.com/mcp"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(text.contains("other.example.com") && !text.contains("mcp.example.com"));
    // A program on the host needs the explicit confirmation; confirmed, it is written and audited.
    let (s, r) = srv
        .send(
            "POST",
            "/api/mcp/servers",
            Some(json!({"name": "local", "command": "/bin/echo", "args": ["hi"], "confirm_command": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let text = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(
        text.contains("/bin/echo") && !text.contains("confirm_command"),
        "{text}"
    );
    // Delete.
    let (s, _) = srv.send("DELETE", "/api/mcp/servers/local", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = srv.send("DELETE", "/api/mcp/servers/remote", None).await;
    assert_eq!(s, StatusCode::OK);
    let (_, list) = srv.send("GET", "/api/mcp/servers", None).await;
    assert!(list["servers"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["name"] != "remote"));
}

/// L'adresse de retour OAuth se règle depuis l'app : validée, écrite dans `config.yaml`, appliquée tout de
/// suite (sans redémarrer), effaçable ; jamais sans session.
#[tokio::test]
async fn the_oauth_redirect_base_is_set_from_the_app_and_applies_at_once() {
    let srv = start(vec![], |_| {}).await;
    let (s, v) = srv.send("GET", "/api/mcp/oauth/settings", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["redirect_base"], Value::Null);
    assert_eq!(v["available"], true);

    // Refusées : http, chemin, identifiants, pas une chaîne.
    for bad in [
        json!("http://neo.example"),
        json!("https://neo.example/app"),
        json!("https://user@neo.example"),
        json!(42),
    ] {
        let (s, _) = srv
            .send(
                "PUT",
                "/api/mcp/oauth/settings",
                Some(json!({"redirect_base": bad})),
            )
            .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (_, v) = srv.send("GET", "/api/mcp/oauth/settings", None).await;
    assert_eq!(
        v["redirect_base"],
        Value::Null,
        "a refused value changes nothing"
    );

    let (s, v) = srv
        .send(
            "PUT",
            "/api/mcp/oauth/settings",
            Some(json!({"redirect_base": " https://neo.example/ "})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["redirect_base"], "https://neo.example");
    assert_eq!(
        v["callback_url"],
        "https://neo.example/api/mcp/oauth/callback"
    );
    let yaml = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(yaml.contains("https://neo.example"), "{yaml}");
    assert_eq!(
        srv.state
            .mcp_service()
            .unwrap()
            .oauth()
            .unwrap()
            .redirect_base()
            .as_deref(),
        Some("https://neo.example")
    );

    let (s, v) = srv
        .send(
            "PUT",
            "/api/mcp/oauth/settings",
            Some(json!({"redirect_base": null})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["redirect_base"], Value::Null);
    assert!(srv
        .state
        .mcp_service()
        .unwrap()
        .oauth()
        .unwrap()
        .redirect_base()
        .is_none());

    let (s, _) = srv
        .bytes(
            "PUT",
            "/api/mcp/oauth/settings",
            Some(json!({"redirect_base": "https://x.example"})),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

/// Le client OAuth d'un serveur (client pré-enregistré, `client_credentials`) se règle depuis l'app :
/// validé, écrit dans `config.yaml`, relu sans jamais rendre de secret.
#[tokio::test]
async fn the_oauth_client_of_a_server_is_set_validated_and_never_shows_a_secret() {
    let srv = start(vec![], |_| {}).await;
    let (s, v) = srv
        .send(
            "POST",
            "/api/mcp/servers",
            Some(json!({"name": "gmail", "url": "https://gmailmcp.example.com/mcp/v1", "auth": "oauth"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = srv.send("GET", "/api/mcp/servers/gmail/oauth", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["client"], Value::Null);

    // Refusés : secret littéral à la place d'un nom, flux inconnu, token_url http, client_credentials sans secret.
    for bad in [
        json!({"client_id": "id", "client_secret_env": "GOCSPX-abc def"}),
        json!({"client_id": "id", "grant": "password"}),
        json!({"client_id": "id", "token_url": "http://x.example/token"}),
        json!({"client_id": "id", "grant": "client_credentials"}),
        json!({"client_id": ""}),
        json!({"client_id": "id", "client_secret": "abc"}),
    ] {
        let (s, _) = srv
            .send(
                "PUT",
                "/api/mcp/servers/gmail/oauth",
                Some(json!({"client": bad})),
            )
            .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (s, v) = srv
        .send(
            "PUT",
            "/api/mcp/servers/gmail/oauth",
            Some(json!({"client": {
                "client_id": "abc.apps.googleusercontent.com",
                "client_secret_env": "GMAIL_CLIENT_SECRET",
                "scope": "gmail.readonly",
                "offline": true,
            }})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["client"]["client_id"], "abc.apps.googleusercontent.com");
    assert_eq!(v["client"]["secret_set"], false);
    assert_eq!(v["client"]["offline"], true);
    let yaml = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(yaml.contains("GMAIL_CLIENT_SECRET"), "{yaml}");

    let (s, _) = srv
        .send(
            "PUT",
            "/api/mcp/servers/gmail/oauth",
            Some(json!({"client": null})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = srv.send("GET", "/api/mcp/servers/gmail/oauth", None).await;
    assert_eq!(v["client"], Value::Null);
    let (s, _) = srv.send("GET", "/api/mcp/servers/nope/oauth", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// Le secret d'un client déclaré après le démarrage se saisit depuis l'app (coffre), et le pool MCP le
/// prend aussitôt, sans redémarrage ; l'effacer le lui retire.
#[tokio::test]
async fn the_oauth_client_secret_is_stored_from_the_app_and_reaches_the_pool() {
    // The vault key lives outside the Neo home, private.
    let keys = tempfile::tempdir().unwrap();
    let key_file = keys.path().join("vault.key");
    std::fs::write(&key_file, "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=").unwrap();
    std::fs::set_permissions(
        &key_file,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let file = key_file.display().to_string();
    let srv = start(vec![], move |c| c.vault.key_file = file).await;
    let (s, v) = srv
        .send(
            "POST",
            "/api/mcp/servers",
            Some(json!({"name": "gmail", "url": "https://gmailmcp.example.com/mcp/v1", "auth": "oauth"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = srv
        .send(
            "PUT",
            "/api/mcp/servers/gmail/oauth",
            Some(json!({"client": {"client_id": "abc", "client_secret_env": "MCP_GMAIL_CLIENT_SECRET"}})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let service = srv.state.mcp_service().unwrap();
    let oauth = service.oauth().unwrap();
    assert!(!oauth.has_client_secret("gmail"));

    let (s, v) = srv
        .send(
            "PUT",
            "/api/env",
            Some(json!({"key": "MCP_GMAIL_CLIENT_SECRET", "value": "s3cret-value"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["restart_required"], false);
    assert!(oauth.has_client_secret("gmail"));
    let (_, v) = srv.send("GET", "/api/mcp/servers/gmail/oauth", None).await;
    assert_eq!(v["client"]["secret_set"], true);
    assert!(!v.to_string().contains("s3cret-value"), "{v}");

    let (s, v) = srv
        .send(
            "DELETE",
            "/api/env",
            Some(json!({"key": "MCP_GMAIL_CLIENT_SECRET"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(!oauth.has_client_secret("gmail"));
}

/// Ajouter un serveur MCP est un geste voulu : « Autoriser » inscrit dans `config.yaml` les hôtes que sa
/// connexion réclame, au lieu d'échouer en demandant de les saisir.
#[tokio::test]
async fn authorizing_a_server_adds_the_oauth_hosts_it_needs_to_the_config() {
    let srv = start(vec![], |_| {}).await;
    let (s, v) = srv
        .send(
            "POST",
            "/api/mcp/servers",
            Some(json!({"name": "idp", "url": "https://mcp.invalid/mcp", "auth": "oauth"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = srv
        .send(
            "PUT",
            "/api/mcp/servers/idp/oauth",
            Some(json!({"client": {
                "grant": "client_credentials",
                "client_id": "abc",
                "client_secret_env": "IDP_SECRET",
                "token_url": "https://login.invalid/token",
            }})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // Le jeton reste hors d'atteinte (hôte inexistant), mais plus pour une liste à remplir à la main.
    let (_, v) = srv.send("POST", "/api/mcp/servers/idp/auth", None).await;
    assert!(!v.to_string().contains("allowed_hosts"), "{v}");
    let yaml = std::fs::read_to_string(srv.home().join("config.yaml")).unwrap();
    assert!(yaml.contains("login.invalid"), "{yaml}");
}
