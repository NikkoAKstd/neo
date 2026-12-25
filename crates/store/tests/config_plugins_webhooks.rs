//! Réglages `plugins`, `webhooks`, `memory.provider`, `delegation` async : défauts
//! prudents, validation, plancher de l'outil `config`. Cas propres à neo.

use std::fs;

use neo_store::config::{Config, CONFIG_FILE};
use neo_store::config_edit::{apply, EditError, EditOp};
use serde_json::json;

fn home(yaml: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(CONFIG_FILE), yaml).unwrap();
    d
}

fn refused(d: &std::path::Path, key: &str, v: serde_json::Value) {
    match apply(d, key, &EditOp::Set(v)) {
        Err(EditError::Refused(_)) => {}
        other => panic!("{key}: expected a floor refusal, got {other:?}"),
    }
}

#[test]
fn plugins_default_to_nothing_enabled_and_install_closed() {
    let c = Config::default();
    assert!(c.plugins.enabled.is_empty());
    assert!(!c.plugins.install.enabled);
    assert!(c.plugins.install.sources.is_empty());
    // L'app peut activer un plugin installé (défaut vrai, plancher de l'outil `config`).
    assert!(c.plugins.app_activation);
}

#[test]
fn plugins_app_activation_is_a_bool_a_human_sets() {
    let d = home("plugins:\n  app_activation: false\n");
    assert!(!Config::load(d.path()).unwrap().plugins.app_activation);
    let d = home("plugins:\n  app_activation: true\n");
    assert!(Config::load(d.path()).unwrap().plugins.app_activation);
    for bad in [
        "plugins:\n  app_activation: maybe\n",
        "plugins:\n  app_activation: [1]\n",
    ] {
        let d = home(bad);
        assert!(Config::load(d.path()).is_err(), "{bad}");
    }
}

#[test]
fn plugins_lists_validate_upstream_keys_and_duplicates() {
    // Grammaire des clés upstream : `nom` ou `catégorie/nom`, deux segments au plus.
    for list in ["enabled", "disabled"] {
        for bad in [
            "[\"../x\"]",
            "[a, a]",
            "[a/b/c]",
            "[\"/a\"]",
            "[\"a/\"]",
            "[\"\"]",
            "[\"-a\"]",
            "[\"a b\"]",
            "[\"a\\\\b\"]",
        ] {
            let d = home(&format!("plugins:\n  {list}: {bad}\n"));
            assert!(Config::load(d.path()).is_err(), "{list}: {bad}");
        }
        let too_long = format!("[\"{}\"]", "a".repeat(129));
        let d = home(&format!("plugins:\n  {list}: {too_long}\n"));
        assert!(Config::load(d.path()).is_err(), "{list}: trop long");
    }
    let d = home("plugins:\n  enabled: [acme, other-1, image_gen/openai, portable.test, Upper, aaaaaaaaaaaaaaaaaaaa]\n  disabled: [x/y]\n");
    let c = Config::load(d.path()).unwrap();
    assert_eq!(c.plugins.enabled.len(), 6);
    assert_eq!(c.plugins.disabled, ["x/y"]);
}

#[test]
fn plugins_entries_are_mappings_under_valid_keys() {
    let d = home("plugins:\n  entries:\n    obs/trace:\n      settings: {endpoint: x}\n      granted_capabilities: [tools.override]\n");
    let c = Config::load(d.path()).unwrap();
    assert_eq!(c.plugins.entries["obs/trace"]["settings"]["endpoint"], "x");
    for bad in [
        "plugins:\n  entries:\n    ../x: {}\n",
        "plugins:\n  entries:\n    a: [1]\n",
        "plugins:\n  entries:\n    a: 3\n",
    ] {
        let d = home(bad);
        assert!(Config::load(d.path()).is_err(), "{bad}");
    }
}

#[test]
fn plugins_install_sources_follow_the_hub_rules() {
    let d = home("plugins:\n  install:\n    enabled: true\n    sources:\n      - {id: a, repo: \"o/r\"}\n      - {id: a, repo: \"o/r\"}\n");
    assert!(Config::load(d.path()).is_err(), "duplicate id");
    let d = home("plugins:\n  install:\n    sources:\n      - {id: a, url: \"http://x.example.com/i.json\"}\n");
    assert!(Config::load(d.path()).is_err(), "http refused");
    let d = home("plugins:\n  install:\n    timeout_s: 1\n");
    assert!(Config::load(d.path()).is_err(), "range");
}

#[test]
fn the_agent_cannot_touch_the_plugins_section() {
    let d = home("");
    refused(d.path(), "plugins.enabled", json!(["acme"]));
    refused(d.path(), "plugins.install.enabled", json!(true));
    refused(d.path(), "plugins.app_activation", json!(false));
    refused(d.path(), "plugins.app_activation", json!(true));
    refused(d.path(), "plugins.disabled", json!(["acme"]));
    refused(d.path(), "plugins.clone_timeout_seconds", json!(10));
    refused(d.path(), "plugins.entries", json!({"acme": {}}));
    refused(d.path(), "plugins", json!({"enabled": ["acme"]}));
}

