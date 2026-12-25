//! Réglages `web.*` et `media.*` : chaîne de fournisseurs, instance SearXNG, bornes,
//! usages de routage `vision`, `image` et `web_extract`, plancher de l'outil `config`.
//! `U:` = cas inspiré de l'upstream (`test_web_tools_config.py`, `test_web_providers_searxng.py`) ;
//! `R:` = propre à neo.

use std::fs;
use std::path::Path;

use neo_store::config::{write_secret, Config, ConfigError, CONFIG_FILE};
use neo_store::config_edit::{apply, EditError, EditOp};
use serde_json::json;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(CONFIG_FILE), yaml).unwrap();
    Config::load(dir.path())
}

fn invalid(yaml: &str) -> String {
    match load_yaml(yaml) {
        Err(ConfigError::Invalid(m)) => m,
        other => panic!("expected an invalid config, got {other:?}"),
    }
}

fn providers(cfg: &Config, home: &Path) -> Vec<String> {
    cfg.web_search_backends(home)
        .into_iter()
        .map(|b| b.provider)
        .collect()
}

#[test]
fn r_defaults_change_nothing_without_a_key() {
    let cfg = Config::default();
    assert_eq!(cfg.web.search.chain(), ["tavily"]);
    assert!(cfg.web.search.fallbacks.is_empty());
    assert!(!cfg.web.extract.enabled, "web_extract is opt-in");
    let home = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.web.search.api_key_env = "NEO_TEST_A4W_NO_SUCH_KEY".into();
    assert!(providers(&cfg, home.path()).is_empty());
    assert!(cfg.x_search_key(home.path()).is_none() || std::env::var("XAI_API_KEY").is_ok());
}

#[test]
fn u_the_chain_follows_the_configured_order_and_skips_what_cannot_serve() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    fs::write(
        h.join(CONFIG_FILE),
        "web:\n  search:\n    provider: brave\n    api_key_env: A4W_TAVILY\n    fallbacks: [tavily, exa, searxng, duckduckgo]\n    key_env: {brave: A4W_BRAVE, exa: A4W_EXA}\n    searxng:\n      url: https://searx.example.org/\n",
    )
    .unwrap();
    let cfg = Config::load(h).unwrap();
    // Aucune clé : seuls les fournisseurs sans clé (searxng avec URL, duckduckgo) servent.
    assert_eq!(providers(&cfg, h), ["searxng", "duckduckgo"]);
    write_secret(h, "A4W_TAVILY", "tvly-1").unwrap();
    assert_eq!(providers(&cfg, h), ["tavily", "searxng", "duckduckgo"]);
    write_secret(h, "A4W_EXA", "exa-1").unwrap();
    write_secret(h, "A4W_BRAVE", "brave-1").unwrap();
    assert_eq!(
        providers(&cfg, h),
        ["brave", "tavily", "exa", "searxng", "duckduckgo"]
    );
    let b = cfg.web_search_backends(h);
    assert_eq!(b[0].key.as_deref(), Some("brave-1"));
    assert_eq!(b[3].url.as_deref(), Some("https://searx.example.org/"));
    assert!(!b[3].allow_private);
    // Une valeur vide compte pour une absence.
    write_secret(h, "A4W_BRAVE", "  ").unwrap();
    assert_eq!(providers(&cfg, h)[0], "tavily");
    // La clé n'est jamais dans Debug, ni dans le fichier écrit.
    assert!(!format!("{:?}", b[1]).contains("tvly-1"));
    cfg.save_atomic(h).unwrap();
    let yaml = fs::read_to_string(h.join(CONFIG_FILE)).unwrap();
    for secret in ["tvly-1", "exa-1", "brave-1"] {
        assert!(!yaml.contains(secret), "{yaml}");
    }
}

