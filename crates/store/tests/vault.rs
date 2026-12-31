//! Le coffre de secrets : chiffrement au repos, clé, résolution, refus.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use neo_store::config::Config;
use neo_store::secrets::{
    declared_secrets, known_secret_values, register_vault, reserved_secret_name, resolve_secret,
    resolve_secret_source, valid_secret_name, SecretSource, SecretStore, Vault, VaultError,
    MAX_SECRETS, MAX_SECRET_BYTES, VAULT_FILE,
};

fn load_text(text: &str, home: &Path) -> Result<Config, neo_store::config::ConfigError> {
    fs::write(home.join("config.yaml"), text).unwrap();
    Config::load(home)
}

fn key_b64(byte: u8) -> String {
    base64::engine::general_purpose::STANDARD.encode([byte; 32])
}

/// Un coffre à clé d'environnement (la clé ne touche jamais le dossier de données).
fn vault(dir: &Path, byte: u8) -> Vault {
    Vault::open(dir, &[], "", Some(&key_b64(byte)))
}

fn write_key_file(path: &Path, b64: &str, mode: u32) {
    fs::write(path, b64).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_secret_round_trips_and_the_file_never_holds_it_in_clear() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 7);
    assert!(v.is_available());
    let secret = "sk-very-secret-value-0123456789";
    v.set("OPEN_ROUTER_KEY", secret).unwrap();
    assert_eq!(v.get("OPEN_ROUTER_KEY").as_deref(), Some(secret));
    assert_eq!(v.names(), vec!["OPEN_ROUTER_KEY".to_string()]);
    let raw = fs::read(data.path().join(VAULT_FILE)).unwrap();
    assert!(raw.starts_with(b"HVLT\x01"));
    assert!(!String::from_utf8_lossy(&raw).contains("very-secret"));
    assert!(!String::from_utf8_lossy(&raw).contains("OPEN_ROUTER_KEY"));
    let mode = fs::metadata(data.path().join(VAULT_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    // No temporary file is left behind.
    let leftovers: Vec<_> = fs::read_dir(data.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(leftovers, vec![VAULT_FILE.to_string()]);
}

#[test]
fn every_write_uses_a_fresh_nonce() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 1);
    let mut nonces = std::collections::BTreeSet::new();
    for _ in 0..20 {
        v.set("A_KEY", "same-value-every-time").unwrap();
        let raw = fs::read(data.path().join(VAULT_FILE)).unwrap();
        assert!(nonces.insert(raw[5..17].to_vec()), "a nonce was reused");
    }
}

#[test]
fn a_new_process_reads_what_another_wrote_and_a_wrong_key_reads_nothing() {
    let data = tempfile::tempdir().unwrap();
    vault(data.path(), 1).set("A_KEY", "value-one-123").unwrap();
    assert_eq!(
        vault(data.path(), 1).get("A_KEY").as_deref(),
        Some("value-one-123")
    );
    let wrong = vault(data.path(), 2);
    assert_eq!(wrong.get("A_KEY"), None);
    // A vault that cannot be decrypted is never overwritten.
    let before = fs::read(data.path().join(VAULT_FILE)).unwrap();
    let err = wrong.set("B_KEY", "other-value-1").unwrap_err();
    assert!(matches!(err, VaultError::Unavailable(_)), "{err}");
    assert_eq!(fs::read(data.path().join(VAULT_FILE)).unwrap(), before);
}

#[test]
fn a_tampered_truncated_or_unversioned_file_is_refused_and_kept() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 3);
    v.set("A_KEY", "value-one-123").unwrap();
    let path = data.path().join(VAULT_FILE);
    let good = fs::read(&path).unwrap();
    for (label, bad) in [
        ("flipped ciphertext bit", {
            let mut b = good.clone();
            let n = b.len();
            b[n - 20] ^= 1;
            b
        }),
        ("flipped header (AAD)", {
            let mut b = good.clone();
            b[4] = 2;
            b
        }),
        ("truncated", good[..20].to_vec()),
        ("bad magic", {
            let mut b = good.clone();
            b[0] = b'X';
            b
        }),
        ("empty", Vec::new()),
    ] {
        fs::write(&path, &bad).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(v.get("A_KEY"), None, "{label}");
        assert!(v.set("B_KEY", "other-value-1").is_err(), "{label}");
        assert_eq!(fs::read(&path).unwrap(), bad, "{label}: file rewritten");
    }
}

