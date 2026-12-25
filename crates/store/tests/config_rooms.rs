//! La section `rooms` (limites du Group Chat) : défauts, bornes, plancher de l'outil `config`.

use neo_store::config::{Config, ConfigError};
use neo_store::config_edit::floor_diff;
use std::fs;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

#[test]
fn rooms_default_to_the_limits_the_server_always_had() {
    let r = Config::default().rooms;
    assert_eq!(
        (
            r.enabled,
            r.max_concurrent_turns,
            r.max_pending_per_room,
            r.max_rounds
        ),
        (true, 3, 20, 6)
    );
    assert_eq!(
        (r.max_member_messages, r.max_members, r.max_turns_per_day),
        (30, 12, 0)
    );
    assert_eq!(load_yaml("llm: {}\n").unwrap().rooms, r);
}

#[test]
fn rooms_parse_roundtrip_and_are_bounded() {
    let cfg = load_yaml(
        "rooms:\n  enabled: false\n  max_concurrent_turns: 2\n  max_rounds: 1\n  max_turns_per_day: 500\n",
    )
    .unwrap();
    assert!(!cfg.rooms.enabled);
    assert_eq!(
        (
            cfg.rooms.max_concurrent_turns,
            cfg.rooms.max_rounds,
            cfg.rooms.max_turns_per_day
        ),
        (2, 1, 500)
    );
    let dir = tempfile::tempdir().unwrap();
    cfg.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
    for (key, bad) in [
        ("max_concurrent_turns", "0"),
        ("max_concurrent_turns", "9"),
        ("max_pending_per_room", "0"),
        ("max_pending_per_room", "101"),
        ("max_rounds", "0"),
        ("max_rounds", "21"),
        ("max_member_messages", "0"),
        ("max_member_messages", "101"),
        ("max_members", "0"),
        ("max_members", "13"),
        ("max_turns_per_day", "1000001"),
    ] {
        assert!(
            matches!(
                load_yaml(&format!("rooms:\n  {key}: {bad}\n")),
                Err(ConfigError::Invalid(m)) if m.contains(&format!("rooms.{key}"))
            ),
            "{key}: {bad}"
        );
    }
    assert!(load_yaml("rooms:\n  depth: 2\n").is_err(), "unknown key");
}

#[test]
fn the_rooms_limits_are_at_the_floor_of_the_config_tool() {
    let old = Config::default();
    let mut new = old.clone();
    assert_eq!(floor_diff(&old, &new), None);
    new.rooms.max_turns_per_day = 1;
    assert_eq!(floor_diff(&old, &new).as_deref(), Some("rooms"));
}
