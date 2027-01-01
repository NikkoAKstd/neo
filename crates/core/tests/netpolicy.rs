//! Politique réseau `tools.network` : syntaxe des entrées, validation stricte,
//! composition « le plus strict l'emporte ».

use neo_core::netpolicy::*;

fn st(mode: NetMode, allow: &[&str]) -> NetSettings {
    NetSettings {
        mode,
        allow: allow.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn default_is_open_like_before() {
    let d = NetSettings::default();
    assert_eq!(d.mode, NetMode::Open);
    assert!(d.allow.is_empty());
    assert!(d.validate().is_ok());
}

#[test]
fn entries_parse_to_exact_host_and_port() {
    let r = |e: &str| parse_entry(e).unwrap();
    assert_eq!(
        r("pypi.org"),
        vec![HostRule {
            host: "pypi.org".into(),
            port: 443
        }]
    );
    assert_eq!(r("PyPI.org:80")[0].render(), "pypi.org:80");
    assert_eq!(r("a.b-c.example.com:8443")[0].port, 8443);
    assert_eq!(r("@pypi").len(), 2);
    assert_eq!(r("@npm").len(), 1);
    assert_eq!(r("@crates").len(), 3);
    assert_eq!(r("@registries").len(), 6);
    // github.com n'est PAS un registre par défaut.
    assert!(r("@registries").iter().all(|x| !x.host.contains("github")));
}

#[test]
fn bad_entries_are_refused() {
    for e in [
        "",
        " pypi.org",
        "pypi.org ",
        "*.pypi.org",
        "*",
        "pypi.org/simple",
        "https://pypi.org",
        "user@pypi.org",
        "pypi.org:",
        "pypi.org:0",
        "pypi.org:65536",
        "pypi.org:80:80",
        "pypi.org:-1",
        "pypi.org:abc",
        // adresses, sous toutes leurs écritures
        "127.0.0.1",
        "10.0.0.1:443",
        "169.254.169.254",
        "2130706433",
        "0x7f000001",
        "0x7f.1",
        "127.1",
        "[::1]",
        "[::1]:443",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1%eth0",
        // noms internes
        "localhost",
        "LOCALHOST",
        "a.localhost",
        "metadata.google.internal",
        "metadata.goog",
        "svc.internal",
        "box.local",
        "nas.lan",
        "single",
        "-bad.example.com",
        "bad-.example.com",
        "a..b.example.com",
        "ex ample.com",
        "exämple.com",
        "@unknown",
        "@",
        "@PYPI",
    ] {
        assert!(parse_entry(e).is_err(), "{e:?} must be refused");
    }
}

#[test]
fn validation_ties_entries_to_the_allowlist_mode() {
    assert!(st(NetMode::Open, &[]).validate().is_ok());
    assert!(st(NetMode::Deny, &[]).validate().is_ok());
    assert!(st(NetMode::Allowlist, &["pypi.org"]).validate().is_ok());
    // `allow` n'a de sens qu'en allowlist : pas d'entrée ignorée en silence.
    assert!(st(NetMode::Open, &["pypi.org"]).validate().is_err());
    assert!(st(NetMode::Deny, &["pypi.org"]).validate().is_err());
    // Une liste vide n'est pas « rien joignable » par accident : on le dit avec `deny`.
    assert!(st(NetMode::Allowlist, &[]).validate().is_err());
    assert!(st(NetMode::Allowlist, &["pypi.org", "127.0.0.1"])
        .validate()
        .is_err());
    let many: Vec<String> = (0..65).map(|i| format!("h{i}.example.com")).collect();
    let big = NetSettings {
        mode: NetMode::Allowlist,
        allow: many,
        ..Default::default()
    };
    assert!(big.validate().is_err());
}

#[test]
fn serde_is_strict() {
    let ok: NetSettings =
        serde_json::from_str(r#"{"mode":"allowlist","allow":["pypi.org"]}"#).unwrap();
    assert_eq!(ok.mode, NetMode::Allowlist);
    for bad in [
        r#"{"mode":"OPEN"}"#,
        r#"{"mode":"permit"}"#,
        r#"{"mode":"open","extra":1}"#,
        r#"{"allow":"pypi.org"}"#,
    ] {
        assert!(serde_json::from_str::<NetSettings>(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_stricter_of_two_policies_wins() {
    let open = st(NetMode::Open, &[]);
    let deny = st(NetMode::Deny, &[]);
    let a = st(NetMode::Allowlist, &["pypi.org", "files.pythonhosted.org"]);
    let b = st(NetMode::Allowlist, &["pypi.org", "registry.npmjs.org"]);
    assert_eq!(open.meet(&open).mode, NetMode::Open);
    for x in [&open, &a, &b, &deny] {
        assert_eq!(x.meet(&deny).mode, NetMode::Deny);
        assert_eq!(deny.meet(x).mode, NetMode::Deny);
    }
    // allowlist l'emporte sur open, dans les deux sens.
    assert_eq!(a.meet(&open).mode, NetMode::Allowlist);
    assert_eq!(open.meet(&a).rules(), a.rules());
    // Deux listes : l'intersection ; vide : deny.
    let both = a.meet(&b);
    assert_eq!(both.mode, NetMode::Allowlist);
    assert_eq!(both.allow, vec!["pypi.org:443".to_string()]);
    let none = a.meet(&st(NetMode::Allowlist, &["crates.io"]));
    assert_eq!(none.mode, NetMode::Deny);
    // Un port différent n'est pas la même règle.
    let c = st(NetMode::Allowlist, &["pypi.org:80"]);
    assert_eq!(a.meet(&c).mode, NetMode::Deny);
}

#[test]
fn rules_match_host_and_port_exactly() {
    let rules = st(NetMode::Allowlist, &["pypi.org", "plain.example.com:80"]).rules();
    assert!(rules_allow(&rules, "pypi.org", 443));
    assert!(!rules_allow(&rules, "pypi.org", 80));
    assert!(rules_allow(&rules, "plain.example.com", 80));
    assert!(!rules_allow(&rules, "sub.pypi.org", 443));
    assert!(!rules_allow(&rules, "pypi.org.evil.com", 443));
}

#[test]
fn host_normalisation() {
    assert_eq!(normalize_host("PyPI.Org.").as_deref(), Some("pypi.org"));
    for bad in [
        "",
        ".",
        "a..b",
        "127.0.0.1",
        "0x7f.1",
        "1",
        "a b",
        "a/b",
        "é.com",
        "-a.com",
    ] {
        assert!(normalize_host(bad).is_none(), "{bad:?}");
    }
}
