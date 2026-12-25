//! Hooks d'événements : de bout en bout avec le vrai agent, le vrai client du
//! démon et un exécuteur factice (`support`). Les hooks sont lancés par l'outil `shell_exec` du DÉMON.
#![cfg(unix)]

mod support;

use std::time::Duration;

use neo_store::config::Config;
use neo_store::hooks_config::HookEntry;
use serde_json::{json, Value};
use support::*;

fn hook(cmd: &str, tools: &[&str]) -> HookEntry {
    HookEntry {
        command: cmd.into(),
        tools: tools.iter().map(|s| s.to_string()).collect(),
        matcher: None,
        timeout_s: None,
    }
}

async fn turn(srv: &Srv) -> Vec<Value> {
    let mut c = connect(srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await
}

fn script() -> Vec<(&'static str, Vec<neo_testkit::Scripted>)> {
    vec![(
        "go",
        vec![
            tool_call(
                "w",
                "web_fetch",
                json!({"url": "https://example.com/news?token=ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5"}),
            ),
            text("done"),
        ],
    )]
}

fn shell_execs(srv: &Srv) -> Vec<(String, String, Value)> {
    srv.daemon
        .execs()
        .into_iter()
        .filter(|e| e.1 == "shell_exec")
        .collect()
}

fn tune_with(cfg: impl FnOnce(&mut Config) + 'static) -> impl FnOnce(&mut Config) {
    move |c: &mut Config| cfg(c)
}

#[tokio::test]
async fn a_pre_hook_that_exits_non_zero_refuses_the_call_with_its_bounded_message() {
    let srv = start_with(
        script(),
        tune_with(|c| c.hooks.pre_tool_call = vec![hook("/opt/check-tool", &["web_fetch"])]),
    )
    .await;
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "shell_exec".into(),
        (
            false,
            format!(
                "not on my watch {}\nsecond line\n[exit code 3]",
                "x".repeat(600)
            ),
        ),
    );
    let frames = turn(&srv).await;
    let r = tool_result(&frames).to_string();
    assert!(
        r.contains("refused by a hook") && r.contains("not on my watch"),
        "{r}"
    );
    // The message is bounded; the second line is not part of it.
    assert!(!r.contains("second line") && r.len() < 700, "{r}");
    // The call itself never ran: only the hook reached the daemon.
    assert!(
        srv.daemon.execs().iter().all(|e| e.1 != "web_fetch"),
        "{:?}",
        srv.daemon.execs()
    );
    let hooks = shell_execs(&srv);
    assert_eq!(hooks.len(), 1);
    let cmd = hooks[0].2["command"].as_str().unwrap();
    // The declared command, the event as one JSON line on stdin, the secret masked.
    assert!(
        cmd.contains("/opt/check-tool") && cmd.contains("<<'NEO_HOOK_EOF'"),
        "{cmd}"
    );
    let line = cmd.lines().rev().nth(1).unwrap();
    let ev: Value = serde_json::from_str(line).unwrap();
    // The wire of upstream's shell hooks (test_top_level_shape_matches_shell_hooks_wire).
    assert_eq!(
        (ev["hook_event_name"].clone(), ev["tool_name"].clone()),
        (json!("pre_tool_call"), json!("web_fetch"))
    );
    assert!(ev["tool_input"]["url"]
        .as_str()
        .unwrap()
        .starts_with("https://example.com"));
    for k in ["session_id", "cwd", "profile", "extra"] {
        assert!(ev.get(k).is_some(), "{k} missing in {ev}");
    }
    assert_eq!(ev["profile"], "default");
    assert_eq!(ev["extra"]["kanban_task_id"], "");
    assert!(!cmd.contains("Ab3dE5"), "args are masked: {cmd}");
    assert!(cmd.len() < 9000);
    // No approval card for a hook: the command is the human's.
    assert!(frames.iter().all(|f| !is_card(f)));
}

