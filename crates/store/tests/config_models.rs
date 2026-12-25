//! Plusieurs modèles et providers : déclaration, validation, sélection, compatibilité.

use neo_store::config::{Config, ConfigError, ResolvedModel, LEGACY_NAME};
use std::fs;

fn load(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

fn invalid(yaml: &str, needle: &str) {
    match load(yaml) {
        Err(ConfigError::Invalid(m)) => assert!(m.contains(needle), "{yaml}: {m}"),
        other => panic!("{yaml}: {other:?}"),
    }
}

const MULTI: &str = r#"
llm:
  base_url: https://openrouter.ai/api/v1
  model: openai/gpt-4o-mini
  api_key_env: OPEN_ROUTER_KEY
providers:
  local:
    base_url: http://127.0.0.1:11434/v1
  groq:
    base_url: https://api.groq.com/openai/v1
    api_key_env: GROQ_KEY
models:
  fast:
    provider: groq
    model: llama-3.3-70b
  offline:
    provider: local
    model: qwen2.5
  smart:
    provider: default
    model: anthropic/claude-sonnet
default_model: fast
"#;

// --- compatibilité avec la configuration existante ----------------------

#[test]
fn legacy_config_is_unchanged() {
    let c = load("llm:\n  model: m1\n  base_url: https://x.test/v1\n  api_key_env: K\n").unwrap();
    assert!(c.providers.is_empty() && c.models.is_empty() && c.default_model.is_none());
    // les nouvelles sessions gardent l'identifiant brut, comme avant
    assert_eq!(
        c.resolve_model(None).unwrap(),
        ResolvedModel {
            name: "m1".into(),
            provider: LEGACY_NAME.into(),
            model_id: "m1".into()
        }
    );
    let p = &c.effective_providers()[LEGACY_NAME];
    assert_eq!(
        (p.base_url.as_str(), p.api_key_env.as_str()),
        ("https://x.test/v1", "K")
    );
}

#[test]
fn defaults_are_the_historical_ones() {
    let c = Config::default();
    assert_eq!(c.resolve_model(None).unwrap().name, "openai/gpt-4o-mini");
    assert_eq!(
        c.effective_providers()[LEGACY_NAME].base_url,
        "https://openrouter.ai/api/v1"
    );
}

#[test]
fn empty_file_loads() {
    assert!(load("").is_ok());
}

// --- déclaration -------------------------------------------------------

#[test]
fn several_providers_and_models_load() {
    let c = load(MULTI).unwrap();
    assert_eq!(c.providers.len(), 2);
    let providers = c.effective_providers();
    assert_eq!(
        providers.keys().map(String::as_str).collect::<Vec<_>>(),
        ["default", "groq", "local"]
    );
    let models = c.effective_models();
    assert_eq!(
        models.keys().map(String::as_str).collect::<Vec<_>>(),
        ["default", "fast", "offline", "smart"]
    );
    assert_eq!(providers["local"].api_key_env, "");
    assert_eq!(providers["local"].kind, "openai-compatible");
}

#[test]
fn user_can_override_the_default_provider_and_model() {
    let c = load(
        "providers:\n  default:\n    base_url: https://p.test/v1\nmodels:\n  default:\n    provider: default\n    model: other\n",
    )
    .unwrap();
    assert_eq!(
        c.effective_providers()["default"].base_url,
        "https://p.test/v1"
    );
    assert_eq!(c.effective_models()["default"].model, "other");
}

#[test]
fn config_roundtrips_through_save() {
    let dir = tempfile::tempdir().unwrap();
    let c = load(MULTI).unwrap();
    c.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), c);
}

// --- sélection ----------------------------------------------------------

#[test]
fn default_model_applies_when_nothing_is_requested() {
    let c = load(MULTI).unwrap();
    assert_eq!(
        c.resolve_model(None).unwrap(),
        ResolvedModel {
            name: "fast".into(),
            provider: "groq".into(),
            model_id: "llama-3.3-70b".into()
        }
    );
}

