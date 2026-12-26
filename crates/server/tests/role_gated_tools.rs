//! Les outils d'agent qui changent la configuration (`config`) sont réservés à l'administrateur, comme leurs
//! équivalents REST : la carte d'approbation d'un opérateur n'ouvre pas ce que l'API lui refuse (NEO-04).

mod support;

use neo_server::auth::Identity;
use neo_store::config::{
    Config, ModelEntry, ProviderEntry, CONFIG_FILE, PROVIDER_KIND_ENGINE_CLAUDE,
};
use neo_store::deployment_config::DeploymentMode;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

const BOB: &str = "bob@example.com";
const BOSS: &str = "boss@example.com";
const FILE: &str = "auth:\n  allowed_logins:\n  - '*@example.com'\n";

fn text(s: &str) -> Scripted {
    Scripted::Text(vec![s.to_string()])
}

async fn connect_as(srv: &Srv, login: &str) -> Client {
    let t = srv
        .state
        .auth
        .tokens
        .mint_ticket(
            &Identity {
                login: login.into(),
            },
            now(),
        )
        .unwrap()
        .as_str()
        .to_owned();
    let url = format!("ws://{}/api/ws?ticket={}", srv.addr, t);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let _ = next_json(&mut c).await;
    call(
        &mut c,
        9000,
        "client.capabilities",
        json!({"server_requests": true}),
    )
    .await;
    c
}

async fn run_turn(c: &mut Client, rt: &str) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let mut n = 0;
    loop {
        let f = next_json(c).await;
        let idle = is_idle(&f);
        if is_card(&f) {
            n += 1;
            let r = call(
                c,
                100 + n,
                "approval.respond",
                json!({"session_id": rt, "choice": "once", "request_id": f["params"]["request_id"]}),
            )
            .await;
            assert_eq!(r["result"]["resolved"], 1, "{r}");
        }
        if idle {
            break;
        }
    }
}

async fn server() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(CONFIG_FILE), FILE).unwrap();
    start_in(
        dir,
        vec![(
            "go",
            vec![
                tool_call(
                    "t1",
                    "config",
                    json!({"action": "set", "key": "kanban.max_concurrent", "value": 5}),
                ),
                text("ok"),
            ],
        )],
        |c: &mut Config| {
            c.deployment.mode = DeploymentMode::Enterprise;
            c.auth.allowed_logins = vec!["*@example.com".into()];
            c.enterprise.admins = vec![BOSS.into()];
        },
    )
    .await
}

