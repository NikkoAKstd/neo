//! `auth.allowed_logins` wildcards and `auth.identity_header` are validated when the config loads.

use neo_store::config::Config;

fn load(auth: &str) -> Result<Config, neo_store::config::ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.yaml"), format!("auth:\n{auth}")).unwrap();
    Config::load(dir.path())
}

#[test]
fn a_wildcard_login_and_an_identity_header_load() {
    let c = load("  allowed_logins: [\"*@corp.example\", \"bob@x.org\"]\n  identity_header: x-forwarded-email\n").unwrap();
    assert_eq!(c.auth.identity_header.as_deref(), Some("x-forwarded-email"));
    assert!(load("  allowed_logins: [a]\n")
        .unwrap()
        .auth
        .identity_header
        .is_none());
}

#[test]
fn a_malformed_wildcard_is_refused() {
    for bad in [
        "*",
        "*@",
        "*corp.example",
        "*@*.example",
        "*@a@b",
        "**@x.org",
    ] {
        let e = load(&format!("  allowed_logins: [\"{bad}\"]\n")).unwrap_err();
        assert!(e.to_string().contains("allowed_logins"), "{bad}: {e}");
    }
}

#[test]
fn a_bad_identity_header_is_refused() {
    for bad in [
        "",
        "X-Forwarded-Email",
        "x_forwarded_email",
        "authorization",
        "cookie",
        "host",
        "tailscale-funnel-request",
    ] {
        let e = load(&format!(
            "  allowed_logins: [a]\n  identity_header: \"{bad}\"\n"
        ))
        .unwrap_err();
        assert!(e.to_string().contains("identity_header"), "{bad}: {e}");
    }
}