#[test]
fn without_a_key_the_vault_is_unavailable_and_says_so() {
    let data = tempfile::tempdir().unwrap();
    let v = Vault::open(data.path(), &[], "", None);
    assert!(!v.is_available());
    assert!(v
        .unavailable_reason()
        .unwrap()
        .contains("no key configured"));
    assert_eq!(v.get("A_KEY"), None);
    assert!(v.names().is_empty());
    let err = v.set("A_KEY", "value-one-123").unwrap_err();
    assert!(err.to_string().contains("unavailable"), "{err}");
    assert!(!data.path().join(VAULT_FILE).exists());
    // An empty or blank key counts as none.
    assert!(!Vault::open(data.path(), &[], "", Some("  ")).is_available());
}

#[test]
fn the_key_must_be_32_bytes_of_base64() {
    let data = tempfile::tempdir().unwrap();
    for bad in [
        "not base64 at all!!",
        "c2hvcnQ=",
        &base64::engine::general_purpose::STANDARD.encode([1u8; 16]),
        &base64::engine::general_purpose::STANDARD.encode([1u8; 33]),
        "hunter2",
    ] {
        let v = Vault::open(data.path(), &[], "", Some(bad));
        assert!(!v.is_available(), "{bad}");
        // The reason never repeats the key text.
        assert!(!v.unavailable_reason().unwrap().contains(bad), "{bad}");
    }
    // URL-safe alphabet and missing padding are accepted.
    let url = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([9u8; 32]);
    assert!(Vault::open(data.path(), &[], "", Some(&url)).is_available());
}

#[test]
fn the_key_file_wins_over_the_environment_and_must_be_private() {
    let data = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let file = keys.path().join("vault.key");

    write_key_file(&file, &key_b64(5), 0o600);
    let v = Vault::open(data.path(), &[], file.to_str().unwrap(), Some(&key_b64(6)));
    assert!(v.is_available());
    v.set("A_KEY", "value-one-123").unwrap();
    // The file key (5) was used, not the environment key (6).
    assert!(vault(data.path(), 5).get("A_KEY").is_some());
    assert!(vault(data.path(), 6).get("A_KEY").is_none());

    // 0400 is accepted.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(Vault::open(data.path(), &[], file.to_str().unwrap(), None).is_available());

    // Readable by the group or others: refused, and the environment key is NOT a fallback.
    for mode in [0o640, 0o604, 0o644, 0o666] {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        let v = Vault::open(data.path(), &[], file.to_str().unwrap(), Some(&key_b64(5)));
        assert!(!v.is_available(), "{mode:o}");
        assert!(v.unavailable_reason().unwrap().contains("0600"));
    }
}

#[test]
fn the_key_file_must_be_absolute_regular_not_a_link_and_outside_the_data_dir() {
    let data = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let file = keys.path().join("vault.key");
    write_key_file(&file, &key_b64(5), 0o600);

    // Relative path.
    assert!(!Vault::open(data.path(), &[], "vault.key", None).is_available());
    // A symbolic link, even to a good file.
    let link = keys.path().join("link.key");
    symlink(&file, &link).unwrap();
    assert!(!Vault::open(data.path(), &[], link.to_str().unwrap(), None).is_available());
    // A directory, a missing file.
    assert!(!Vault::open(data.path(), &[], keys.path().to_str().unwrap(), None).is_available());
    let missing = Vault::open(data.path(), &[], "/nonexistent/vault.key", None);
    assert_eq!(
        missing.unavailable_reason(),
        Some("the vault key file /nonexistent/vault.key cannot be opened: it does not exist")
    );
    // In the data directory (or under it), or in a directory kept out.
    let inside = data.path().join("vault.key");
    write_key_file(&inside, &key_b64(5), 0o600);
    let v = Vault::open(data.path(), &[], inside.to_str().unwrap(), None);
    assert!(!v.is_available());
    assert!(v.unavailable_reason().unwrap().contains("must not live"));
    let sub = data.path().join("sub");
    fs::create_dir(&sub).unwrap();
    write_key_file(&sub.join("k"), &key_b64(5), 0o600);
    assert!(!Vault::open(data.path(), &[], sub.join("k").to_str().unwrap(), None).is_available());
    assert!(!Vault::open(data.path(), &[keys.path()], file.to_str().unwrap(), None).is_available());
    // Wrong contents.
    write_key_file(&file, "short", 0o600);
    assert!(!Vault::open(data.path(), &[], file.to_str().unwrap(), None).is_available());
}

