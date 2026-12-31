//! The grants of MCP servers and tools, judged at each call (docs/administration/mcp-permissions.md): a right taken
//! back applies to the conversations already open, a server gains nothing by what it says of itself, and what it runs
//! with is what the configuration gives.
#![cfg(unix)]

mod mcp_support;
mod support;

use std::time::Duration;

use axum::http::StatusCode;
use mcp_support::*;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::AuditQuery;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::{create, is_card, is_idle, read_until, send, text, tool_call, tool_result, Client};

fn tool(name: &str, args: Value) -> Scripted {
    tool_call("call_m", &format!("mcp__fake__{name}"), args)
}

fn echo() -> Scripted {
    tool("echo", json!({"text": "hello"}))
}

async fn listed(srv: &McpSrv) {
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true, "{t}");
}

async fn go(c: &mut Client, rt: &str) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
}

/// One turn to its end, every card answered `choice`: the result of the tool, and the cards.
async fn turn(c: &mut Client, rt: &str, choice: &str) -> (Value, Vec<Value>) {
    go(c, rt).await;
    let (mut frames, mut cards) = (vec![], vec![]);
    loop {
        frames.extend(read_until(c, |f| is_card(f) || is_idle(f)).await);
        let last = frames.last().unwrap().clone();
        if is_idle(&last) {
            return (tool_result(&frames), cards);
        }
        send(
            c,
            3,
            "approval.respond",
            json!({"session_id": rt, "choice": choice, "request_id": last["params"]["request_id"]}),
        )
        .await;
        cards.push(last["params"].clone());
    }
}

async fn put(srv: &McpSrv, uri: &str, body: Value) {
    let (s, r) = srv.send("PUT", uri, Some(body)).await;
    assert_eq!(s, StatusCode::OK, "{r}");
}

fn free(c: &mut neo_store::config::Config) {
    c.audit.enabled = true;
    c.mcp_servers.get_mut("fake").unwrap().require_approval = false;
}

