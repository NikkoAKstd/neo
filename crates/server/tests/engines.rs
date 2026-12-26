//! Harnais externes (providers `engine-*`) : un faux CLI qui parle le `stream-json` de Claude Code.
#![cfg(unix)]

mod support;

use std::os::unix::fs::PermissionsExt;

use neo_core::SessionRepo;
use neo_store::config::{
    ModelEntry, ProviderEntry, PROVIDER_KIND_ENGINE_CLAUDE, PROVIDER_KIND_ENGINE_CODEX,
    PROVIDER_KIND_ENGINE_COPILOT, PROVIDER_KIND_ENGINE_OPENCODE,
};
use serde_json::{json, Value};
use support::*;

fn fake_cli(dir: &std::path::Path, body: &str) -> String {
    let p = dir.join("fake-claude");
    std::fs::write(&p, format!("#!/bin/sh\ncat >/dev/null\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

fn tune(cmd: String) -> impl FnOnce(&mut neo_store::config::Config) {
    tune_as(PROVIDER_KIND_ENGINE_CLAUDE, "sonnet", cmd)
}

fn tune_as(
    kind: &'static str,
    model: &'static str,
    cmd: String,
) -> impl FnOnce(&mut neo_store::config::Config) {
    move |c| {
        c.providers.insert(
            "cc".into(),
            ProviderEntry {
                kind: kind.into(),
                command: cmd,
                ..ProviderEntry::default()
            },
        );
        c.models.insert(
            "claude".into(),
            ModelEntry {
                provider: "cc".into(),
                model: model.into(),
                ..ModelEntry::default()
            },
        );
        c.default_model = Some("claude".into());
    }
}

const OK: &str = r#"cat <<'EOF2'
{"type":"system","subtype":"init","session_id":"thr-1"}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hel"}}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"lo"}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"file.txt"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"Hello","usage":{"input_tokens":12,"output_tokens":3}}
EOF2"#;

#[tokio::test]
async fn an_engine_model_runs_the_external_cli_and_persists_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = fake_cli(dir.path(), OK);
    let srv = start_in(dir, vec![("go", vec![text("native")])], tune(cmd)).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let all = serde_json::to_string(&frames).unwrap();
    assert!(all.contains("Hel") && all.contains("file.txt"), "{all}");
    assert!(!all.contains("native"), "{all}");
    let rows = srv.state.store.history(&stored).await.unwrap();
    let last = rows.last().unwrap();
    assert_eq!(last.role, "assistant");
    assert!(last.content.contains("Hello"));
    assert!(rows.iter().any(|r| r.role == "tool"), "{rows:?}");
    let thread = std::fs::read_to_string(
        srv._dir
            .path()
            .join("engine-threads")
            .join(format!("{stored}.cc")),
    )
    .unwrap();
    assert_eq!(thread.trim(), "thr-1");
    let _: Value = json!(null);
}

#[tokio::test]
async fn the_tools_of_an_external_cli_show_in_the_trace() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = fake_cli(dir.path(), OK);
    let srv = start_in(dir, vec![("go", vec![text("native")])], tune(cmd)).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let id = neo_store::SessionId(stored);
    for _ in 0..200 {
        let traces = srv.state.store.trace_list(&id, 10).await.unwrap();
        if let Some(t) = traces.first().filter(|t| t.status.is_some()) {
            let spans = srv.state.store.trace_get(&id, &t.trace_id).await.unwrap();
            if spans.iter().any(|s| s.name == "tool Bash") {
                return;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    panic!("no span of the tool");
}

#[tokio::test]
async fn a_failing_engine_reports_an_error_without_leaking_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = fake_cli(dir.path(), "echo SECRET-STDERR >&2\nexit 3");
    let srv = start_in(dir, vec![("go", vec![text("native")])], tune(cmd)).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    let all = serde_json::to_string(&frames).unwrap();
    assert!(!all.contains("SECRET-STDERR"), "{all}");
    assert!(all.contains("error"), "{all}");
}

#[tokio::test]
async fn an_engine_model_offers_the_efforts_its_cli_publishes_and_receives_the_chosen_one() {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("args");
    let models = r#"{"type":"control_response","response":{"subtype":"success","request_id":"levels","response":{"models":[{"value":"sonnet","resolvedModel":"claude-s","supportsEffort":true,"supportedEffortLevels":["low","medium","high","xhigh","max"]}]}}}"#;
    let cmd = fake_cli(
        dir.path(),
        &format!(
            "case \"$*\" in *--input-format*) echo '{models}'; exit 0;; esac\necho \"$*\" >> '{}'\n{OK}",
            seen.display()
        ),
    );
    let srv = start_in(dir, vec![("go", vec![text("native")])], tune(cmd)).await;
    let scale = srv.state.models.effort_scale("claude").await;
    assert_eq!(
        scale.levels.unwrap(),
        ["low", "medium", "high", "xhigh", "max"]
    );
    // Sans choix, le harnais garde son propre niveau : l'écran n'en annonce aucun.
    assert_eq!(scale.auto, None);

    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    submit(&mut c, &rt).await;
    let set = json!({"key": "reasoning_effort", "value": "max", "session_id": rt});
    let r = call(&mut c, 90, "config.set", set).await;
    assert_eq!(r["result"]["value"], "max", "{r}");
    submit(&mut c, &rt).await;
    let lines = std::fs::read_to_string(&seen).unwrap();
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(!lines[0].contains("--effort"), "{lines:?}");
    assert!(lines[1].contains("--effort max"), "{lines:?}");
}

#[tokio::test]
async fn an_engine_cli_silent_about_effort_never_receives_the_option() {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("args");
    let cmd = fake_cli(
        dir.path(),
        &format!("echo \"$*\" >> '{}'\n{OK}", seen.display()),
    );
    let srv = start_in(dir, vec![("go", vec![text("native")])], tune(cmd)).await;
    assert_eq!(srv.state.models.effort_scale("claude").await.levels, None);
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let set = json!({"key": "reasoning_effort", "value": "high", "session_id": rt});
    call(&mut c, 90, "config.set", set).await;
    submit(&mut c, &rt).await;
    let lines = std::fs::read_to_string(&seen).unwrap();
    assert!(!lines.contains("--effort"), "{lines}");
}

/// Le niveau `max` choisi dans une conversation : ce que l'écran propose, puis la ligne de commande du tour.
async fn chosen_max(
    kind: &'static str,
    model: &'static str,
    catalog: &str,
) -> (Option<Vec<String>>, String) {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("args");
    let cmd = fake_cli(
        dir.path(),
        &format!(
            "case \"$1\" in debug|models) cat <<'EOF3'\n{catalog}\nEOF3\nexit 0;; esac\necho \"$*\" >> '{}'\necho '{{}}'",
            seen.display()
        ),
    );
    let tuned = tune_as(kind, model, cmd);
    let srv = start_in(dir, vec![("go", vec![text("native")])], tuned).await;
    let scale = srv.state.models.effort_scale("claude").await;
    assert_eq!(scale.auto, None);
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let set = json!({"key": "reasoning_effort", "value": "max", "session_id": rt});
    call(&mut c, 90, "config.set", set).await;
    submit(&mut c, &rt).await;
    (scale.levels, std::fs::read_to_string(&seen).unwrap())
}

fn names(levels: &[&str]) -> Option<Vec<String>> {
    Some(levels.iter().map(|l| (*l).to_owned()).collect())
}

#[tokio::test]
async fn codex_offers_the_levels_of_its_catalog() {
    let catalog = r#"{"models":[{"slug":"gpt-x","supported_reasoning_levels":[{"effort":"low"},{"effort":"high"},{"effort":"xhigh"},{"effort":"ultra"}]}]}"#;
    let (levels, args) = chosen_max(PROVIDER_KIND_ENGINE_CODEX, "gpt-x", catalog).await;
    assert_eq!(levels, names(&["low", "high", "xhigh"]));
    assert!(args.contains("-c model_reasoning_effort=xhigh"), "{args}");
}

#[tokio::test]
async fn codex_without_a_catalog_falls_back_on_the_built_in_table() {
    let (levels, args) = chosen_max(PROVIDER_KIND_ENGINE_CODEX, "gpt-5.3-codex", "?").await;
    assert_eq!(levels, names(&["none", "low", "medium", "high", "xhigh"]));
    assert!(args.contains("model_reasoning_effort=xhigh"), "{args}");
}

#[tokio::test]
async fn opencode_offers_the_variants_of_its_model() {
    let catalog = "openai/x\n{\n  \"id\": \"x\",\n  \"providerID\": \"openai\",\n  \"variants\": {\n    \"low\": {},\n    \"max\": {}\n  }\n}";
    let (levels, args) = chosen_max(PROVIDER_KIND_ENGINE_OPENCODE, "openai/x", catalog).await;
    assert_eq!(levels, names(&["low", "max"]));
    assert!(args.contains("--variant max"), "{args}");
}

#[tokio::test]
async fn copilot_offers_the_levels_of_the_built_in_table() {
    let (levels, args) = chosen_max(PROVIDER_KIND_ENGINE_COPILOT, "claude-opus-5.5", "").await;
    assert_eq!(levels, names(&["low", "medium", "high", "xhigh", "max"]));
    assert!(args.contains("--reasoning-effort max"), "{args}");
}
