//! Custom agents (`<home>/agents/*.md`): `delegate_task {agent}` runs a child with the agent's role,
//! its narrower tools, and refuses a name that is not defined.
#![cfg(unix)]

mod support;

use std::time::Duration;

use serde_json::{json, Value};
use support::*;

fn results(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| is_event(f, "tool.complete"))
        .map(|f| f["params"]["payload"]["result"].to_string())
        .collect()
}

#[tokio::test]
async fn a_named_agent_brings_its_role_and_only_narrows_the_tools() {
    let dir = tempfile::tempdir().unwrap();
    let agents = dir.path().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("reviewer.md"),
        "---\ndescription: Reads code, changes nothing\ntools: [web]\n---\nYou are a strict reviewer. SENTINEL-ROLE",
    )
    .unwrap();
    let srv = start_in(
        dir,
        vec![
            ("child review", vec![text("R done")]),
            (
                "go",
                vec![
                    delegate(json!([{"goal": "child review", "agent": "reviewer"}])),
                    tool_call(
                        "bad",
                        "delegate_task",
                        json!({"tasks": [{"goal": "x", "agent": "ghost"}]}),
                    ),
                    text("ok"),
                    text("fin"),
                ],
            ),
        ],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let out = results(&frames);
    assert!(
        out[1].contains("unknown agent") && out[1].contains("reviewer"),
        "{out:?}"
    );
    // The parent's tool description lists the defined agent.
    let parent = &srv.fake.requests_for("go")[0];
    assert!(parent["tools"]
        .to_string()
        .contains("Reads code, changes nothing"));
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while srv.fake.requests_for("child review").is_empty() {
        assert!(tokio::time::Instant::now() < end, "the child did not run");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let req = &srv.fake.requests_for("child review")[0];
    assert!(req["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("SENTINEL-ROLE"));
    let tools = offered(req);
    assert!(tools.contains(&"web_fetch".to_owned()), "{tools:?}");
    assert!(
        !tools.contains(&"shell_exec".to_owned()) && !tools.contains(&"write_file".to_owned()),
        "{tools:?}"
    );
}

#[tokio::test]
async fn the_agents_action_lists_what_this_session_can_name() {
    let dir = tempfile::tempdir().unwrap();
    let agents = dir.path().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("scout.md"),
        "---\ndescription: Looks around\nmax_rounds: 3\n---\nYou scout.",
    )
    .unwrap();
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![
                tool_call("l", "delegate_task", json!({"action": "agents"})),
                text("ok"),
            ],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let out = results(&frames);
    assert!(
        out[0].contains("scout") && out[0].contains("Looks around"),
        "{out:?}"
    );
    assert!(out[0].contains("max_rounds"), "{out:?}");
}
