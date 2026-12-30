//! Les sections `skills`, `memory`, `mcp` et `mcp_servers`.

use neo_store::config::{resolve_refs, validate_mcp_server, Config, ConfigError, McpServerEntry};
use std::fs;

fn load_yaml(yaml: &str) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

fn invalid(yaml: &str, needle: &str) {
    match load_yaml(yaml) {
        Err(ConfigError::Invalid(m)) => assert!(m.contains(needle), "{yaml}: {m}"),
        other => panic!("{yaml}: {other:?}"),
    }
}

#[test]
fn defaults_exacts() {
    let c = Config::default();
    assert!(c.skills.enabled);
    assert!(c.skills.disabled.is_empty());
    assert_eq!(c.skills.index_max_bytes, 8192);
    let m = &c.memory;
    assert!(m.memory_enabled && m.user_profile_enabled && !m.write_approval);
    assert_eq!((m.memory_char_limit, m.user_char_limit), (8000, 4000));
    let p = &c.mcp;
    assert!(!p.enabled && !p.allow_launchers && !p.require_isolation);
    assert_eq!(p.max_live, 2);
    assert_eq!(
        (p.idle_timeout_s, p.acquire_timeout_s, p.init_timeout_s),
        (300, 30, 30)
    );
    assert_eq!((p.call_timeout_s, p.memory_max_mb), (120, 128));
    assert_eq!(p.max_schema_bytes_per_session, 24576);
    assert_eq!(p.socket.to_str(), Some("/run/neo/mcp.sock"));
    assert!(c.mcp_servers.is_empty());
    let e = McpServerEntry::default();
    assert!(e.enabled && e.require_approval && e.files.is_default());
    assert!(e.url.is_none() && e.command.is_none() && e.timeout_s.is_none() && e.auth.is_none());
}

#[test]
fn fichier_m3_sans_ces_sections_se_charge() {
    let c = load_yaml("tools:\n  enabled: true\nllm: {}\n").unwrap();
    assert_eq!(c.skills, Config::default().skills);
    assert_eq!(c.memory, Config::default().memory);
    assert_eq!(c.mcp, Config::default().mcp);
}

#[test]
fn chaque_plage_est_refusee_a_ses_bornes() {
    let cases: [(&str, &str, [u64; 2], [u64; 2]); 10] = [
        ("skills", "index_max_bytes", [1024, 32768], [1023, 32769]),
        ("memory", "memory_char_limit", [200, 32000], [199, 32001]),
        ("memory", "user_char_limit", [100, 16000], [99, 16001]),
        ("mcp", "max_live", [1, 2], [0, 3]),
        ("mcp", "idle_timeout_s", [60, 3600], [59, 3601]),
        ("mcp", "acquire_timeout_s", [5, 60], [4, 61]),
        ("mcp", "init_timeout_s", [5, 120], [4, 121]),
        ("mcp", "call_timeout_s", [5, 600], [4, 601]),
        ("mcp", "memory_max_mb", [64, 256], [63, 257]),
        (
            "mcp",
            "max_schema_bytes_per_session",
            [4096, 65536],
            [4095, 65537],
        ),
    ];
    for (sec, key, ok, bad) in cases {
        for v in ok {
            load_yaml(&format!("{sec}:\n  {key}: {v}\n"))
                .unwrap_or_else(|e| panic!("{key}={v}: {e}"));
        }
        for v in bad {
            invalid(&format!("{sec}:\n  {key}: {v}\n"), &format!("{sec}.{key}"));
        }
    }
}

#[test]
fn cles_inconnues_refusees() {
    for y in [
        "skills:\n  nope: 1\n",
        "memory:\n  nope: 1\n",
        "mcp:\n  nope: 1\n",
        "mcp_servers:\n  a:\n    url: https://x.y\n    nope: 1\n",
    ] {
        match load_yaml(y) {
            Err(ConfigError::Parse(m)) => assert!(m.contains("nope"), "{y}: {m}"),
            other => panic!("{y}: {other:?}"),
        }
    }
}

fn http() -> McpServerEntry {
    McpServerEntry {
        url: Some("https://example.com/mcp".into()),
        ..Default::default()
    }
}
fn stdio() -> McpServerEntry {
    McpServerEntry {
        command: Some("/usr/bin/foo".into()),
        ..Default::default()
    }
}
fn err(name: &str, e: &McpServerEntry, launchers: bool) -> String {
    validate_mcp_server(name, e, launchers).unwrap_err()
}

