use neo_store::config::resolve_home;
use std::path::PathBuf;

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    }
}

#[test]
fn resolve_home_neo_shared_home_priority() {
    // NEO_SHARED_HOME takes priority over NEO_HOME and HOME
    let p = resolve_home(env(&[
        ("NEO_SHARED_HOME", "/var/lib/neo"),
        ("NEO_HOME", "/tmp/rust-home"),
        ("HOME", "/tmp/workspace123"),
    ]));
    assert_eq!(p.unwrap(), PathBuf::from("/var/lib/neo"));
}

#[test]
fn resolve_home_neo_home_when_shared_not_set() {
    // NEO_HOME is used when NEO_SHARED_HOME is not set
    let p = resolve_home(env(&[("NEO_HOME", "/opt/neo"), ("HOME", "/home/user")]));
    assert_eq!(p.unwrap(), PathBuf::from("/opt/neo"));
}

#[test]
fn resolve_home_fallback_to_home() {
    // Falls back to HOME/.neo when neither override is set
    let p = resolve_home(env(&[("HOME", "/home/user")]));
    assert_eq!(p.unwrap(), PathBuf::from("/home/user/.neo"));
}

#[test]
fn resolve_home_neo_shared_home_empty_falls_back() {
    // Empty NEO_SHARED_HOME falls back to NEO_HOME
    let p = resolve_home(env(&[
        ("NEO_SHARED_HOME", ""),
        ("NEO_HOME", "/custom/path"),
        ("HOME", "/home/user"),
    ]));
    assert_eq!(p.unwrap(), PathBuf::from("/custom/path"));
}

#[test]
fn resolve_home_neo_shared_home_whitespace_falls_back() {
    // Whitespace-only NEO_SHARED_HOME falls back to NEO_HOME
    let p = resolve_home(env(&[
        ("NEO_SHARED_HOME", "   "),
        ("NEO_HOME", "/custom/path"),
        ("HOME", "/home/user"),
    ]));
    assert_eq!(p.unwrap(), PathBuf::from("/custom/path"));
}

#[test]
fn resolve_home_neo_shared_home_tilde_expansion() {
    // NEO_SHARED_HOME with ~/ expands using HOME
    let p = resolve_home(env(&[
        ("NEO_SHARED_HOME", "~/my-neo"),
        ("HOME", "/home/user"),
    ]));
    assert_eq!(p.unwrap(), PathBuf::from("/home/user/my-neo"));
}

#[test]
fn resolve_home_neo_shared_home_tilde_without_home_errors() {
    // NEO_SHARED_HOME with ~/ but no HOME errors
    assert!(resolve_home(env(&[("NEO_SHARED_HOME", "~/my-neo")])).is_err());
}

#[test]
fn resolve_home_rejects_relative_neo_shared_home() {
    // Relative NEO_SHARED_HOME is rejected
    assert!(resolve_home(env(&[
        ("NEO_SHARED_HOME", "rel/path"),
        ("HOME", "/home/user"),
    ]))
    .is_err());
}

#[test]
fn resolve_home_rejects_invalid_tilde_forms_neo_shared_home() {
    // Invalid tilde forms in NEO_SHARED_HOME are rejected
    for v in ["~", "~user/x", "~x"] {
        assert!(
            resolve_home(env(&[("NEO_SHARED_HOME", v), ("HOME", "/h")])).is_err(),
            "{v}"
        );
    }
}