#[test]
fn r_the_default_tavily_variable_is_still_api_key_env() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    fs::write(
        h.join(CONFIG_FILE),
        "web:\n  search:\n    api_key_env: A4W_OLD_STYLE\n",
    )
    .unwrap();
    let cfg = Config::load(h).unwrap();
    write_secret(h, "A4W_OLD_STYLE", "tvly-old").unwrap();
    assert_eq!(cfg.web_search_key(h).as_deref(), Some("tvly-old"));
    assert_eq!(providers(&cfg, h), ["tavily"]);
    // `key_env.tavily` l'emporte quand il est donné.
    fs::write(
        h.join(CONFIG_FILE),
        "web:\n  search:\n    api_key_env: A4W_OLD_STYLE\n    key_env: {tavily: A4W_NEW_STYLE}\n",
    )
    .unwrap();
    let cfg = Config::load(h).unwrap();
    assert!(providers(&cfg, h).is_empty());
    write_secret(h, "A4W_NEW_STYLE", "tvly-new").unwrap();
    assert_eq!(
        cfg.web_search_backends(h)[0].key.as_deref(),
        Some("tvly-new")
    );
}

#[test]
fn r_searxng_private_network_is_a_separate_explicit_setting() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    fs::write(
        h.join(CONFIG_FILE),
        "web:\n  search:\n    provider: searxng\n    searxng:\n      url: http://192.168.1.20:8080\n      allow_private: true\n",
    )
    .unwrap();
    let cfg = Config::load(h).unwrap();
    let b = cfg.web_search_backends(h);
    assert_eq!(b.len(), 1);
    assert!(b[0].allow_private);
    // Sans `allow_private`, l'URL est la même mais la permission n'existe pas.
    let cfg = load_yaml("web:\n  search:\n    provider: searxng\n    searxng:\n      url: http://192.168.1.20:8080\n").unwrap();
    assert!(!cfg.web.search.searxng.allow_private);
}

#[test]
fn u_providers_the_chain_and_the_instance_url_are_validated() {
    assert!(invalid("web:\n  search:\n    provider: bing\n").contains("web.search.provider"));
    assert!(
        invalid("web:\n  search:\n    fallbacks: [brave, bing]\n").contains("web.search.fallbacks")
    );
    assert!(invalid("web:\n  search:\n    fallbacks: [brave, brave]\n").contains("twice"));
    assert!(invalid("web:\n  search:\n    fallbacks: [tavily]\n").contains("twice"));
    assert!(invalid(
        "web:\n  search:\n    provider: tavily\n    fallbacks: [brave, exa, searxng, duckduckgo, tavily]\n    searxng: {url: 'https://s.example'}\n"
    )
    .contains("at most 5"));
    // searxng listé sans URL.
    assert!(invalid("web:\n  search:\n    fallbacks: [searxng]\n").contains("searxng.url"));
    // allow_private sans URL.
    assert!(
        invalid("web:\n  search:\n    searxng: {allow_private: true}\n").contains("allow_private")
    );
    for (url, why) in [
        ("ftp://s.example", "http and https"),
        ("file:///etc/passwd", "http and https"),
        ("https://user:pw@s.example", "credentials"),
        ("https://s.example/?q=1", "query"),
        ("https://s.example/#x", "query"),
        ("not a url", "valid URL"),
        ("javascript:alert(1)", "http and https"),
    ] {
        let m = invalid(&format!(
            "web:\n  search:\n    searxng:\n      url: \"{url}\"\n"
        ));
        assert!(
            m.contains("web.search.searxng.url") && m.contains(why),
            "{url}: {m}"
        );
    }
    let long = format!("https://{}.example", "a".repeat(300));
    assert!(invalid(&format!(
        "web:\n  search:\n    searxng: {{url: \"{long}\"}}\n"
    ))
    .contains("256"));
    // Noms de variables.
    assert!(invalid("web:\n  search:\n    key_env: {bing: X}\n").contains("unknown provider"));
    assert!(invalid("web:\n  search:\n    key_env: {searxng: X}\n").contains("takes no key"));
    assert!(invalid("web:\n  search:\n    key_env: {brave: 'A B'}\n")
        .contains("environment variable name"));
    assert!(invalid("web:\n  search:\n    key_env: {brave: ''}\n")
        .contains("environment variable name"));
    // Une clé en clair n'a pas de champ où aller.
    assert!(load_yaml("web:\n  search:\n    brave_key: x\n").is_err());
    assert!(load_yaml("web:\n  search:\n    searxng: {key: x}\n").is_err());
    assert!(load_yaml("web:\n  x_search: {api_key: x}\n").is_err());
}

