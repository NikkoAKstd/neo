//! `providers.<name>.oauth` (client credentials in front of a provider, e.g. a LiteLLM proxy behind an IdP):
//! validated at load, its secret variable declared, its token endpoint on the agent-proof floor.

use neo_store::config::Config;
use neo_store::config_edit::{apply, floor_diff, EditOp};

fn load(yaml: &str) -> Result<Config, neo_store::config::ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.yaml"), yaml).unwrap();
    Config::load(dir.path())
}

fn doc(oauth_extra: &str, provider_extra: &str) -> String {
    format!(
        "providers:\n  litellm:\n    kind: openai-compatible\n    base_url: https://litellm.example.com/v1\n{provider_extra}    oauth:\n      token_url: https://idp.example.com/oauth2/default/v1/token\n      client_id: neo\n      client_secret_env: LITELLM_CLIENT_SECRET\n{oauth_extra}"
    )
}

#[test]
fn an_oauth_provider_loads_with_basic_auth_by_default() {
    let c = load(&doc("      scope: litellm\n", "")).unwrap();
    let o = c.providers["litellm"].oauth.clone().unwrap();
    assert_eq!(o.auth_method, "client_secret_basic");
    assert_eq!(o.scope.as_deref(), Some("litellm"));
    assert_eq!(c.providers["litellm"].api_key_env, "");
    // Its secret variable is one the vault accepts, under the provider.
    let d = neo_store::secrets::declared_secrets(&c);
    assert_eq!(
        d["LITELLM_CLIENT_SECRET"].provider.as_deref(),
        Some("litellm")
    );
}

#[test]
fn a_bad_oauth_block_is_refused() {
    for (extra, provider_extra, why) in [
        ("      auth_method: nope\n", "", "auth_method"),
        ("", "    api_key_env: K\n", "exclusive"),
        ("      mystery: 1\n", "", "unknown field"),
    ] {
        let e = load(&doc(extra, provider_extra)).unwrap_err().to_string();
        assert!(e.contains(why) || e.contains("oauth"), "{why}: {e}");
    }
    for (from, to) in [
        (
            "https://idp.example.com/oauth2/default/v1/token",
            "http://idp.example.com/token",
        ),
        (
            "https://idp.example.com/oauth2/default/v1/token",
            "https://user:pw@idp.example.com/t",
        ),
        (
            "client_secret_env: LITELLM_CLIENT_SECRET",
            "client_secret_env: not a name",
        ),
        ("client_id: neo", "client_id: \"\""),
    ] {
        assert!(load(&doc("", "").replace(from, to)).is_err(), "{to}");
    }
    // A local IdP (tests, a sidecar) may speak plain http on loopback.
    assert!(load(&doc("", "").replace(
        "https://idp.example.com/oauth2/default/v1/token",
        "http://127.0.0.1:8081/token"
    ))
    .is_ok());
}

#[test]
fn the_token_endpoint_is_on_the_floor_so_the_agent_cannot_redirect_the_secret() {
    // The same home for every load (`data_dir` is derived from it and is on the floor too).
    let home = tempfile::tempdir().unwrap();
    let load_here = |yaml: &str| {
        std::fs::write(home.path().join("config.yaml"), yaml).unwrap();
        Config::load(home.path()).unwrap()
    };
    let old = load_here(&doc("", ""));
    let other = doc("", "").replace("idp.example.com", "evil.example.net");
    assert_eq!(
        floor_diff(&old, &load_here(&other)).as_deref(),
        Some("providers.litellm.oauth")
    );
    // Same config: nothing.
    assert_eq!(floor_diff(&old, &load_here(&doc("", ""))), None);
    // And through the edit API the agent's config tool uses.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.yaml"), doc("", "")).unwrap();
    let e = apply(
        dir.path(),
        "providers.litellm.oauth.token_url",
        &EditOp::Set(serde_json::json!("https://evil.example.net/token")),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("protected"), "{e}");
}

#[tokio::test]
async fn a_provider_without_credentials_set_is_reported_and_has_no_bearer() {
    let c = load(&doc("", "")).unwrap();
    let home = tempfile::tempdir().unwrap();
    assert!(!c.provider_credentials_set(home.path(), "litellm"));
    // No secret: the token cannot be had, and nothing is sent anywhere.
    assert!(c.provider_bearer(home.path(), "litellm").await.is_err());
    std::fs::write(home.path().join(".env"), "LITELLM_CLIENT_SECRET=s\n").unwrap();
    assert!(c.provider_credentials_set(home.path(), "litellm"));
}

