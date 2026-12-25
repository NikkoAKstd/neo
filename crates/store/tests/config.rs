use neo_store::config::{
    mask_secret, read_secret, resolve_home, write_atomic_with, write_secret, Config, ConfigError,
};
use std::fs;
use std::path::PathBuf;

#[test]
fn load_defaults_when_file_missing() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::load(dir.path()).unwrap();
    assert_eq!(cfg, Config::default_for(dir.path()));
    assert_eq!(cfg.server.listen.to_string(), "127.0.0.1:9119");
    assert_eq!(cfg.llm.api_key_env, "OPEN_ROUTER_KEY");
    assert_eq!(cfg.llm.base_url, "https://openrouter.ai/api/v1");
    assert_eq!(cfg.data_dir, dir.path());
}

#[test]
fn partial_file_gets_defaults_for_missing_fields() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), "llm:\n  model: foo/bar\n").unwrap();
    let cfg = Config::load(dir.path()).unwrap();
    assert_eq!(cfg.llm.model, "foo/bar");
    assert_eq!(cfg.llm.api_key_env, "OPEN_ROUTER_KEY");
    assert_eq!(cfg.server.listen.to_string(), "127.0.0.1:9119");
    assert_eq!(cfg.data_dir, dir.path());
}

#[test]
fn save_then_load_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.auth.allowed_logins = vec!["alice".into()];
    cfg.save_atomic(dir.path()).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
}

#[test]
fn save_is_atomic_no_partial_file_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");
    fs::write(&path, "original: true\n").unwrap();
    let err = write_atomic_with(&path, b"new content", || {
        Err(std::io::Error::other("injected failure"))
    });
    assert!(err.is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "original: true\n");
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("config.yaml")]);
}

#[test]
fn save_creates_missing_home_dir() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("nested").join("home");
    Config::default_for(&home).save_atomic(&home).unwrap();
    assert!(home.join("config.yaml").is_file());
}

#[test]
fn env_secret_is_never_in_config_yaml() {
    let dir = tempfile::tempdir().unwrap();
    let secret = "sk-or-v1-supersecretvalue123456";
    write_secret(dir.path(), "OPEN_ROUTER_KEY", secret).unwrap();
    let cfg = Config::default_for(dir.path());
    cfg.save_atomic(dir.path()).unwrap();
    let yaml = fs::read_to_string(dir.path().join("config.yaml")).unwrap();
    assert!(!yaml.contains(secret));
    assert!(!yaml.contains("sk-"));
    assert!(yaml.contains("api_key_env: OPEN_ROUTER_KEY"));
    assert_eq!(cfg.llm.api_key_env, "OPEN_ROUTER_KEY");
    assert_eq!(cfg.llm_api_key(dir.path()).as_deref(), Some(secret));
}

#[test]
fn mask_secret_keeps_last_four_only() {
    assert_eq!(mask_secret("sk-abcdef123456"), "****3456");
    assert_eq!(mask_secret("abcd"), "****");
    assert_eq!(mask_secret("ab"), "**");
    assert_eq!(mask_secret(""), "");
    // multi-byte: counts chars, never slices inside a code point
    assert_eq!(mask_secret("clé-secrète-éàü€"), "****éàü€");
    assert_eq!(mask_secret("é€"), "**");
}

#[test]
fn empty_allowed_logins_is_valid_but_denies_everyone() {
    // An empty `auth.allowed_logins` is valid config: it means NO login is
    // allowed (deny by default), not "allow everyone".
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.yaml"),
        "auth:\n  allowed_logins: []\n",
    )
    .unwrap();
    let cfg = Config::load(dir.path()).unwrap();
    assert!(cfg.auth.allowed_logins.is_empty());
    let other = tempfile::tempdir().unwrap();
    let cfg2 = Config::load(other.path()).unwrap();
    assert!(cfg2.auth.allowed_logins.is_empty());
}

#[test]
fn non_loopback_listen_address_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.yaml"),
        "server:\n  listen: 192.168.1.5:9119\n",
    )
    .unwrap();
    assert!(matches!(
        Config::load(dir.path()),
        Err(ConfigError::NonLoopbackListen(_))
    ));
}

#[test]
fn unspecified_listen_address_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.yaml"),
        "server:\n  listen: 0.0.0.0:9119\n",
    )
    .unwrap();
    assert!(matches!(
        Config::load(dir.path()),
        Err(ConfigError::NonLoopbackListen(_))
    ));
}

#[test]
fn loopback_listen_addresses_are_accepted() {
    for addr in ["127.0.0.1:1", "127.5.6.7:80", "[::1]:9119"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("config.yaml"),
            format!("server:\n  listen: \"{addr}\"\n"),
        )
        .unwrap();
        assert!(Config::load(dir.path()).is_ok(), "{addr}");
    }
}

#[test]
fn invalid_yaml_returns_error_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.yaml"), "llm: [unclosed\n  : :").unwrap();
    assert!(matches!(
        Config::load(dir.path()),
        Err(ConfigError::Parse(_))
    ));
}

