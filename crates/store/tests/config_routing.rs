//! Lot Modèles : `routing` (usage -> alias déclaré), `fallback` (déclencheurs, refroidissement,
//! bornes) et `models.<n>.fallback_on`.

use neo_core::llm::FallbackReason;
use neo_store::config::{Config, ConfigError, ROUTING_USAGES, ROUTING_WIRED};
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

const MODELS: &str = "models:\n  fast: {provider: default, model: m-fast}\n  smart: {provider: default, model: m-smart, fallbacks: [fast]}\n";

#[test]
fn without_routing_or_fallback_nothing_changes() {
    let c = load("").unwrap();
    assert_eq!(c.routing, Default::default());
    for u in ROUTING_USAGES {
        assert_eq!(c.routing.get(u), None, "{u}");
    }
    // les déclencheurs par défaut sont prudents : ni `auth`, ni `context_exceeded`
    assert_eq!(
        c.fallback.on,
        ["rate_limit", "server_error", "timeout", "network"]
    );
    assert_eq!(c.fallback.cooldown_secs, 30);
    assert_eq!(c.fallback.max_switches, 4);
    let s = c.fallback_settings();
    assert_eq!(s.on, FallbackReason::DEFAULT_ON);
    assert!(!s.on.contains(&FallbackReason::Auth));
}

#[test]
fn every_usage_accepts_a_declared_alias_only() {
    // les treize usages, chacun avec un alias déclaré
    let mut yaml = String::from(MODELS);
    yaml.push_str("routing:\n");
    for u in ROUTING_USAGES {
        yaml.push_str(&format!("  {u}: fast\n"));
    }
    let c = load(&yaml).unwrap();
    for u in ROUTING_USAGES {
        assert_eq!(c.routing.get(u), Some("fast"), "{u}");
    }
    assert!(ROUTING_WIRED.iter().all(|u| ROUTING_USAGES.contains(u)));
    // jamais une URL, un identifiant fournisseur, un provider ou un alias inconnu
    for bad in [
        "https://evil.example/v1",
        "m-fast",
        "default2",
        "openai",
        "FAST",
        "",
    ] {
        for u in ROUTING_USAGES {
            let y = format!("{MODELS}routing:\n  {u}: \"{bad}\"\n");
            invalid(&y, &format!("routing.{u}"));
        }
    }
    // `default` (issu de `llm:`) est un alias déclaré
    assert!(load("routing:\n  title: default\n").is_ok());
}

#[test]
fn an_unknown_usage_or_shape_is_refused() {
    for y in [
        "routing:\n  titles: x\n",
        "routing: fast\n",
        "routing:\n  title: [fast]\n",
        "routing:\n  title: {model: fast}\n",
    ] {
        assert!(load(&format!("{MODELS}{y}")).is_err(), "{y}");
    }
}

#[test]
fn routing_survives_a_save_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let c = load(&format!(
        "{MODELS}routing:\n  cron: fast\n  default: smart\n"
    ))
    .unwrap();
    c.save_atomic(dir.path()).unwrap();
    let back = Config::load(dir.path()).unwrap();
    assert_eq!(back.routing.cron.as_deref(), Some("fast"));
    assert_eq!(back.routing.default.as_deref(), Some("smart"));
}

#[test]
fn fallback_triggers_are_named_and_validated() {
    let c = load(&format!(
        "{MODELS}fallback:\n  on: [rate_limit, auth, context_exceeded]\n  cooldown_secs: 0\n  max_switches: 2\n"
    ))
    .unwrap();
    let s = c.fallback_settings();
    assert_eq!(
        s.on,
        [
            FallbackReason::RateLimit,
            FallbackReason::Auth,
            FallbackReason::ContextExceeded
        ]
    );
    assert!(s.cooldown.is_zero() && s.max_switches == 2);
    // [] coupe tout secours
    assert!(load("fallback:\n  on: []\n")
        .unwrap()
        .fallback_settings()
        .on
        .is_empty());
    invalid("fallback:\n  on: [429]\n", "unknown trigger");
    invalid("fallback:\n  on: [rate_limit, rate_limit]\n", "repeated");
    invalid("fallback:\n  cooldown_secs: 601\n", "cooldown_secs");
    invalid("fallback:\n  max_switches: 5\n", "max_switches");
    assert!(load("fallback:\n  unknown: 1\n").is_err());
}

