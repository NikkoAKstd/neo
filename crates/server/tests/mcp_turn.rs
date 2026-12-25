//! Tours avec un outil MCP stdio (`fake_mcp.py` derrière le vrai démon MCP), faux LLM : outils
//! figés à la création de la session, carte d'approbation, désactivation,
//! `reload.mcp`, enfants, expurgation des secrets dans la sortie.
#![cfg(unix)]

mod mcp_support;
mod support;

use std::time::Duration;

use mcp_support::*;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::{
    call, create, delegate, find, is_card, is_event, is_idle, offered, read_until, send, text,
    tool_call, tool_result, Client,
};

fn echo(t: &str) -> Scripted {
    tool_call("call_m", "mcp__fake__echo", json!({ "text": t }))
}

async fn test_fake(srv: &McpSrv) {
    let (_, t) = srv.send("POST", "/api/mcp/servers/fake/test", None).await;
    assert_eq!(t["ok"], true, "{t}");
}

async fn submit_go(c: &mut Client, rt: &str) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
}

async fn respond(c: &mut Client, rt: &str, card: &Value, choice: &str) -> Vec<Value> {
    send(
        c,
        3,
        "approval.respond",
        json!({"session_id": rt, "choice": choice, "request_id": card["params"]["request_id"]}),
    )
    .await;
    read_until(c, is_idle).await
}

