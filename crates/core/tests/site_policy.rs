//! La politique de sites : normalisation, frontières de domaine, IDN, IP, autorité ambiguë.
//! Cas repris de `tests/tools/test_url_safety*.py` et `tools/website_policy.py` d'hermes-agent.

use neo_core::site_policy::{host_of_url, normalize_host, SitePolicy, SiteRefusal, MAX_ENTRIES};

fn p(deny: &[&str], allow: &[&str]) -> SitePolicy {
    let d: Vec<String> = deny.iter().map(|s| s.to_string()).collect();
    let a: Vec<String> = allow.iter().map(|s| s.to_string()).collect();
    SitePolicy::new(&d, &a).unwrap()
}

#[test]
fn names_are_normalized() {
    for (raw, want) in [
        ("Example.COM", "example.com"),
        ("example.com.", "example.com"),
        ("  example.com  ", "example.com"),
        ("EXAMPLE.com...", "example.com"),
        ("münich.example", "xn--mnich-kva.example"),
        ("xn--mnich-kva.example", "xn--mnich-kva.example"),
        ("MÜNICH.example.", "xn--mnich-kva.example"),
    ] {
        // Trailing dots beyond one are trimmed too.
        assert_eq!(normalize_host(raw).as_deref(), Ok(want), "{raw}");
    }
}

#[test]
fn ip_addresses_and_junk_are_not_domain_names() {
    for bad in [
        "127.0.0.1",
        "10.0.0.1",
        "::1",
        "[::1]",
        "2606:4700:4700::1111",
        "[2606:4700:4700::1111]",
        "2130706433",
        "0x7f.1",
        "0x7f000001",
        "127.1",
        "1.2.3.4.",
        "",
        ".",
        "a..b",
        ".example.com",
        "exa mple.com",
        "example.com/path",
        "example.com:8080",
        "user@example.com",
        "*.",
        "a%2eb",
        "https://example.com",
        &"a".repeat(260),
    ] {
        assert!(normalize_host(bad).is_err(), "{bad:?}");
    }
    // Entries are validated at construction, naming the list and the rank, never more.
    let e = SitePolicy::new(&["ok.example".into(), "10.0.0.1".into()], &[]).unwrap_err();
    assert!(e.contains("web.policy.deny[1]"), "{e}");
    let e = SitePolicy::new(&[], &["https://x.example".into()]).unwrap_err();
    assert!(e.contains("web.policy.allow[0]"), "{e}");
    let many: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("a{i}.example")).collect();
    assert!(SitePolicy::new(&many, &[]).is_err());
}

#[test]
fn a_domain_covers_itself_and_its_subdomains_on_component_boundaries() {
    let pol = p(&["example.com"], &[]);
    for h in [
        "example.com",
        "EXAMPLE.COM",
        "example.com.",
        "a.example.com",
        "a.b.c.example.com",
        "WWW.Example.Com",
    ] {
        assert_eq!(pol.check_host(h), Err(SiteRefusal::Denied), "{h}");
    }
    for h in [
        "badexample.com",
        "example.com.evil.org",
        "example.org",
        "xexample.com",
        "com",
        "example.co",
        "my-example.com",
    ] {
        assert_eq!(pol.check_host(h), Ok(()), "{h}");
    }
    // `*.example.com` means the same.
    let w = p(&["*.example.com"], &[]);
    assert_eq!(w.check_host("example.com"), Err(SiteRefusal::Denied));
    assert_eq!(w.check_host("a.example.com"), Err(SiteRefusal::Denied));
}

#[test]
fn idn_entries_and_hosts_meet_in_punycode() {
    let pol = p(&["münich.example"], &[]);
    assert_eq!(
        pol.check_host("xn--mnich-kva.example"),
        Err(SiteRefusal::Denied)
    );
    assert_eq!(pol.check_host("MÜNICH.example"), Err(SiteRefusal::Denied));
    assert_eq!(
        pol.check_host("sub.münich.example"),
        Err(SiteRefusal::Denied)
    );
    let pol = p(&["xn--mnich-kva.example"], &[]);
    assert_eq!(pol.check_host("münich.example"), Err(SiteRefusal::Denied));
    // Full-width dots are dots for the IDNA processing (a known bypass of naive matchers).
    assert_eq!(pol.check_host("münich。example"), Err(SiteRefusal::Denied));
}