#[test]
fn regles_de_validate_mcp_server() {
    validate_mcp_server("gh", &http(), false).unwrap();
    validate_mcp_server("a_b-9", &stdio(), false).unwrap();
    for bad in ["", "-a", "A", "a b", "é", &"a".repeat(33)] {
        assert!(validate_mcp_server(bad, &http(), false).is_err(), "{bad:?}");
    }
    validate_mcp_server(&"a".repeat(32), &http(), false).unwrap();

    assert_eq!(
        err("x", &McpServerEntry::default(), false),
        "provide exactly one of url or command"
    );
    let mut both = http();
    both.command = Some("/bin/x".into());
    assert_eq!(
        err("x", &both, false),
        "provide exactly one of url or command"
    );

    let mut e = http();
    e.url = Some("http://example.com".into());
    assert_eq!(err("x", &e, false), "MCP url must use https");

    // OAuth est pris en charge pour un serveur https ; pas pour un serveur stdio, ni avec
    // un en-tête `Authorization` (changement voulu de l'ancien « MCP OAuth is not supported »).
    let mut e = http();
    e.auth = Some("oauth".into());
    validate_mcp_server("x", &e, false).unwrap();
    e.headers
        .insert("Authorization".into(), "Bearer ${T}".into());
    assert_eq!(
        err("x", &e, false),
        "auth: oauth cannot be combined with an Authorization header"
    );
    let mut e = stdio();
    e.auth = Some("oauth".into());
    assert_eq!(
        err("x", &e, false),
        "MCP OAuth is only for HTTP servers (url)"
    );

    let mut e = stdio();
    e.command = Some("foo".into());
    assert_eq!(err("x", &e, false), "MCP command must be an absolute path");

    let mut e = stdio();
    e.command = Some("/usr/bin/npx".into());
    assert_eq!(
        err("x", &e, false),
        "MCP launcher npx is refused (set mcp.allow_launchers)"
    );
    validate_mcp_server("x", &e, true).unwrap();
    for l in ["uvx", "pipx", "bunx", "pnpm", "pnpx"] {
        e.command = Some(format!("/opt/{l}"));
        assert!(err("x", &e, false).contains(l));
    }

    let mut e = stdio();
    e.args = vec!["a".into(); 33];
    assert!(validate_mcp_server("x", &e, false).is_err());
    e.args = vec!["a".into(); 32];
    e.args[0] = "x".repeat(1025);
    assert!(validate_mcp_server("x", &e, false).is_err());
    e.args[0] = "x".repeat(1024);
    validate_mcp_server("x", &e, false).unwrap();

    let mut e = stdio();
    for i in 0..33 {
        e.env.insert(format!("K{i}"), "v".into());
    }
    assert!(validate_mcp_server("x", &e, false).is_err());
    e.env.remove("K0");
    validate_mcp_server("x", &e, false).unwrap();

    let mut e = http();
    for i in 0..17 {
        e.headers.insert(format!("H{i}"), "${S}".into());
    }
    assert!(validate_mcp_server("x", &e, false).is_err());
    e.headers.remove("H0");
    validate_mcp_server("x", &e, false).unwrap();

    let mut e = http();
    e.headers
        .insert("Authorization".into(), "Bearer abc".into());
    assert_eq!(
        err("x", &e, false),
        "MCP header Authorization must reference a secret as ${NAME}"
    );

    for bad in [
        "Bearer abc${X}",
        "tok$${X}",
        "$${X}",
        "sk-secret ${X}",
        "${X} tail",
        "Bearer ",
        "${x}",
        "${X",
    ] {
        let mut e = http();
        e.headers.insert("Authorization".into(), bad.into());
        assert_eq!(
            err("x", &e, false),
            "MCP header Authorization must reference a secret as ${NAME}",
            "{bad}"
        );
    }
    for good in ["${X}", "Bearer ${GH_TOKEN}", "${A}${B}"] {
        let mut e = http();
        e.headers.insert("Authorization".into(), good.into());
        validate_mcp_server("x", &e, false).unwrap_or_else(|m| panic!("{good}: {m}"));
    }

    let mut e = stdio();
    e.headers.insert("A".into(), "${X}".into());
    assert_eq!(err("x", &e, false), "headers are only for HTTP servers");
    let mut e = http();
    e.env.insert("A".into(), "b".into());
    assert_eq!(
        err("x", &e, false),
        "env and args are only for stdio servers"
    );
    let mut e = http();
    e.args = vec!["a".into()];
    assert_eq!(
        err("x", &e, false),
        "env and args are only for stdio servers"
    );

    let mut e = http();
    e.timeout_s = Some(4);
    assert!(validate_mcp_server("x", &e, false).is_err());
    e.timeout_s = Some(601);
    assert!(validate_mcp_server("x", &e, false).is_err());
    e.timeout_s = Some(600);
    validate_mcp_server("x", &e, false).unwrap();
}