#[test]
fn a_model_can_name_its_own_triggers() {
    let c = load(
        "models:\n  fast: {provider: default, model: a, fallbacks: [], fallback_on: [auth]}\n  smart: {provider: default, model: b, fallbacks: [fast]}\n",
    )
    .unwrap();
    let s = c.fallback_settings();
    assert_eq!(s.per_model["fast"], [FallbackReason::Auth]);
    assert!(!s.per_model.contains_key("smart"));
    invalid(
        "models:\n  fast: {provider: default, model: a, fallback_on: [nope]}\n",
        "models.fast.fallback_on",
    );
}

#[test]
fn model_windows_come_from_config_then_the_builtin_table() {
    let c = load("models:\n  big: {provider: default, model: x, context_window: 1000000}\n  small: {provider: default, model: y, context_window: 8192}\n  plain: {provider: default, model: z}\n").unwrap();
    let w = c.model_windows();
    assert_eq!((w["big"], w["small"]), (1_000_000, 8192));
    assert_eq!(w["plain"], 128_000);
    assert!(w.contains_key("default"));
}

const AUTO: &str = "models:\n  jev: {provider: default, model: typesafe/jev-1.14}\n  fast: {provider: default, model: m-fast}\n  mid: {provider: default, model: m-mid}\n  strong: {provider: default, model: m-strong}\nrouting:\n  auto: {router: jev, simple: fast, intermediate: mid, complex: strong}\n";

#[test]
fn auto_routing_is_off_without_a_section() {
    let c = load(MODELS).unwrap();
    assert!(c.routing.auto.is_none());
    assert!(!c.effective_models().contains_key("auto"));
}

#[test]
fn auto_routing_adds_a_virtual_alias_usable_everywhere() {
    let c = load(&format!("{AUTO}default_model: auto\n")).unwrap();
    let m = c.effective_models();
    assert_eq!(m["auto"].model, "typesafe/jev-1.14");
    assert!(c.auto_routing_for("auto").is_some());
    assert!(c.auto_routing_for("mid").is_none());
    // Background work never reaches the router: the fallback tier stands in.
    assert_eq!(c.concrete_model("auto"), "mid");
    assert_eq!(c.concrete_model("fast"), "fast");
    // The alias is not written back into models.
    assert!(!c.models.contains_key("auto"));
}

#[test]
fn auto_routing_validation() {
    invalid(&AUTO.replace("complex: strong", "complex: nope"), "complex");
    invalid(&AUTO.replace("router: jev", "router: nope"), "router");
    invalid(&AUTO.replace("complex: strong", "complex: auto"), "complex");
    invalid(
        &AUTO.replace(
            "}\nrouting",
            "}\n  auto: {provider: default, model: x}\nrouting",
        ),
        "already a declared model",
    );
    invalid(
        &AUTO.replace("complex: strong}", "complex: strong, fallback_tier: huge}"),
        "fallback_tier",
    );
    invalid(
        &AUTO.replace("complex: strong}", "complex: strong, min_confidence: 2}"),
        "min_confidence",
    );
    invalid(
        &AUTO.replace("complex: strong}", "complex: strong, timeout_s: 0}"),
        "timeout_s",
    );
    invalid(
        &AUTO.replace("complex: strong}", "complex: strong, alias: Bad Name}"),
        "alias",
    );
}

#[test]
fn auto_routing_effort_defaults_to_off_and_is_validated() {
    let c = load(AUTO).unwrap();
    let a = c.routing.auto.as_ref().unwrap();
    assert_eq!(a.effort, "off");
    assert_eq!(a.effort_of_tier("simple").as_deref(), Some("low"));
    assert_eq!(a.effort_of_tier("complex").as_deref(), Some("high"));
    assert_eq!(a.effort_of_tier("nope"), None);
    // The ceiling applies to the tiers' efforts and to any other level.
    let c = load(&AUTO.replace(
        "complex: strong}",
        "complex: strong, effort: tier, complex_effort: max, max_effort: medium}",
    ))
    .unwrap();
    let a = c.routing.auto.as_ref().unwrap();
    assert_eq!(a.effort_of_tier("complex").as_deref(), Some("medium"));
    assert_eq!(a.clamp_effort("low"), "low");
    assert_eq!(a.clamp_effort("xhigh"), "medium");
    invalid(
        &AUTO.replace("complex: strong}", "complex: strong, effort: always}"),
        "effort must be",
    );
    invalid(
        &AUTO.replace("complex: strong}", "complex: strong, simple_effort: lots}"),
        "simple_effort",
    );
    invalid(
        &AUTO.replace("complex: strong}", "complex: strong, max_effort: huge}"),
        "max_effort",
    );
}
