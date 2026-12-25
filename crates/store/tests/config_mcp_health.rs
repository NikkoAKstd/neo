//! Réglages `mcp.*` et `mcp_servers.<n>.{elicitation,sampling,auth}` (défauts
//! prudents, plages, OAuth https).

use neo_store::config::{validate_mcp_server, Config, McpServerEntry, OsvOnError};

fn load(yaml: &str) -> Result<Config, String> {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("config.yaml"), yaml).unwrap();
    Config::load(d.path()).map_err(|e| e.to_string())
}

#[test]
fn defaults_change_nothing_risky() {
    let m = Config::default().mcp;
    assert!(!m.osv_check && m.osv_on_error == OsvOnError::Deny);
    assert_eq!(m.ping_interval_s, 0, "aucun ping actif sans réglage");
    assert!(m.pin_tools);
    assert!(m.oauth.redirect_base.is_none() && m.oauth.allowed_hosts.is_empty());
    let e = McpServerEntry::default();
    assert!(!e.elicitation && !e.sampling && e.auth.is_none() && e.require_approval);
}

#[test]
fn ranges_are_enforced() {
    for bad in [
        "mcp: {ping_interval_s: 5}",
        "mcp: {ping_interval_s: 601}",
        "mcp: {ping_timeout_s: 1}",
        "mcp: {max_consecutive_failures: 1}",
        "mcp: {max_consecutive_failures: 21}",
        "mcp: {restart_backoff_s: 61}",
        "mcp: {restart_backoff_max_s: 0}",
        "mcp: {sampling_max_tokens: 8}",
        "mcp: {sampling_max_tokens: 9000}",
        "mcp: {sampling_max_per_call: 0}",
        "mcp: {sampling_max_per_hour: 101}",
        "mcp: {osv_on_error: maybe}",
    ] {
        assert!(load(bad).is_err(), "{bad}");
    }
    for ok in [
        "mcp: {ping_interval_s: 0}",
        "mcp: {ping_interval_s: 10, sampling_max_tokens: 8192, osv_on_error: allow}",
    ] {
        load(ok).unwrap();
    }
}

#[test]
fn the_oauth_redirect_base_must_be_a_bare_https_origin() {
    for bad in [
        "http://h.example",
        "https://h.example/path",
        "https://h.example/?x=1",
        "https://u:p@h.example",
        "https://",
        "ftp://h.example",
    ] {
        let y = format!("mcp: {{oauth: {{redirect_base: '{bad}'}}}}");
        assert!(load(&y).is_err(), "{bad}");
    }
    let c = load("mcp: {oauth: {redirect_base: 'https://h.example.ts.net/', allowed_hosts: [auth.example.com]}}")
        .unwrap();
    assert_eq!(c.mcp.oauth.allowed_hosts, ["auth.example.com"]);
}

#[test]
fn allowed_hosts_are_plain_lowercase_dns_names() {
    for bad in [
        "Auth.Example.com",
        "https://a.example",
        "a.example:443",
        "*.example.com",
        "",
        "localhost",
    ] {
        let y = format!("mcp: {{oauth: {{allowed_hosts: ['{bad}']}}}}");
        assert!(load(&y).is_err(), "{bad}");
    }
    let many: Vec<String> = (0..17).map(|i| format!("h{i}.example.com")).collect();
    assert!(load(&format!("mcp: {{oauth: {{allowed_hosts: {many:?}}}}}")).is_err());
}

#[test]
fn oauth_is_for_https_urls_without_an_authorization_header() {
    let mut e = McpServerEntry {
        url: Some("https://x.example/mcp".into()),
        auth: Some("oauth".into()),
        ..McpServerEntry::default()
    };
    validate_mcp_server("x", &e, false).unwrap();
    e.url = Some("http://x.example/mcp".into());
    assert!(validate_mcp_server("x", &e, false).is_err());
    let c = McpServerEntry {
        command: Some("/bin/x".into()),
        auth: Some("oauth".into()),
        ..McpServerEntry::default()
    };
    assert!(validate_mcp_server("x", &c, false).is_err());
}

#[test]
fn server_flags_round_trip_in_the_file() {
    let c = load(
        "mcp_servers:\n  a:\n    url: https://a.example/mcp\n    elicitation: true\n    sampling: true\n",
    )
    .unwrap();
    assert!(c.mcp_servers["a"].elicitation && c.mcp_servers["a"].sampling);
    assert!(c.mcp_server_errors().is_empty());
}
