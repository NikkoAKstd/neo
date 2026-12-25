//! Section `compression`, métadonnées de modèle de `models.*`, usage par session.
use std::fs;

use neo_store::config::{Config, ConfigError, CONFIG_FILE};
use neo_store::config_edit::{apply, EditOp};
use neo_store::{NewSession, Store};
use serde_json::json;

fn load(yaml: &str) -> Result<Config, ConfigError> {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("config.yaml"), yaml).unwrap();
    Config::load(d.path())
}

#[test]
fn compression_defaults_match_upstream_and_are_on() {
    let c = Config::default().compression;
    assert!(c.enabled);
    assert_eq!(
        (c.threshold, c.protect_last_turns, c.min_messages_between),
        (0.5, 2, 8)
    );
    let p = load("compression:\n  threshold: 0.7\n  protect_last_turns: 3\n  enabled: false\n")
        .unwrap();
    assert!(!p.compression.enabled);
    assert_eq!(p.compression.threshold, 0.7);
}

#[test]
fn compression_keys_are_validated() {
    for bad in [
        "threshold: 0.05",
        "threshold: 1.5",
        "protect_last_turns: 0",
        "protect_last_turns: 99",
        "min_messages_between: 1",
        "mode: x",
    ] {
        assert!(load(&format!("compression:\n  {bad}\n")).is_err(), "{bad}");
    }
}

#[test]
fn model_metadata_comes_from_config_then_table_then_default() {
    let c = load("models:\n  big: {provider: default, model: acme-x, context_window: 500000, max_output_tokens: 8000, supports_vision: true}\n  plain: {provider: default, model: gpt-4.1}\n  nada: {provider: default, model: zzz}\n").unwrap();
    let big = c.model_meta("big");
    assert_eq!(
        (
            big.context_window,
            big.max_output_tokens,
            big.supports_vision
        ),
        (500_000, Some(8000), true)
    );
    assert_eq!(c.model_meta("plain").context_window, 1_047_576);
    assert_eq!(c.model_meta("nada").context_window, 128_000);
    // l'identifiant brut d'une session ancienne retrouve son entrée déclarée
    assert_eq!(c.model_meta("acme-x").context_window, 500_000);
    assert_eq!(c.model_meta("never-declared").context_window, 128_000);
}

#[test]
fn model_metadata_ranges() {
    for bad in [
        "context_window: 10",
        "context_window: 99999999",
        "max_output_tokens: 1",
        "context_window: 8000, max_output_tokens: 8000",
    ] {
        let r = load(&format!(
            "models:\n  m: {{provider: default, model: x, {bad}}}\n"
        ));
        assert!(
            matches!(r, Err(ConfigError::Invalid(m)) if m.contains("models.m")),
            "{bad}"
        );
    }
}

#[test]
fn compression_and_model_metadata_are_not_floor_keys() {
    // « ne sont PAS sensibles » : l'outil `config` les écrit (avec carte), le plancher reste intact.
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join(CONFIG_FILE),
        "models:\n  m: {provider: default, model: x}\n",
    )
    .unwrap();
    apply(d.path(), "compression.threshold", &EditOp::Set(json!(0.6))).unwrap();
    apply(d.path(), "compression.enabled", &EditOp::Set(json!(false))).unwrap();
    apply(
        d.path(),
        "models.m.context_window",
        &EditOp::Set(json!(64000)),
    )
    .unwrap();
    assert_eq!(
        Config::load(d.path())
            .unwrap()
            .model_meta("m")
            .context_window,
        64_000
    );
    assert!(apply(d.path(), "compression.threshold", &EditOp::Set(json!(7))).is_err());
    assert!(apply(d.path(), "approvals.mode", &EditOp::Set(json!("off"))).is_err());
    assert!(apply(
        d.path(),
        "providers.x.base_url",
        &EditOp::Set(json!("https://e.example"))
    )
    .is_err());
}

#[tokio::test]
async fn usage_totals_anchor_and_compression_counter() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("h.db")).unwrap();
    let s = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "p".into(),
            tools_json: "[]".into(),
            cwd: None,
            mcp_tools_json: "[]".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        store.session_usage(&s.id).await.unwrap(),
        Default::default()
    );
    store
        .record_session_usage(&s.id, 100, 10, 0, 4)
        .await
        .unwrap();
    store
        .record_session_usage(&s.id, 150, 20, 0, 6)
        .await
        .unwrap();
    let u = store.session_usage(&s.id).await.unwrap();
    assert_eq!(
        (u.input, u.output, u.calls, u.last_prompt, u.anchor_rows),
        (250, 30, 2, 150, Some(6))
    );
    store.note_compression(&s.id).await.unwrap();
    let u = store.session_usage(&s.id).await.unwrap();
    assert_eq!((u.compressions, u.anchor_rows), (1, None));
    store.record_session_usage(&s.id, 5, 1, 0, 2).await.unwrap();
    store.set_session_model(&s.id, "other").await.unwrap();
    assert_eq!(store.session_usage(&s.id).await.unwrap().anchor_rows, None);
    // une session inconnue ne crée rien
    store
        .record_session_usage(&neo_store::SessionId("nope".into()), 1, 1, 0, 1)
        .await
        .unwrap();
}
