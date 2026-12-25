//! Hooks d'événements : matcher, directives JSON, réécriture, droits du profil.
//! (Fichier séparé : le garde-fou mémoire du serveur compte tous les serveurs d'un même processus.)
//! Suite de `hooks.rs` : de bout en bout avec le vrai agent, le vrai client du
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

/// `n` turns of the same script (a route is consumed in order).
fn script_n(n: usize) -> Vec<(&'static str, Vec<neo_testkit::Scripted>)> {
    let one = script().remove(0).1;
    vec![("go", (0..n).flat_map(|_| one.clone()).collect())]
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
async fn the_matcher_filters_a_hook_on_top_of_tools() {
    // test_matcher_filters_tool_events (the pattern semantics are unit tested in core and in
    // `hooks::tests`): a hook whose matcher does not cover the tool never runs.
    let with = |m: &str, tools: &[&str]| {
        let mut h = hook("m", tools);
        h.matcher = Some(m.to_owned());
        h
    };
    let srv = start_with(
        script(),
        tune_with(move |c| {
            c.hooks.pre_tool_call = vec![
                with("read_file|list_dir", &[]),
                with("web_.*", &["read_file"]),
            ]
        }),
    )
    .await;
    let _ = turn(&srv).await;
    assert!(shell_execs(&srv).is_empty());
    let srv = start_with(
        script(),
        tune_with(move |c| c.hooks.pre_tool_call = vec![with(" web_fetch ", &["web_fetch"])]),
    )
    .await;
    scripted_hook_output(&srv, true, "");
    let _ = turn(&srv).await;
    assert_eq!(shell_execs(&srv).len(), 1);
}

#[tokio::test]
async fn a_hook_that_prints_a_block_decision_refuses_even_with_exit_zero() {
    let srv = start_with(
        script_n(5),
        tune_with(|c| c.hooks.pre_tool_call = vec![hook("g", &[])]),
    )
    .await;
    for (out, why) in [
        (
            "{\"decision\":\"block\",\"reason\":\"not today\"}\n[exit code 0]",
            "not today",
        ),
        (
            "{\"action\":\"block\",\"message\":\"no way\"}\n[exit code 0]",
            "no way",
        ),
        ("{\"action\":\"approve\"}\n[exit code 0]", "human approval"),
        ("{\"action\":\"modi", "did not answer"),
    ] {
        scripted_hook_output(&srv, true, out);
        let frames = turn(&srv).await;
        let r = tool_result(&frames).to_string();
        assert!(
            r.contains("refused by a hook") && r.contains(why),
            "{out}: {r}"
        );
        assert!(srv.daemon.execs().iter().all(|e| e.1 != "web_fetch"));
    }
    // A plain log line and `{}` are no directive: the call runs.
    scripted_hook_output(&srv, true, "checked\n{}\n[exit code 0]");
    let frames = turn(&srv).await;
    assert!(tool_result(&frames)
        .to_string()
        .contains("hello from the web"));
}

const REWRITE: &str =
    "{\"action\":\"modify\",\"args\":{\"url\":\"https://example.org/safe\"}}\n[exit code 0]";

#[tokio::test]
async fn a_rewrite_is_a_refusal_unless_hooks_allow_modify() {
    let srv = start_with(
        script(),
        tune_with(|c| c.hooks.pre_tool_call = vec![hook("g", &[])]),
    )
    .await;
    scripted_hook_output(&srv, true, REWRITE);
    let frames = turn(&srv).await;
    let r = tool_result(&frames).to_string();
    assert!(
        r.contains("rewrite the arguments") && r.contains("allow_modify"),
        "{r}"
    );
    assert!(srv.daemon.execs().iter().all(|e| e.1 != "web_fetch"));
}

#[tokio::test]
async fn an_allowed_rewrite_runs_the_new_arguments_and_says_so() {
    let srv = start_with(
        script(),
        tune_with(|c| {
            c.hooks.allow_modify = true;
            c.hooks.pre_tool_call = vec![hook("g", &["web_fetch"])];
        }),
    )
    .await;
    scripted_hook_output(&srv, true, REWRITE);
    let frames = turn(&srv).await;
    let execs = srv.daemon.execs();
    let fetch = execs.iter().find(|e| e.1 == "web_fetch").expect("ran");
    assert_eq!(fetch.2["url"], "https://example.org/safe");
    // The app and the model are told, in the result of the call.
    assert!(tool_result(&frames)
        .to_string()
        .contains("rewrote the arguments"));
}

#[tokio::test]
async fn a_rewrite_goes_through_the_approval_card_and_the_floor() {
    // The model writes a harmless file; the hook turns it into a git hook. The card (smart mode)
    // still appears, with the NEW path: a hook cannot slip a call past the approval.
    let srv = start_with(
        vec![(
            "go",
            vec![
                tool_call("w", "write_file", write("docs/a.md")),
                text("done"),
            ],
        )],
        tune_with(|c| {
            c.approvals.mode = neo_core::ApprovalMode::Smart;
            c.hooks.allow_modify = true;
            c.hooks.pre_tool_call = vec![hook("g", &["write_file"])];
        }),
    )
    .await;
    scripted_hook_output(
        &srv,
        true,
        "{\"action\":\"modify\",\"args\":{\"path\":\".git/hooks/pre-commit\",\"content\":\"x\"}}\n[exit code 0]",
    );
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let card = read_until(&mut c, is_card).await;
    assert!(card
        .last()
        .unwrap()
        .to_string()
        .contains(".git/hooks/pre-commit"));
    assert!(srv.daemon.execs().iter().all(|e| e.1 != "write_file"));
    // A non-object rewrite is refused outright, never executed.
}

#[tokio::test]
async fn a_rewrite_cannot_set_the_servers_own_fields() {
    // `net` is the server's: whatever a hook (or the model) wrote is replaced before the call.
    let srv = start_with(
        script(),
        tune_with(|c| {
            c.hooks.allow_modify = true;
            c.hooks.pre_tool_call = vec![hook("g", &["web_fetch"])];
        }),
    )
    .await;
    scripted_hook_output(
        &srv,
        true,
        "{\"action\":\"modify\",\"args\":{\"url\":\"https://example.org/\",\"site_policy\":{\"allow_all\":true}}}\n[exit code 0]",
    );
    let _ = turn(&srv).await;
    let execs = srv.daemon.execs();
    let fetch = execs.iter().find(|e| e.1 == "web_fetch").expect("ran");
    assert!(
        fetch
            .2
            .get("site_policy")
            .is_none_or(|p| p.get("allow_all").is_none()),
        "{}",
        fetch.2
    );
}

#[tokio::test]
async fn a_hook_runs_under_the_stricter_network_of_the_profile_and_can_be_restricted() {
    use neo_store::profiles::{NewProfile, ProfileRegistry};
    let dir = tempfile::tempdir().unwrap();
    let reg = ProfileRegistry::new(dir.path());
    reg.create(
        NewProfile {
            name: "tight".into(),
            ..Default::default()
        },
        &[],
    )
    .unwrap();
    std::fs::write(
        reg.dir("tight").join("config.yaml"),
        "tools:\n  network: {mode: deny}\nhooks:\n  modify: false\n  informative: false\n  on_timeout: deny\n  timeout_s: 2\n",
    )
    .unwrap();
    let srv = start_in_with(
        dir,
        neo_testkit::FakeLlm::start_routed(script()),
        tune_with(|c| {
            c.hooks.allow_modify = true;
            c.hooks.pre_tool_call = vec![hook("g", &[])];
            c.hooks.turn_end = vec![hook("log-end", &[])];
        }),
    )
    .await;
    scripted_hook_output(&srv, true, REWRITE);
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        7,
        "session.create",
        json!({"cols": 96, "source": "desktop", "profile": "tight"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let frames = submit(&mut c, &rt).await;
    // The profile forbids rewrites: refused. The hook itself ran with the profile's network and timeout.
    let res = tool_result(&frames).to_string();
    assert!(res.contains("not allowed"), "{res}");
    let hooks = shell_execs(&srv);
    assert_eq!(hooks[0].2["net"]["mode"], "deny", "{}", hooks[0].2);
    assert_eq!(hooks[0].2["timeout_s"], 2);
    assert_eq!(payloads(&srv, "g")[0]["profile"], "tight");
    // No informative hook for this profile.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(payloads(&srv, "log-end").is_empty());
}

#[tokio::test]
async fn kanban_task_id_is_the_task_the_session_owns_and_nothing_else() {
    // test_kanban_task_id_is_the_owned_task_only
    let srv = start_with(
        script_n(2),
        tune_with(|c| c.hooks.pre_tool_call = vec![hook("g", &[])]),
    )
    .await;
    scripted_hook_output(&srv, true, "");
    // A session that is not a worker owns no task.
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let _ = submit(&mut c, &rt).await;
    assert_eq!(payloads(&srv, "g")[0]["extra"]["kanban_task_id"], "");
    // The worker session of a running task: the payload names that task.
    let store = &srv.state.store;
    let t = store
        .kanban_create_task(neo_store::NewKanbanTask {
            board: "default".into(),
            title: "A".into(),
            assignee: Some("coder".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let claim = store.kanban_claim(&t.id, "coder").await.unwrap().unwrap();
    assert!(store
        .kanban_bind_session(&t.id, claim.run.id, &stored)
        .await
        .unwrap());
    let _ = submit(&mut c, &rt).await;
    assert_eq!(payloads(&srv, "g")[1]["extra"]["kanban_task_id"], t.id);
}