#[test]
fn a_vault_file_open_to_others_or_a_link_is_refused() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 1);
    v.set("A_KEY", "value-one-123").unwrap();
    let path = data.path().join(VAULT_FILE);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(v.get("A_KEY"), None);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(v.get("A_KEY").is_some());
    // Replaced by a link to a copy.
    let copy = data.path().join("copy");
    fs::copy(&path, &copy).unwrap();
    fs::remove_file(&path).unwrap();
    symlink(&copy, &path).unwrap();
    assert_eq!(v.get("A_KEY"), None);
}

#[test]
fn names_values_and_sizes_are_checked() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 1);
    for bad in [
        "",
        "1KEY",
        "A KEY",
        "A=B",
        "A-B",
        "A\nB",
        "é_KEY",
        &"A".repeat(129),
    ] {
        assert!(
            matches!(v.set(bad, "value-one-123"), Err(VaultError::InvalidName(_))),
            "{bad:?}"
        );
        assert!(!valid_secret_name(bad));
    }
    assert!(matches!(
        v.set("A_KEY", ""),
        Err(VaultError::InvalidValue(_))
    ));
    assert!(matches!(
        v.set("A_KEY", "a\0b"),
        Err(VaultError::InvalidValue(_))
    ));
    for bad in ["a\rb", "a\u{2028}b", "a\u{0085}b", "a\u{7f}b", "a\u{1b}[0m"] {
        assert!(
            matches!(v.set("A_KEY", bad), Err(VaultError::InvalidValue(_))),
            "{bad:?}"
        );
    }
    // A multi-line key (PEM) is still a valid secret.
    v.set("PEM_KEY", "-----BEGIN-----\n\tabc\n-----END-----")
        .unwrap();
    let big = "x".repeat(MAX_SECRET_BYTES + 1);
    let err = v.set("A_KEY", &big).unwrap_err();
    assert!(
        !err.to_string().contains("xxxx"),
        "the value is never echoed"
    );
    v.set("A_KEY", &"x".repeat(MAX_SECRET_BYTES)).unwrap();
    // Values may hold newlines and quotes.
    v.set("PEM_KEY", "line1\nline2 \"q\" 'r' \\ é").unwrap();
    assert_eq!(
        v.get("PEM_KEY").as_deref(),
        Some("line1\nline2 \"q\" 'r' \\ é")
    );
    assert!(valid_secret_name("OPEN_ROUTER_KEY") && valid_secret_name("_x1"));
}

#[test]
fn the_vault_holds_a_bounded_number_of_secrets() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 1);
    for i in 0..MAX_SECRETS {
        v.set(&format!("K_{i}"), "value-one-123").unwrap();
    }
    assert!(matches!(
        v.set("ONE_TOO_MANY", "value-one-123"),
        Err(VaultError::Full)
    ));
    // Replacing an existing one is still fine.
    v.set("K_0", "value-two-456").unwrap();
    assert_eq!(v.names().len(), MAX_SECRETS);
}