fn told(srv: &Srv) -> String {
    let r = &srv.fake.requests()[1];
    r["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .take(2)
        .map(|m| m["content"].to_string())
        .collect::<Vec<_>>()
        .join(" | ")
}

#[tokio::test]
async fn an_operators_agent_cannot_edit_the_config_even_with_an_approved_card() {
    let srv = server().await;
    let mut bob = connect_as(&srv, BOB).await;
    let (rt, _) = create(&mut bob).await;
    run_turn(&mut bob, &rt).await;
    let file: String = std::fs::read_to_string(srv._dir.path().join(CONFIG_FILE)).unwrap();
    assert_eq!(file, FILE, "the file must not change");
    assert_ne!(srv.state.kanban.kanban().max_concurrent, 5);
    assert!(
        told(&srv).contains("reserved to administrators"),
        "{}",
        told(&srv)
    );
}

/// A copy without an owner would pass for a session of the server, which may use these tools.
#[tokio::test]
async fn neither_can_the_agent_of_a_copied_conversation() {
    let srv = server().await;
    let mut bob = connect_as(&srv, BOB).await;
    let (rt, stored) = create(&mut bob).await;
    srv.state
        .store
        .append_message(
            &neo_store::SessionId(stored),
            neo_store::NewMessage {
                role: neo_store::Role::User,
                content: "hello".into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    let r = call(&mut bob, 1, "session.branch", json!({"session_id": rt})).await;
    let copy = r["result"]["session_id"].as_str().unwrap().to_owned();
    run_turn(&mut bob, &copy).await;
    let file: String = std::fs::read_to_string(srv._dir.path().join(CONFIG_FILE)).unwrap();
    assert_eq!(file, FILE, "the file must not change");
}

#[tokio::test]
async fn an_administrators_agent_still_can() {
    let srv = server().await;
    let mut boss = connect_as(&srv, BOSS).await;
    let (rt, _) = create(&mut boss).await;
    run_turn(&mut boss, &rt).await;
    assert_eq!(
        srv.state.kanban.kanban().max_concurrent,
        5,
        "{}",
        told(&srv)
    );
    assert!(!told(&srv).contains("reserved to administrators"));
    let _: Value = json!(null);
}

/// NEO-05: a model served by an external harness runs outside Neo's approvals and sandbox, with the
/// server's own file rights: an operator's session never starts the program; an administrator's does.
#[cfg(unix)]
#[tokio::test]
async fn an_external_harness_runs_for_an_administrator_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("harness-ran");
    let cli = dir.path().join("fake-claude");
    std::fs::write(
        &cli,
        format!(
            "#!/bin/sh\ncat >/dev/null\ntouch {}\necho '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"hi\"}}'\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cmd = cli.to_string_lossy().into_owned();
    let srv = start_in(
        dir,
        vec![("go", vec![text("native")])],
        move |c: &mut Config| {
            c.deployment.mode = DeploymentMode::Enterprise;
            c.auth.allowed_logins = vec!["*@example.com".into()];
            c.enterprise.admins = vec![BOSS.into()];
            c.providers.insert(
                "cc".into(),
                ProviderEntry {
                    kind: PROVIDER_KIND_ENGINE_CLAUDE.into(),
                    command: cmd,
                    ..ProviderEntry::default()
                },
            );
            c.models.insert(
                "claude".into(),
                ModelEntry {
                    provider: "cc".into(),
                    model: "sonnet".into(),
                    ..ModelEntry::default()
                },
            );
            c.default_model = Some("claude".into());
        },
    )
    .await;

    let mut bob = connect_as(&srv, BOB).await;
    let (rt, _) = create(&mut bob).await;
    let frames = submit(&mut bob, &rt).await;
    let all = serde_json::to_string(&frames).unwrap();
    assert!(all.contains("reserved to administrators"), "{all}");
    assert!(
        !marker.exists(),
        "the harness must not be started for an operator"
    );

    let mut boss = connect_as(&srv, BOSS).await;
    let (rt, _) = create(&mut boss).await;
    submit(&mut boss, &rt).await;
    assert!(marker.exists(), "an administrator's turn runs the harness");
}

/// The same harness, run by the engine daemon (`engines.sandbox`): refused to an operator unless
/// `engines.allow_operators` opens it, and then it runs in the daemon's own home, not the server's.
#[cfg(unix)]
#[tokio::test]
async fn a_sandboxed_harness_can_be_opened_to_operators() {
    use neo_tools::daemon::engine::{serve_engine_for, EngineDaemon, EngineOptions};
    use neo_tools::daemon::mcp::Confinement;
    use std::os::unix::fs::PermissionsExt;

    for allow in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let bin = base.join("engine-bin");
        std::fs::create_dir(&bin).unwrap();
        let marker = base.join("harness-ran");
        let cli = bin.join("fake-claude");
        std::fs::write(
            &cli,
            format!(
                "#!/bin/sh\ncat >/dev/null\necho \"$HOME $(pwd)\" > {}\necho '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"hi\"}}'\n",
                marker.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut opts = EngineOptions::new(base.join("engine-state"));
        opts.path_dirs = vec![bin];
        let daemon = EngineDaemon::new(opts, Confinement::UnconfinedForTests).unwrap();
        let socket = base.join("e.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(serve_engine_for(
            listener,
            std::sync::Arc::new(daemon),
            None,
        ));

        let sock = socket.clone();
        let srv = start_in(
            dir,
            vec![("go", vec![text("native")])],
            move |c: &mut Config| {
                c.deployment.mode = DeploymentMode::Enterprise;
                c.auth.allowed_logins = vec!["*@example.com".into()];
                c.enterprise.admins = vec![BOSS.into()];
                c.engines.sandbox = true;
                c.engines.socket = sock;
                c.engines.allow_operators = allow;
                c.providers.insert(
                    "cc".into(),
                    ProviderEntry {
                        kind: PROVIDER_KIND_ENGINE_CLAUDE.into(),
                        command: "fake-claude".into(),
                        ..ProviderEntry::default()
                    },
                );
                c.models.insert(
                    "claude".into(),
                    ModelEntry {
                        provider: "cc".into(),
                        model: "sonnet".into(),
                        ..ModelEntry::default()
                    },
                );
                c.default_model = Some("claude".into());
            },
        )
        .await;

        let mut bob = connect_as(&srv, BOB).await;
        let (rt, _) = create(&mut bob).await;
        let frames = submit(&mut bob, &rt).await;
        let all = serde_json::to_string(&frames).unwrap();
        if allow {
            let seen = std::fs::read_to_string(&marker).expect("the operator's harness ran");
            assert!(seen.contains("/engine-state/home"), "{seen}");
            assert!(seen.contains("/engine-state/workspaces/"), "{seen}");
        } else {
            assert!(all.contains("reserved to administrators"), "{all}");
            assert!(!marker.exists(), "no harness for an operator");
        }
        // An administrator may always.
        let mut boss = connect_as(&srv, BOSS).await;
        let (rt, _) = create(&mut boss).await;
        let _ = std::fs::remove_file(&marker);
        submit(&mut boss, &rt).await;
        assert!(marker.exists(), "an administrator's turn runs the harness");
    }
}

#[test]
fn operators_cannot_be_given_a_harness_that_runs_under_the_servers_uid() {
    let mut c = Config::default();
    c.engines.allow_operators = true;
    let e = c.validate().expect_err("allow_operators needs sandbox");
    assert!(e.to_string().contains("engines.sandbox"), "{e}");
    c.engines.sandbox = true;
    c.validate().unwrap();
}
