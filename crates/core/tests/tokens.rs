//! Estimation de tokens : `test_cjk_token_estimation.py`, `TestEstimateTokensRough`,
//! `test_estimator_parity.py` (partie hors cache), ancre sur l'usage réel.
use neo_core::llm::ChatMessage;
use neo_core::tokens::*;
use serde_json::json;

fn m(role: &str, c: &str) -> ChatMessage {
    ChatMessage {
        role: role.into(),
        content: c.into(),
        tool_calls: None,
        tool_call_id: None,
    }
}

#[test]
fn text_estimates() {
    assert_eq!(estimate_text(""), 0);
    assert_eq!(estimate_text("a"), 1); // le plafond évite 0
    assert_eq!(estimate_text("abcd"), 1);
    assert_eq!(estimate_text("abcde"), 2);
    // CJK : ~1 token par caractère (test_message_estimate_counts_korean_content_as_token_dense)
    assert!(estimate_message(&m("user", &format!("압축 테스트 {}", "가".repeat(1000)))) >= 1000);
    // cyrillique : 2 octets par caractère, donc ~chars/2
    assert_eq!(estimate_text(&"я".repeat(100)), 50);
    // référence caractère par caractère
    let mixed = "héllo 世界 привет abc";
    let (mut dense, mut bytes) = (0u64, 0u64);
    for c in mixed.chars() {
        if is_cjk_dense(c) {
            dense += 1
        } else {
            bytes += c.len_utf8() as u64
        }
    }
    assert_eq!(estimate_text(mixed), dense + bytes.div_ceil(4));
}

#[test]
fn tool_call_message_counts_even_without_content() {
    let mut a = m("assistant", "");
    a.tool_calls = Some(json!([{"id":"1","function":{"name":"terminal","arguments":"{}"}}]));
    assert!(estimate_message(&a) > MESSAGE_OVERHEAD_TOKENS);
}

#[test]
fn tools_are_priced_on_name_description_and_parameters() {
    let d = json!({"type":"function","function":{"name":"read_file","description":"Read a file","parameters":{"type":"object","properties":{"path":{"type":"string"}}}}});
    assert!(estimate_tools(std::slice::from_ref(&d)) > 10);
    assert_eq!(estimate_tools(&[]), 0);
}

#[test]
fn provider_usage_is_the_reference_when_it_exists() {
    let msgs = vec![
        m("user", "q1"),
        m("assistant", "a1"),
        m("user", &"x".repeat(400)),
    ];
    let (e, src) = estimate_with_anchor(None, "sys", &msgs, &[]);
    assert_eq!(src, EstimateSource::Estimated);
    assert_eq!(e, estimate_request("sys", &msgs, &[]));
    // l'ancre couvrait 1 message (user q1) : prompt + completion (la réponse) + ce qui suit
    let a = UsageAnchor {
        prompt: 5000,
        completion: 7,
        messages: 1,
    };
    let (e, src) = estimate_with_anchor(Some(a), "sys", &msgs, &[]);
    assert_eq!(src, EstimateSource::Provider);
    assert_eq!(e, 5007 + estimate_message(&msgs[2]));
    // une ancre qui dépasse l'historique, ou sans prompt, est ignorée
    for bad in [
        UsageAnchor {
            prompt: 5000,
            completion: 7,
            messages: 9,
        },
        UsageAnchor {
            prompt: 0,
            completion: 7,
            messages: 1,
        },
    ] {
        assert_eq!(
            estimate_with_anchor(Some(bad), "sys", &msgs, &[]).1,
            EstimateSource::Estimated
        );
    }
}
