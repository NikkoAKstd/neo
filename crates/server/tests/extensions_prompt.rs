//! Prompt système et outils des sessions : index des skills, puis bloc mémoire, outils
//! `skills_list`/`skill_view`/`memory` offerts sans démon ni `tools.enabled`, le tout
//! **figé** à la création de la session (une activation ou une écriture de mémoire ne
//! touche que les sessions suivantes).
#![cfg(unix)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::{ExtKind, NewCronJob, SessionId, Store};
use neo_testkit::{FakeLlm, Scripted};
use serde_json::{json, Value};
use support::*;

const BASE: &str = "You are Neo, an agent that gets things done with its tools.";
/// The last line of the prompt of a conversation (a scheduled run is told its own time).
const STARTED: &str = "This conversation started on ";

fn write_skill(home: &Path, name: &str, desc: &str) {
    let d = home.join("skills").join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {desc}\n---\n# {name}\nbody\n"),
    )
    .unwrap();
}

fn write_memory(home: &Path, file: &str, entries: &[&str]) {
    let d = home.join("memories");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(file), entries.join("\n§\n")).unwrap();
}

/// A server WITHOUT tools (no daemon, `AppState::build_with_tools(.., None)`) over `dir`.
async fn start_bare(
    dir: tempfile::TempDir,
    routes: Vec<(&str, Vec<Scripted>)>,
    tune: impl FnOnce(&mut Config),
) -> Srv {
    let fake = FakeLlm::start_routed(routes);
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    cfg.tools.enabled = false;
    // These tests are about the index and the memory, not the skill-writing tools.
    cfg.skills.agent_create = false;
    cfg.skills.agent_manage = false;
    cfg.skills.creation_nudge_interval = 0;
    cfg.memory.review_interval = 0;
    tune(&mut cfg);
    let state = AppState::build_with_tools(store, Arc::new(cfg), dir.path(), None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(state.cron.clone().run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        state,
        daemon: Daemon::start(),
        fake,
        _dir: dir,
    }
}

/// `(system_prompt, tool names)` stored for `id`.
async fn stored(store: &Store, id: &str) -> (String, Vec<String>) {
    let rec = store.get_session(&SessionId(id.to_owned())).await.unwrap();
    let tools: Vec<String> = serde_json::from_str(&rec.tools_json).unwrap();
    (rec.system_prompt, tools)
}

fn request_tool_names(req: &Value) -> Vec<String> {
    req["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn prepared() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write_skill(dir.path(), "demo", "Demonstration skill");
    write_memory(
        dir.path(),
        "MEMORY.md",
        &["project uses rust", "deploys on friday"],
    );
    write_memory(dir.path(), "USER.md", &["prefers tea"]);
    dir
}

#[tokio::test]
async fn a_new_session_gets_index_then_memory_and_the_tools_without_daemon() {
    let srv = start_bare(prepared(), vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    let (prompt, tools) = stored(&srv.state.store, &id).await;

    assert!(prompt.starts_with(BASE), "{prompt}");
    let skills = prompt.find("## Skills").expect("skills block");
    let avail = prompt.find("<available_skills>").expect("index");
    let mem = prompt.find("project uses rust").expect("memory block");
    assert!(prompt.contains("demo: Demonstration skill"), "{prompt}");
    assert!(prompt.contains("deploys on friday") && prompt.contains("prefers tea"));
    // The memory block comes AFTER the skills index.
    assert!(skills < avail && avail < mem, "{prompt}");
    assert_eq!(tools, ["web_fetch", "skills_list", "skill_view", "memory"]);
}

#[tokio::test]
async fn activation_and_memory_writes_mid_session_only_reach_the_next_session() {
    let dir = prepared();
    let home = dir.path().to_owned();
    let srv = start_bare(dir, vec![("go", vec![text("ok")])], |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt1, first) = create(&mut c).await;
    let (prompt1, tools1) = stored(&srv.state.store, &first).await;
    // The starting point really carries what the later changes would alter.
    assert!(prompt1.contains("<available_skills>") && prompt1.contains("demo: Demonstration"));
    assert!(prompt1.contains("project uses rust"));
    assert!(tools1.contains(&"skill_view".to_owned()) && tools1.contains(&"memory".to_owned()));

    // Mid-session: the skill is disabled, the memory changes.
    srv.state
        .store
        .set_extension_enabled(ExtKind::Skill, "demo", false)
        .await
        .unwrap();
    write_memory(&home, "MEMORY.md", &["brand new fact"]);

    // The existing session keeps its prompt and tools (stored and as sent to the LLM).
    assert_eq!(stored(&srv.state.store, &first).await.0, prompt1);
    submit(&mut c, &rt1).await;
    let req = &srv.fake.requests()[0];
    assert_eq!(req["messages"][0]["content"], prompt1.as_str());
    let offered = request_tool_names(req);
    for t in &tools1 {
        assert!(offered.contains(t), "{t} not offered in {offered:?}");
    }

    // The next session sees the change: no index, no skill tools, the new memory.
    let (_, second) = create(&mut c).await;
    let (prompt2, tools2) = stored(&srv.state.store, &second).await;
    assert!(!prompt2.contains("## Skills") && !prompt2.contains("demo"));
    assert!(prompt2.contains("brand new fact") && !prompt2.contains("project uses rust"));
    assert_eq!(tools2, ["web_fetch", "memory"]);

    // And re-enabling reaches the third one.
    srv.state
        .store
        .set_extension_enabled(ExtKind::Skill, "demo", true)
        .await
        .unwrap();
    let (_, third) = create(&mut c).await;
    let (prompt3, tools3) = stored(&srv.state.store, &third).await;
    assert!(prompt3.contains("<available_skills>"));
    assert_eq!(tools3, ["web_fetch", "skills_list", "skill_view", "memory"]);
}

#[tokio::test]
async fn skills_disabled_in_config_means_no_index_and_no_skill_tools() {
    let srv = start_bare(prepared(), vec![], |c| c.skills.enabled = false).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    let (prompt, tools) = stored(&srv.state.store, &id).await;
    assert!(!prompt.contains("## Skills") && !prompt.contains("<available_skills>"));
    assert!(prompt.contains("prefers tea"));
    assert_eq!(tools, ["web_fetch", "memory"]);
}

#[tokio::test]
async fn a_skill_disabled_by_config_is_neither_indexed_nor_offered() {
    let srv = start_bare(prepared(), vec![], |c| {
        c.skills.disabled = vec!["demo".into()]
    })
    .await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    let (prompt, tools) = stored(&srv.state.store, &id).await;
    assert!(!prompt.contains("## Skills"));
    assert_eq!(tools, ["web_fetch", "memory"]);
}

#[tokio::test]
async fn both_memory_targets_off_means_no_block_and_no_memory_tool() {
    let srv = start_bare(prepared(), vec![], |c| {
        c.memory.memory_enabled = false;
        c.memory.user_profile_enabled = false;
    })
    .await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    let (prompt, tools) = stored(&srv.state.store, &id).await;
    assert!(!prompt.contains("project uses rust") && !prompt.contains("prefers tea"));
    assert!(prompt.contains("<available_skills>"));
    assert_eq!(tools, ["web_fetch", "skills_list", "skill_view"]);
}

#[tokio::test]
async fn nothing_to_add_leaves_the_base_prompt_untouched() {
    let srv = start_bare(tempfile::tempdir().unwrap(), vec![], |_| {}).await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    let (prompt, tools) = stored(&srv.state.store, &id).await;
    assert!(prompt.starts_with(BASE), "{prompt}");
    assert!(!prompt.contains("<available_skills>") && !prompt.contains("\n\n\n"));
    assert!(prompt.contains("personal agent"));
    // No tool of files or commands: nothing is said of them.
    assert!(!prompt.contains("outline") && !prompt.contains("`explore`"));
    assert!(
        prompt.lines().last().unwrap().starts_with(STARTED),
        "{prompt}"
    );
    // No skill: no skill tools; the memory tool is still offered (it can write).
    assert_eq!(tools, ["web_fetch", "memory"]);
}

#[tokio::test]
async fn an_organization_is_told_apart_from_a_person() {
    let srv = start_bare(tempfile::tempdir().unwrap(), vec![], |c| {
        c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
    })
    .await;
    let mut c = connect(&srv).await;
    let (_, id) = create(&mut c).await;
    let (prompt, tools) = stored(&srv.state.store, &id).await;
    assert!(prompt.contains("You work for an organization"), "{prompt}");
    assert!(!prompt.contains("personal agent"));
    // Its server does not start reading pages with the tools off.
    assert_eq!(tools, ["memory"]);
}

#[tokio::test]
async fn a_cron_run_has_the_memory_block_and_skills_but_not_the_memory_tool() {
    let srv = start_bare(prepared(), vec![("job prompt", vec![text("done")])], |c| {
        c.cron.enabled = true
    })
    .await;
    let job = srv
        .state
        .store
        .create_job(NewCronJob {
            name: "j".into(),
            prompt: "job prompt".into(),
            schedule: "every 60m".into(),
            timezone: "Europe/Paris".into(),
            deliver: "local".into(),
            model: None,
            provider: None,
            base_url: None,
            next_run_at: Some(now() * 1000 - 1_000),
        })
        .await
        .unwrap();
    srv.state.cron.wake();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let sid = loop {
        let runs = srv.state.store.runs_for(&job.id, 5).await.unwrap();
        if let Some(s) = runs.first().and_then(|r| r.session_id.clone()) {
            break s;
        }
        assert!(tokio::time::Instant::now() < deadline, "no cron run");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let (prompt, tools) = stored(&srv.state.store, &sid).await;
    assert!(prompt.contains("<available_skills>") && prompt.contains("prefers tea"));
    assert_eq!(tools, ["web_fetch", "skills_list", "skill_view"]);
    assert!(prompt.starts_with(BASE) && !prompt.contains(STARTED));
}

#[tokio::test]
async fn a_child_has_neither_the_memory_block_nor_the_extension_tools() {
    let dir = prepared();
    let srv = start_in(
        dir,
        vec![
            ("child A", vec![text("A done")]),
            (
                "go",
                vec![
                    delegate(json!([{"goal": "child A"}])),
                    text("Dispatched."),
                    text("ok"),
                ],
            ),
        ],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, stored_id) = create(&mut c).await;
    let (_, parent_tools) = stored(&srv.state.store, &stored_id).await;
    assert!(parent_tools.contains(&"memory".to_owned()));
    assert!(parent_tools.contains(&"delegate_task".to_owned()));
    submit(&mut c, &rt).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let child = loop {
        if let Some(r) = srv.fake.requests_for("child A").first() {
            break r.clone();
        }
        assert!(tokio::time::Instant::now() < deadline, "no child request");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let sys = child["messages"][0]["content"].as_str().unwrap();
    assert!(
        !sys.contains("prefers tea") && !sys.contains("## Skills"),
        "{sys}"
    );
    // It is told where it runs, like its parent.
    assert!(
        sys.starts_with("You are a Neo sub-agent") && sys.contains("# Where you run"),
        "{sys}"
    );
    let names = request_tool_names(&child);
    for t in ["memory", "skills_list", "skill_view", "delegate_task"] {
        assert!(!names.contains(&t.to_owned()), "{t} in {names:?}");
    }
}

#[tokio::test]
async fn the_toggle_updates_what_the_tools_see_at_once() {
    use neo_extensions::skills::SkillSource;
    let srv = start_bare(prepared(), vec![], |_| {}).await;
    let ext = srv.state.sessions.extensions.clone().expect("extensions");
    assert!(ext.is_enabled("default", "demo"));
    assert!(ext.set_skill_enabled("demo", false, None).await.unwrap());
    // No waiting: the cache was updated by the write itself.
    assert!(!ext.is_enabled("default", "demo"));
    assert!(ext.enabled_catalog("default").skills().is_empty());
    assert!(ext.set_skill_enabled("demo", true, None).await.unwrap());
    assert!(ext.is_enabled("default", "demo"));
}

/// Building the state leaves no detached task behind (idle CPU stays at zero).
#[tokio::test]
async fn building_the_state_spawns_no_background_task() {
    let dir = prepared();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let cfg = Config::default_for(dir.path());
    let _state = AppState::build_with_tools(store, Arc::new(cfg), dir.path(), None);
    let m = tokio::runtime::Handle::current().metrics();
    assert_eq!(m.num_alive_tasks(), 0);
}