#[test]
fn requested_model_wins_over_the_default() {
    let c = load(MULTI).unwrap();
    let r = c.resolve_model(Some("offline")).unwrap();
    assert_eq!(
        (r.provider.as_str(), r.model_id.as_str()),
        ("local", "qwen2.5")
    );
}

#[test]
fn unknown_requested_model_is_an_error() {
    let c = load(MULTI).unwrap();
    assert!(matches!(
        c.resolve_model(Some("nope")),
        Err(ConfigError::Invalid(m)) if m.contains("nope")
    ));
}

#[test]
fn a_profile_config_can_pick_its_own_default() {
    // Un profil porte une config de même schéma (docs/fr/contributing/contract/bot-profiles.md) :
    // son `default_model` remplace celui de la racine.
    let root = load(MULTI).unwrap();
    let profile =
        load(&format!("{MULTI}\n").replace("default_model: fast", "default_model: offline"))
            .unwrap();
    assert_eq!(root.resolve_model(None).unwrap().name, "fast");
    assert_eq!(profile.resolve_model(None).unwrap().name, "offline");
}

// --- validation ---------------------------------------------------------

#[test]
fn model_with_unknown_provider_is_refused() {
    invalid(
        "models:\n  a:\n    provider: ghost\n    model: x\n",
        "unknown provider",
    );
}

#[test]
fn default_model_must_exist() {
    invalid("default_model: ghost\n", "default_model");
}

#[test]
fn empty_model_id_is_refused() {
    invalid("models:\n  a:\n    provider: default\n", "model is empty");
}

#[test]
fn provider_checks() {
    invalid("providers:\n  a:\n    base_url: ftp://x\n", "http");
    invalid("providers:\n  a:\n    base_url: ''\n", "http");
    invalid(
        "providers:\n  a:\n    base_url: https://user:pw@x.test\n",
        "credentials",
    );
    invalid(
        "providers:\n  a:\n    base_url: https://x.test\n    kind: anthropic\n",
        "unsupported kind",
    );
}

#[test]
fn the_three_wire_formats_are_accepted() {
    for kind in [
        "openai-compatible",
        "anthropic-messages",
        "openai-responses",
    ] {
        let yaml = format!(
            "providers:\n  a:\n    base_url: https://x.test/v1\n    kind: {kind}\nmodels:\n  m:\n    provider: a\n    model: id\n"
        );
        let c = load(&yaml).expect(kind);
        assert_eq!(c.effective_providers()["a"].kind, kind);
    }
}

#[test]
fn names_are_restricted() {
    invalid(
        "providers:\n  Bad Name:\n    base_url: https://x.test\n",
        "invalid name",
    );
    invalid(
        "models:\n  '../x':\n    provider: default\n    model: m\n",
        "invalid name",
    );
}

#[test]
fn counts_are_bounded() {
    let mut y = String::from("providers:\n");
    for i in 0..17 {
        y.push_str(&format!("  p{i}:\n    base_url: https://x.test\n"));
    }
    invalid(&y, "at most 16 providers");
    let mut y = String::from("models:\n");
    for i in 0..65 {
        y.push_str(&format!("  m{i}:\n    provider: default\n    model: x\n"));
    }
    invalid(&y, "at most 64 models");
}

// --- secrets ------------------------------------------------------------

#[test]
fn keys_are_read_per_provider_from_env_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".env"),
        "GROQ_KEY=gsk-1\nOPEN_ROUTER_KEY=or-1\n",
    )
    .unwrap();
    let c = load(MULTI).unwrap();
    assert_eq!(
        c.provider_api_key(dir.path(), "groq").as_deref(),
        Some("gsk-1")
    );
    assert_eq!(
        c.provider_api_key(dir.path(), "default").as_deref(),
        Some("or-1")
    );
    // pas de variable déclarée, ou provider inconnu : aucune clé
    assert_eq!(c.provider_api_key(dir.path(), "local"), None);
    assert_eq!(c.provider_api_key(dir.path(), "ghost"), None);
}

