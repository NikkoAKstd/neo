//! `bootstrap` d'un plugin : son texte est ajouté au contexte de chaque tour des profils dans la portée du
//! plugin, tant que le plugin est ACTIF. Le contexte de tour est dans le message système, jamais compacté
//! (voir `crates/core/tests/compaction.rs`) : c'est la réponse à l'absence d'un hook après compaction.
#![cfg(unix)]

use std::sync::Arc;

use neo_core::TurnContext;
use neo_server::extensions::{Extensions, PluginBootstrapContext};
use neo_server::plugins::scope;
use neo_store::config::Config;
use neo_store::{NewSession, Store};

fn plugin(data: &std::path::Path, name: &str, manifest_extra: &str, bootstrap: Option<&str>) {
    let d = data.join("plugins").join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("plugin.yaml"),
        format!(
            "manifest_version: 1\nname: {name}\nversion: '1.0'\ndescription: d\n{manifest_extra}"
        ),
    )
    .unwrap();
    if let Some(b) = bootstrap {
        std::fs::write(d.join("BOOTSTRAP.md"), b).unwrap();
    }
}

async fn session(store: &Store, profile: &str) -> String {
    store
        .create_session_in_profile(
            NewSession {
                model: "m".into(),
                system_prompt: "s".into(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            },
            profile,
        )
        .await
        .unwrap()
        .id
        .0
}

#[tokio::test]
async fn an_active_plugin_bootstrap_reaches_the_profiles_in_its_scope_only() {
    let t = tempfile::tempdir().unwrap();
    let data = t.path().to_path_buf();
    let store = Store::open(&data.join("neo.db")).unwrap();
    plugin(
        &data,
        "sp",
        "bootstrap: BOOTSTRAP.md\n",
        Some("Use the skills first.\n"),
    );
    plugin(
        &data,
        "off",
        "bootstrap: BOOTSTRAP.md\n",
        Some("NOT ACTIVE\n"),
    );
    let mut cfg = Config::default_for(&data);
    cfg.plugins.enabled = vec!["sp".into()];
    let ext = Arc::new(Extensions::new(store.clone(), &cfg, &data));
    let ctx = PluginBootstrapContext(ext);
    let coder = session(&store, "coder").await;
    let writer = session(&store, "writer").await;

    // For everybody by default; only active plugins count.
    let b = ctx.context_for(&coder, "hi").await.unwrap();
    assert!(
        b.contains("Use the skills first.") && b.contains("plugin `sp`"),
        "{b}"
    );
    assert!(!b.contains("NOT ACTIVE"));
    assert!(ctx.context_for(&writer, "hi").await.is_some());

    // Limited to `coder`: `writer` gets nothing.
    scope::set(&data.join("plugins"), "sp", Some(&["coder".to_string()])).unwrap();
    assert!(ctx.context_for(&coder, "hi").await.is_some());
    assert_eq!(ctx.context_for(&writer, "hi").await, None);
}

#[tokio::test]
async fn a_plugin_without_bootstrap_or_with_a_bad_one_adds_nothing() {
    let t = tempfile::tempdir().unwrap();
    let data = t.path().to_path_buf();
    let store = Store::open(&data.join("neo.db")).unwrap();
    plugin(&data, "plain", "", None);
    plugin(&data, "missing", "bootstrap: BOOTSTRAP.md\n", None);
    plugin(&data, "bad", "bootstrap: ../x.md\n", None);
    // A link is never followed.
    plugin(&data, "linked", "bootstrap: BOOTSTRAP.md\n", None);
    std::fs::write(data.join("secret.md"), "SECRET").unwrap();
    std::os::unix::fs::symlink(
        data.join("secret.md"),
        data.join("plugins/linked/BOOTSTRAP.md"),
    )
    .unwrap();
    let mut cfg = Config::default_for(&data);
    cfg.plugins.enabled = ["plain", "missing", "bad", "linked"]
        .map(String::from)
        .to_vec();
    let ext = Arc::new(Extensions::new(store.clone(), &cfg, &data));
    let s = session(&store, "coder").await;
    assert_eq!(
        PluginBootstrapContext(ext).context_for(&s, "hi").await,
        None
    );
}

#[tokio::test]
async fn a_bootstrap_over_the_size_limit_is_refused_not_truncated() {
    let t = tempfile::tempdir().unwrap();
    let data = t.path().to_path_buf();
    let store = Store::open(&data.join("neo.db")).unwrap();
    plugin(
        &data,
        "big",
        "bootstrap: BOOTSTRAP.md\n",
        Some(&"x".repeat(100_000)),
    );
    plugin(
        &data,
        "ok",
        "bootstrap: BOOTSTRAP.md\n",
        Some(&"y".repeat(8 * 1024)),
    );
    let mut cfg = Config::default_for(&data);
    cfg.plugins.enabled = vec!["big".into(), "ok".into()];
    let ext = Arc::new(Extensions::new(store.clone(), &cfg, &data));
    let s = session(&store, "coder").await;
    let b = PluginBootstrapContext(ext)
        .context_for(&s, "hi")
        .await
        .unwrap();
    assert!(
        b.contains("plugin `ok`") && !b.contains("plugin `big`"),
        "a half text would mislead"
    );
    assert!(b.len() < 9 * 1024, "{}", b.len());
}
