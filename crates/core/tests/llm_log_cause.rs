//! `LlmError::log_cause` : la cause d'un échec du provider pour le journal, en vocabulaire FIXE.
//! Jamais le texte de l'erreur, qui peut porter un corps de réponse, une URL ou une clé.

use neo_core::llm::{ErrorClass, FallbackReason, LlmError};

#[test]
fn each_failure_has_a_fixed_cause() {
    let cases = [
        (LlmError::Network("x".into()), "network"),
        (LlmError::Timeout("x".into()), "timeout"),
        (
            LlmError::NotAllowed("some-model".into()),
            "model_not_allowed",
        ),
        (LlmError::Decode("x".into()), "decode"),
        (LlmError::Truncated, "stream_truncated"),
        (
            LlmError::Status {
                code: 429,
                class: ErrorClass::RateLimited,
                detail: Default::default(),
            },
            "rate_limit",
        ),
        (
            LlmError::Status {
                code: 503,
                class: ErrorClass::Server,
                detail: Default::default(),
            },
            "server_error",
        ),
        (
            LlmError::Status {
                code: 400,
                class: ErrorClass::ContextExceeded,
                detail: Default::default(),
            },
            "context_exceeded",
        ),
        (
            LlmError::Status {
                code: 401,
                class: ErrorClass::Auth,
                detail: Default::default(),
            },
            "auth",
        ),
        (
            LlmError::Status {
                code: 422,
                class: ErrorClass::Other,
                detail: Default::default(),
            },
            "http_4xx",
        ),
        (
            LlmError::FallbackExhausted {
                models: vec!["default".into(), "repli-1".into()],
                last: FallbackReason::RateLimit,
            },
            "fallback_exhausted tried=2 last=rate_limit",
        ),
    ];
    for (e, want) in cases {
        assert_eq!(e.log_cause(), want, "{e:?}");
    }
    // Never an exact status code: the log carries fixed texts only.
    let none = LlmError::Status {
        code: 502,
        class: ErrorClass::Server,
        detail: Default::default(),
    }
    .log_cause();
    assert!(!none.chars().any(|c| c.is_ascii_digit()), "{none}");
}

#[test]
fn a_cause_never_carries_the_error_text() {
    let secret = "sk-or-v1-SECRET https://api.example.com/v1 {\"error\":\"body\"}";
    for e in [
        LlmError::Network(secret.into()),
        LlmError::Timeout(secret.into()),
        LlmError::Decode(secret.into()),
        LlmError::NotAllowed(secret.into()),
    ] {
        let cause = e.log_cause();
        assert!(
            !cause.contains("SECRET") && !cause.contains("example") && !cause.contains("body"),
            "{cause}"
        );
    }
}