#[test]
fn allow_lists_admit_only_their_domains_and_never_an_ip() {
    let pol = p(&[], &["good.example", "docs.other.example"]);
    for h in [
        "good.example",
        "x.good.example",
        "docs.other.example",
        "a.docs.other.example",
    ] {
        assert_eq!(pol.check_host(h), Ok(()), "{h}");
    }
    for h in [
        "other.example",
        "evil.example",
        "good.example.evil.example",
        "goodexample",
    ] {
        assert_eq!(pol.check_host(h), Err(SiteRefusal::NotAllowed), "{h}");
    }
    for h in ["127.0.0.1", "[::1]", "2130706433", "93.184.216.34"] {
        assert_eq!(pol.check_host(h), Err(SiteRefusal::NotADomain), "{h}");
    }
    // deny wins over allow.
    let both = p(&["bad.good.example"], &["good.example"]);
    assert_eq!(
        both.check_host("bad.good.example"),
        Err(SiteRefusal::Denied)
    );
    assert_eq!(
        both.check_host("x.bad.good.example"),
        Err(SiteRefusal::Denied)
    );
    assert_eq!(both.check_host("fine.good.example"), Ok(()));
}

#[test]
fn a_deny_only_policy_leaves_ip_literals_to_the_ssrf_filter() {
    let pol = p(&["example.com"], &[]);
    assert_eq!(pol.check_host("93.184.216.34"), Ok(()));
    assert_eq!(pol.check_host("[2606:4700:4700::1111]"), Ok(()));
}

#[test]
fn empty_lists_change_nothing() {
    let pol = SitePolicy::default();
    assert!(pol.is_empty());
    for u in [
        "https://anything.example/",
        "http://127.0.0.1/",
        "not a url",
        "",
        "https://a b/",
    ] {
        assert_eq!(pol.check_url(u), Ok(()), "{u}");
    }
}

#[test]
fn urls_are_judged_on_the_host_that_a_parser_would_connect_to() {
    let pol = p(&["blocked.example"], &[]);
    for u in [
        "https://blocked.example/",
        "HTTPS://BLOCKED.EXAMPLE/x",
        "https://blocked.example:8443/x?q=1#f",
        "http://user:pw@blocked.example/",
        "https://a.blocked.example./",
        "  https://blocked.example/  ",
        "https://x@y@blocked.example/",
        "http://blocked.example?x=1",
        "http://blocked.example#f",
    ] {
        assert_eq!(pol.check_url(u), Err(SiteRefusal::Denied), "{u}");
    }
    for u in [
        "https://fine.example/blocked.example",
        "https://fine.example/?next=https://blocked.example/",
        "https://fine.example/#blocked.example",
        "https://blocked.example.fine.example/",
        "https://fine.example/p@blocked.example",
        "https://blocked.example@fine.example/",
        "https://blocked.example:pw@fine.example/",
    ] {
        assert_eq!(pol.check_url(u), Ok(()), "{u}");
    }
}

#[test]
fn an_ambiguous_authority_is_refused_when_a_policy_exists() {
    // Cases of `test_url_safety_authority.py`: the host a WHATWG parser reads may differ from a
    // naive reading, so no host is read at all and a policy fails closed.
    let pol = p(&["blocked.example"], &[]);
    for u in [
        "http://blocked.example\\@fine.example/",
        "http:\\\\blocked.example\\x",
        "http://%62locked.example/",
        "http://blocked.example%5C@fine.example",
        "http://blocked.example\t@fine.example",
        "http://blocked.example\n@fine.example",
        "http://blocked.example\r@fine.example",
        "http://blocked.example\0@fine.example",
        "http://bloc\tked.example/",
        "http://blocked example/",
        "https://example.com/a\nb",
        "example.com/path",
        "//blocked.example/",
        "http://",
        "",
    ] {
        assert_eq!(host_of_url(u), None, "{u:?}");
        assert!(pol.check_url(u).is_err(), "{u:?}");
    }
    // Legitimate URLs keep working (backslash and `@` AFTER the authority are fine).
    for u in [
        "https://example.com/a\\b?q=c\\d",
        "https://example.com/%5C@x",
        "https://example.com/p@q?x=@y#frag@z",
        "https://example.com:8443/x",
        "http://[2606:4700:4700::1111]:8080/",
        "HTTPS://EXAMPLE.COM/",
        "  https://example.com/  ",
    ] {
        assert!(host_of_url(u).is_some(), "{u:?}");
        assert_eq!(pol.check_url(u), Ok(()), "{u:?}");
    }
    assert_eq!(
        host_of_url("http://[2606:4700:4700::1111]:8080/").as_deref(),
        Some("2606:4700:4700::1111")
    );
}

#[test]
fn a_refusal_never_repeats_the_site() {
    let pol = p(&["secret-host.example"], &[]);
    let e = pol
        .check_url("https://secret-host.example/")
        .unwrap_err()
        .to_string();
    assert!(!e.contains("secret-host"), "{e}");
}