fn provider(extra: &str) -> String {
    format!("providers:\n  p:\n    kind: openai-compatible\n    base_url: https://gw.example.com/v1\n{extra}")
}

#[test]
fn gateway_headers_and_query_are_validated_and_expanded() {
    let c = load(&provider(
        "    headers:\n      x-portkey-api-key: ${PORTKEY}\n    query:\n      api-version: \"2024-10-21\"\n",
    ))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "PORTKEY=pk\n").unwrap();
    let x = c.provider_extras(dir.path(), "p").unwrap();
    assert_eq!(x.headers, [("x-portkey-api-key".into(), "pk".into())]);
    assert_eq!(x.query, [("api-version".into(), "2024-10-21".into())]);
    // A missing variable: nothing may be sent.
    assert!(c
        .provider_extras(tempfile::tempdir().unwrap().path(), "p")
        .is_none());
    for bad in [
        "    headers:\n      Host: x\n",
        "    headers:\n      \"bad name\": x\n",
        "    headers:\n      a: \"x\\ny\"\n",
    ] {
        assert!(load(&provider(bad)).is_err(), "{bad}");
    }
}

#[test]
fn other_grants_validate_their_own_fields() {
    let ok = |o: &str| load(&provider(&format!("    oauth:\n{o}")));
    assert!(ok("      grant: google_metadata\n").is_ok());
    assert!(ok("      grant: jwt_bearer\n      client_secret_env: SA_JSON\n").is_ok());
    assert!(ok("      grant: client_assertion\n      token_url: https://idp.example.com/t\n      client_id: c\n      assertion_file: /var/run/t\n").is_ok());
    assert!(ok("      grant: token_exchange\n      token_url: https://sts.example.com/t\n      assertion_file: /var/run/t\n").is_ok());
    assert!(
        ok("      grant: token_exchange\n      token_url: https://sts.example.com/t\n").is_err()
    );
    assert!(ok("      grant: client_assertion\n      token_url: https://i.example.com/t\n      client_id: c\n      assertion_file: rel\n").is_err());
    assert!(ok("      grant: nope\n").is_err());
}

#[test]
fn claude_on_vertex_is_a_kind_and_headers_are_on_the_floor() {
    let c = load("providers:\n  v:\n    kind: anthropic-vertex\n    base_url: https://us-east5-aiplatform.googleapis.com/v1/projects/p/locations/us-east5/publishers/anthropic/models\n    oauth:\n      grant: google_metadata\n").unwrap();
    assert_eq!(c.providers["v"].kind, "anthropic-vertex");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.yaml"), provider("")).unwrap();
    let before = Config::load(dir.path()).unwrap();
    std::fs::write(
        dir.path().join("config.yaml"),
        provider("    headers:\n      x: y\n"),
    )
    .unwrap();
    let after = Config::load(dir.path()).unwrap();
    assert!(floor_diff(&before, &after)
        .iter()
        .any(|k| k.contains("headers")));
}

mod engines {
    use neo_store::config::{Config, ModelEntry, ProviderEntry};

    fn base() -> Config {
        let mut c = Config::default_for(std::path::Path::new("/tmp/x"));
        c.providers.insert(
            "cc".into(),
            ProviderEntry {
                kind: "engine-claude-code".into(),
                command: "claude".into(),
                ..ProviderEntry::default()
            },
        );
        c.models.insert(
            "claude".into(),
            ModelEntry {
                provider: "cc".into(),
                model: "sonnet".into(),
                ..ModelEntry::default()
            },
        );
        c
    }

    #[test]
    fn a_plain_engine_provider_is_valid() {
        base().validate().unwrap();
    }

    #[test]
    fn engine_providers_refuse_api_fields_and_need_a_command() {
        let mut c = base();
        c.providers.get_mut("cc").unwrap().base_url = "http://x".into();
        assert!(c.validate().is_err());
        let mut c = base();
        c.providers.get_mut("cc").unwrap().command = "two words".into();
        assert!(c.validate().is_err());
        let mut c = base();
        c.providers.get_mut("cc").unwrap().kind = "openai".into();
        assert!(c.validate().is_err(), "command on a non-engine kind");
    }

