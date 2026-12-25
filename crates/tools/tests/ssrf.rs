//! SSRF filter: address table and URL validation.
#![cfg(unix)]

use std::net::IpAddr;

use neo_tools::daemon::web::ssrf::{check_addr, parse_url};

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

#[test]
fn refused_addresses() {
    for a in [
        "127.0.0.1",
        "127.255.255.254",
        "::1",
        "10.0.0.1",
        "10.255.255.255",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "100.127.255.255",
        "fc00::1",
        "fd12:3456::1",
        "fe80::1",
        "0.0.0.0",
        "::",
        "::ffff:127.0.0.1",
        "::ffff:10.1.2.3",
        "::ffff:169.254.169.254",
        "::127.0.0.1",
        "64:ff9b::7f00:1",
        "2002:7f00:1::1",
        "255.255.255.255",
        "224.0.0.1",
        "ff02::1",
        "192.0.2.1",
        "2001:db8::1",
    ] {
        assert!(check_addr(ip(a)).is_err(), "{a} must be refused");
    }
}

#[test]
fn accepted_addresses() {
    for a in [
        "93.184.216.34",
        "8.8.8.8",
        "172.32.0.1",
        "100.128.0.1",
        "2606:4700:4700::1111",
        "::ffff:8.8.8.8",
    ] {
        assert!(check_addr(ip(a)).is_ok(), "{a} must be accepted");
    }
}

#[test]
fn numeric_host_forms_are_refused() {
    for u in [
        "http://2130706433/",
        "http://0x7f.1/",
        "http://0x7f000001/",
        "http://0177.0.0.1/",
        "http://127.1/",
        "http://017700000001/",
        "http://[::ffff:127.0.0.1]/",
        "http://[::1]/",
        "http://127.0.0.1/",
        "http://8.8.8.8.5/",
        "http://0x08080808/",
    ] {
        let refused = match parse_url(u) {
            Err(_) => true,
            Ok(url) => url
                .host_str()
                .and_then(|h| h.trim_matches(['[', ']']).parse::<IpAddr>().ok())
                .is_some_and(|i| check_addr(i).is_err()),
        };
        assert!(refused, "{u} must be refused");
    }
}

#[test]
fn non_canonical_public_literals_are_refused() {
    // Public address in a non-canonical form: refused as a form.
    for u in ["http://134744072/", "http://0x8.8.8.8/", "http://08.8.8.8/"] {
        assert!(parse_url(u).is_err(), "{u}");
    }
}

#[test]
fn valid_urls() {
    for u in [
        "http://example.com/",
        "https://example.com/a?b=c#d",
        "https://example.com:443/",
        "http://example.com:80/x",
        "http://93.184.216.34/",
        "https://[2606:4700:4700::1111]/",
        "https://Example.COM/",
    ] {
        assert!(parse_url(u).is_ok(), "{u}");
    }
}

#[test]
fn invalid_urls() {
    let long = format!("http://example.com/{}", "a".repeat(2048));
    for u in [
        "ftp://example.com/",
        "file:///etc/passwd",
        "gopher://example.com/",
        "http://user@example.com/",
        "http://user:pw@example.com/",
        "http://:pw@example.com/",
        "http://example.com:8080/",
        "https://example.com:22/",
        "http://example.com:0/",
        "not a url",
        "",
        "http:///x",
        "http://exa mple.com/",
        long.as_str(),
    ] {
        assert!(parse_url(u).is_err(), "{u}");
    }
}

#[test]
fn at_sign_outside_the_authority_is_fine() {
    for u in [
        "https://medium.com/@user/post-1",
        "https://www.npmjs.com/package/@types/node",
        "https://example.com/search?email=a@b.com",
        "https://example.com/#@frag",
    ] {
        assert!(parse_url(u).is_ok(), "{u}");
    }
}

#[test]
fn credentials_in_the_authority_are_still_refused() {
    for u in [
        "http://a@127.0.0.1/",
        "http://user:pw@example.com/",
        "http://user@example.com/",
        "https://@example.com/",
        "http://example.com@evil.com/",
    ] {
        assert!(parse_url(u).is_err(), "{u}");
    }
}
