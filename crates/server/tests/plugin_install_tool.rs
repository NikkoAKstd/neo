//! L'outil `plugin_install` : installation côté serveur depuis un dépôt Git local (aucun réseau), jamais activée,
//! avec une portée par profil, et la carte d'approbation qui la dit.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use neo_core::{Tool, ToolCtx};
use neo_server::agent_tools::plugin_install::PluginInstallTool;
use neo_server::plugins::scope::Scopes;
use neo_store::config::Config;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args([
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn repo(root: &Path, name: &str, files: &[(&str, &str)]) -> String {
    let dir = root.join("repos").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    for (p, c) in files {
        std::fs::write(dir.join(p), c).unwrap();
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    format!("file://{}", dir.display())
}

fn ctx() -> ToolCtx {
    let (progress, _rx) = mpsc::channel(4);
    ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: CancellationToken::new(),
        progress,
        host: None,
    }
}

fn tool(data: &Path) -> PluginInstallTool {
    let mut cfg = Config::default_for(data);
    cfg.plugins.install.enabled = true;
    PluginInstallTool::new(Arc::new(cfg))
}

const ACME: &[(&str, &str)] = &[
    (
        "plugin.yaml",
        "name: acme\nversion: '1.0'\ndescription: d\n",
    ),
    ("__init__.py", "def register(ctx): pass\n"),
];

#[tokio::test]
async fn a_plugin_is_installed_in_the_global_store_disabled_and_for_the_chosen_profiles() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let url = repo(&root, "acme", ACME);
    let tool = tool(&data);

    // The card says what it does, every time (no "session", no "always").
    let spec = tool
        .approval(&json!({"identifier": url, "profiles": ["coder"]}))
        .unwrap();
    assert!(spec.command.contains("profiles: coder"), "{}", spec.command);
    assert!(!spec.allow_session && !spec.allow_permanent);
    let all = tool.approval(&json!({"identifier": url})).unwrap();
    assert!(all.command.contains("ALL profiles"), "{}", all.command);

    let out = tool
        .call(ctx(), json!({"identifier": url, "profiles": ["coder"]}))
        .await
        .unwrap();
    assert!(
        out.content.contains("DISABLED") && out.content.contains("coder"),
        "{}",
        out.content
    );
    // In the global store (not in any workspace), never enabled.
    let plugins = data.join("plugins");
    assert!(plugins.join("acme").join("plugin.yaml").is_file());
    let cfg = std::fs::read_to_string(data.join("config.yaml")).unwrap_or_default();
    assert!(!cfg.contains("acme"), "installing never enables");
    // Scope: only `coder` sees its skills.
    let s = Scopes::read(&plugins);
    assert!(s.allows("coder", "acme") && !s.allows("writer", "acme"));

    // Installed already: refused, the scope is untouched.
    let e = tool
        .call(ctx(), json!({"identifier": url}))
        .await
        .unwrap_err();
    assert!(!e.is_empty());
    assert!(!Scopes::read(&plugins).allows("writer", "acme"));
}

#[tokio::test]
async fn bad_sources_and_dangerous_content_are_refused_and_leave_nothing() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let tool = tool(&data);
    for bad in [
        json!({"identifier": "catalogname"}),
        json!({"identifier": "a/b", "profiles": []}),
        json!({}),
    ] {
        assert!(tool.call(ctx(), bad).await.is_err());
    }
    assert!(!data.join("plugins").join("scopes.json").exists());
}

#[tokio::test]
async fn a_plugin_with_mcp_servers_cannot_be_limited_to_some_profiles() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let url = repo(
        &root,
        "withmcp",
        &[
            (
                "plugin.yaml",
                "name: withmcp\nversion: '1.0'\ndescription: d\nmcp_servers:\n  srv:\n    command: x\n",
            ),
            ("__init__.py", "def register(ctx): pass\n"),
        ],
    );
    let tool = tool(&data);
    let e = tool
        .call(ctx(), json!({"identifier": url, "profiles": ["coder"]}))
        .await
        .unwrap_err();
    assert!(e.contains("MCP") && e.contains("all profiles"), "{e}");
    assert!(
        !data.join("plugins").join("withmcp").exists(),
        "it was removed"
    );
    assert!(!data.join("plugins").join("scopes.json").exists());
    // For all profiles it installs.
    let ok = tool.call(ctx(), json!({"identifier": url})).await.unwrap();
    assert!(ok.content.contains("all profiles"), "{}", ok.content);
    assert!(data
        .join("plugins")
        .join("withmcp")
        .join("plugin.yaml")
        .is_file());
}
