//! Cas d'upstream (`tests/tools/test_url_safety.py`, `test_url_safety_authority.py`) appliqués au
//! filtre d'adresses et au contrôle d'URL du démon. Les tables viennent de
//! `crates/tools/tests/netpolicy_cases/upstream.json`, générée par
//! `scripts/netpolicy-cases/gen.py` ; chaque écart assumé est listé ici avec sa raison.
#![cfg(unix)]

use std::net::IpAddr;

use neo_tools::daemon::net::parse_network_text;
use neo_tools::daemon::netproxy::{check_resolved, check_target};
use neo_tools::daemon::web::ssrf::{check_addr, parse_ip_lenient, parse_url};

fn cases() -> serde_json::Value {
    serde_json::from_str(include_str!("netpolicy_cases/upstream.json")).unwrap()
}

fn list(key: &str) -> Vec<String> {
    cases()[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key}"))
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

/// Un URL est « refusé » quand il ne s'analyse pas, ou quand son hôte est une adresse refusée.
fn url_refused(u: &str) -> bool {
    match parse_url(u) {
        Err(_) => true,
        Ok(url) => url
            .host_str()
            .and_then(parse_ip_lenient)
            .is_some_and(|i| check_addr(i).is_err()),
    }
}

#[test]
fn upstream_blocked_ips_are_refused() {
    let v = list("blocked_ips");
    assert_eq!(v.len(), 11);
    for a in v {
        let ip: IpAddr = a.parse().unwrap();
        assert!(check_addr(ip).is_err(), "{a}");
        // Le proxy juge de la même façon, après résolution.
        assert!(check_resolved(&[ip]).is_err(), "{a}");
    }
}

#[test]
fn upstream_allowed_ips_are_accepted() {
    let v = list("allowed_ips");
    assert_eq!(v.len(), 4);
    for a in v {
        let ip: IpAddr = a.parse().unwrap();
        assert!(check_addr(ip).is_ok(), "{a}");
    }
}

#[test]
fn upstream_resolved_pairs_are_refused() {
    // Un nom public qui RÉSOUT vers une adresse interne : refusé par le proxy après résolution.
    let pairs = cases()["resolved_pairs"].as_array().unwrap().clone();
    assert_eq!(pairs.len(), 6);
    for p in pairs {
        let ip = p[0].as_str().unwrap();
        let ip = parse_ip_lenient(ip).unwrap_or_else(|| panic!("{ip}"));
        assert!(check_resolved(&[ip]).is_err(), "{ip}");
    }
}

#[test]
fn upstream_scope_id_and_mixed_answers() {
    // upstream : `fe80::1%eth0` ne contourne pas le filtre ; une adresse non analysable échoue
    // fermé ; une seule adresse interne dans la réponse refuse tout (rebinding).
    let ip = parse_ip_lenient("fe80::1%eth0").unwrap();
    assert!(check_addr(ip).is_err());
    assert!(parse_ip_lenient("not-an-ip%garbage").is_none());
    let public: IpAddr = "93.184.216.34".parse().unwrap();
    let private: IpAddr = "10.0.0.7".parse().unwrap();
    assert!(check_resolved(&[public]).is_ok());
    assert!(check_resolved(&[public, private]).is_err());
    assert!(check_resolved(&[private, public]).is_err());
    assert!(check_resolved(&[]).is_err(), "no answer is a refusal");
}

#[test]
fn upstream_translated_wrapper_hits_the_filter() {
    // `::ffff:0:a9fe:a9fe` enveloppe 169.254.169.254 (RFC 2765, TestIPv4TranslatedIPv6SSRF).
    for a in ["::ffff:0:a9fe:a9fe", "::ffff:0:7f00:1", "::ffff:0:c612:58"] {
        assert!(check_addr(a.parse().unwrap()).is_err(), "{a}");
    }
    assert!(
        parse_url("http://[::ffff:0:a9fe:a9fe]/").is_err()
            || url_refused("http://[::ffff:0:a9fe:a9fe]/")
    );
}

#[test]
fn upstream_unusable_urls_are_refused() {
    let v = list("unusable_urls");
    assert_eq!(v.len(), 4);
    for u in v {
        assert!(parse_url(&u).is_err(), "{u:?}");
    }
}

#[test]
fn upstream_ambiguous_authority_urls_are_refused() {
    let mut all = list("ambiguous");
    all.extend(list("userinfo"));
    assert_eq!(all.len(), 19);
    for u in all {
        assert!(url_refused(&u), "{u:?} must be refused");
    }
}

#[test]
fn upstream_floor_urls_never_reach_an_internal_address() {
    // Les URL du plancher « métadonnées » d'upstream, écrites de façon ambiguë.
    let v = list("floor_refused");
    assert_eq!(v.len(), 5);
    for u in v {
        assert!(url_refused(&u), "{u:?}");
    }
    for u in list("always_blocked_urls") {
        assert!(url_refused(&u), "{u:?}");
    }
}

/// Écarts assumés de `legitimate` (le fetcher d'ici est plus strict qu'upstream) :
/// - les ports autres que 80 et 443 (`:8443`, `:8080`) : `web_fetch` ne les ouvre jamais ;
const LEGIT_GAPS: &[&str] = &[
    "https://example.com:8443/x",
    "http://[2606:4700:4700::1111]:8080/",
];

#[test]
fn upstream_legitimate_urls_still_pass() {
    let v = list("legitimate");
    assert_eq!(v.len(), 10);
    let mut passed = 0;
    for u in v {
        if LEGIT_GAPS.contains(&u.as_str()) {
            assert!(parse_url(&u).is_err(), "{u:?}: gap documented as refused");
            continue;
        }
        assert!(parse_url(&u).is_ok(), "{u:?} must pass");
        passed += 1;
    }
    assert_eq!(passed, 8);
}

#[test]
fn upstream_floor_unaffected_urls_name_no_internal_address() {
    // upstream : le plancher ne revendique pas ces URL. Ici elles ne désignent aucune adresse
    // interne non plus (certaines sont refusées pour d'autres raisons : identifiants, schéma).
    for u in list("floor_unaffected") {
        if let Ok(url) = parse_url(&u) {
            let internal = url
                .host_str()
                .and_then(parse_ip_lenient)
                .is_some_and(|i| check_addr(i).is_err());
            assert!(!internal, "{u:?}");
        }
    }
}

#[test]
fn proxy_refuses_every_spelling_of_an_internal_address() {
    // Hôtes d'un CONNECT : aucune écriture d'une adresse (décimale, hexadécimale, octale, IPv6,
    // mappée, crochets, zone) ni nom interne ne passe, même si l'administrateur l'écrivait dans la
    // liste (elle est refusée à la validation, voir netpolicy.rs).
    let rules = parse_network_text("mode allowlist\nallow pypi.org\n")
        .unwrap()
        .rules();
    for h in [
        "127.0.0.1",
        "2130706433",
        "0x7f000001",
        "0x7f.1",
        "0177.0.0.1",
        "127.1",
        "017700000001",
        "[::1]",
        "::1",
        "[::ffff:127.0.0.1]",
        "[::ffff:169.254.169.254]",
        "[fe80::1%eth0]",
        "169.254.169.254",
        "100.100.100.200",
        "10.0.0.1",
        "localhost",
        "LOCALHOST.",
        "foo.localhost",
        "metadata.google.internal",
        "metadata.google.internal.",
        "metadata",
        "db.internal",
        "printer.local",
        "pypi.org@127.0.0.1",
        "pypi.org\\@127.0.0.1",
        "pypi.org/",
        "pypi.org%2f",
        "pypi .org",
        "",
        ".",
        "pypi..org",
        "-pypi.org",
        "%31%32%37.0.0.1",
    ] {
        assert!(
            check_target(&rules, h, 443).is_err(),
            "{h:?} must be refused"
        );
    }
    // Le nom de la liste passe, à la casse et au point final près ; pas un autre port.
    assert_eq!(check_target(&rules, "PyPI.org.", 443).unwrap(), "pypi.org");
    assert!(check_target(&rules, "pypi.org", 80).is_err());
    assert!(check_target(&rules, "pypi.org", 8443).is_err());
    assert!(
        check_target(&rules, "evil.pypi.org", 443).is_err(),
        "no wildcard, no subdomain"
    );
    assert!(check_target(&rules, "pypi.org.evil.com", 443).is_err());
}

/// Écarts assumés par rapport à l'upstream :
/// - exception d'hôte `multimedia.nt.qq.com.cn` (adresse de benchmark tolérée pour un hôte
///   précis) : propre au connecteur QQ, aucun équivalent ici ;
/// - `NEO_ALLOW_PRIVATE_URLS` / `security.allow_private_urls` et `fake_ip_ranges` : AUCUN
///   réglage n'assouplit le filtre d'adresses ici (pas de contournement par l'agent) ;
/// - DNS délégué au proxy quand `HTTPS_PROXY` est défini : ici le proxy EST le démon, qui résout
///   lui-même ;
/// - client httpx « SSRF-guarded » (sockets Unix, transport personnalisé) : propre à Python.
#[test]
fn documented_gaps_are_really_gaps() {
    // L'adresse de benchmark est refusée pour tout hôte, sans exception.
    assert!(check_addr("198.18.0.23".parse().unwrap()).is_err());
    assert!(check_resolved(&["198.18.0.23".parse().unwrap()]).is_err());
}