#[test]
fn the_files_of_a_stdio_server_are_plain_absolute_folders() {
    let with = |yaml: &str| {
        load_yaml(&format!(
            "mcp_servers:\n  a:\n    command: /usr/bin/foo\n    files: {yaml}\n"
        ))
        .map(|c| c.mcp_servers["a"].clone())
    };
    let e = with("{read: [/srv/docs], write: [/srv/out]}").unwrap();
    validate_mcp_server("a", &e, false).unwrap();
    assert_eq!(e.files.read, Some(vec!["/srv/docs".to_owned()]));
    assert_eq!(e.files.write, ["/srv/out"]);
    // An empty list is a choice (the system folders only), not the absence of one: it survives a save.
    let e = with("{read: []}").unwrap();
    assert_eq!(e.files.read, Some(vec![]));
    let again = serde_json::to_value(&e).unwrap();
    assert_eq!(again["files"], serde_json::json!({"read": []}));
    // Nothing said, nothing written.
    let plain = serde_json::to_value(stdio()).unwrap();
    assert!(plain.get("files").is_none(), "{plain}");

    for bad in ["srv", "", "/srv/../etc", "/srv/\n"] {
        for key in ["read", "write"] {
            let mut e = stdio();
            let list = vec![bad.to_owned()];
            match key {
                "read" => e.files.read = Some(list),
                _ => e.files.write = list,
            }
            let m = err("a", &e, false);
            assert!(m.contains(&format!("files.{key}")), "{bad:?}: {m}");
        }
    }
    let mut e = stdio();
    e.files.write = vec!["/srv/a".into(); 17];
    assert!(err("a", &e, false).contains("at most 16"));
    let mut e = http();
    e.files.read = Some(vec![]);
    assert_eq!(
        err("a", &e, false),
        "files is only for stdio servers (command)"
    );
    assert!(with("{execute: [/srv]}").is_err());
}

#[test]
fn resolve_refs_cas() {
    let look = |n: &str| (n == "GH").then(|| "tok".to_string());
    assert_eq!(resolve_refs("Bearer ${GH}", look).unwrap(), "Bearer tok");
    assert_eq!(resolve_refs("plain", look).unwrap(), "plain");
    assert_eq!(
        resolve_refs("Bearer ${NOPE}", look).unwrap_err(),
        "environment variable NOPE is not set"
    );
    assert_eq!(resolve_refs("a$${X}b", look).unwrap(), "a${X}b");
    let e = resolve_refs("${sk-secret-value}", look).unwrap_err();
    assert!(!e.contains("sk-secret-value"), "{e}");
    assert!(resolve_refs("${gh}", look).is_err());
    assert!(resolve_refs("${}", look).is_err());
    assert!(resolve_refs("${GH", look).is_err());
    assert!(resolve_refs(&format!("${{A{}}}", "A".repeat(64)), look).is_err());
}

#[test]
fn dix_sept_serveurs_refuses_et_entree_invalide_toleree() {
    let mut y = String::from("mcp_servers:\n");
    for i in 0..16 {
        y.push_str(&format!("  s{i}:\n    url: https://e.com/{i}\n"));
    }
    assert_eq!(load_yaml(&y).unwrap().mcp_servers.len(), 16);
    y.push_str("  s16:\n    url: https://e.com/16\n");
    invalid(&y, "at most 16 mcp_servers");

    let c = load_yaml(
        "mcp_servers:\n  ok:\n    url: https://e.com\n  bad:\n    url: http://e.com\n  Bad Name:\n    url: https://e.com\n",
    )
    .unwrap();
    assert_eq!(c.mcp_servers.len(), 3);
    let errs = c.mcp_server_errors();
    assert_eq!(errs.len(), 2);
    assert_eq!(errs["bad"], "MCP url must use https");
    assert!(errs.contains_key("Bad Name") && !errs.contains_key("ok"));
}

#[test]
fn aller_retour_save_load() {
    let c = load_yaml(
        "skills:\n  disabled: [a]\nmcp:\n  enabled: true\nmcp_servers:\n  gh:\n    url: https://e.com\n    headers:\n      Authorization: Bearer ${GH}\n",
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    c.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), c);
}
