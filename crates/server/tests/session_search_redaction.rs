//! Secrets dans le texte dérivé de `session_search`. Cas portés d'upstream :
//! `tests/tools/test_session_search_redaction.py`.
#![cfg(unix)]

mod support;

use neo_server::agent_tools::redact::redact_derived;
use neo_store::{NewMessage, NewSession, Role};
use serde_json::{json, Value};
use support::*;

const SECRETS: [&str; 9] = [
    "sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
    "AKIAIOSFODNN7EXAMPLE",
    "AIzaSyA1B2C3D4E5F6G7H8I9J0K1L2M3N4O5P6Q",
    "ghp_16C7e42F292c6912E7710c838347Ae178B4a",
    "github_pat_11ABCDEFG0abcdefghijkl_mnopqrstuvwxyz0123456789",
    "xoxb-123456789012-1234567890123-AbCdEfGhIjKlMnOpQrStUvWx",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
    "hunter2hunter2hunter2",
    "Zm9vYmFyYmF6cXV4",
];

#[test]
fn known_secret_shapes_are_masked_inside_prose() {
    for s in &SECRETS[..7] {
        let out = redact_derived(&format!("my key is {s} please keep it"));
        assert!(!out.contains(s), "{s} leaked: {out}");
        assert!(
            out.contains("[REDACTED]")
                && out.starts_with("my key is ")
                && out.ends_with(" please keep it"),
            "{out}"
        );
    }
    // Quoted, in a URL-less config line, after a Bearer.
    assert_eq!(
        redact_derived("use \"sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789\" here"),
        "use \"[REDACTED]\" here"
    );
    assert!(
        !redact_derived("Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456789")
            .contains("abcdefghijkl")
    );
}

#[test]
fn a_value_assigned_to_a_secret_name_is_masked() {
    for (input, gone) in [
        ("api_key=hunter2hunter2", "hunter2hunter2"),
        ("API_KEY: \"hunter2hunter2\"", "hunter2hunter2"),
        ("export OPENAI_API_KEY=somethinglong123", "somethinglong123"),
        ("password: correcthorsebattery", "correcthorsebattery"),
        ("{\"token\":\"abcdefgh12345678\"}", "abcdefgh12345678"),
        ("password = correcthorse", "correcthorse"),
    ] {
        let out = redact_derived(input);
        assert!(!out.contains(gone), "{input} -> {out}");
        assert!(out.contains("[REDACTED]"), "{input} -> {out}");
    }
    // The name stays readable.
    assert!(redact_derived("api_key=hunter2hunter2").starts_with("api_key="));
}

#[test]
fn private_key_blocks_are_masked_whole() {
    let pem = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA7\nabcdefghijklmnop\n-----END RSA PRIVATE KEY-----\nafter";
    let out = redact_derived(pem);
    assert_eq!(out, "before\n[REDACTED]\nafter");
    // No END: everything up to the end of the text.
    assert_eq!(
        redact_derived("x -----BEGIN PRIVATE KEY----- MIIEvQ"),
        "x [REDACTED]"
    );
    // A public key or a certificate is not a secret.
    assert!(
        redact_derived("-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----")
            .contains("MIIB")
    );
}

#[test]
fn ordinary_text_is_untouched() {
    for t in [
        "How do I deploy the Docker container?",
        "the token: refresh",
        "tokens are cheap, passwords are long",
        "see sk-short and AKIA and ghp_ and eyJ",
        "ask-me-anything about skills-hub",
        "task: write the report",
        "authorization: required",
        "",
        "日本語のテキスト and emoji 🙂",
    ] {
        assert_eq!(redact_derived(t), t, "{t}");
    }
}

#[test]
fn masking_is_idempotent_and_never_longer_than_needed() {
    let text = "a sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789 b password: hunter2hunter2 c";
    let once = redact_derived(text);
    assert_eq!(redact_derived(&once), once);
    assert!(once.len() < text.len());
}

// ------------------------------------------------------------------ par l'outil

fn new_session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

fn tool_text(frames: &[Value]) -> String {
    let r = &find(frames, |f| is_event(f, "tool.complete"))["params"]["payload"]["result"];
    r["output"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(r["error"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// Server over a data dir with one conversation holding `secret`, the model calling `session_search`
/// with the arguments `build(session id, anchor id)` makes.
async fn run_with(secret: &str, build: impl Fn(&str, i64) -> Value) -> String {
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session_in_profile(new_session(), "default")
        .await
        .unwrap();
    let m = store
        .append_message(
            &s.id,
            NewMessage {
                role: Role::User,
                content: format!("deploy with this key {secret} thanks"),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    drop(store);
    let args = build(&s.id.0, m.id);
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![tool_call("t1", "session_search", args), text("ok")],
        )],
        |_| {},
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    tool_text(&submit(&mut c, &rt).await)
}

#[tokio::test]
async fn discovery_and_browse_never_return_a_secret_but_an_explicit_read_stays_verbatim() {
    let secret = SECRETS[0];
    // Discovery: the excerpt around the searched word.
    let out = run_with(secret, |_, _| json!({"query": "deploy"})).await;
    assert!(!out.contains(secret) && out.contains("[REDACTED]"), "{out}");
    // Discovery searching for a word of the key itself: marks survive, the key does not.
    let out = run_with(secret, |_, _| json!({"query": "AbCdEfGhIjKl"})).await;
    assert!(!out.contains(secret), "{out}");
    // Browse: the preview.
    let out = run_with(secret, |_, _| json!({})).await;
    assert!(!out.contains(secret), "{out}");
    // Explicit read and scroll: the conversation as it is (the user's own words).
    let out = run_with(secret, |id, _| json!({"session_id": id})).await;
    assert!(out.contains(secret), "{out}");
    let out = run_with(
        secret,
        |id, a| json!({"session_id": id, "around_message_id": a}),
    )
    .await;
    assert!(out.contains(secret), "{out}");
}

#[tokio::test]
async fn the_text_sent_to_the_summary_model_is_masked_too() {
    use neo_store::config::ModelEntry;
    let secret = SECRETS[0];
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session_in_profile(new_session(), "default")
        .await
        .unwrap();
    store
        .append_message(
            &s.id,
            NewMessage {
                role: Role::User,
                content: format!("kiwi pie, the key is {secret}"),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    drop(store);
    let srv = start_in(
        dir,
        vec![
            (
                "go",
                vec![
                    tool_call(
                        "t1",
                        "session_search",
                        json!({"query": "kiwi", "summarize": true}),
                    ),
                    text("ok"),
                ],
            ),
            ("Excerpts", vec![text("about a pie")]),
        ],
        |c| {
            for (a, id) in [("default", "fake-model"), ("sum", "sum-id")] {
                c.models.insert(
                    a.into(),
                    ModelEntry {
                        provider: "default".into(),
                        model: id.into(),
                        ..Default::default()
                    },
                );
            }
            c.routing.session_search = Some("sum".into());
        },
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let out = tool_text(&submit(&mut c, &rt).await);
    assert!(out.contains("about a pie"), "{out}");
    let sent = srv.fake.requests_for("Excerpts")[0].to_string();
    assert!(
        !sent.contains(secret) && sent.contains("[REDACTED]"),
        "{sent}"
    );
}