#[tokio::test]
async fn a_pre_hook_that_succeeds_lets_the_call_run_and_post_and_turn_end_hooks_fire() {
    let srv = start_with(
        script(),
        tune_with(|c| {
            c.hooks.pre_tool_call = vec![hook("true", &[])];
            c.hooks.post_tool_call = vec![hook("log-post", &["web_fetch"])];
            c.hooks.turn_end = vec![hook("log-end", &[])];
        }),
    )
    .await;
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("shell_exec".into(), (true, String::new()));
    let frames = turn(&srv).await;
    assert!(tool_result(&frames)
        .to_string()
        .contains("hello from the web"));
    eventually("post and turn_end hooks", || shell_execs(&srv).len() >= 3).await;
    let cmds: Vec<String> = shell_execs(&srv)
        .iter()
        .map(|e| e.2["command"].as_str().unwrap().to_owned())
        .collect();
    assert!(cmds.iter().any(|c| c.contains("log-post")
        && c.contains("\"hook_event_name\":\"post_tool_call\"")
        && c.contains("hello from the web")));
    assert!(cmds
        .iter()
        .any(|c| c.contains("log-end") && c.contains("\"hook_event_name\":\"turn_end\"")));
}

#[tokio::test]
async fn a_failing_post_hook_never_stops_the_turn() {
    let srv = start_with(
        script(),
        tune_with(|c| c.hooks.post_tool_call = vec![hook("boom", &[])]),
    )
    .await;
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("shell_exec".into(), (false, "[exit code 9]".into()));
    let frames = turn(&srv).await;
    assert!(tool_result(&frames)
        .to_string()
        .contains("hello from the web"));
    assert!(frames.iter().any(|f| is_event(f, "message.complete")));
}

#[tokio::test]
async fn a_hook_that_times_out_refuses_by_default_and_can_be_allowed() {
    let timeout_text = "[killed: time limit of 1 s reached]";
    for (on_timeout, runs) in [("deny", false), ("allow", true)] {
        let srv = start_with(
            script(),
            tune_with(move |c| {
                c.hooks.pre_tool_call = vec![hook("sleep 100", &[])];
                c.hooks.on_timeout = on_timeout.into();
            }),
        )
        .await;
        srv.daemon
            .runner
            .scripted
            .lock()
            .unwrap()
            .insert("shell_exec".into(), (false, timeout_text.into()));
        let frames = turn(&srv).await;
        let r = tool_result(&frames).to_string();
        assert_eq!(r.contains("hello from the web"), runs, "{on_timeout}: {r}");
        if !runs {
            assert!(r.contains("did not answer in time"), "{r}");
        }
    }
}

#[tokio::test]
async fn hooks_only_see_the_tools_they_name_and_empty_hooks_change_nothing() {
    let srv = start_with(
        script(),
        tune_with(|c| c.hooks.pre_tool_call = vec![hook("other", &["read_file"])]),
    )
    .await;
    let frames = turn(&srv).await;
    assert!(tool_result(&frames)
        .to_string()
        .contains("hello from the web"));
    assert!(shell_execs(&srv).is_empty());
    let srv = start_with(script(), tune_with(|_| {})).await;
    let frames = turn(&srv).await;
    assert!(tool_result(&frames)
        .to_string()
        .contains("hello from the web"));
    assert!(shell_execs(&srv).is_empty());
    tokio::time::sleep(Duration::from_millis(50)).await;
}

fn payloads(srv: &Srv, needle: &str) -> Vec<Value> {
    shell_execs(srv)
        .iter()
        .map(|e| e.2["command"].as_str().unwrap().to_owned())
        .filter(|c| c.contains(needle))
        .map(|c| serde_json::from_str(c.lines().rev().nth(1).unwrap()).unwrap())
        .collect()
}

fn scripted_hook_output(srv: &Srv, ok: bool, text: &str) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("shell_exec".into(), (ok, text.into()));
}

#[tokio::test]
async fn session_start_fires_once_and_session_end_after_every_turn() {
    // test_session_boundary_hooks / on_session_start, on_session_end (completed flags).
    let srv = start_with(
        script(),
        tune_with(|c| {
            c.hooks.session_start = vec![hook("log-start", &[])];
            c.hooks.session_end = vec![hook("log-end", &[])];
        }),
    )
    .await;
    scripted_hook_output(&srv, true, "");
    let _ = turn(&srv).await;
    eventually("session hooks", || {
        !payloads(&srv, "log-start").is_empty() && !payloads(&srv, "log-end").is_empty()
    })
    .await;
    let start = &payloads(&srv, "log-start")[0];
    assert_eq!(start["hook_event_name"], "session_start");
    assert_eq!(start["extra"]["model"], "fake-model");
    assert!(start["tool_name"].is_null() && start["tool_input"].is_null());
    let end = &payloads(&srv, "log-end")[0];
    assert_eq!(end["hook_event_name"], "session_end");
    assert_eq!(
        (
            &end["extra"]["completed"],
            &end["extra"]["interrupted"],
            &end["extra"]["failed"]
        ),
        (&json!(true), &json!(false), &json!(false))
    );
    assert_eq!(payloads(&srv, "log-start").len(), 1);
}

