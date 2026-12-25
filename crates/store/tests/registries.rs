//! Registres de paquets d'entreprise : validation et variables produites.
use neo_store::config::{Config, RegistrySettings};

fn cfg(r: RegistrySettings) -> Config {
    let mut c = Config::default_for(std::path::Path::new("/tmp/x"));
    c.registries = r;
    c
}

fn reg() -> RegistrySettings {
    RegistrySettings {
        npm: Some("https://af.example.com/artifactory/api/npm/npm-virtual".into()),
        pypi: Some("https://af.example.com/artifactory/api/pypi/pypi/simple".into()),
        go: Some("https://af.example.com/artifactory/api/go/go".into()),
        token_env: Some("AF_TOKEN".into()),
        ca_file: Some("/etc/ssl/corp.pem".into()),
        ..RegistrySettings::default()
    }
}

#[test]
fn token_registries_produce_the_package_manager_variables() {
    cfg(reg()).validate().unwrap();
    let (env, secrets) = reg()
        .env(|k| (k == "AF_TOKEN").then(|| "s3cr:t/".to_owned()))
        .unwrap();
    assert_eq!(
        env["npm_config_//af.example.com/artifactory/api/npm/npm-virtual/:_authToken"],
        "s3cr:t/"
    );
    assert_eq!(
        env["PIP_INDEX_URL"],
        "https://__token__:s3cr%3At%2F@af.example.com/artifactory/api/pypi/pypi/simple"
    );
    assert_eq!(env["UV_INDEX_URL"], env["PIP_INDEX_URL"]);
    assert_eq!(
        env["GOPROXY"],
        "https://af.example.com/artifactory/api/go/go"
    );
    assert_eq!(env["NODE_EXTRA_CA_CERTS"], "/etc/ssl/corp.pem");
    assert!(secrets.contains(&"s3cr:t/".to_owned()));
    assert!(secrets.iter().any(|s| s.contains("s3cr%3At%2F")));
}

#[test]
fn basic_credentials_use_the_username() {
    let mut r = reg();
    r.token_env = None;
    r.username_env = Some("AF_USER".into());
    r.password_env = Some("AF_PASS".into());
    cfg(r.clone()).validate().unwrap();
    let (env, _) = r
        .env(|k| match k {
            "AF_USER" => Some("bob".into()),
            "AF_PASS" => Some("pw".into()),
            _ => None,
        })
        .unwrap();
    assert!(env["PIP_INDEX_URL"].starts_with("https://bob:pw@af.example.com/"));
    assert!(env
        .keys()
        .any(|k| k.starts_with("npm_config_//af.example.com/") && k.ends_with(":_auth")));
}

#[test]
fn a_missing_credential_is_an_error_not_a_silent_fallback() {
    assert!(reg().env(|_| None).unwrap_err().contains("AF_TOKEN"));
}

#[test]
fn invalid_registries_are_refused() {
    let bad = |f: fn(&mut RegistrySettings)| {
        let mut r = reg();
        f(&mut r);
        assert!(cfg(r).validate().is_err());
    };
    bad(|r| r.npm = Some("http://af.example.com/npm".into()));
    bad(|r| r.npm = Some("https://user:pw@af.example.com/npm".into()));
    bad(|r| r.pypi = Some("https://af.example.com/simple?x=1".into()));
    bad(|r| r.token_env = Some("not a name".into()));
    bad(|r| r.username_env = Some("U".into()));
    bad(|r| r.ca_file = Some("relative.pem".into()));
    bad(|r| {
        r.npm = None;
        r.pypi = None;
    });
    let mut r = reg();
    r.npm = Some("http://127.0.0.1:8081/npm/".into());
    cfg(r).validate().unwrap();
}
