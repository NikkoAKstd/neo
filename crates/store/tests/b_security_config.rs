//! Réglages : défauts prudents, validation, plancher de l'outil `config`.

use std::fs;
use std::path::Path;

use neo_store::config::{Config, ConfigError};
use neo_store::config_edit::{check_shape, floor_diff, EditError, EditOp};
use serde_json::json;

fn load(text: &str, home: &Path) -> Result<Config, ConfigError> {
    fs::write(home.join("config.yaml"), text).unwrap();
    Config::load(home)
}

#[test]
fn defaults_change_nothing() {
    let c = Config::default();
    assert!(c.security.redact_tool_output);
    assert_eq!(c.vault.key_file, "");
    assert!(c.web.policy.deny.is_empty() && c.web.policy.allow.is_empty());
    assert!(c.web.policy.build().unwrap().is_empty());
}

#[test]
fn the_settings_are_validated() {
    let d = tempfile::tempdir().unwrap();
    assert!(load("vault:\n  key_file: /etc/neo/vault.key\n", d.path()).is_ok());
    for bad in ["relative/key", "~/key", "./key"] {
        let e = load(&format!("vault:\n  key_file: {bad}\n"), d.path()).unwrap_err();
        assert!(e.to_string().contains("vault.key_file"), "{bad}: {e}");
    }
    let ok = load(
        "web:\n  policy:\n    deny: [Example.COM, '*.tracker.example', münich.example]\n    allow: []\n",
        d.path(),
    )
    .unwrap();
    assert!(ok
        .web
        .policy
        .build()
        .unwrap()
        .check_host("a.example.com")
        .is_err());
    for bad in [
        "web:\n  policy:\n    deny: [10.0.0.1]\n",
        "web:\n  policy:\n    allow: ['https://x.example']\n",
        "web:\n  policy:\n    deny: ['']\n",
        "web:\n  policy:\n    nope: []\n",
    ] {
        assert!(load(bad, d.path()).is_err(), "{bad}");
    }
    let e = load("security:\n  redact_tool_output: maybe\n", d.path());
    assert!(e.is_err());
}

#[test]
fn the_agent_config_tool_cannot_touch_the_new_settings() {
    for (key, value) in [
        ("vault.key_file", json!("/tmp/k")),
        ("vault", json!({"key_file": "/tmp/k"})),
        ("security.redact_tool_output", json!(false)),
        ("security", json!({"redact_tool_output": false})),
        ("web.policy.deny", json!(["x.example"])),
        ("web.policy.allow", json!(["x.example"])),
        ("web.policy", json!({"allow": ["x.example"]})),
    ] {
        match check_shape(key, &EditOp::Set(value)) {
            Err(EditError::Refused(m)) => assert!(m.contains("protected"), "{key}: {m}"),
            other => panic!("{key}: {other:?}"),
        }
    }
    // The config diff catches the same changes done by any other route (alias, whole subtree...).
    let base = Config::default();
    let mut c = base.clone();
    c.vault.key_file = "/tmp/k".into();
    assert_eq!(floor_diff(&base, &c).as_deref(), Some("vault"));
    let mut c = base.clone();
    c.security.redact_tool_output = false;
    assert_eq!(floor_diff(&base, &c).as_deref(), Some("security"));
    let mut c = base.clone();
    c.web.policy.allow = vec!["x.example".into()];
    assert!(floor_diff(&base, &c).is_some());
}

#[test]
fn hooks_are_validated_and_belong_to_the_floor() {
    let d = tempfile::tempdir().unwrap();
    assert!(Config::default().hooks.is_empty());
    let ok = load(
        "hooks:\n  timeout_s: 5\n  on_timeout: allow\n  pre_tool_call:\n    - {command: /bin/check, tools: [shell_exec], timeout_s: 3}\n  turn_end:\n    - {command: notify}\n",
        d.path(),
    )
    .unwrap();
    assert!(ok.hooks.allow_on_timeout() && !ok.hooks.is_empty());
    // Events of the session, the matcher (a blank one means no filter), and the opt-in rewrite.
    let more = load(
        "hooks:\n  allow_modify: true\n  session_start: [{command: a}]\n  session_end: [{command: b}]\n  post_tool_call: [{command: c, matcher: 'terminal|file_.*'}]\n  pre_tool_call: [{command: d, matcher: '   ', tools: [shell_exec]}]\n",
        d.path(),
    )
    .unwrap();
    assert!(more.hooks.allow_modify && !Config::default().hooks.allow_modify);
    assert_eq!(more.hooks.session_start.len(), 1);
    assert_eq!(
        more.hooks.post_tool_call[0].matcher.as_deref(),
        Some("terminal|file_.*")
    );
    for bad in [
        "hooks:\n  timeout_s: 0\n",
        "hooks:\n  timeout_s: 31\n",
        "hooks:\n  on_timeout: maybe\n",
        "hooks:\n  pre_tool_call: [{command: ''}]\n",
        "hooks:\n  pre_tool_call: [{command: \"a\\nb\"}]\n",
        "hooks:\n  pre_tool_call: [{command: a, timeout_s: 99}]\n",
        "hooks:\n  pre_tool_call: [{command: a, tools: ['bad name']}]\n",
        "hooks:\n  turn_end: [{command: a, tools: [x]}]\n",
        "hooks:\n  turn_end: [{command: a, matcher: x}]\n",
        "hooks:\n  session_start: [{command: a, matcher: x}]\n",
        "hooks:\n  session_end: [{command: a, tools: [x]}]\n",
        "hooks:\n  pre_tool_call: [{command: a, matcher: 'terminal('}]\n",
        "hooks:\n  pre_tool_call: [{command: a, matcher: '(?=x)'}]\n",
        "hooks:\n  session_end: [{command: a},{command: a},{command: a},{command: a},{command: a}]\n",
        "hooks:\n  allow_modify: maybe\n",
        "hooks:\n  post_tool_call: [{command: a},{command: a},{command: a},{command: a},{command: a}]\n",
    ] {
        assert!(load(bad, d.path()).is_err(), "{bad}");
    }
    for key in [
        "hooks",
        "hooks.pre_tool_call",
        "hooks.on_timeout",
        "hooks.allow_modify",
        "hooks.session_end",
    ] {
        assert!(
            matches!(
                check_shape(key, &EditOp::Set(json!([]))),
                Err(EditError::Refused(_))
            ),
            "{key}"
        );
    }
    let base = Config::default();
    let mut c = base.clone();
    c.hooks.timeout_s = 20;
    assert_eq!(floor_diff(&base, &c).as_deref(), Some("hooks"));
}

#[test]
fn taint_policy_defaults_to_warn_and_is_validated() {
    use neo_core::taint::TaintPolicy;
    let d = tempfile::tempdir().unwrap();
    let c = Config::default();
    assert_eq!(c.security.taint_policy(), TaintPolicy::Warn);
    assert!(c.security.taint_tools.is_empty());
    let c = load(
        "security:\n  taint: strict\n  taint_tools: [my_scraper]\n",
        d.path(),
    )
    .unwrap();
    assert_eq!(c.security.taint_policy(), TaintPolicy::Strict);
    for bad in [
        "security:\n  taint: paranoid\n",
        "security:\n  taint_tools: ['bad name']\n",
    ] {
        assert!(load(bad, d.path()).is_err(), "{bad}");
    }
    // Weakening it is a floor change: the agent's `config` tool cannot do it.
    let base = Config::default();
    let mut weaker = base.clone();
    weaker.security.taint = "off".into();
    assert_eq!(floor_diff(&base, &weaker).as_deref(), Some("security"));
}