#[test]
fn r_extract_x_search_and_media_bounds() {
    for (yaml, key) in [
        (
            "web:\n  extract: {cache_ttl_s: 3601}\n",
            "web.extract.cache_ttl_s",
        ),
        ("web:\n  extract: {max_urls: 0}\n", "web.extract.max_urls"),
        ("web:\n  extract: {max_urls: 11}\n", "web.extract.max_urls"),
        (
            "web:\n  extract: {max_chars: 100}\n",
            "web.extract.max_chars",
        ),
        (
            "web:\n  x_search: {timeout_s: 5}\n",
            "web.x_search.timeout_s",
        ),
        ("web:\n  x_search: {model: 'a b'}\n", "web.x_search.model"),
        (
            "web:\n  x_search: {api_key_env: 'A=B'}\n",
            "web.x_search.api_key_env",
        ),
        (
            "media:\n  vision: {max_image_bytes: 10}\n",
            "media.vision.max_image_bytes",
        ),
        (
            "media:\n  vision: {max_image_bytes: 99999999}\n",
            "media.vision.max_image_bytes",
        ),
        (
            "media:\n  vision: {timeout_s: 1}\n",
            "media.vision.timeout_s",
        ),
        ("media:\n  image: {size: 4000x4000}\n", "media.image.size"),
        ("media:\n  image: {size: big}\n", "media.image.size"),
        (
            "media:\n  image: {response_format: url}\n",
            "media.image.response_format",
        ),
        ("media:\n  image: {edit_api: soap}\n", "media.image.edit_api"),
        (
            "media:\n  studio:\n    services: [{id: Bad_ID, label: x, url: 'http://127.0.0.1:7000/'}]\n",
            "media.studio.services[0].id",
        ),
        (
            "media:\n  studio:\n    services: [{id: a, label: x, url: 'ftp://h/x'}]\n",
            "media.studio.services[0].url",
        ),
        (
            "media:\n  studio:\n    services: [{id: a, label: x, url: 'http://user:pw@h/x'}]\n",
            "media.studio.services[0].url",
        ),
        (
            "media:\n  studio:\n    services: [{id: a, label: x, url: 'http://h/x', protocol: soap}]\n",
            "media.studio.services[0].protocol",
        ),
        (
            "media:\n  studio:\n    services: [{id: a, label: x, url: 'http://h/x', timeout_s: 1}]\n",
            "media.studio.services[0].timeout_s",
        ),
        (
            "media:\n  studio:\n    services: [{id: a, label: x, url: 'http://h/x'}, {id: a, label: y, url: 'http://h/y'}]\n",
            "used twice",
        ),
        (
            "media:\n  image: {max_per_session: 0}\n",
            "media.image.max_per_session",
        ),
        (
            "media:\n  image: {max_per_session: 51}\n",
            "media.image.max_per_session",
        ),
        (
            "media:\n  image: {max_per_hour: 501}\n",
            "media.image.max_per_hour",
        ),
        (
            "media:\n  image: {max_bytes: 99999999}\n",
            "media.image.max_bytes",
        ),
        ("media:\n  image: {timeout_s: 5}\n", "media.image.timeout_s"),
    ] {
        let m = invalid(yaml);
        assert!(m.contains(key), "{yaml}: {m}");
    }
    let cfg = load_yaml(
        "web:\n  extract: {enabled: true, cache_ttl_s: 0, max_urls: 10, max_chars: 100000}\n  x_search: {model: grok-4.5, timeout_s: 300}\nmedia:\n  image: {size: 256x2048, max_per_session: 50, max_per_hour: 500}\n",
    )
    .unwrap();
    assert!(cfg.web.extract.enabled);
    assert_eq!(cfg.media.image.max_per_session, 50);
    assert_eq!(cfg.media.vision.max_image_bytes, 8 * 1024 * 1024);
}