#[tokio::test]
async fn a_right_taken_back_applies_to_an_open_conversation_and_is_recorded() {
    let script = (0..5).flat_map(|_| [echo(), text("done")]).collect();
    let srv = start(vec![("go", script)], free).await;
    listed(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, stored) = create(&mut c).await;
    assert_eq!(turn(&mut c, &rt, "once").await.0["result"], "hello");

    // Switched off for everyone.
    put(
        &srv,
        "/api/mcp/servers/fake/tools",
        json!({"exclude": ["echo"]}),
    )
    .await;
    let (r, cards) = turn(&mut c, &rt, "once").await;
    assert!(
        r.to_string().contains("switched off by the administrator"),
        "{r}"
    );
    assert!(cards.is_empty(), "nobody is asked about a refused call");
    put(&srv, "/api/mcp/servers/fake/tools", json!({"exclude": []})).await;

    // Taken from this agent only.
    put(
        &srv,
        "/api/mcp/agent-tools/default",
        json!({"tools": ["fake/env"]}),
    )
    .await;
    let r = turn(&mut c, &rt, "once").await.0;
    assert!(r.to_string().contains("not granted to this agent"), "{r}");
    put(&srv, "/api/mcp/agent-tools/default", json!({"tools": null})).await;

    // The whole server.
    put(
        &srv,
        "/api/mcp/servers/fake/enabled",
        json!({"enabled": false}),
    )
    .await;
    let r = turn(&mut c, &rt, "once").await.0;
    assert!(r.to_string().contains("is disabled"), "{r}");

    // Given back, it works again: nothing else had to be done.
    put(
        &srv,
        "/api/mcp/servers/fake/enabled",
        json!({"enabled": true}),
    )
    .await;
    assert_eq!(turn(&mut c, &rt, "once").await.0["result"], "hello");

    let mut reasons = vec![];
    for _ in 0..100 {
        let page = srv
            .state
            .store
            .audit_list(AuditQuery {
                action: Some("mcp.tool.call".into()),
                limit: 20,
                ..Default::default()
            })
            .await
            .unwrap();
        reasons = page
            .iter()
            .map(|e| {
                (
                    e.target.clone(),
                    e.outcome.clone(),
                    e.detail["reason"].clone(),
                )
            })
            .collect();
        if reasons.len() == 3 {
            assert!(page.iter().all(|e| e.detail["session"] == stored));
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    reasons.sort_by_key(|r| r.2.to_string());
    let want = ["not_this_agent", "server_off", "tool_off"]
        .map(|why| ("fake/echo".to_owned(), "denied".to_owned(), json!(why)));
    assert_eq!(reasons, want);
}

#[tokio::test]
async fn a_call_already_running_ends_and_the_next_one_is_refused() {
    let srv = start(
        vec![(
            "go",
            vec![
                tool("sleep", json!({"s": 2})),
                text("done"),
                echo(),
                text("done"),
            ],
        )],
        free,
    )
    .await;
    listed(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    go(&mut c, &rt).await;
    read_until(&mut c, |f| support::is_event(f, "tool.start")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    put(
        &srv,
        "/api/mcp/servers/fake/enabled",
        json!({"enabled": false}),
    )
    .await;
    let frames = read_until(&mut c, is_idle).await;
    let r = tool_result(&frames);
    assert!(r["result"].is_string() && r["error"].is_null(), "{r}");
    let r = turn(&mut c, &rt, "once").await.0;
    assert!(r.to_string().contains("is disabled"), "{r}");
}

#[tokio::test]
async fn a_tool_can_ask_each_time_or_never_whatever_the_rule_of_its_server() {
    let script = (0..4).flat_map(|_| [echo(), text("done")]).collect();
    let srv = start(vec![("go", script)], |_| {}).await;
    listed(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    // `require_approval`: « always » is offered, and is remembered.
    let (_, cards) = turn(&mut c, &rt, "always").await;
    assert_eq!(cards.len(), 1);
    assert!(turn(&mut c, &rt, "once").await.1.is_empty());
    // `ask`: what was granted for good no longer counts, and is no longer offered.
    put(
        &srv,
        "/api/mcp/servers/fake/tools",
        json!({"ask": ["echo"]}),
    )
    .await;
    let (r, cards) = turn(&mut c, &rt, "always").await;
    assert_eq!(r["result"], "hello");
    assert_eq!(
        (&cards[0]["allow_session"], &cards[0]["allow_permanent"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(turn(&mut c, &rt, "once").await.1.len(), 1, "asked again");
}

#[tokio::test]
async fn a_tool_granted_without_a_card_leaves_the_others_asking() {
    let script = vec![echo(), text("done"), tool("env", json!({})), text("done")];
    let srv = start(vec![("go", script)], |c| {
        c.mcp_servers.get_mut("fake").unwrap().tools.allow = vec!["echo".into()];
    })
    .await;
    listed(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert!(turn(&mut c, &rt, "once").await.1.is_empty());
    assert_eq!(turn(&mut c, &rt, "deny").await.1.len(), 1);

    // Both at once has no meaning: refused, nothing is written.
    let (s, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/tools",
            Some(json!({"ask": ["echo"]})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(r.to_string().contains("both in ask and in allow"), "{r}");
}

#[tokio::test]
async fn the_servers_of_an_agent_are_out_of_reach_of_the_others() {
    let srv = start(vec![], |cfg| {
        let reg = ProfileRegistry::new(&cfg.data_dir);
        for name in ["alone", "plain"] {
            let new = NewProfile {
                name: name.into(),
                ..Default::default()
            };
            reg.create(new, &[]).unwrap();
        }
        let own = json!({"mcp_servers": {"mine": stdio()}});
        let file = reg.dir("alone").join("config.yaml");
        std::fs::write(file, serde_json::to_string(&own).unwrap()).unwrap();
    })
    .await;
    let mcp = srv.state.mcp_service().unwrap();
    let why = |agent: &'static str, server: &'static str| {
        let mcp = mcp.clone();
        async move {
            mcp.withheld(agent, server, "echo")
                .await
                .map(|w| w.as_str())
        }
    };
    assert_eq!(why("alone", "alone.mine").await, None);
    assert_eq!(why("plain", "fake").await, None);
    assert_eq!(why("plain", "alone.mine").await, Some("not_this_agent"));
    assert_eq!(why("default", "alone.mine").await, Some("not_this_agent"));
    // An agent with servers of its own does not get the shared ones.
    assert_eq!(why("alone", "fake").await, Some("not_this_agent"));
    assert_eq!(why("plain", "nobody").await, Some("server_off"));
}

#[tokio::test]
async fn a_conversation_that_cannot_be_read_has_no_grant() {
    let srv = start(vec![], free).await;
    let mcp = srv.state.mcp_service().unwrap();
    let why = neo_extensions::mcp::McpGate::refusal(&*mcp, "fake", "echo", "no-such-session").await;
    assert!(why.unwrap().contains("cannot be read"));
}

#[tokio::test]
async fn the_effective_grants_are_shown_with_what_decides_them_and_no_secret() {
    let srv = start(vec![], |c| {
        let fake = c.mcp_servers.get_mut("fake").unwrap();
        fake.tools.exclude = vec!["env".into()];
        fake.tools.ask = vec!["read".into()];
        fake.tools.allow = vec!["echo".into()];
        fake.timeout_s = Some(30);
        c.mcp
            .agent_tools
            .insert("default".into(), vec!["fake/echo".into()]);
    })
    .await;
    listed(&srv).await;
    let (_, raw) = srv.send("GET", "/api/mcp/servers", None).await;
    assert_no_secret("the grants", raw.to_string().as_bytes());
    let row = |name: &str| {
        let all = raw["servers"].as_array().unwrap();
        all.iter().find(|s| s["name"] == name).unwrap()["grants"].clone()
    };
    let g = row("fake");
    let of = |tool: &str| {
        let t = g["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == tool)
            .unwrap();
        (
            t["grant"].as_str().unwrap().to_owned(),
            t["from"].as_str().unwrap().to_owned(),
        )
    };
    for (tool, grant, from) in [
        ("env", "off", "tools.exclude"),
        ("read", "ask_each_time", "tools.ask"),
        ("echo", "allow", "tools.allow"),
        ("big", "ask", "require_approval"),
    ] {
        assert_eq!(of(tool), (grant.to_owned(), from.to_owned()), "{tool}");
    }
    assert_eq!(g["source"], "config");
    assert_eq!(g["credentials"], json!(["API_KEY"]));
    // What the kernel of this machine really gives, as the daemon said it.
    assert_eq!(g["isolation"], srv.mcp.isolation().as_str());
    assert_eq!(
        (&g["files_read"], &g["files_write"]),
        (&Value::Null, &json!([]))
    );
    assert_eq!(g["limits"]["timeout_s"], 30);
    assert_eq!(g["limits"]["memory_mb"], 128);
    assert_eq!(
        g["limited_agents"],
        json!([{"agent": "default", "tools": ["echo"]}])
    );
    let gh = row("gh");
    assert_eq!(
        (&gh["runs"], &gh["files"]),
        (&json!("remote"), &json!("none"))
    );
    assert_eq!(gh["credentials"], json!(["GH_TOKEN"]));
    assert_eq!(gh["isolation"], Value::Null, "a remote server is not here");
}

#[tokio::test]
async fn a_server_without_network_reaches_nothing() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    for network in [true, false] {
        let srv = start(
            vec![(
                "go",
                vec![
                    tool("connect", json!({"host": "127.0.0.1", "port": port})),
                    text("done"),
                ],
            )],
            |c| {
                free(c);
                c.mcp_servers.get_mut("fake").unwrap().network = network;
            },
        )
        .await;
        let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
        if !network && t.to_string().contains("cannot be applied here") {
            // Refused, not started with the network it must not have.
            neo_testkit::skip("this machine does not give network namespaces");
            return;
        }
        assert_eq!(t["ok"], true, "{t}");
        let mut c = ws(&srv).await;
        let (rt, _) = create(&mut c).await;
        let r = turn(&mut c, &rt, "once").await.0;
        assert_eq!(r["result"] == "ok", network, "network: {network} -> {r}");
        let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
        let fake = l["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "fake")
            .unwrap();
        assert_eq!(fake["grants"]["network"], network);
    }
}

#[tokio::test]
async fn a_server_reads_the_folders_it_was_given_and_no_other() {
    let dir = tempfile::Builder::new().prefix("hm").tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let file = |name: &str| root.join(name).join("note");
    for name in ["given", "other"] {
        std::fs::create_dir(root.join(name)).unwrap();
        std::fs::write(file(name), name).unwrap();
    }
    let read = |name: &str| tool("read", json!({"path": file(name)}));
    let script = vec![read("given"), text("done"), read("other"), text("done")];
    let program = std::path::PathBuf::from(fake_mcp());
    let folders = vec![
        program.parent().unwrap().to_string_lossy().into_owned(),
        root.join("given").to_string_lossy().into_owned(),
    ];
    let srv = start(vec![("go", script)], |c| {
        free(c);
        c.mcp_servers.get_mut("fake").unwrap().files.read = Some(folders.clone());
    })
    .await;
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    if srv.mcp.isolation() == neo_tools::wire::McpIsolation::Shared {
        // Refused, not started with all the files it must not read.
        assert!(t.to_string().contains("cannot isolate the server"), "{t}");
        neo_testkit::skip("this kernel has no Landlock");
        return;
    }
    assert_eq!(t["ok"], true, "{t}");
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    assert_eq!(turn(&mut c, &rt, "once").await.0["result"], "given");
    assert_eq!(turn(&mut c, &rt, "once").await.0["result"], "EACCES");
    let (_, l) = srv.send("GET", "/api/mcp/servers", None).await;
    let all = l["servers"].as_array().unwrap();
    let fake = all.iter().find(|s| s["name"] == "fake").unwrap();
    assert_eq!(fake["grants"]["files_read"], json!(folders));
}

#[tokio::test]
async fn a_new_secret_replaces_the_old_one_without_touching_the_configuration() {
    // The key of the vault lives outside the folder of neo, private.
    let keys = tempfile::tempdir().unwrap();
    let key_file = keys.path().join("vault.key");
    std::fs::write(&key_file, "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=").unwrap();
    std::fs::set_permissions(
        &key_file,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let file = key_file.display().to_string();
    let srv = start(
        vec![(
            "go",
            vec![
                tool("env", json!({})),
                text("done"),
                tool("env", json!({})),
                text("done"),
            ],
        )],
        move |c| {
            free(c);
            c.vault.key_file = file;
        },
    )
    .await;
    listed(&srv).await;
    let before = std::fs::read(srv.home().join("config.yaml")).unwrap();
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    turn(&mut c, &rt, "once").await;
    // Without the old one in `.env`, which wins over the vault.
    std::fs::write(srv.home().join(".env"), format!("GH_TOKEN={GH_TOKEN}\n")).unwrap();
    let fresh = "sk-live-RotatedValue-1122334455667788";
    let (s, r) = srv
        .send(
            "PUT",
            "/api/env",
            Some(json!({"key": "API_KEY", "value": fresh})),
        )
        .await;
    assert_eq!(
        (s, &r["restart_required"]),
        (StatusCode::OK, &json!(false)),
        "{r}"
    );
    let r = turn(&mut c, &rt, "once").await.0.to_string();
    // The program got the new value, and neither one comes out.
    assert!(
        r.contains("***") && !r.contains(fresh) && !r.contains(API_KEY),
        "{r}"
    );
    assert_eq!(
        std::fs::read(srv.home().join("config.yaml")).unwrap(),
        before
    );
}