#[test]
fn remove_deletes_one_secret_and_reports_a_missing_one() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 1);
    v.set("A_KEY", "value-one-123").unwrap();
    v.set("B_KEY", "value-two-456").unwrap();
    assert!(v.remove("A_KEY").unwrap());
    assert!(!v.remove("A_KEY").unwrap());
    assert_eq!(v.get("A_KEY"), None);
    assert_eq!(v.get("B_KEY").as_deref(), Some("value-two-456"));
    assert!(matches!(
        v.remove("bad name"),
        Err(VaultError::InvalidName(_))
    ));
}

#[test]
fn reserved_names_are_refused() {
    for name in [
        "PATH",
        "path",
        "HOME",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "SHELL",
        "IFS",
        "BASH_ENV",
        "PYTHONPATH",
        "NODE_OPTIONS",
        "HTTPS_PROXY",
        "SSL_CERT_FILE",
        "NEO_VAULT_KEY",
        "NEO_HOME",
        "GIT_SSH_COMMAND",
        "LC_ALL",
        "XDG_CONFIG_HOME",
        "LISTEN_FDS",
    ] {
        assert!(reserved_secret_name(name), "{name}");
    }
    for name in [
        "OPEN_ROUTER_KEY",
        "TAVILY_API_KEY",
        "GITHUB_TOKEN",
        "PATHOLOGY_KEY",
        "MY_HOME_KEY",
    ] {
        assert!(!reserved_secret_name(name), "{name}");
    }
}

// ------------------------------------------------------------ résolution

#[test]
fn resolution_order_is_dotenv_then_environment_then_vault() {
    let home = tempfile::tempdir().unwrap();
    let v = Arc::new(vault(home.path(), 1));
    register_vault(home.path(), v.clone());
    let name = "BSEC_RESOLVE_ORDER_KEY";

    // Nothing anywhere.
    assert_eq!(resolve_secret(home.path(), name), None);

    // Vault only.
    v.set(name, "from-the-vault-123").unwrap();
    assert_eq!(
        resolve_secret_source(home.path(), name),
        Some(("from-the-vault-123".into(), SecretSource::Vault))
    );

    // The process environment wins over the vault.
    std::env::set_var(name, "from-the-environment");
    assert_eq!(
        resolve_secret_source(home.path(), name),
        Some(("from-the-environment".into(), SecretSource::Env))
    );

    // `.env` wins over both.
    fs::write(
        home.path().join(".env"),
        format!("{name}=from-dotenv-file\n"),
    )
    .unwrap();
    assert_eq!(
        resolve_secret(home.path(), name).as_deref(),
        Some("from-dotenv-file")
    );

    // An empty environment value yields to the vault (and stays the answer when the vault has none).
    fs::remove_file(home.path().join(".env")).unwrap();
    std::env::set_var(name, "  ");
    assert_eq!(
        resolve_secret(home.path(), name).as_deref(),
        Some("from-the-vault-123")
    );
    v.remove(name).unwrap();
    assert_eq!(resolve_secret(home.path(), name).as_deref(), Some("  "));
    std::env::remove_var(name);
    assert_eq!(resolve_secret(home.path(), name), None);
}

#[test]
fn read_secret_and_the_config_accessors_go_through_the_same_resolution() {
    let home = tempfile::tempdir().unwrap();
    let v = Arc::new(vault(home.path(), 1));
    register_vault(home.path(), v.clone());
    let mut cfg = Config::default_for(home.path());
    cfg.llm.api_key_env = "BSEC_LLM_KEY_X".into();
    cfg.web.search.api_key_env = "BSEC_SEARCH_KEY_X".into();
    assert_eq!(cfg.llm_api_key(home.path()), None);
    v.set("BSEC_LLM_KEY_X", "vault-llm-key-123").unwrap();
    v.set("BSEC_SEARCH_KEY_X", "vault-search-key-123").unwrap();
    assert_eq!(
        cfg.llm_api_key(home.path()).as_deref(),
        Some("vault-llm-key-123")
    );
    assert_eq!(
        cfg.provider_api_key(home.path(), "default").as_deref(),
        Some("vault-llm-key-123")
    );
    assert_eq!(
        cfg.web_search_key(home.path()).as_deref(),
        Some("vault-search-key-123")
    );
    assert_eq!(
        neo_store::config::read_secret(home.path(), "BSEC_LLM_KEY_X").as_deref(),
        Some("vault-llm-key-123")
    );
    assert_eq!(
        SecretStore::new(home.path())
            .resolve("BSEC_LLM_KEY_X")
            .as_deref(),
        Some("vault-llm-key-123")
    );
    assert_eq!(
        SecretStore::new(home.path()).source("BSEC_LLM_KEY_X"),
        Some(SecretSource::Vault)
    );
}