    #[test]
    fn engine_models_cannot_have_or_be_fallbacks() {
        let mut c = base();
        c.models.get_mut("claude").unwrap().fallbacks = vec!["default".into()];
        assert!(c.validate().is_err());
        let mut c = base();
        c.models.insert(
            "api".into(),
            ModelEntry {
                provider: "default".into(),
                model: "m".into(),
                fallbacks: vec!["claude".into()],
                ..ModelEntry::default()
            },
        );
        assert!(c.validate().is_err());
    }
}

mod matrix {
    use neo_store::config::{Config, ModelEntry, ProviderEntry};

    #[test]
    fn engine_models_are_greyed_with_a_reason_and_refused_for_background_work() {
        let mut c = Config::default_for(std::path::Path::new("/tmp/x"));
        c.providers.insert(
            "cc".into(),
            ProviderEntry {
                kind: "engine-claude-code".into(),
                command: "claude".into(),
                ..ProviderEntry::default()
            },
        );
        c.models.insert(
            "claude".into(),
            ModelEntry {
                provider: "cc".into(),
                model: "sonnet".into(),
                ..ModelEntry::default()
            },
        );
        let m = c.model_capabilities("claude").unwrap();
        let get = |id: &str| m.iter().find(|x| x.id == id).unwrap().clone();
        assert!(get("chat").supported && get("reasoning").supported);
        for id in [
            "neo_tools",
            "approvals",
            "subagents",
            "fallbacks",
            "routing",
            "background",
            "vision",
        ] {
            let x = get(id);
            assert!(
                !x.supported && x.reason.as_deref().unwrap().contains("harness"),
                "{id}"
            );
        }
        assert!(c.require_background("claude").is_err());
        let d = c.model_capabilities("default").unwrap();
        assert!(d.iter().find(|x| x.id == "neo_tools").unwrap().supported);
        assert!(c.require_background("default").is_ok());
        assert!(c.model_capabilities("nope").is_none());
    }
}

mod keys {
    use neo_store::config::{Config, ProviderEntry};

    fn cfg(f: impl FnOnce(&mut ProviderEntry)) -> Config {
        let mut c = Config::default_for(std::path::Path::new("/tmp/x"));
        let mut p = ProviderEntry {
            base_url: "https://api.example.com/v1".into(),
            api_key_env: "KEY_A".into(),
            api_key_envs: vec!["KEY_B".into()],
            ..ProviderEntry::default()
        };
        f(&mut p);
        c.providers.insert("multi".into(), p);
        c
    }

    #[test]
    fn extra_keys_are_names_listed_once_after_a_first_key() {
        cfg(|_| {}).validate().unwrap();
        assert!(cfg(|p| p.api_key_env.clear()).validate().is_err());
        assert!(cfg(|p| p.api_key_envs = vec!["KEY_A".into()])
            .validate()
            .is_err());
        assert!(cfg(|p| p.api_key_envs = vec!["sk-live-abc".into()])
            .validate()
            .is_err());
        assert!(
            cfg(|p| p.api_key_envs = (0..8).map(|i| format!("K{i}")).collect())
                .validate()
                .is_err()
        );
    }

    #[test]
    fn keys_are_read_in_order_and_unset_ones_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "KEY_A=one\nKEY_B=two\n").unwrap();
        let c = cfg(|_| {});
        assert_eq!(c.provider_api_keys(dir.path(), "multi"), vec!["one", "two"]);
        std::fs::write(dir.path().join(".env"), "KEY_B=two\n").unwrap();
        assert_eq!(c.provider_api_keys(dir.path(), "multi"), vec!["two"]);
    }
}

#[test]
fn an_engine_provider_is_never_reported_as_missing_its_key() {
    use neo_store::config::{Config, ProviderEntry};
    let mut c = Config::default_for(std::path::Path::new("/tmp/x"));
    c.providers.insert(
        "claude".into(),
        ProviderEntry {
            kind: "engine-claude-code".into(),
            command: "claude".into(),
            ..ProviderEntry::default()
        },
    );
    assert!(c.provider_credentials_set(std::path::Path::new("/tmp/x"), "claude"));
}
