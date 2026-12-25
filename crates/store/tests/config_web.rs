//! The `web.*` configuration section: provider, key read from the secrets.

use neo_store::config::{write_secret, Config, ConfigError};
use std::fs;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

#[test]
fn web_defaults_to_tavily_read_from_the_secrets() {
    let cfg = Config::default();
    assert_eq!(cfg.web.search.provider, "tavily");
    assert_eq!(cfg.web.search.api_key_env, "TAVILY_API_KEY");
}

#[test]
fn web_section_parses_and_roundtrips() {
    let cfg =
        load_yaml("web:\n  search:\n    provider: tavily\n    api_key_env: MY_TAVILY\n").unwrap();
    assert_eq!(cfg.web.search.api_key_env, "MY_TAVILY");
    let dir = tempfile::tempdir().unwrap();
    cfg.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
}

#[test]
fn unknown_provider_or_key_is_refused() {
    assert!(matches!(
        load_yaml("web:\n  search:\n    provider: bing\n"),
        Err(ConfigError::Invalid(m)) if m.contains("web.search.provider")
    ));
    assert!(matches!(
        load_yaml("web:\n  search:\n    api_key_env: \"\"\n"),
        Err(ConfigError::Invalid(_))
    ));
    // The key itself never goes in the file.
    assert!(load_yaml("web:\n  search:\n    api_key: tvly-x\n").is_err());
    assert!(load_yaml("web:\n  other: 1\n").is_err());
}

#[test]
fn key_comes_from_the_env_file_and_never_lands_in_config_yaml() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let mut cfg = Config::default_for(home);
    cfg.web.search.api_key_env = "NEO_TEST_TAVILY_SURELY_UNSET".into();
    assert_eq!(cfg.web_search_key(home), None);
    write_secret(home, "NEO_TEST_TAVILY_SURELY_UNSET", "tvly-secret-abcdef").unwrap();
    assert_eq!(
        cfg.web_search_key(home).as_deref(),
        Some("tvly-secret-abcdef")
    );
    // An empty value counts as no key.
    write_secret(home, "NEO_TEST_TAVILY_SURELY_UNSET", "").unwrap();
    assert_eq!(cfg.web_search_key(home), None);
    write_secret(home, "NEO_TEST_TAVILY_SURELY_UNSET", "tvly-secret-abcdef").unwrap();
    cfg.save_atomic(home).unwrap();
    let yaml = fs::read_to_string(home.join("config.yaml")).unwrap();
    assert!(!yaml.contains("tvly-"), "{yaml}");
}