#[test]
fn a_credentialed_command_resolves_its_references_from_the_vault() {
    let home = tempfile::tempdir().unwrap();
    let v = Arc::new(vault(home.path(), 1));
    register_vault(home.path(), v.clone());
    let cfg = load_text(
        "tools:\n  credentials:\n    gh:\n      program: gh\n      env:\n        GH_TOKEN: ${BSEC_GH_TOKEN_X}\n      allow: [[pr]]\n",
        home.path(),
    )
    .unwrap();
    assert!(cfg.cli_env(home.path(), "gh").is_err());
    v.set("BSEC_GH_TOKEN_X", "ghp_vaulttoken0123456789")
        .unwrap();
    assert_eq!(
        cfg.cli_env(home.path(), "gh").unwrap()["GH_TOKEN"],
        "ghp_vaulttoken0123456789"
    );
}

#[test]
fn declared_secrets_are_exactly_the_variables_the_config_references() {
    let home = tempfile::tempdir().unwrap();
    let cfg = load_text(
        "llm:\n  api_key_env: LLM_KEY\nproviders:\n  groq:\n    base_url: https://api.groq.com/openai/v1\n    api_key_env: GROQ_KEY\n  local:\n    base_url: http://127.0.0.1:8080/v1\nweb:\n  search:\n    api_key_env: SEARCH_KEY\ntools:\n  credentials:\n    gh:\n      program: gh\n      env:\n        GH_TOKEN: ${GITHUB_TOKEN}\n      allow: [[pr]]\nmcp_servers:\n  srv:\n    url: https://example.com/mcp\n    headers:\n      Authorization: Bearer ${SRV_TOKEN}\n",
        home.path(),
    )
    .unwrap();
    let d = declared_secrets(&cfg);
    let names: Vec<&str> = d.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        vec![
            // Toujours déclarée : la clé du classement des modèles se colle dans Réglages › Modèles.
            "ARTIFICIAL_ANALYSIS_API_KEY",
            // Le mode Code lit GITHUB_TOKEN, puis GH_TOKEN.
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GITLAB_TOKEN",
            "GROQ_KEY",
            "LLM_KEY",
            "SEARCH_KEY",
            "SRV_TOKEN",
            "XAI_API_KEY"
        ]
    );
    assert_eq!(d["GROQ_KEY"].category, "provider");
    assert_eq!(d["GROQ_KEY"].provider.as_deref(), Some("groq"));
    assert_eq!(d["SEARCH_KEY"].category, "search");
    assert_eq!(d["GITHUB_TOKEN"].category, "tool");
    assert!(d["GH_TOKEN"].fallback && !d["GITHUB_TOKEN"].fallback);
    let named = load_text(
        "mcp_servers:\n  srv:\n    url: https://example.com/mcp\n    headers:\n      Authorization: Bearer ${GH_TOKEN}\n",
        home.path(),
    )
    .unwrap();
    assert!(!declared_secrets(&named)["GH_TOKEN"].fallback);
}

#[test]
fn a_reserved_variable_named_by_the_config_is_not_declared() {
    let home = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(home.path());
    cfg.llm.api_key_env = "PATH".into();
    assert!(!declared_secrets(&cfg).contains_key("PATH"));
}

