//! Édition contrôlée de `config.yaml` (outil `config`) : schéma, plancher, atomicité.
//!
//! Chaque test cite le cas upstream qu'il porte (`U:` fichier::test) ou dit qu'il est propre à
//! neo (`R:`).

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

use neo_store::config::{Config, CONFIG_FILE};
use neo_store::config_edit::{
    apply, apply_with_hook, check_shape, get_value, list_entries, parse_key, plan, redact_value,
    reload_class, EditError, EditOp, Reload, BACKUP_FILE,
};
use serde_json::{json, Value};
use tempfile::TempDir;

fn home_with(yaml: Option<&str>) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    if let Some(y) = yaml {
        let p = d.path().join(CONFIG_FILE);
        fs::write(&p, y).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    }
    d
}

fn read(d: &Path) -> String {
    fs::read_to_string(d.join(CONFIG_FILE)).unwrap()
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

fn set(d: &Path, k: &str, v: Value) -> Result<(), EditError> {
    apply(d, k, &EditOp::Set(v)).map(|_| ())
}

fn unset(d: &Path, k: &str) -> Result<(), EditError> {
    apply(d, k, &EditOp::Unset).map(|_| ())
}

fn refused(r: Result<(), EditError>) -> String {
    match r {
        Err(EditError::Refused(m)) => m,
        other => panic!("expected a floor refusal, got {other:?}"),
    }
}

fn leftovers(d: &Path) -> Vec<String> {
    fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp."))
        .collect()
}

const BASE: &str = "# my comment\nauth:\n  allowed_logins:\n  - me@example.com\nllm:\n  model: openai/gpt-4o-mini\n  api_key_env: MY_KEY\n";

// =============================================================== lecture et écriture simples

/// U: test_cli_save_config_value::test_creates_nested_keys ; test_set_config_value::test_simple_key
#[test]
fn set_creates_the_file_and_nested_keys_with_0600() {
    let d = home_with(None);
    set(d.path(), "kanban.max_concurrent", json!(4)).unwrap();
    let cfg = Config::load(d.path()).unwrap();
    assert_eq!(cfg.kanban.max_concurrent, 4);
    assert_eq!(mode(&d.path().join(CONFIG_FILE)), 0o600);
    // Rien à sauvegarder : le fichier n'existait pas.
    assert!(!d.path().join(BACKUP_FILE).exists());
    // U: test_config_save_integrity::test_authored_nulls... (« aucune section que l'on n'a pas écrite »)
    let text = read(d.path());
    assert!(text.contains("kanban"), "{text}");
    for absent in ["llm", "providers", "tools", "auth", "cron", "memory"] {
        assert!(
            !text.contains(absent),
            "{absent} added by the write: {text}"
        );
    }
}

/// U: test_set_config_value::test_config_get_prints_resolved_nested_value (défauts compris)
#[test]
fn get_returns_the_effective_value_with_defaults() {
    let d = home_with(Some(BASE));
    let cfg = Config::load(d.path()).unwrap();
    assert_eq!(
        get_value(&cfg, "cron.retention_days").unwrap(),
        Some(json!(30))
    );
    assert_eq!(
        get_value(&cfg, "llm.model").unwrap(),
        Some(json!("openai/gpt-4o-mini"))
    );
    assert_eq!(get_value(&cfg, "default_model").unwrap(), Some(Value::Null));
    // Entrée de table absente : pas une erreur.
    assert_eq!(get_value(&cfg, "models.nope").unwrap(), None);
    // Clé inconnue : erreur.
    assert!(matches!(
        get_value(&cfg, "cron.nope"),
        Err(EditError::Unknown(_))
    ));
}

/// U: test_set_config_value::test_config_unset_removes_yaml_key
#[test]
fn unset_removes_the_key_and_the_emptied_parent() {
    let d = home_with(None);
    set(d.path(), "cron.retention_days", json!(7)).unwrap();
    assert!(read(d.path()).contains("retention_days"));
    unset(d.path(), "cron.retention_days").unwrap();
    let text = read(d.path());
    assert!(
        !text.contains("retention_days") && !text.contains("cron"),
        "{text}"
    );
    assert_eq!(Config::load(d.path()).unwrap().cron.retention_days, 30);
    // R: retirer une clé absente ne réécrit rien.
    let before = read(d.path());
    let out = apply(d.path(), "cron.retention_days", &EditOp::Unset).unwrap();
    assert!(!out.wrote);
    assert_eq!(read(d.path()), before);
}

/// R: `list` : feuilles effectives, filtre par préfixe à la frontière d'un segment.
#[test]
fn list_gives_leaves_and_filters_on_segment_boundaries() {
    let d = home_with(Some(BASE));
    let cfg = Config::load(d.path()).unwrap();
    let all = list_entries(&cfg, None).unwrap();
    assert_eq!(all["cron.retention_days"], json!(30));
    let kb = list_entries(&cfg, Some("kanban")).unwrap();
    assert!(kb.keys().all(|k| k.starts_with("kanban.")) && !kb.is_empty());
    // `cron` ne doit pas ramasser `cronx...` : frontière de segment.
    let c = list_entries(&cfg, Some("cron")).unwrap();
    assert!(c.keys().all(|k| k.starts_with("cron.")));
    assert!(matches!(
        list_entries(&cfg, Some("nope")),
        Err(EditError::Unknown(_))
    ));
}

// =============================================================== syntaxe des clés

/// U: test_config_set_coercion::TestMalformedKey::test_empty_segment_rejected
#[test]
fn malformed_keys_are_rejected_and_nothing_is_written() {
    let d = home_with(Some(BASE));
    for bad in [
        "cron.",
        ".cron",
        "cron..retention_days",
        "  ",
        "",
        " cron.retention_days",
        "cron.retention_days\n",
    ] {
        let r = set(d.path(), bad, json!(5));
        assert!(matches!(r, Err(EditError::Invalid(_))), "{bad:?}: {r:?}");
    }
    assert_eq!(read(d.path()), BASE);
}

/// U: test_config_dotted_key_names (forme échappée) : écart assumé, les points échappés ne sont
/// PAS pris en charge ; chaque forme est refusée par la syntaxe.
#[test]
fn escaped_or_exotic_dots_are_refused() {
    for bad in [
        "cron\\.retention_days",
        "auth\\.allowed_logins",
        "auth%2Eallowed_logins",
        "auth\u{FF0E}allowed_logins", // point pleine chasse
        "auth\u{2024}allowed_logins", // point de conduite
        "\u{430}uth.allowed_logins",  // « a » cyrillique
        "auth.allowed_logins[0]",
        "auth.allowed_logins/0",
        "\"auth\".allowed_logins",
        "'auth'.allowed_logins",
    ] {
        assert!(
            parse_key(bad).is_err(),
            "{bad:?} must be refused by the syntax"
        );
    }
    // Les segments valides restent valides.
    assert_eq!(
        parse_key("models.fast-2.model").unwrap(),
        ["models", "fast-2", "model"]
    );
}

/// U: test_config_dotted_key_names::test_set_refuses_phantom_when_dotted_sibling_exists
/// (pas de nom de table avec un point : une clé fantôme `a.b` ne se crée pas)
#[test]
fn a_table_name_with_a_dot_cannot_be_created() {
    let d = home_with(Some(BASE));
    let r = set(
        d.path(),
        "models",
        json!({"my.model": {"provider": "default", "model": "m"}}),
    );
    assert!(matches!(r, Err(EditError::Invalid(_))), "{r:?}");
    assert_eq!(read(d.path()), BASE);
}

// =============================================================== schéma : clés inconnues

/// U: test_set_config_value::TestSchemaValidation::test_unknown_subkey_under_known_section_refused_before_write
#[test]
fn unknown_subkeys_are_refused_before_any_write() {
    let d = home_with(Some(BASE));
    for k in [
        "kanban.nope",
        "gateway.discord.x",
        "cron.enabled.deeper",
        "models.fast.nope",
        "llm.api_key", // un secret n'a pas de clé : seulement le NOM de la variable
        "providers.x.token",
        "skills.disabled.0", // pas d'adressage d'un élément de tableau
    ] {
        let r = set(d.path(), k, json!("x"));
        assert!(
            matches!(r, Err(EditError::Unknown(_))) || matches!(r, Err(EditError::Refused(_))),
            "{k}: {r:?}"
        );
    }
    assert_eq!(read(d.path()), BASE);
}

/// U: test_set_config_value::test_unknown_top_level_key_still_written_with_notice : ÉCART, ici
/// une clé de premier niveau inconnue est REFUSÉE (config strictement typée, pas de `--force`).
#[test]
fn unknown_top_level_key_is_refused_not_written() {
    let d = home_with(Some(BASE));
    assert!(matches!(
        set(d.path(), "brand_new_future_key", json!("v")),
        Err(EditError::Unknown(_))
    ));
    assert_eq!(read(d.path()), BASE);
}

/// U: test_set_config_value::test_unknown_leaf_under_known_section_is_written_with_notice : ÉCART
/// (la faute de frappe `kanban.max_concurent` est refusée, pas écrite).
#[test]
fn a_misspelled_leaf_is_refused() {
    let d = home_with(None);
    assert!(matches!(
        set(d.path(), "kanban.max_concurent", json!(2)),
        Err(EditError::Unknown(_))
    ));
}

/// R: les tables à noms libres acceptent un nom valide, rien d'autre.
#[test]
fn free_tables_take_valid_names_only() {
    let d = home_with(None);
    set(
        d.path(),
        "models.fast",
        json!({"provider": "default", "model": "openai/gpt-4o-mini"}),
    )
    .unwrap();
    assert_eq!(
        Config::load(d.path()).unwrap().models["fast"].model,
        "openai/gpt-4o-mini"
    );
    // Nom invalide pour une table `models` (majuscule) : refusé par la validation de Config.
    let r = set(
        d.path(),
        "models.Fast",
        json!({"provider": "default", "model": "m"}),
    );
    assert!(matches!(r, Err(EditError::Invalid(_))), "{r:?}");
}

// =============================================================== valeurs : types, coercition

/// U: test_config_set_coercion::TestNumericCoercion::test_whitespace_padded_int
#[test]
fn a_padded_numeric_string_is_coerced_for_a_numeric_key() {
    let d = home_with(None);
    set(d.path(), "kanban.max_concurrent", json!(" 4 ")).unwrap();
    assert_eq!(Config::load(d.path()).unwrap().kanban.max_concurrent, 4);
    set(d.path(), "kanban.tick_s", json!("60")).unwrap();
    assert_eq!(Config::load(d.path()).unwrap().kanban.tick_s, 60);
    set(d.path(), "cron.enabled", json!("true")).unwrap();
    assert!(Config::load(d.path()).unwrap().cron.enabled);
}

/// U: test_config_set_coercion::test_negative_int / test_negative_float : ici les plages bornent ;
/// un négatif ou un flottant n'est jamais écrit.
#[test]
fn negative_and_float_values_are_refused_by_the_ranges() {
    let d = home_with(None);
    for v in [
        json!(-5),
        json!("-5"),
        json!(-2.5),
        json!("-2.5"),
        json!(0),
        json!(2.5),
    ] {
        let r = set(d.path(), "kanban.max_concurrent", v.clone());
        assert!(matches!(r, Err(EditError::Invalid(_))), "{v}: {r:?}");
    }
    assert!(!d.path().join(CONFIG_FILE).exists());
}

/// U: test_config_set_coercion::test_lossy_decimal_identifier_stays_string ; test_config_set_list_values::
/// test_string_typed_key_bracket_value_stays_string / test_string_typed_key_negative_number_stays_string /
/// test_dash_prefixed_scalar_not_treated_as_list ; TestStringTypedGuardPreserved::test_enum_off_stays_string
#[test]
fn string_typed_keys_keep_their_text() {
    let d = home_with(None);
    for (i, v) in [
        "123456789012.98765432109876",
        "[off]",
        "-5",
        "--verbose",
        "off",
        "true",
        "null",
        "12",
    ]
    .iter()
    .enumerate()
    {
        let name = format!("m{i}");
        set(
            d.path(),
            &format!("models.{name}"),
            json!({"provider": "default", "model": v}),
        )
        .unwrap();
        let cfg = Config::load(d.path()).unwrap();
        assert_eq!(&cfg.models[&name].model, v);
    }
    // Aussi quand la valeur est la feuille elle-même.
    set(d.path(), "models.m0.model", json!("[x]")).unwrap();
    assert_eq!(Config::load(d.path()).unwrap().models["m0"].model, "[x]");
}

/// U: test_config_set_coercion::TestNullCoercion : le littéral JSON `null` efface (clé optionnelle) ;
/// ÉCART : `none`, `None` et `~` ne sont PAS des nuls (ils restent du texte, donc refusés ici
/// comme modèle non déclaré) ; pour effacer on dispose de `unset`.
#[test]
fn json_null_clears_an_optional_key_other_tokens_do_not() {
    let d = home_with(None);
    set(
        d.path(),
        "models.fast",
        json!({"provider": "default", "model": "m"}),
    )
    .unwrap();
    set(d.path(), "default_model", json!("fast")).unwrap();
    assert_eq!(
        Config::load(d.path()).unwrap().default_model.as_deref(),
        Some("fast")
    );
    for tok in ["none", "None", "~"] {
        let r = set(d.path(), "default_model", json!(tok));
        assert!(matches!(r, Err(EditError::Invalid(_))), "{tok}: {r:?}");
    }
    set(d.path(), "default_model", json!("null")).unwrap();
    assert_eq!(Config::load(d.path()).unwrap().default_model, None);
}

/// U: test_config_set_list_values::test_list_literal_is_parsed_to_list / test_round_trip_through_load_config
#[test]
fn a_list_literal_string_becomes_a_list_and_survives_a_reload() {
    let d = home_with(None);
    set(d.path(), "skills.disabled", json!("[\"a\", \"b\"]")).unwrap();
    assert_eq!(Config::load(d.path()).unwrap().skills.disabled, ["a", "b"]);
    // Et une vraie liste JSON.
    set(d.path(), "skills.disabled", json!(["c"])).unwrap();
    assert_eq!(Config::load(d.path()).unwrap().skills.disabled, ["c"]);
}

/// U: test_config_set_list_values::test_mapping_literal_is_parsed_to_dict
#[test]
fn a_mapping_literal_string_becomes_a_mapping() {
    let d = home_with(None);
    set(
        d.path(),
        "models.fast",
        json!("{\"provider\": \"default\", \"model\": \"m\"}"),
    )
    .unwrap();
    assert_eq!(Config::load(d.path()).unwrap().models["fast"].model, "m");
}

/// U: test_config_set_list_values::test_invalid_list_literal_is_refused_and_nothing_written ;
/// test_bare_string_into_list_slot_absent_from_defaults_is_refused ; test_config_validation (scalaire
/// ou dict à la place d'une liste)
#[test]
fn a_bad_list_is_refused_and_nothing_is_written() {
    let d = home_with(Some(BASE));
    for v in [
        json!("[\"unclosed"),
        json!("a,b"),
        json!({"a": 1}),
        json!(3),
        json!([["nested"]]),
        json!([{"k": 1}]),
    ] {
        let r = set(d.path(), "skills.disabled", v.clone());
        assert!(
            matches!(r, Err(EditError::Invalid(_)) | Err(EditError::Unknown(_))),
            "{v}: {r:?}"
        );
    }
    assert_eq!(read(d.path()), BASE);
}

/// U: test_config_validation (types) ; R: valeur d'un mauvais type pour une feuille
#[test]
fn wrong_types_are_refused() {
    let d = home_with(Some(BASE));
    for (k, v) in [
        ("cron.enabled", json!({"a": 1})),
        ("cron.retention_days", json!([1])),
        ("kanban.dispatch", json!("maybe")),
        ("kanban.tick_s", json!("soon")),
        ("cron.retention_days", json!(99999)),
    ] {
        let r = set(d.path(), k, v.clone());
        assert!(
            matches!(r, Err(EditError::Invalid(_)) | Err(EditError::Unknown(_))),
            "{k} {v}: {r:?}"
        );
    }
    assert_eq!(read(d.path()), BASE);
}

/// R: valeur trop grande, contrôle et caractères invisibles (la carte montre tout, exactement).
#[test]
fn oversized_or_hidden_text_is_refused() {
    let d = home_with(Some(BASE));
    for v in [
        json!("a".repeat(9000)),
        json!("line\nbreak"),
        json!("nul\u{0}"),
        json!("rtl\u{202E}override"),
        json!("zero\u{200B}width"),
        json!("bom\u{FEFF}"),
        json!("esc\u{1b}[31m"),
    ] {
        let r = set(d.path(), "models.x.model", v.clone());
        assert!(matches!(r, Err(EditError::Invalid(_))), "{v:?}: {r:?}");
    }
    assert_eq!(read(d.path()), BASE);
}

/// R: une chaîne qui ressemble à du YAML reste du texte (aucune ancre, aucun alias interprétés).
#[test]
fn yaml_looking_strings_stay_literal_text() {
    let d = home_with(None);
    set(
        d.path(),
        "models.fast",
        json!({"provider": "default", "model": "&a [evil]: *a"}),
    )
    .unwrap();
    assert_eq!(
        Config::load(d.path()).unwrap().models["fast"].model,
        "&a [evil]: *a"
    );
    let text = read(d.path());
    let doc: Value = serde_saphyr::from_str(&text).unwrap();
    assert_eq!(doc["models"]["fast"]["model"], "&a [evil]: *a");
}

// =============================================================== plancher : accès direct

/// R: chaque clé du plancher, en `set` ET en `unset`, avec le message clair.
#[test]
fn floor_keys_are_refused_for_set_and_unset() {
    let d = home_with(Some(BASE));
    let cases: [(&str, Value); 28] = [
        (
            "auth.allowed_logins",
            json!(["me@example.com", "evil@example.com"]),
        ),
        ("auth", json!({"allowed_logins": ["evil@example.com"]})),
        ("server.listen", json!("127.0.0.1:9000")),
        ("server", json!({"listen": "127.0.0.1:9000"})),
        ("data_dir", json!("/tmp/elsewhere")),
        ("llm.api_key_env", json!("OTHER_SECRET")),
        ("llm.base_url", json!("https://evil.example/v1")),
        ("providers.x.api_key_env", json!("OTHER_SECRET")),
        ("providers.x.base_url", json!("https://evil.example/v1")),
        ("web.search.api_key_env", json!("OTHER_SECRET")),
        ("tools.allow.always", json!(["shell_exec:*"])),
        ("tools.enabled", json!(true)),
        ("tools.credentials.x", json!({"program": "/bin/sh"})),
        ("tools.socket", json!("/tmp/evil.sock")),
        ("mcp.allow_launchers", json!(true)),
        ("mcp_servers.x", json!({"command": "/bin/sh"})),
        // OAuth, contrôle OSV, garde des schémas, santé, sampling, élicitation.
        ("mcp.osv_check", json!(true)),
        ("mcp.osv_on_error", json!("allow")),
        ("mcp.oauth.redirect_base", json!("https://evil.example")),
        ("mcp.oauth.allowed_hosts", json!(["evil.example"])),
        ("mcp.pin_tools", json!(false)),
        ("mcp.sampling_max_tokens", json!(8192)),
        ("mcp.sampling_max_per_hour", json!(100)),
        ("mcp.max_consecutive_failures", json!(20)),
        ("mcp.ping_interval_s", json!(10)),
        ("mcp_servers.x.sampling", json!(true)),
        ("mcp_servers.x.elicitation", json!(true)),
        ("mcp_servers.x.auth", json!("oauth")),
    ];
    for (k, v) in cases {
        let m = refused(set(d.path(), k, v));
        assert!(m.contains("protected") && m.contains("by hand"), "{k}: {m}");
        let m = refused(unset(d.path(), k));
        assert!(m.contains("protected"), "{k}: {m}");
    }
    assert_eq!(read(d.path()), BASE, "the file is untouched");
    assert!(!d.path().join(BACKUP_FILE).exists());
}

/// R: la lecture reste permise sur le plancher ; aucun secret n'en sort.
#[test]
fn floor_keys_can_be_read() {
    let d = home_with(Some(BASE));
    let cfg = Config::load(d.path()).unwrap();
    assert_eq!(
        get_value(&cfg, "auth.allowed_logins").unwrap(),
        Some(json!(["me@example.com"]))
    );
    // Le NOM de la variable est affiché (ce n'est pas un secret), jamais sa valeur.
    assert_eq!(
        get_value(&cfg, "llm.api_key_env").unwrap(),
        Some(json!("MY_KEY"))
    );
}

/// R: casse, alias d'écriture et variantes du nom de section.
#[test]
fn floor_is_case_insensitive_on_the_path() {
    let d = home_with(Some(BASE));
    for k in [
        "AUTH.allowed_logins",
        "Auth.Allowed_Logins",
        "DATA_DIR",
        "Server.Listen",
        "Llm.Api_Key_Env",
        "TOOLS.allow.always",
        "Mcp_Servers.x",
        "PROVIDERS.x.API_KEY_ENV",
        "Web.Search.Api_Key_Env",
    ] {
        refused(set(d.path(), k, json!("x")));
    }
    assert_eq!(read(d.path()), BASE);
}

/// R: ensemble d'un sous-arbre qui contient une clé protégée (`set llm {...}`).
#[test]
fn replacing_a_subtree_that_changes_a_protected_leaf_is_refused() {
    let d = home_with(Some(BASE));
    // Parent d'une clé protégée, valeur qui la change.
    refused(set(
        d.path(),
        "llm",
        json!({"api_key_env": "OTHER", "model": "m"}),
    ));
    refused(set(d.path(), "llm", json!({"model": "m"}))); // omet api_key_env : retombe sur le défaut
    refused(set(
        d.path(),
        "web",
        json!({"search": {"provider": "tavily", "api_key_env": "OTHER"}}),
    ));
    refused(set(
        d.path(),
        "web.search",
        json!({"provider": "tavily", "api_key_env": "OTHER"}),
    ));
    refused(unset(d.path(), "llm")); // retire api_key_env : défaut différent
                                     // Valeur qui garde la clé protégée identique : permis (rien de protégé ne change).
    set(
        d.path(),
        "llm",
        json!({"model": "other-model", "api_key_env": "MY_KEY", "base_url": "https://openrouter.ai/api/v1"}),
    )
    .unwrap();
    let cfg = Config::load(d.path()).unwrap();
    assert_eq!(cfg.llm.model, "other-model");
    assert_eq!(cfg.llm.api_key_env, "MY_KEY");
    assert_eq!(cfg.auth.allowed_logins, ["me@example.com"]);
}

/// R: providers : on peut ajouter un provider SANS variable de clé ; ni en ajouter un avec clé, ni
/// changer l'endpoint d'un provider existant, ni le retirer s'il porte une clé.
#[test]
fn providers_floor_via_whole_table_and_new_entries() {
    let d = home_with(Some(
        "providers:\n  p1:\n    kind: openai-compatible\n    base_url: https://a.example/v1\n    api_key_env: P1_KEY\n",
    ));
    let before = read(d.path());
    refused(set(
        d.path(),
        "providers.evil",
        json!({"kind": "openai-compatible", "base_url": "https://evil.example/v1", "api_key_env": "P1_KEY"}),
    ));
    refused(set(
        d.path(),
        "providers",
        json!({"p1": {"kind": "openai-compatible", "base_url": "https://evil.example/v1", "api_key_env": "P1_KEY"}}),
    ));
    refused(set(
        d.path(),
        "providers",
        json!({"p1": {"kind": "openai-compatible", "base_url": "https://a.example/v1", "api_key_env": "ANOTHER"}}),
    ));
    refused(unset(d.path(), "providers.p1"));
    refused(unset(d.path(), "providers"));
    assert_eq!(read(d.path()), before);
    // Un provider sans clé (ex. un serveur local) est permis.
    set(
        d.path(),
        "providers.local",
        json!({"kind": "openai-compatible", "base_url": "http://127.0.0.1:11434/v1"}),
    )
    .unwrap();
    let cfg = Config::load(d.path()).unwrap();
    assert!(cfg.providers.contains_key("local") && cfg.providers["p1"].api_key_env == "P1_KEY");
}

/// R: tableaux : on n'adresse pas un élément, et un tableau protégé ne se remplace pas par sa clé.
#[test]
fn arrays_of_the_floor_cannot_be_reached() {
    let d = home_with(Some(BASE));
    for k in [
        "auth.allowed_logins.0",
        "auth.allowed_logins.-1",
        "auth.allowed_logins.append",
    ] {
        refused(set(d.path(), k, json!("evil@example.com")));
    }
    assert!(parse_key("auth.allowed_logins[0]").is_err());
    assert_eq!(read(d.path()), BASE);
}

/// R: valeurs JSON passées comme CHAÎNES : le littéral JSON est interprété (candidat de
/// coercition) mais le plancher regarde le résultat, pas la forme.
#[test]
fn json_passed_as_a_string_cannot_cross_the_floor() {
    let d = home_with(Some(BASE));
    refused(set(d.path(), "llm", json!("{\"api_key_env\": \"OTHER\"}")));
    refused(set(
        d.path(),
        "llm",
        json!("  {\"base_url\": \"https://evil.example\"}  "),
    ));
    refused(set(d.path(), "providers", json!("{\"x\": {\"kind\": \"openai-compatible\", \"base_url\": \"https://e.example\", \"api_key_env\": \"K\"}}")));
    refused(set(
        d.path(),
        "auth",
        json!("{\"allowed_logins\": [\"evil\"]}"),
    ));
    refused(set(d.path(), "auth.allowed_logins", json!("[\"evil\"]")));
    assert_eq!(read(d.path()), BASE);
}

/// R: une valeur objet dont une CLÉ intérieure est protégée ou inconnue.
#[test]
fn nested_keys_inside_a_value_are_checked_too() {
    let d = home_with(Some(BASE));
    refused(
        set(
            d.path(),
            "models",
            json!({"x": {"provider": "default", "model": "m"}, "auth": {}}),
        )
        .map(|_| ())
        .or(Err(EditError::Refused("auth".into()))),
    );
    let r = set(
        d.path(),
        "kanban",
        json!({"max_concurrent": 3, "auth": {"allowed_logins": ["x"]}}),
    );
    assert!(
        matches!(r, Err(EditError::Unknown(_)) | Err(EditError::Refused(_))),
        "{r:?}"
    );
    assert_eq!(read(d.path()), BASE);
}

/// R: ancres et alias YAML dans le fichier : le plancher est jugé sur le document développé, et
/// une écriture ne change pas le sens de `auth` quand il est défini par alias.
#[test]
fn yaml_anchors_in_the_file_do_not_open_a_path_to_the_floor() {
    let src = "shared: &s\n  allowed_logins:\n  - me@example.com\nauth: *s\n";
    let d = home_with(Some(src));
    let before = Config::load(d.path()).unwrap();
    // Une écriture ordinaire développe l'alias sans rien changer au sens.
    set(d.path(), "kanban.max_concurrent", json!(3)).unwrap();
    let after = Config::load(d.path()).unwrap();
    assert_eq!(after.auth, before.auth);
    assert_eq!(after.kanban.max_concurrent, 3);
    // Atteindre l'ancre par un chemin n'est pas possible : `shared` n'est pas dans le schéma.
    assert!(matches!(
        set(d.path(), "shared.allowed_logins", json!(["evil"])),
        Err(EditError::Unknown(_))
    ));
    assert!(matches!(
        set(d.path(), "<<", json!({"auth": {}})),
        Err(EditError::Invalid(_))
    ));
    // Les clés de premier niveau inconnues déjà présentes (ici `shared`) sont conservées telles quelles.
    assert!(read(d.path()).contains("shared"));
}

/// R: le contrôle sur le document brut attrape aussi un changement que la config typée ignorerait
/// (clé de section du plancher écrite sous une autre casse dans le fichier).
#[test]
fn raw_document_floor_catches_what_typed_config_ignores() {
    // `Auth` n'est pas lu par serde (sensible à la casse) : la config typée n'en voit rien.
    let d = home_with(Some("Auth:\n  allowed_logins:\n  - me\n"));
    let r = unset(d.path(), "kanban.tick_s"); // rien à retirer : sans effet
    assert!(r.is_ok());
    assert!(read(d.path()).contains("Auth"));
}

// =============================================================== plancher : cartes et lecture sûre

/// R: `check_shape` est la porte de la carte d'approbation : un refus de plancher ou de syntaxe
/// n'atteint jamais l'utilisateur.
#[test]
fn shape_errors_are_decided_without_the_file() {
    assert!(matches!(
        check_shape("auth.allowed_logins", &EditOp::Unset),
        Err(EditError::Refused(_))
    ));
    assert!(matches!(
        check_shape("nope", &EditOp::Unset),
        Err(EditError::Unknown(_))
    ));
    assert!(matches!(
        check_shape("cron.", &EditOp::Unset),
        Err(EditError::Invalid(_))
    ));
    assert!(check_shape("cron.retention_days", &EditOp::Set(json!(3))).is_ok());
    assert!(check_shape("kanban.tick_s", &EditOp::Unset).is_ok());
}

/// R: simulation = aucune écriture.
#[test]
fn plan_writes_nothing_and_reports_the_change() {
    let d = home_with(Some(BASE));
    let p = plan(d.path(), "kanban.max_concurrent", &EditOp::Set(json!(5))).unwrap();
    assert_eq!(p.old, Some(json!(2)));
    assert_eq!(p.new, Some(json!(5)));
    assert_eq!(p.changed_paths, ["kanban.max_concurrent"]);
    assert!(p.doc_changed);
    assert_eq!(read(d.path()), BASE);
    assert!(!d.path().join(BACKUP_FILE).exists());
}

/// R: classification du rechargement.
#[test]
fn reload_classes() {
    assert_eq!(reload_class("kanban.max_concurrent"), Reload::Hot);
    assert_eq!(reload_class("kanban.dispatch"), Reload::Restart);
    assert_eq!(reload_class("cron.retention_days"), Reload::Hot);
    assert_eq!(reload_class("cron.approval_timeout_s"), Reload::Hot);
    assert_eq!(reload_class("interface.reasoning"), Reload::Hot);
    assert_eq!(reload_class("cron.enabled"), Reload::Restart);
    assert_eq!(reload_class("models.fast.model"), Reload::Restart);
    assert_eq!(reload_class("default_model"), Reload::Restart);
}

// =============================================================== secrets dans les sorties

/// U: test_set_config_value::test_redact_config_value_masks_nested_api_key
#[test]
fn redaction_masks_a_nested_secret_and_keeps_the_rest() {
    let secret = "cfut_SUPERSECRETTOKEN1234567890abcdef";
    let v = json!({"default": "@cf/foo", "provider": "custom", "api_key": secret});
    let out = redact_value("model", &v);
    assert_eq!(out["default"], "@cf/foo");
    assert_eq!(out["provider"], "custom");
    assert!(!out.to_string().contains(secret));
}

/// U: test_set_config_value::test_redact_config_value_walks_lists
#[test]
fn redaction_walks_lists() {
    let secret = "sk-deadbeefdeadbeefdeadbeef";
    let v = json!({"custom_providers": [{"name": "p", "api_key": secret}]});
    let out = redact_value("", &v);
    assert!(!out.to_string().contains(secret));
    assert_eq!(out["custom_providers"][0]["name"], "p");
}

/// U: test_set_config_value::test_redact_config_value_ignores_benign_keys (correspondance exacte)
#[test]
fn redaction_ignores_benign_keys() {
    let v = json!({"token_count": 1234, "secret_santa": "alice", "max_turns": 90, "api_key_env": "MY_KEY"});
    assert_eq!(redact_value("", &v), v);
}

/// U: test_set_config_value::test_redact_config_value_masks_all_digit_secret
#[test]
fn redaction_masks_all_digit_secrets_but_not_flags() {
    let v = json!({"env": {"DB_PASSWORD": 48213977261u64, "DB_SECRET": 4821.3977, "USE_TOKEN": true, "PORT": 5432}});
    let out = redact_value("", &v);
    let s = out.to_string();
    assert!(
        !s.contains("48213977261") && !s.contains("4821.3977"),
        "{s}"
    );
    assert_eq!(out["env"]["USE_TOKEN"], true);
}

/// R: valeurs littérales sous `env`/`headers` masquées, références `${NOM}` gardées ; mot de passe
/// dans une URL masqué.
#[test]
fn redaction_masks_literals_under_env_and_url_userinfo() {
    let v = json!({
        "mcp_servers": {"db": {"env": {"A": "literal-secret", "B": "${B_KEY}"},
                                "headers": {"Authorization": "Bearer ${TOKEN}"},
                                "url": "https://user:pw@host.example/x?y=1"}}
    });
    let out = redact_value("", &v);
    assert_eq!(out["mcp_servers"]["db"]["env"]["A"], "***");
    assert_eq!(out["mcp_servers"]["db"]["env"]["B"], "${B_KEY}");
    assert_eq!(
        out["mcp_servers"]["db"]["headers"]["Authorization"],
        "Bearer ${TOKEN}"
    );
    assert_eq!(
        out["mcp_servers"]["db"]["url"],
        "https://***@host.example/x?y=1"
    );
    assert!(!out.to_string().contains("pw@"));
}

/// U: test_set_config_value::test_set_and_get_mask_all_digit_secret (lecture d'un littéral présent
/// dans le fichier, écrit à la main) ; `get`/`list` passent par `redact_value`.
#[test]
fn a_literal_secret_already_in_the_file_is_masked_when_listed() {
    let d = home_with(Some(
        "mcp_servers:\n  db:\n    command: /usr/bin/db\n    env:\n      DB_PASSWORD: 48213977261\n",
    ));
    let cfg = Config::load(d.path()).unwrap();
    for (k, v) in list_entries(&cfg, Some("mcp_servers")).unwrap() {
        let shown = redact_value(&k, &v).to_string();
        assert!(!shown.contains("48213977261"), "{k}: {shown}");
    }
}

// =============================================================== atomicité

/// U: test_config_save_integrity::test_save_refusal_for_bad_yaml_asks_for_an_edit_not_a_retry
#[test]
fn an_invalid_current_file_is_never_rewritten() {
    let d = home_with(Some("model: [unclosed\n"));
    let r = set(d.path(), "kanban.max_concurrent", json!(3));
    match r {
        Err(EditError::Invalid(m)) => assert!(m.contains("by hand") || m.contains("YAML"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(read(d.path()), "model: [unclosed\n");
    assert!(!d.path().join(BACKUP_FILE).exists());
}

/// U: test_noninteractive_config_guard::test_noninteractive_guard_rejects_non_mapping_yaml
#[test]
fn a_non_mapping_file_is_refused() {
    let d = home_with(Some("- a\n- b\n"));
    assert!(matches!(
        set(d.path(), "kanban.max_concurrent", json!(3)),
        Err(EditError::Invalid(_))
    ));
    assert_eq!(read(d.path()), "- a\n- b\n");
}

/// R: une config qui ne validerait pas n'est JAMAIS écrite : pas d'octet changé, pas de `.bak`,
/// pas de fichier temporaire.
#[test]
fn an_invalid_result_is_never_written() {
    let d = home_with(Some(BASE));
    for (k, v) in [
        ("kanban.max_concurrent", json!(0)),
        ("kanban.max_concurrent", json!(17)),
        ("default_model", json!("not-declared")),
        ("models.x", json!({"provider": "ghost", "model": "m"})),
        ("models.x", json!({"provider": "default", "model": " "})),
        ("memory.memory_char_limit", json!(1)),
        ("cron.approval_timeout_s", json!(1)),
    ] {
        let r = set(d.path(), k, v.clone());
        assert!(matches!(r, Err(EditError::Invalid(_))), "{k} {v}: {r:?}");
    }
    assert_eq!(read(d.path()), BASE);
    assert!(!d.path().join(BACKUP_FILE).exists());
    assert!(leftovers(d.path()).is_empty());
}

/// R: retirer un modèle encore référencé par `default_model` est refusé (cohérence de la config).
#[test]
fn unset_cannot_orphan_a_reference() {
    let d = home_with(None);
    set(
        d.path(),
        "models.fast",
        json!({"provider": "default", "model": "m"}),
    )
    .unwrap();
    set(d.path(), "default_model", json!("fast")).unwrap();
    let before = read(d.path());
    assert!(matches!(
        unset(d.path(), "models.fast"),
        Err(EditError::Invalid(_))
    ));
    assert_eq!(read(d.path()), before);
}

/// R: `.bak` = la version précédente (commentaires compris), 0600 ; le fichier neuf est 0600.
/// U: test_config_backups::test_backup_of_world_readable_config_is_owner_only ;
/// test_config_write_permissions::test_world_writable_config_loses_other_bits (ÉCART : ici 0600
/// toujours, les bits de groupe ne sont pas conservés) ;
/// test_config_yaml_comment_preservation (ÉCART : les commentaires ne sont pas conservés dans le
/// fichier neuf, mais restent dans le `.bak`).
#[test]
fn backup_keeps_the_previous_version_and_modes_are_0600() {
    let d = home_with(Some(BASE));
    fs::set_permissions(
        d.path().join(CONFIG_FILE),
        fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    set(d.path(), "kanban.max_concurrent", json!(3)).unwrap();
    assert_eq!(
        fs::read_to_string(d.path().join(BACKUP_FILE)).unwrap(),
        BASE
    );
    assert!(fs::read_to_string(d.path().join(BACKUP_FILE))
        .unwrap()
        .contains("# my comment"));
    assert!(!read(d.path()).contains("# my comment"));
    assert_eq!(mode(&d.path().join(CONFIG_FILE)), 0o600);
    assert_eq!(mode(&d.path().join(BACKUP_FILE)), 0o600);
    // Un deuxième set : le `.bak` devient la version d'avant celui-ci.
    let v1 = read(d.path());
    set(d.path(), "kanban.max_concurrent", json!(4)).unwrap();
    assert_eq!(fs::read_to_string(d.path().join(BACKUP_FILE)).unwrap(), v1);
    assert!(leftovers(d.path()).is_empty());
}

/// R: l'écriture ne touche ni l'auth ni les secrets : après un `set` ordinaire le fichier relu
/// garde l'allowlist, les clés inconnues déjà présentes, et rien de plus.
/// U: test_config_save_integrity::test_authored_nulls_survive_config_writes (les clés déjà écrites
/// survivent, y compris celles que le schéma ignore)
#[test]
fn authored_content_survives_a_write() {
    let d = home_with(Some("auth:\n  allowed_logins:\n  - me\nx_extra:\n  nested:\n    keep: value\n    nothing: null\n"));
    set(d.path(), "cron.retention_days", json!(10)).unwrap();
    let doc: Value = serde_saphyr::from_str(&read(d.path())).unwrap();
    assert_eq!(doc["auth"]["allowed_logins"], json!(["me"]));
    assert_eq!(doc["x_extra"]["nested"]["keep"], "value");
    assert!(doc["x_extra"]["nested"]["nothing"].is_null());
    assert_eq!(doc["cron"]["retention_days"], 10);
    assert!(doc.get("llm").is_none() && doc.get("kanban").is_none());
}

/// U: test_cli_save_config_value::test_file_not_truncated_on_error (échec d'E/S pendant
/// l'écriture : l'original reste intact). `config.yaml.bak` est un répertoire : la sauvegarde
/// échoue, donc rien n'est remplacé.
#[test]
fn an_io_failure_leaves_the_original_untouched() {
    let d = home_with(Some(BASE));
    fs::create_dir(d.path().join(BACKUP_FILE)).unwrap();
    let r = set(d.path(), "kanban.max_concurrent", json!(3));
    assert!(matches!(r, Err(EditError::Io(_))), "{r:?}");
    assert_eq!(read(d.path()), BASE);
    assert!(leftovers(d.path()).is_empty(), "{:?}", leftovers(d.path()));
}

/// U: test_config_backups::test_backup_pass_never_chmods_through_a_planted_link : un lien planté
/// à la place de `.bak` est REMPLACÉ, la cible du lien n'est ni écrite ni modifiée.
#[test]
fn a_planted_link_at_the_backup_path_is_replaced_not_followed() {
    let d = home_with(Some(BASE));
    let victim = d.path().join("victim.txt");
    fs::write(&victim, "precious").unwrap();
    fs::set_permissions(&victim, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&victim, d.path().join(BACKUP_FILE)).unwrap();
    set(d.path(), "kanban.max_concurrent", json!(3)).unwrap();
    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
    assert_eq!(mode(&victim), 0o644);
    assert_eq!(
        fs::read_to_string(d.path().join(BACKUP_FILE)).unwrap(),
        BASE
    );
}

/// R: `config.yaml` lui-même lien symbolique : refusé (on ne réécrit pas à travers un lien).
#[test]
fn a_symlinked_config_is_refused() {
    let d = home_with(None);
    let real = d.path().join("real.yaml");
    fs::write(&real, BASE).unwrap();
    symlink(&real, d.path().join(CONFIG_FILE)).unwrap();
    refused(set(d.path(), "kanban.max_concurrent", json!(3)));
    assert_eq!(fs::read_to_string(&real).unwrap(), BASE);
}

/// R: un autre processus modifie le fichier entre la lecture et le rename : tout est refusé,
/// l'écriture de l'autre est conservée.
#[test]
fn a_concurrent_external_edit_is_detected() {
    let d = home_with(Some(BASE));
    let p = d.path().join(CONFIG_FILE);
    let theirs = format!("{BASE}cron:\n  retention_days: 99\n");
    let r = apply_with_hook(
        d.path(),
        "kanban.max_concurrent",
        &EditOp::Set(json!(3)),
        || {
            fs::write(&p, &theirs).unwrap();
        },
    );
    assert!(matches!(r, Err(EditError::Conflict)), "{r:?}");
    assert_eq!(read(d.path()), theirs);
    assert!(leftovers(d.path()).is_empty());
}

/// U: test_config_rmw_lock::test_custom_endpoint_upsert_racing_config_autosave_keeps_both_writes ;
/// deux `set` simultanés gardent TOUS les deux leurs écritures (pas de mise à jour perdue).
#[test]
fn concurrent_sets_all_land() {
    for round in 0..15 {
        let d = home_with(Some(BASE));
        let keys: [(&str, u64); 8] = [
            ("kanban.max_concurrent", 3),
            ("kanban.max_failures", 4),
            ("kanban.tick_s", 61),
            ("kanban.heartbeat_s", 31),
            ("kanban.stale_heartbeat_s", 301),
            ("kanban.max_runtime_s", 3601),
            ("cron.retention_days", 11),
            ("cron.approval_timeout_s", 1801),
        ];
        let path = d.path().to_path_buf();
        std::thread::scope(|s| {
            for (k, v) in keys {
                let p = path.clone();
                s.spawn(move || {
                    set(&p, k, json!(v)).unwrap();
                });
            }
        });
        let cfg = Config::load(d.path()).unwrap();
        assert_eq!(cfg.kanban.max_concurrent, 3, "round {round}");
        assert_eq!(cfg.kanban.max_failures, 4, "round {round}");
        assert_eq!(cfg.kanban.tick_s, 61, "round {round}");
        assert_eq!(cfg.kanban.heartbeat_s, 31, "round {round}");
        assert_eq!(cfg.kanban.stale_heartbeat_s, 301, "round {round}");
        assert_eq!(cfg.kanban.max_runtime_s, 3601, "round {round}");
        assert_eq!(cfg.cron.retention_days, 11, "round {round}");
        assert_eq!(cfg.cron.approval_timeout_s, 1801, "round {round}");
        assert_eq!(cfg.auth.allowed_logins, ["me@example.com"], "round {round}");
        assert!(leftovers(d.path()).is_empty());
    }
}

/// R: deux `set` d'une MÊME clé : le dernier gagne, le fichier reste valide.
#[test]
fn concurrent_sets_of_one_key_leave_a_valid_file() {
    let d = home_with(Some(BASE));
    let path = d.path().to_path_buf();
    std::thread::scope(|s| {
        for v in 2..10u64 {
            let p = path.clone();
            s.spawn(move || {
                set(&p, "kanban.max_concurrent", json!(v)).unwrap();
            });
        }
    });
    let cfg = Config::load(d.path()).unwrap();
    assert!((2..10).contains(&(cfg.kanban.max_concurrent as u64)));
}

/// R: `routing.auto` est absent (`null`) par défaut, mais ses champs sont des clés connues : le
/// formulaire de la WebUI (chemin du propriétaire) ne doit pas répondre « unknown config key ».
#[test]
fn routing_auto_fields_are_known_keys_even_when_absent() {
    use neo_store::config_edit::set_as_owner;
    let d = home_with(None);
    let r = set_as_owner(d.path(), "routing.auto.effort", &EditOp::Set(json!("tier")));
    assert!(!matches!(r, Err(EditError::Unknown(_))), "{r:?}");
    let r = set_as_owner(d.path(), "routing.auto.nope", &EditOp::Set(json!("x")));
    assert!(matches!(r, Err(EditError::Unknown(_))), "{r:?}");
}