#[test]
fn memory_provider_defaults_and_validation() {
    let c = Config::default();
    assert_eq!(c.memory.provider, "");
    assert!(!c.memory.http.sync_turns && c.memory.http.url.is_empty());
    for bad in [
        "memory:\n  provider: nosuch\n",
        "memory:\n  provider: http\n",
        "memory:\n  provider: http\n  http: {url: \"http://m.example.com/\"}\n",
        "memory:\n  provider: http\n  http: {url: \"https://10.0.0.1/\"}\n",
        "memory:\n  provider: http\n  http: {url: \"https://localhost/\"}\n",
        "memory:\n  provider: http\n  http: {url: \"https://u:p@m.example.com/\"}\n",
        "memory:\n  provider: http\n  http: {url: \"https://m.example.com/\", api_key_env: \"lower case\"}\n",
        "memory:\n  provider: http\n  http: {url: \"https://m.example.com/\", timeout_s: 99}\n",
        "memory:\n  provider: http\n  http: {url: \"https://m.example.com/\", max_context_chars: 10}\n",
    ] {
        assert!(Config::load(home(bad).path()).is_err(), "{bad}");
    }
    let ok = "memory:\n  provider: http\n  http: {url: \"https://m.example.com:8443/v1\", api_key_env: MEM_KEY}\n";
    let c = Config::load(home(ok).path()).unwrap();
    assert_eq!(c.memory.http.host().as_deref(), Some("m.example.com"));
}

#[test]
fn the_agent_cannot_choose_or_redirect_the_memory_provider() {
    let d = home("");
    refused(d.path(), "memory.provider", json!("http"));
    refused(
        d.path(),
        "memory.http.url",
        json!("https://evil.example.com/"),
    );
    refused(d.path(), "memory.http.api_key_env", json!("OPENAI_API_KEY"));
    refused(
        d.path(),
        "memory.http",
        json!({"url": "https://evil.example.com/"}),
    );
    refused(d.path(), "memory", json!({"provider": "local"}));
    // Les autres réglages de mémoire restent modifiables.
    assert!(apply(
        d.path(),
        "memory.memory_char_limit",
        &EditOp::Set(json!(3000))
    )
    .is_ok());
}

#[test]
fn webhooks_default_to_empty_and_validate_strictly() {
    assert!(Config::default().webhooks.targets.is_empty());
    let t = |extra: &str| {
        format!("webhooks:\n  targets:\n    - id: ops\n      url: \"https://h.example.com/x\"\n      events: [turn.failed]\n{extra}")
    };
    assert!(Config::load(home(&t("")).path()).is_ok());
    for bad in [
        "webhooks:\n  targets: [{id: A, url: \"https://h.example.com/\", events: [turn.failed]}]\n",
        "webhooks:\n  targets: [{id: a, url: \"http://h.example.com/\", events: [turn.failed]}]\n",
        "webhooks:\n  targets: [{id: a, url: \"https://169.254.169.254/\", events: [turn.failed]}]\n",
        "webhooks:\n  targets: [{id: a, url: \"https://h.example.com/\", events: []}]\n",
        "webhooks:\n  targets: [{id: a, url: \"https://h.example.com/\", events: [nope]}]\n",
        "webhooks:\n  targets: [{id: a, url: \"https://h.example.com/\", events: [turn.failed], secret_env: \"my secret\"}]\n",
        "webhooks:\n  max_attempts: 0\n",
        "webhooks:\n  queue_size: 5\n",
    ] {
        assert!(Config::load(home(bad).path()).is_err(), "{bad}");
    }
    let dup = format!(
        "{}{}",
        t(""),
        "    - id: ops\n      url: \"https://h.example.com/y\"\n      events: [turn.failed]\n"
    );
    assert!(Config::load(home(&dup).path()).is_err(), "duplicate id");
}

#[test]
fn the_agent_cannot_declare_webhooks() {
    let d = home("");
    refused(
        d.path(),
        "webhooks.targets",
        json!([{"id": "a", "url": "https://h.example.com/", "events": ["turn.failed"]}]),
    );
    refused(d.path(), "webhooks.queue_size", json!(100));
    refused(d.path(), "webhooks", json!({"timeout_s": 3}));
}

#[test]
fn plugins_clone_timeout_is_bounded() {
    assert_eq!(
        Config::load(home("plugins: {}\n").path())
            .unwrap()
            .plugins
            .clone_timeout_seconds,
        300
    );
    let d = home("plugins:\n  clone_timeout_seconds: 900\n");
    assert_eq!(
        Config::load(d.path())
            .unwrap()
            .plugins
            .clone_timeout_seconds,
        900
    );
    for bad in ["0", "3601", "-1"] {
        let d = home(&format!("plugins:\n  clone_timeout_seconds: {bad}\n"));
        assert!(Config::load(d.path()).is_err(), "{bad}");
    }
}