#[cfg(unix)]
#[test]
fn env_file_is_created_with_mode_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    write_secret(dir.path(), "A_KEY", "v1").unwrap();
    let mode = fs::metadata(dir.path().join(".env"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn write_secret_preserves_other_keys_and_comments() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".env"),
        "# my comment\nOTHER=keep\nA_KEY=old\n\n# trailing\n",
    )
    .unwrap();
    write_secret(dir.path(), "A_KEY", "new").unwrap();
    write_secret(dir.path(), "B_KEY", "b").unwrap();
    let text = fs::read_to_string(dir.path().join(".env")).unwrap();
    assert_eq!(
        text,
        "# my comment\nOTHER=keep\nA_KEY=new\n\n# trailing\nB_KEY=b\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join(".env"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn read_secret_parses_quotes_and_export() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".env"),
        "export Q1=\"quoted val\"\nQ2='single'\n  SPACED = plain \n",
    )
    .unwrap();
    assert_eq!(read_secret(dir.path(), "Q1").as_deref(), Some("quoted val"));
    assert_eq!(read_secret(dir.path(), "Q2").as_deref(), Some("single"));
    assert_eq!(read_secret(dir.path(), "SPACED").as_deref(), Some("plain"));
}

#[test]
fn read_secret_prefers_dotenv_over_process_env() {
    let dir = tempfile::tempdir().unwrap();
    // PATH is always set in the process environment; .env must win over it.
    fs::write(dir.path().join(".env"), "PATH=from-dotenv\n").unwrap();
    assert_eq!(
        read_secret(dir.path(), "PATH").as_deref(),
        Some("from-dotenv")
    );
    // Falls back to the process env when .env lacks the key.
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        read_secret(empty.path(), "PATH"),
        std::env::var("PATH").ok()
    );
    assert_eq!(read_secret(empty.path(), "NEO_SURELY_UNSET_VAR_X"), None);
}

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    }
}

#[test]
fn resolve_home_uses_override_else_default() {
    let p = resolve_home(env(&[("NEO_HOME", "/tmp/custom"), ("HOME", "/home/u")]));
    assert_eq!(p.unwrap(), PathBuf::from("/tmp/custom"));
    let p = resolve_home(env(&[("HOME", "/home/u")]));
    assert_eq!(p.unwrap(), PathBuf::from("/home/u/.neo"));
}

#[test]
fn resolve_home_rejects_missing_home() {
    assert!(resolve_home(env(&[])).is_err());
    assert!(resolve_home(env(&[("HOME", "")])).is_err());
}

#[test]
fn resolve_home_rejects_relative_override() {
    assert!(resolve_home(env(&[("NEO_HOME", "rel/dir"), ("HOME", "/h")])).is_err());
    assert!(resolve_home(env(&[("HOME", "relhome")])).is_err());
}

#[test]
fn resolve_home_expands_tilde_slash() {
    let p = resolve_home(env(&[("NEO_HOME", "~/x"), ("HOME", "/home/u")]));
    assert_eq!(p.unwrap(), PathBuf::from("/home/u/x"));
    assert!(resolve_home(env(&[("NEO_HOME", "~/x")])).is_err());
}

#[test]
fn resolve_home_rejects_other_tilde_forms() {
    for v in ["~", "~user/x", "~x"] {
        assert!(
            resolve_home(env(&[("NEO_HOME", v), ("HOME", "/h")])).is_err(),
            "{v}"
        );
    }
}

#[test]
fn resolve_home_blank_override_falls_back_to_home() {
    for v in ["", "   ", "\t"] {
        let p = resolve_home(env(&[("NEO_HOME", v), ("HOME", "/home/u")]));
        assert_eq!(p.unwrap(), PathBuf::from("/home/u/.neo"), "{v:?}");
    }
}

fn dir_names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn concurrent_write_secret_calls_do_not_lose_keys() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let home = home.clone();
            std::thread::spawn(move || {
                write_secret(&home, &format!("KEY_{i}"), &format!("val{i}")).unwrap()
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    for i in 0..8 {
        assert_eq!(
            read_secret(&home, &format!("KEY_{i}")),
            Some(format!("val{i}"))
        );
    }
    assert_eq!(dir_names(&home), vec![".env".to_string()]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(home.join(".env"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn concurrent_save_atomic_never_leaves_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let home = home.clone();
            std::thread::spawn(move || {
                let mut cfg = Config::default_for(&home);
                cfg.llm.model = format!("model-{i}");
                cfg.auth.allowed_logins = (0..50).map(|j| format!("user{i}-{j}")).collect();
                for _ in 0..20 {
                    cfg.save_atomic(&home).unwrap();
                    Config::load(&home).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert!(Config::load(&home).is_ok());
    assert_eq!(dir_names(&home), vec!["config.yaml".to_string()]);
}

#[test]
fn save_atomic_writes_long_data_dir_as_plain_scalar() {
    let dir = tempfile::tempdir().unwrap();
    // Far beyond any folding width.
    let long = dir
        .path()
        .join("a".repeat(70))
        .join("b".repeat(70))
        .join("c".repeat(70));
    let cfg = Config::default_for(&long);
    cfg.save_atomic(dir.path()).unwrap();
    let text = fs::read_to_string(dir.path().join("config.yaml")).unwrap();
    let line = text
        .lines()
        .find(|l| l.starts_with("data_dir:"))
        .unwrap_or_else(|| panic!("no data_dir line in:\n{text}"));
    assert!(
        !text.contains(">-") && !text.contains('|'),
        "block scalar in:\n{text}"
    );
    assert!(line.contains(long.to_str().unwrap()), "{line}");
    assert_eq!(Config::load(dir.path()).unwrap().data_dir, long);
}