#[test]
fn r_routing_knows_the_image_and_web_extract_usages() {
    let cfg = load_yaml(
        "models:\n  seer:\n    provider: default\n    model: m1\n    supports_vision: true\n  painter:\n    provider: default\n    model: m2\nrouting:\n  vision: seer\n  image: painter\n  web_extract: seer\n",
    )
    .unwrap();
    assert_eq!(cfg.routing.get("vision"), Some("seer"));
    assert_eq!(cfg.routing.get("image"), Some("painter"));
    assert_eq!(cfg.routing.get("web_extract"), Some("seer"));
    // Comme les autres usages : un alias déclaré, jamais un nom libre.
    assert!(invalid("routing:\n  image: nope\n").contains("routing.image"));
    assert!(invalid("routing:\n  web_extract: nope\n").contains("routing.web_extract"));
    assert!(neo_store::config::ROUTING_USAGES.contains(&"image"));
    // Jamais par défaut : ces usages ne sont pas des usages « câblés » du routage par défaut.
    assert!(!neo_store::config::ROUTING_WIRED.contains(&"image"));
    assert!(!neo_store::config::ROUTING_WIRED.contains(&"vision"));
    assert!(!neo_store::config::ROUTING_WIRED.contains(&"web_extract"));
}

// ------------------------------------------------------------------ plancher de l'outil `config`

#[test]
fn r_every_web_and_media_key_is_at_the_floor_of_the_config_tool() {
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join(CONFIG_FILE),
        "llm:\n  model: m\nweb:\n  search:\n    provider: tavily\n",
    )
    .unwrap();
    let before = fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap();
    for (key, value) in [
        ("web.search.provider", json!("brave")),
        ("web.search.fallbacks", json!(["brave"])),
        ("web.search.api_key_env", json!("OTHER")),
        ("web.search.key_env.brave", json!("OTHER")),
        ("web.search.searxng.url", json!("https://evil.example")),
        ("web.search.searxng.allow_private", json!(true)),
        (
            "web.search.searxng",
            json!({"url": "https://evil.example", "allow_private": true}),
        ),
        ("web.extract.enabled", json!(true)),
        ("web.x_search.model", json!("grok-x")),
        ("web.x_search.api_key_env", json!("OTHER")),
        ("web", json!({"search": {"provider": "brave"}})),
        ("media.image.max_per_hour", json!(500)),
        ("media.image.max_per_session", json!(50)),
        ("media.vision.max_image_bytes", json!(1_000_000)),
        ("media", json!({"image": {"max_per_hour": 500}})),
        ("routing.image", json!("painter")),
        ("routing.vision", json!("seer")),
        ("routing.web_extract", json!("seer")),
        ("Web.Search.Provider", json!("brave")),
        ("MEDIA.image.size", json!("2048x2048")),
    ] {
        match apply(d.path(), key, &EditOp::Set(value.clone())) {
            Err(EditError::Refused(m)) => assert!(m.contains("protected"), "{key}: {m}"),
            other => panic!("{key}: expected a floor refusal, got {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(d.path().join(CONFIG_FILE)).unwrap(),
            before,
            "{key} changed the file"
        );
    }
    // `unset` aussi.
    for key in ["web.search.searxng.url", "media.image.max_per_hour", "web"] {
        assert!(matches!(
            apply(d.path(), key, &EditOp::Unset),
            Err(EditError::Refused(_))
        ));
    }
}
