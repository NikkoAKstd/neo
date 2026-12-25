//! Les fichiers d'exemple de `docs/examples/` : ils doivent se charger, et l'exemple de config.yaml
//! doit nommer TOUTES les clés que `Config` connaît. Une clé ajoutée au code sans être ajoutée à
//! `config.example.yaml` fait échouer ce test : l'exemple reste complet.

use std::collections::BTreeSet;
use std::fs;

use neo_store::config::{CliEntry, Config, McpServerEntry, ModelEntry, ProviderEntry};
use serde_json::Value;

fn example_path(name: &str) -> String {
    format!("{}/../../docs/examples/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn example_text() -> String {
    fs::read_to_string(example_path("config.example.yaml")).unwrap()
}

fn example_value() -> Value {
    serde_saphyr::from_str(&example_text()).expect("config.example.yaml is YAML")
}

/// Every key path of `v` (`a`, `a.b`, …); an empty or non-object value is a leaf.
fn key_paths(v: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    if let Value::Object(m) = v {
        for (k, child) in m {
            let p = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            out.insert(p.clone());
            key_paths(child, &p, out);
        }
    }
}

fn paths_of(v: &Value) -> BTreeSet<String> {
    let mut s = BTreeSet::new();
    key_paths(v, "", &mut s);
    s
}

#[test]
fn the_config_example_loads_and_validates() {
    let dir = tempfile::tempdir().unwrap();
    fs::copy(
        example_path("config.example.yaml"),
        dir.path().join("config.yaml"),
    )
    .unwrap();
    let cfg = Config::load(dir.path()).unwrap_or_else(|e| panic!("config.example.yaml: {e}"));
    // The example turns the main permission knobs on, to show them.
    assert!(!cfg.tools.roots.is_empty());
    assert!(
        cfg.mcp_server_errors().is_empty(),
        "{:?}",
        cfg.mcp_server_errors()
    );
}

#[test]
fn the_config_example_names_every_key_of_the_config() {
    let default = serde_json::to_value(Config::default()).unwrap();
    let example = example_value();
    let have = paths_of(&example);
    let missing: Vec<String> = paths_of(&default)
        .into_iter()
        // `data_dir` is filled in by the server; the example still names it.
        .filter(|p| !have.contains(p))
        .collect();
    assert!(
        missing.is_empty(),
        "docs/examples/config.example.yaml lacks these keys of Config (add them, with a comment):\n  {}",
        missing.join("\n  ")
    );
}

/// An entry of a map-valued section (models, providers, credentials, mcp_servers) names every
/// field of its struct.
fn entries_cover<T: serde::Serialize + Default>(example: &Value, section: &str) {
    let want = paths_of(&serde_json::to_value(T::default()).unwrap());
    let mut node = example;
    for part in section.split('.') {
        node = node
            .get(part)
            .unwrap_or_else(|| panic!("example has no `{section}`"));
    }
    let map = node
        .as_object()
        .unwrap_or_else(|| panic!("`{section}` is not a map"));
    assert!(
        !map.is_empty(),
        "`{section}` needs at least one sample entry"
    );
    for (name, entry) in map {
        let have = paths_of(entry);
        let missing: Vec<&String> = want.iter().filter(|p| !have.contains(*p)).collect();
        assert!(
            missing.is_empty(),
            "`{section}.{name}` in config.example.yaml lacks: {missing:?}"
        );
    }
}

#[test]
fn every_sample_entry_names_every_field_of_its_struct() {
    let example = example_value();
    entries_cover::<ModelEntry>(&example, "models");
    entries_cover::<ProviderEntry>(&example, "providers");
    entries_cover::<CliEntry>(&example, "tools.credentials");
    entries_cover::<McpServerEntry>(&example, "mcp_servers");
}

#[test]
fn the_profile_example_is_a_valid_override() {
    let text = fs::read_to_string(example_path("profile.config.example.yaml")).unwrap();
    let doc: Value = serde_saphyr::from_str(&text).expect("YAML");
    let map = doc.as_object().expect("a mapping");
    let policy = neo_store::profile_policy::ProfilePolicyDoc::from_config_map(map)
        .unwrap_or_else(|e| panic!("profile.config.example.yaml: {e:?}"));
    assert!(!policy.is_empty());
}

#[test]
fn the_examples_show_the_models_lot() {
    // Lot Modèles : `routing` nomme les treize usages, `fallback` ses trois réglages, et le profil
    // d'exemple porte `models.allowed` (déclarés dans l'exemple racine).
    use neo_store::config::ROUTING_USAGES;
    let example = example_value();
    let routing = example["routing"].as_object().expect("routing");
    for u in ROUTING_USAGES {
        assert!(
            routing.contains_key(u),
            "routing.{u} is missing from the example"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    fs::copy(
        example_path("config.example.yaml"),
        dir.path().join("config.yaml"),
    )
    .unwrap();
    let cfg = Config::load(dir.path()).unwrap();
    assert!(cfg.routing.title.is_some() && cfg.routing.cron.is_some());
    assert_eq!(cfg.fallback.max_switches, 4);
    // le profil d'exemple est une surcharge valide AU-DESSUS de cet exemple racine
    let text = fs::read_to_string(example_path("profile.config.example.yaml")).unwrap();
    let doc = neo_store::profile_policy::ProfilePolicyDoc::from_yaml(&text).unwrap();
    let allowed = doc
        .models
        .as_ref()
        .and_then(|m| m.allowed.clone())
        .expect("models.allowed");
    let eff = neo_store::profile_policy::resolve(&cfg, &doc).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(eff.allowed_models, Some(allowed));
}
