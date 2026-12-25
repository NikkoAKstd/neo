//! Réglages : `cron.agent.*` (outil `cronjob_manage`) et `tools.lazy` (chargement paresseux).
//! Les deux sont des règles de sécurité : au plancher de l'outil `config`.

use std::fs;
use std::path::Path;

use neo_store::config::{Config, ConfigError, CONFIG_FILE, MAX_LAZY_TOOLS};
use neo_store::config_edit::{apply, EditError, EditOp};
use serde_json::json;

fn load(yaml: &str) -> Result<Config, ConfigError> {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(CONFIG_FILE), yaml).unwrap();
    Config::load(d.path())
}

fn invalid(yaml: &str) -> String {
    match load(yaml) {
        Err(ConfigError::Invalid(m)) => m,
        other => panic!("expected an invalid config, got {other:?}"),
    }
}

#[test]
fn defaults_keep_the_current_behaviour_and_bound_the_agent() {
    let c = Config::default();
    assert_eq!(c.tools.lazy, neo_store::config::DEFAULT_LAZY_TOOLS);
    // An empty list is a choice: everything is sent.
    assert!(load("tools:\n  lazy: []\n").unwrap().tools.lazy.is_empty());
    assert!(c.cron.agent.enabled);
    assert_eq!(
        (
            c.cron.agent.max_jobs,
            c.cron.agent.max_prompt_chars,
            c.cron.agent.min_interval_minutes
        ),
        (20, 4000, 15)
    );
}

#[test]
fn cron_agent_ranges_are_validated() {
    for (k, v, msg) in [
        ("max_jobs", "0", "max_jobs"),
        ("max_jobs", "201", "max_jobs"),
        ("max_prompt_chars", "199", "max_prompt_chars"),
        ("max_prompt_chars", "20001", "max_prompt_chars"),
        ("min_interval_minutes", "0", "min_interval_minutes"),
        ("min_interval_minutes", "1441", "min_interval_minutes"),
        ("script_timeout_s", "4", "script_timeout_s"),
        ("script_timeout_s", "301", "script_timeout_s"),
        ("script_max_output", "1023", "script_max_output"),
        ("script_max_output", "65537", "script_max_output"),
    ] {
        let m = invalid(&format!("cron:\n  agent:\n    {k}: {v}\n"));
        assert!(m.contains(msg), "{k}={v}: {m}");
    }
    let c = load("cron:\n  agent:\n    max_jobs: 200\n    max_prompt_chars: 200\n    min_interval_minutes: 1\n    enabled: false\n").unwrap();
    assert!(!c.cron.agent.enabled);
    // An unknown key is refused like everywhere in the config.
    assert!(load("cron:\n  agent:\n    max_job: 3\n").is_err());
}

#[test]
fn lazy_tools_are_validated() {
    assert_eq!(
        load("tools:\n  lazy: [web_fetch, search_files]\n")
            .unwrap()
            .tools
            .lazy,
        ["web_fetch", "search_files"]
    );
    for (yaml, msg) in [
        ("tools:\n  lazy: [tool_search]\n", "never be lazy"),
        ("tools:\n  lazy: [tool_call]\n", "never be lazy"),
        ("tools:\n  lazy: [clarify]\n", "never be lazy"),
        ("tools:\n  lazy: [web_fetch, web_fetch]\n", "twice"),
        ("tools:\n  lazy: [\"\"]\n", "lowercase"),
        ("tools:\n  lazy: [Web_Fetch]\n", "lowercase"),
        ("tools:\n  lazy: [\"a b\"]\n", "lowercase"),
        ("tools:\n  lazy: [\"../x\"]\n", "lowercase"),
    ] {
        let m = invalid(yaml);
        assert!(m.contains(msg), "{yaml}: {m}");
    }
    let many: Vec<String> = (0..=MAX_LAZY_TOOLS).map(|i| format!("t{i}")).collect();
    let m = invalid(&format!("tools:\n  lazy: [{}]\n", many.join(", ")));
    assert!(m.contains("at most"), "{m}");
}

fn refused(home: &Path, key: &str, v: serde_json::Value) {
    match apply(home, key, &EditOp::Set(v)) {
        Err(EditError::Refused(m)) => assert!(m.contains("protected"), "{key}: {m}"),
        other => panic!("{key}: expected a floor refusal, got {other:?}"),
    }
}

#[test]
fn the_config_tool_cannot_touch_cron_agent_nor_tools_lazy() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(CONFIG_FILE), "cron:\n  retention_days: 30\n").unwrap();
    refused(d.path(), "cron.agent.max_jobs", json!(200));
    refused(d.path(), "cron.agent.enabled", json!(false));
    refused(d.path(), "cron.agent.min_interval_minutes", json!(1));
    refused(d.path(), "cron.agent", json!({"max_jobs": 200}));
    refused(d.path(), "Cron.Agent.Max_Prompt_Chars", json!(20000));
    refused(d.path(), "tools.lazy", json!(["web_fetch"]));
    // The whole-section write is caught by the diff of the config, not only by the path.
    refused(d.path(), "cron", json!({"agent": {"max_jobs": 200}}));
    // The neighbouring keys stay editable.
    apply(d.path(), "cron.retention_days", &EditOp::Set(json!(7))).unwrap();
    // ... and the file never got a protected value.
    let text = fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap();
    assert!(!text.contains("max_jobs"), "{text}");
}