#[tokio::test]
async fn a_failing_session_hook_never_stops_the_turn() {
    let srv = start_with(
        script(),
        tune_with(|c| c.hooks.session_end = vec![hook("boom", &[])]),
    )
    .await;
    scripted_hook_output(
        &srv,
        false,
        "secret ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5\n[exit code 9]",
    );
    let frames = turn(&srv).await;
    assert!(frames.iter().any(|f| is_event(f, "message.complete")));
    eventually("failure counted", || shell_execs(&srv).len() == 1).await;
}

#[tokio::test]
async fn a_pre_llm_call_hook_that_exits_non_zero_refuses_the_turn_before_any_request() {
    let srv = start_with(
        script(),
        tune_with(|c| c.hooks.pre_llm_call = vec![hook("/opt/gate-turn", &[])]),
    )
    .await;
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "shell_exec".into(),
        (false, "no turns today\n[exit code 3]".into()),
    );
    let frames = turn(&srv).await;
    let all = serde_json::to_string(&frames).unwrap();
    assert!(all.contains("blocked by a hook"), "{all}");
    // The model was never asked and no tool ran: only the hook reached the daemon.
    assert_eq!(shell_execs(&srv).len(), 1, "only the hook ran");
    assert!(
        !all.contains("tool.start") && !all.contains("message.complete"),
        "{all}"
    );
}

#[tokio::test]
async fn pre_llm_call_sees_the_prompt_and_every_event_says_whether_plan_mode_is_on() {
    let srv = start_with(
        script(),
        tune_with(|c| {
            c.hooks.pre_llm_call = vec![hook("gate", &[])];
            c.hooks.turn_end = vec![hook("log-end", &[])];
        }),
    )
    .await;
    scripted_hook_output(&srv, true, "");
    let _ = turn(&srv).await;
    eventually("hooks", || {
        !payloads(&srv, "gate").is_empty() && !payloads(&srv, "log-end").is_empty()
    })
    .await;
    let gate = &payloads(&srv, "gate")[0];
    assert_eq!(gate["hook_event_name"], "pre_llm_call");
    assert!(
        gate["extra"]["prompt"].as_str().unwrap().contains("go"),
        "{gate}"
    );
    assert_eq!(gate["extra"]["plan_mode"], false);
    assert_eq!(payloads(&srv, "log-end")[0]["extra"]["plan_mode"], false);
}

#[tokio::test]
async fn notification_and_plan_approved_hooks_fire_around_the_plan_card() {
    let srv = start_with(
        vec![(
            "go",
            vec![
                tool_call("t1", "exit_plan_mode", json!({"plan": "1. read\n2. write"})),
                text("done"),
            ],
        )],
        tune_with(|c| {
            c.hooks.notification = vec![hook("notify", &[])];
            c.hooks.plan_approved = vec![hook("approved", &[])];
        }),
    )
    .await;
    scripted_hook_output(&srv, true, "");
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    call(
        &mut c,
        20,
        "config.set",
        json!({"session_id": rt, "key": "plan_mode", "value": "on"}),
    )
    .await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let frames = read_until(&mut c, |f| {
        f["method"] == "clarify" && f["params"]["questions"][0]["qid"] == "plan_mode"
    })
    .await;
    let req = frames.last().unwrap().clone();
    eventually("notification", || !payloads(&srv, "notify").is_empty()).await;
    let n = &payloads(&srv, "notify")[0];
    assert_eq!(
        (
            n["hook_event_name"].as_str(),
            n["extra"]["kind"].as_str(),
            n["extra"]["plan_mode"].as_bool()
        ),
        (Some("notification"), Some("plan"), Some(true))
    );
    assert!(payloads(&srv, "approved").is_empty(), "not approved yet");
    call(
        &mut c,
        3,
        "clarify.lock",
        json!({"request_id": req["id"], "question_id": "plan_mode", "answer": "approve"}),
    )
    .await;
    read_until(&mut c, is_idle).await;
    eventually("plan_approved", || !payloads(&srv, "approved").is_empty()).await;
    assert_eq!(
        payloads(&srv, "approved")[0]["hook_event_name"],
        "plan_approved"
    );
}
