//! Le provider par défaut : `default_provider` et la conversion de l'ancienne forme (`llm:`).

use neo_store::config::{Config, CONFIG_FILE};
use neo_store::default_provider::migrate;

fn home_with(yaml: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(CONFIG_FILE), yaml).unwrap();
    d
}

const OLD: &str = "
llm:
  base_url: https://openrouter.ai/api/v1
  model: openai/gpt-4o-mini
  api_key_env: OPEN_ROUTER_KEY
providers:
  openai:
    kind: openai-compatible
    base_url: https://api.openai.com/v1
    api_key_env: OPENAI_API_KEY
models:
  fast:
    provider: default
    model: openai/gpt-4o-mini
  smart:
    provider: openai
    model: gpt-4o
routing:
  title: default
";

#[test]
fn the_old_form_becomes_a_named_default_provider() {
    let home = home_with(OLD);
    let name = migrate(home.path()).unwrap();
    assert_eq!(name.as_deref(), Some("openrouter"));
    let cfg = Config::load(home.path()).unwrap();
    assert_eq!(cfg.default_provider.as_deref(), Some("openrouter"));
    assert_eq!(
        cfg.providers["openrouter"].base_url,
        "https://openrouter.ai/api/v1"
    );
    assert_eq!(cfg.providers["openrouter"].api_key_env, "OPEN_ROUTER_KEY");
    // `fast` already named the model: it is the new default model, now on the named provider.
    assert_eq!(cfg.models["fast"].provider, "openrouter");
    assert_eq!(cfg.default_model.as_deref(), Some("fast"));
    assert_eq!(
        cfg.models.len(),
        2,
        "no model is invented when one already matches"
    );
    // The old names still resolve (routing.title is "default").
    let models = cfg.effective_models();
    assert_eq!(models["default"].provider, "openrouter");
    assert_eq!(models["default"].model, "openai/gpt-4o-mini");
    assert_eq!(
        cfg.effective_providers()["default"].base_url,
        "https://openrouter.ai/api/v1"
    );
    assert_eq!(cfg.routing.title.as_deref(), Some("default"));
    // The historical `llm` reflects the default provider and model, for the code that still reads it.
    assert_eq!(cfg.llm.base_url, "https://openrouter.ai/api/v1");
    assert_eq!(cfg.llm.api_key_env, "OPEN_ROUTER_KEY");
    assert_eq!(cfg.llm.model, "openai/gpt-4o-mini");
    let r = cfg.resolve_model(None).unwrap();
    assert_eq!(
        (r.name.as_str(), r.provider.as_str()),
        ("fast", "openrouter")
    );
    // The file no longer has the section, and the previous version is kept.
    let text = std::fs::read_to_string(home.path().join(CONFIG_FILE)).unwrap();
    assert!(!text.contains("llm:"), "{text}");
    assert!(home.path().join("config.yaml.bak").exists());
    // Done once: a second call changes nothing.
    assert_eq!(migrate(home.path()).unwrap(), None);
}

#[test]
fn a_declared_provider_with_the_same_address_and_key_is_reused() {
    let home = home_with(
        "
llm:
  base_url: https://api.openai.com/v1/
  model: gpt-4o
  api_key_env: OPENAI_API_KEY
providers:
  mine:
    kind: openai-compatible
    base_url: https://api.openai.com/v1
    api_key_env: OPENAI_API_KEY
",
    );
    assert_eq!(migrate(home.path()).unwrap().as_deref(), Some("mine"));
    let cfg = Config::load(home.path()).unwrap();
    assert_eq!(
        cfg.providers.len(),
        1,
        "the equivalent provider is not duplicated"
    );
    // The model was only the implicit one: it gets an alias on the provider.
    assert_eq!(cfg.default_model.as_deref(), Some("gpt-4o"));
    assert_eq!(cfg.models["gpt-4o"].provider, "mine");
}

#[test]
fn a_file_without_the_old_form_is_left_alone() {
    let home = home_with("default_model: null\n");
    assert_eq!(migrate(home.path()).unwrap(), None);
    let none = tempfile::tempdir().unwrap();
    assert_eq!(migrate(none.path()).unwrap(), None);
    assert!(
        !none.path().join(CONFIG_FILE).exists(),
        "nothing is created"
    );
}

#[test]
fn default_provider_must_be_declared() {
    let home = home_with("default_provider: nowhere\n");
    let e = Config::load(home.path()).unwrap_err().to_string();
    assert!(e.contains("default_provider"), "{e}");
    let home = home_with("default_provider: default\n");
    assert!(Config::load(home.path()).is_err());
}

#[test]
fn saving_does_not_write_the_derived_llm_section() {
    let home = home_with(OLD);
    migrate(home.path()).unwrap();
    let cfg = Config::load(home.path()).unwrap();
    cfg.save_atomic(home.path()).unwrap();
    let text = std::fs::read_to_string(home.path().join(CONFIG_FILE)).unwrap();
    assert!(!text.contains("llm:"), "{text}");
    assert!(text.contains("default_provider: openrouter"), "{text}");
    assert_eq!(Config::load(home.path()).unwrap(), cfg);
}
