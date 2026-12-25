//! Métadonnées de modèle : cas portés de `tests/agent/test_model_metadata.py` (partie hors réseau).
use neo_core::model_meta::*;

fn ctx(model: &str) -> u64 {
    resolve_meta(model, &ExplicitMeta::default()).context_window
}

#[test]
fn empty_model_uses_the_default() {
    // test_empty_model_uses_fallback_context
    assert_eq!(ctx(""), DEFAULT_CONTEXT_WINDOW);
    assert_eq!(
        resolve_meta("", &Default::default()).context_source,
        MetaSource::Default
    );
}

#[test]
fn the_longest_key_wins_over_its_family() {
    // DEFAULT_CONTEXT_LENGTHS : « gpt-5.4-mini » (400k) avant « gpt-5 » (400k), « gpt-4.1 » avant « gpt-4 »
    assert_eq!(ctx("gpt-4.1-mini"), 1_047_576);
    assert_eq!(ctx("gpt-4o"), 128_000);
    assert_eq!(ctx("grok-4.6"), 500_000);
    assert_eq!(ctx("grok-2-vision"), 8192);
    assert_eq!(ctx("claude-sonnet-4-6"), 1_000_000);
    assert_eq!(ctx("claude-3-haiku"), 200_000);
}

#[test]
fn provider_prefix_date_suffix_and_variants_are_absorbed() {
    assert_eq!(ctx("openai/gpt-4.1-2025-04-14"), 1_047_576);
    assert_eq!(ctx("anthropic/claude-sonnet-4.6"), 1_000_000);
    assert_eq!(ctx("openai:gpt-4.1"), 1_047_576);
    // test_variant_matches_base_but_real_sku_keeps_own_window
    for v in ["nitro", "floor", "exacto", "online"] {
        assert_eq!(ctx(&format!("x-ai/grok-4.6:{v}")), ctx("x-ai/grok-4.6"));
        assert_eq!(ctx(&format!("x-ai/grok-4.6:{v}")), 500_000);
    }
    assert_eq!(
        normalize_model_id("x-ai/grok-4.6:free"),
        "x-ai/grok-4.6:free"
    );
    // les points valent des tirets (Nous : claude-opus-4-6, OpenRouter : claude-opus-4.6)
    assert_eq!(ctx("claude-opus-4.6"), ctx("claude-opus-4-6"));
}

#[test]
fn strip_provider_prefix_cases() {
    // TestStripProviderPrefix
    assert_eq!(normalize_model_id("openrouter:foo"), "foo");
    assert_eq!(normalize_model_id("http://x:1/v1"), "http://x:1/v1");
    assert_eq!(normalize_model_id("acme:foo"), "acme:foo");
    assert_eq!(normalize_model_id("local:qwen:0.5b"), "qwen:0.5b");
    assert_eq!(normalize_model_id("openai:latest"), "openai:latest");
    assert_eq!(normalize_model_id("qwen:0.5b"), "qwen:0.5b");
}

#[test]
fn solar_ids_match_only_on_an_id_boundary() {
    // test_upstage_solar_ids_match_legacy_keys_only_on_an_id_boundary
    let family = ctx("solar-foo");
    assert!(family > 128_000);
    for m in [
        "solar-mini4",
        "solar-pro4",
        "upstage/solar-mini4",
        "solar-mini12",
    ] {
        assert_eq!(ctx(m), family, "{m}");
    }
    assert_eq!(ctx("solar-mini-250422"), ctx("solar-mini"));
    assert_eq!(ctx("upstage/solar-pro-3"), ctx("solar-pro3"));
    assert_eq!(ctx("solar-pro3-260323"), ctx("solar-pro3"));
    assert!(ctx("solar-mini") < MINIMUM_CONTEXT_LENGTH);
    assert_ne!(ctx("ft:solar-news-correction"), family);
}

#[test]
fn config_beats_table_and_bad_values_are_ignored() {
    let e = ExplicitMeta {
        context_window: Some(32_000),
        max_output_tokens: Some(4096),
        supports_vision: Some(true),
        ..Default::default()
    };
    let m = resolve_meta("gpt-4.1", &e);
    assert_eq!(
        (m.context_window, m.context_source),
        (32_000, MetaSource::Config)
    );
    assert_eq!(m.max_output_tokens, Some(4096));
    assert!(m.supports_vision && m.supports_tools && !m.supports_reasoning);
    // test_non_positive_lengths : une valeur hors plage retombe sur la table
    for bad in [0u64, 10, 99_999_999] {
        let m = resolve_meta(
            "gpt-4.1",
            &ExplicitMeta {
                context_window: Some(bad),
                ..Default::default()
            },
        );
        assert_eq!(
            (m.context_window, m.context_source),
            (1_047_576, MetaSource::Table)
        );
    }
}