#[test]
fn known_values_cover_declared_variables_the_whole_vault_and_the_vault_key() {
    let home = tempfile::tempdir().unwrap();
    let v = Arc::new(vault(home.path(), 1));
    register_vault(home.path(), v.clone());
    let mut cfg = Config::default_for(home.path());
    cfg.llm.api_key_env = "BSEC_KNOWN_LLM_X".into();
    v.set("BSEC_KNOWN_LLM_X", "declared-vault-value-1").unwrap();
    v.set("NOT_DECLARED_ANYWHERE", "undeclared-vault-value")
        .unwrap();
    std::env::set_var("BSEC_KNOWN_ENV_X", "plain-env-value-xyz");
    cfg.web.search.api_key_env = "BSEC_KNOWN_ENV_X".into();
    let known = known_secret_values(&cfg, home.path());
    for want in [
        "declared-vault-value-1",
        "undeclared-vault-value",
        "plain-env-value-xyz",
    ] {
        assert!(known.iter().any(|k| k == want), "{want}");
    }
    std::env::remove_var("BSEC_KNOWN_ENV_X");
}

#[test]
fn the_debug_output_of_a_vault_shows_neither_key_nor_secrets() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 7);
    v.set("A_KEY", "value-one-123").unwrap();
    let dbg = format!("{v:?}");
    assert!(!dbg.contains(&key_b64(7)) && !dbg.contains("value-one"));
}

#[test]
fn declared_secrets_cover_webhooks_memory_http_and_search_fallbacks() {
    let home = tempfile::tempdir().unwrap();
    let cfg = load_text(
        "web:\n  search:\n    provider: brave\n    fallbacks: [exa, duckduckgo]\n    key_env:\n      brave: MY_BRAVE_KEY\nmemory:\n  provider: http\n  http:\n    url: https://memory.example.com/v1\n    api_key_env: MEM_KEY\nwebhooks:\n  targets:\n    - id: ops\n      url: https://hooks.example.com/x\n      events: [turn.failed]\n      secret_env: HOOK_SECRET\n",
        home.path(),
    );
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => panic!("{e}"),
    };
    let d = declared_secrets(&cfg);
    for (name, restart) in [
        ("MY_BRAVE_KEY", true),
        ("EXA_API_KEY", true),
        ("XAI_API_KEY", true),
        ("MEM_KEY", false),
        ("HOOK_SECRET", false),
    ] {
        assert_eq!(
            d.get(name).map(|x| x.restart_required),
            Some(restart),
            "{name}"
        );
    }
}

#[test]
fn declared_secrets_cover_the_oauth_client_of_an_mcp_server() {
    let home = tempfile::tempdir().unwrap();
    let cfg = load_text(
        "mcp_servers:\n  gmail:\n    url: https://gmailmcp.example.com/mcp/v1\n    auth: oauth\n    oauth:\n      client_id: abc\n      client_secret_env: MCP_GMAIL_CLIENT_SECRET\n",
        home.path(),
    );
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => panic!("{e}"),
    };
    let d = declared_secrets(&cfg);
    assert_eq!(
        d.get("MCP_GMAIL_CLIENT_SECRET").map(|x| x.restart_required),
        Some(false)
    );
}

#[test]
fn a_vault_that_disappears_is_an_outage_not_an_empty_vault() {
    let data = tempfile::tempdir().unwrap();
    let v = vault(data.path(), 7);
    v.set("FIRST_TOKEN", "first-secret-value").unwrap();
    let (file, away) = (data.path().join(VAULT_FILE), data.path().join("away"));
    fs::rename(&file, &away).unwrap();

    // Nothing is written next to the real vault, and outputs are still masked.
    let refused = v.set("SECOND_TOKEN", "second-secret-value");
    assert!(matches!(refused, Err(VaultError::Unavailable(_))));
    assert!(v.ready().is_err());
    assert!(!file.exists());
    assert_eq!(v.values(), ["first-secret-value"]);

    fs::rename(&away, &file).unwrap();
    v.set("SECOND_TOKEN", "second-secret-value").unwrap();
    assert_eq!(v.get("FIRST_TOKEN").as_deref(), Some("first-secret-value"));
}