#[tokio::test]
async fn a_session_created_after_the_test_calls_the_tool_through_a_card() {
    let srv = start(vec![("go", vec![echo("hello mcp"), text("done")])], |_| {}).await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let rec = srv
        .state
        .store
        .get_session(&neo_store::SessionId(stored))
        .await
        .unwrap();
    assert!(rec.mcp_tools_json.contains("mcp__fake__echo"));
    submit_go(&mut c, &rt).await;
    let mut before = read_until(&mut c, is_card).await;
    let card = before.pop().unwrap();
    let p = &card["params"];
    assert_eq!(p["pattern_key"], "mcp__fake__echo");
    assert_eq!(p["description"], "MCP fake : echo");
    assert!(p["command"]
        .as_str()
        .unwrap()
        .starts_with("mcp__fake__echo {"));
    assert_eq!(p["allow_session"], true);
    assert_eq!(p["allow_permanent"], true);
    let mut frames = respond(&mut c, &rt, &card, "once").await;
    before.append(&mut frames);
    let frames = before;
    let start = find(&frames, |f| is_event(f, "tool.start"));
    assert_eq!(start["params"]["payload"]["name"], "mcp__fake__echo");
    // mcp_turn.jsonl:59 : `{"result": "<texte>"}`.
    let r = tool_result(&frames);
    assert_eq!(r["result"], "hello mcp", "{r}");
    let req = &srv.fake.requests_for("go")[0];
    let tools = offered(req);
    assert!(tools.contains(&"mcp__fake__echo".to_owned()), "{tools:?}");
    let echo_def = req["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "mcp__fake__echo")
        .unwrap();
    assert_eq!(
        echo_def["function"]["description"],
        "[MCP fake] Echo the text back."
    );
}

#[tokio::test]
async fn a_denied_card_is_a_tool_error() {
    let srv = start(vec![("go", vec![echo("x"), text("done")])], |_| {}).await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    let card = read_until(&mut c, is_card).await.pop().unwrap();
    let frames = respond(&mut c, &rt, &card, "deny").await;
    let r = tool_result(&frames);
    assert_eq!(r["status"], "blocked", "{r}");
}

#[tokio::test]
async fn an_expired_card_is_a_refusal() {
    let srv = start(vec![("go", vec![echo("x"), text("done")])], |_| {}).await;
    srv.state
        .sessions
        .interaction
        .set_approval_timeout(Duration::from_millis(300));
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(frames.iter().any(is_card));
    let r = tool_result(&frames);
    assert_eq!(r["status"], "blocked", "{r}");
}

#[tokio::test]
async fn require_approval_false_runs_without_card() {
    let srv = start(vec![("go", vec![echo("free"), text("done")])], |c| {
        c.mcp_servers.get_mut("fake").unwrap().require_approval = false;
    })
    .await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(!frames.iter().any(is_card));
    assert_eq!(tool_result(&frames)["result"], "free");
}

#[tokio::test]
async fn a_session_created_before_the_test_has_no_mcp_tool() {
    let srv = start(vec![("go", vec![text("done")])], |_| {}).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    test_fake(&srv).await;
    submit_go(&mut c, &rt).await;
    read_until(&mut c, is_idle).await;
    let tools = offered(&srv.fake.requests_for("go")[0]);
    assert!(!tools.iter().any(|t| t.starts_with("mcp__")), "{tools:?}");
    assert_eq!(srv.mcp.live_count(), 1, "creating a session starts nothing");
}

#[tokio::test]
async fn session_creation_starts_no_server() {
    let srv = start(vec![], |_| {}).await;
    test_fake(&srv).await;
    let (_, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/enabled",
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(r["ok"], true);
    let mcp = srv.mcp.clone();
    eventually("stopped", || mcp.live_count() == 0).await;
    srv.send(
        "PUT",
        "/api/mcp/servers/fake/enabled",
        Some(json!({"enabled": true})),
    )
    .await;
    let mut c = ws(&srv).await;
    let (_, stored) = create(&mut c).await;
    let rec = srv
        .state
        .store
        .get_session(&neo_store::SessionId(stored))
        .await
        .unwrap();
    assert!(rec.mcp_tools_json.contains("mcp__fake__echo"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(srv.mcp.live_count(), 0);
}

#[tokio::test]
async fn a_server_disabled_after_creation_fails_the_call() {
    let srv = start(vec![("go", vec![echo("x"), text("done")])], |c| {
        c.mcp_servers.get_mut("fake").unwrap().require_approval = false;
    })
    .await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    let (_, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/enabled",
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(r["enabled"], false);
    submit_go(&mut c, &rt).await;
    let frames = read_until(&mut c, is_idle).await;
    let r = tool_result(&frames);
    assert!(
        r["error"]
            .as_str()
            .unwrap_or_default()
            .contains("MCP server 'fake' is disabled"),
        "{r}"
    );
}

#[tokio::test]
async fn reload_keeps_the_tools_of_the_current_session() {
    let srv = start(vec![("go", vec![text("one"), text("two")])], |_| {}).await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    let mut cfg = neo_store::config::Config::load(&srv.home()).unwrap();
    cfg.mcp_servers.remove("fake");
    cfg.save_atomic(&srv.home()).unwrap();
    let r = call(&mut c, 7, "reload.mcp", json!({"session_id": rt})).await;
    assert_eq!(r["result"]["status"], "reloaded");
    submit_go(&mut c, &rt).await;
    read_until(&mut c, is_idle).await;
    let tools = offered(&srv.fake.requests_for("go")[0]);
    assert!(tools.contains(&"mcp__fake__echo".to_owned()), "{tools:?}");
    // Une nouvelle session ne l'a plus.
    let (rt2, stored2) = create(&mut c).await;
    let _ = rt2;
    let rec = srv
        .state
        .store
        .get_session(&neo_store::SessionId(stored2))
        .await
        .unwrap();
    assert!(!rec.mcp_tools_json.contains("mcp__fake__"));
}

#[tokio::test]
async fn a_child_never_sees_an_mcp_tool() {
    let srv = start(
        vec![
            ("child M", vec![text("child done")]),
            (
                "go",
                vec![
                    delegate(json!([{"goal": "child M"}])),
                    text("Dispatched."),
                    text("All done."),
                ],
            ),
        ],
        |_| {},
    )
    .await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    read_until(&mut c, is_idle).await;
    read_until(&mut c, |f| {
        is_event(f, "message.complete") && f["params"]["payload"]["text"] == "All done."
    })
    .await;
    let parent = offered(&srv.fake.requests_for("go")[0]);
    assert!(parent.contains(&"mcp__fake__echo".to_owned()));
    let child = srv.fake.requests_for("child M");
    assert!(!child.is_empty());
    let tools = offered(&child[0]);
    assert!(!tools.iter().any(|t| t.starts_with("mcp__")), "{tools:?}");
}

#[tokio::test]
async fn a_secret_in_the_output_is_redacted_everywhere() {
    let srv = start(
        vec![(
            "go",
            vec![
                tool_call("call_e", "mcp__fake__env", json!({})),
                text("done"),
            ],
        )],
        |c| {
            c.mcp_servers.get_mut("fake").unwrap().require_approval = false;
        },
    )
    .await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    let frames = read_until(&mut c, is_idle).await;
    let r = tool_result(&frames);
    let out = r["result"].as_str().unwrap();
    assert!(out.contains("API_KEY=***"), "{out}");
    for f in &frames {
        assert_no_secret("frame", f.to_string().as_bytes());
    }
    // Ce que le modèle a reçu ensuite et ce qui est persisté.
    for req in srv.fake.requests_for("go") {
        assert_no_secret("llm request", req.to_string().as_bytes());
    }
    let (_, msgs) = srv
        .send("GET", &format!("/api/sessions/{stored}/messages"), None)
        .await;
    assert_no_secret("messages", msgs.to_string().as_bytes());
    for l in srv.logs() {
        assert_no_secret("log", l.as_bytes());
    }
    srv.assert_config_unchanged();
}

/// I1 : l'état d'activation est chargé à la construction. Désactivé avant un redémarrage, un
/// serveur reste refusé à une session créée avant (outils figés), sans aucun lancement.
#[tokio::test]
async fn a_disabled_server_stays_disabled_after_a_restart() {
    let srv = start(vec![("go", vec![echo("x"), text("done")])], |c| {
        c.mcp_servers.get_mut("fake").unwrap().require_approval = false;
    })
    .await;
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (_, stored) = create(&mut c).await;
    let (_, r) = srv
        .send(
            "PUT",
            "/api/mcp/servers/fake/enabled",
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(r["enabled"], false);
    let mcp = srv.mcp.clone();
    eventually("stopped", || mcp.live_count() == 0).await;

    let again = srv.restarted().await;
    let mut c2 = ws_to(&again.state, again.addr).await;
    let r = call(&mut c2, 4, "session.resume", json!({"session_id": stored})).await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    submit_go(&mut c2, &rt).await;
    let frames = read_until(&mut c2, is_idle).await;
    let r = tool_result(&frames);
    assert!(
        r["error"]
            .as_str()
            .unwrap_or_default()
            .contains("MCP server 'fake' is disabled"),
        "{r}"
    );
    assert_eq!(srv.mcp.live_count(), 0);
}

/// Un run cron reçoit les outils MCP figés ; sa carte est parquée comme les autres.
#[tokio::test]
async fn a_cron_run_calls_an_mcp_tool_through_a_parked_card() {
    let srv = start(
        vec![("job-mcp", vec![echo("from cron"), text("ok")])],
        |c| {
            c.cron.enabled = true;
        },
    )
    .await;
    test_fake(&srv).await;
    let job = srv
        .state
        .store
        .create_job(neo_store::NewCronJob {
            name: "Mcp".into(),
            prompt: "job-mcp".into(),
            schedule: "every 60m".into(),
            timezone: "Europe/Paris".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            next_run_at: Some(support::now() * 1000 - 1000),
        })
        .await
        .unwrap();
    srv.state.cron.wake();
    let store = srv.state.store.clone();
    let runs = async {
        loop {
            let runs = store.runs_for(&job.id, 5).await.unwrap();
            if runs
                .first()
                .is_some_and(|r| r.state == neo_store::CronRunState::WaitingApproval)
            {
                return runs;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let runs = tokio::time::timeout(Duration::from_secs(10), runs)
        .await
        .expect("parked");
    let stored = runs[0].session_id.clone().unwrap();
    let mut c = ws(&srv).await;
    let r = call(&mut c, 50, "session.resume", json!({"session_id": stored})).await;
    let runtime = r["result"]["session_id"].as_str().unwrap().to_owned();
    let card = r["result"]["pending_approval"].clone();
    assert_eq!(card["pattern_key"], "mcp__fake__echo", "{card}");
    let r = call(
        &mut c,
        51,
        "approval.respond",
        json!({"session_id": runtime, "choice": "once", "request_id": card["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1);
    let done = async {
        loop {
            let runs = store.runs_for(&job.id, 5).await.unwrap();
            if runs.first().is_some_and(|r| r.finished_at.is_some()) {
                return runs;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let runs = tokio::time::timeout(Duration::from_secs(10), done)
        .await
        .expect("finished");
    assert_eq!(
        runs[0].state,
        neo_store::CronRunState::Succeeded,
        "{:?}",
        runs[0]
    );
    let reqs = srv.fake.requests_for("job-mcp");
    let tool_msg = reqs[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap()
        .clone();
    assert!(tool_msg.to_string().contains("from cron"), "{tool_msg}");
}

/// A server over the session budget is not dropped: its tool is named on `tool_search`, stays out
/// of the list, and runs through `tool_call` with its own card.
#[tokio::test]
async fn a_server_over_the_budget_is_loaded_on_demand() {
    let call_it = tool_call(
        "call_b",
        "tool_call",
        json!({"name": "mcp__fake__echo", "arguments": {"text": "on demand"}}),
    );
    let srv = start(vec![("go", vec![call_it, text("done")])], |c| {
        // `aa`, `ab` and `ac` come first by name and leave no room for `fake`.
        c.mcp.max_schema_bytes_per_session = 4096;
        for name in ["aa", "ab", "ac"] {
            c.mcp_servers.insert(name.into(), stdio());
        }
    })
    .await;
    for name in ["aa", "ab", "ac"] {
        let path = format!("/api/mcp/servers/{name}/test");
        let (_, t) = srv.send("POST", &path, None).await;
        assert_eq!(t["ok"], true, "{t}");
    }
    test_fake(&srv).await;
    let mut c = ws(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit_go(&mut c, &rt).await;
    let card = read_until(&mut c, is_card).await.pop().unwrap();
    assert_eq!(card["params"]["pattern_key"], "mcp__fake__echo");
    let frames = respond(&mut c, &rt, &card, "once").await;
    assert_eq!(tool_result(&frames)["output"], "on demand");
    let req = &srv.fake.requests_for("go")[0];
    let tools = offered(req);
    assert!(!tools.contains(&"mcp__fake__echo".to_owned()), "{tools:?}");
    assert!(tools.contains(&"tool_call".to_owned()), "{tools:?}");
    assert!(req["tools"].to_string().contains("mcp__fake__echo"));
}