#[test]
fn saved_config_holds_names_never_keys() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".env"), "GROQ_KEY=gsk-secret\n").unwrap();
    let c = load(MULTI).unwrap();
    c.save_atomic(dir.path()).unwrap();
    let yaml = fs::read_to_string(dir.path().join("config.yaml")).unwrap();
    assert!(yaml.contains("GROQ_KEY") && !yaml.contains("gsk-secret"));
}

// --- modèles de secours (HTTP 429) --------------------------------------

#[test]
fn fallbacks_load_in_declared_order() {
    let c = load(
        "models:\n  a:\n    provider: default\n    model: x\n    fallbacks: [c, b]\n  b:\n    provider: default\n    model: y\n  c:\n    provider: default\n    model: z\n",
    )
    .unwrap();
    assert_eq!(c.models["a"].fallbacks, ["c", "b"]);
    assert!(c.models["b"].fallbacks.is_empty());
}

#[test]
fn fallbacks_roundtrip_through_save() {
    let dir = tempfile::tempdir().unwrap();
    let c = load(
        "models:\n  a:\n    provider: default\n    model: x\n    fallbacks: [b]\n  b:\n    provider: default\n    model: y\n",
    )
    .unwrap();
    c.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), c);
}

#[test]
fn fallback_may_target_the_implicit_default_model() {
    let c = load("models:\n  a:\n    provider: default\n    model: x\n    fallbacks: [default]\n")
        .unwrap();
    assert_eq!(c.models["a"].fallbacks, ["default"]);
}

#[test]
fn fallback_validation() {
    let head = "models:\n  a:\n    provider: default\n    model: x\n";
    invalid(
        &format!("{head}    fallbacks: [ghost]\n"),
        "unknown fallback",
    );
    invalid(&format!("{head}    fallbacks: [a]\n"), "repeats");
    invalid(
        &format!("{head}    fallbacks: [default, default]\n"),
        "repeats",
    );
    let many: Vec<String> = (0..5).map(|i| format!("f{i}")).collect();
    let mut y = String::from(head);
    y.push_str(&format!("    fallbacks: [{}]\n", many.join(", ")));
    for f in &many {
        y.push_str(&format!("  {f}:\n    provider: default\n    model: m\n"));
    }
    invalid(&y, "at most 4 fallbacks");
}

// --- création par l'agent (opt-in) ---------------------------------------------------------

#[test]
fn skill_creation_is_on_by_default_and_profile_creation_is_off() {
    let c = Config::default();
    assert!(c.skills.agent_create && !c.profiles.agent_create);
    let c = load("").unwrap();
    assert!(c.skills.agent_create && !c.profiles.agent_create);
}

#[test]
fn agent_creation_can_be_enabled_per_feature_and_roundtrips() {
    let c = load("skills:\n  agent_create: false\n").unwrap();
    assert!(!c.skills.agent_create && !c.profiles.agent_create);
    let c = load("profiles:\n  agent_create: true\n").unwrap();
    assert!(c.skills.agent_create && c.profiles.agent_create);
    let both = load("skills:\n  agent_create: true\nprofiles:\n  agent_create: true\n").unwrap();
    let dir = tempfile::tempdir().unwrap();
    both.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), both);
}

#[test]
fn unknown_profiles_fields_are_refused() {
    assert!(load("profiles:\n  agent_create: true\n  anything: 1\n").is_err());
}

#[test]
fn a_persistent_creation_can_never_be_always_allowed() {
    for key in [
        "skill_create:review-pr",
        "profile_create:bot",
        "project_share:p_0123456789ab",
    ] {
        invalid(
            &format!("tools:\n  allow:\n    always: ['{key}']\n"),
            "would skip the card",
        );
    }
    // les autres clés restent permises
    assert!(load("tools:\n  allow:\n    always: ['shell_exec:ls']\n").is_ok());
}
