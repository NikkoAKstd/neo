//! Politique réseau du démon : plafond, politique effective d'un appel, fichier de
//! politique ; et ce que le serveur envoie (`ProxyTool`).
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_core::Tool;
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::net::{effective, load_network, parse_network_text, plan, NetPlan};
use neo_tools::proxy::ProxyTool;
use serde_json::json;

fn s(mode: NetMode, allow: &[&str]) -> NetSettings {
    NetSettings {
        mode,
        allow: allow.iter().map(|x| x.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn without_a_ceiling_the_server_policy_decides() {
    let open = NetSettings::default();
    assert_eq!(plan(&effective(&open, None)), NetPlan::Open);
    assert_eq!(
        plan(&effective(&open, Some(&s(NetMode::Deny, &[])))),
        NetPlan::Deny
    );
    match plan(&effective(
        &open,
        Some(&s(NetMode::Allowlist, &["pypi.org"])),
    )) {
        NetPlan::Allow(r, _) => assert_eq!(r.len(), 1),
        p => panic!("{p:?}"),
    }
}

#[test]
fn a_server_request_can_never_loosen_the_ceiling() {
    // Plafond deny : quoi que dise le serveur (ou un modèle qui forgerait l'argument).
    let deny = s(NetMode::Deny, &[]);
    for asked in [
        None,
        Some(NetSettings::default()),
        Some(s(NetMode::Allowlist, &["pypi.org"])),
        Some(s(NetMode::Deny, &[])),
    ] {
        assert_eq!(
            plan(&effective(&deny, asked.as_ref())),
            NetPlan::Deny,
            "{asked:?}"
        );
    }
    // Plafond allowlist : open devient la liste du plafond ; une autre liste, l'intersection.
    let ceiling = s(NetMode::Allowlist, &["pypi.org", "registry.npmjs.org"]);
    assert_eq!(
        plan(&effective(&ceiling, Some(&NetSettings::default()))),
        plan(&effective(&ceiling, None))
    );
    match plan(&effective(
        &ceiling,
        Some(&s(NetMode::Allowlist, &["pypi.org", "evil.example.com"])),
    )) {
        NetPlan::Allow(r, _) => {
            assert_eq!(r.len(), 1);
            assert_eq!(r[0].host, "pypi.org");
        }
        p => panic!("{p:?}"),
    }
    assert_eq!(
        plan(&effective(
            &ceiling,
            Some(&s(NetMode::Allowlist, &["evil.example.com"]))
        )),
        NetPlan::Deny
    );
}

#[test]
fn an_invalid_request_is_denied_not_ignored() {
    let open = NetSettings::default();
    for bad in [
        s(NetMode::Allowlist, &[]),
        s(NetMode::Allowlist, &["127.0.0.1"]),
        s(NetMode::Open, &["pypi.org"]),
    ] {
        assert_eq!(
            plan(&effective(&open, Some(&bad))),
            NetPlan::Deny,
            "{bad:?}"
        );
    }
}

#[test]
fn network_text_is_strict() {
    let ok =
        parse_network_text("# commentaire\nmode allowlist\nallow @registries\nallow github.com\n")
            .unwrap();
    assert_eq!(ok.mode, NetMode::Allowlist);
    assert_eq!(ok.rules().len(), 7);
    assert_eq!(parse_network_text("").unwrap(), NetSettings::default());
    assert_eq!(
        parse_network_text("mode deny\n").unwrap().mode,
        NetMode::Deny
    );
    for bad in [
        "mode permit",
        "mode",
        "mode open\nmode deny",
        "allow pypi.org", // allow sans allowlist
        "mode allowlist", // allowlist sans entrée
        "mode allowlist\nallow 10.0.0.1",
        "mode allowlist\nallow *.pypi.org",
        "mode allowlist\nallow pypi.org\nextra x",
        "mode open\nallow pypi.org",
    ] {
        assert!(parse_network_text(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_network_file_must_belong_to_the_administrator() {
    let tmp = tempfile::tempdir().unwrap();
    let me = unsafe { libc::geteuid() };
    let f = tmp.path().join("tools-network");
    // Absent : aucun plafond.
    assert_eq!(
        load_network(Some(&f), &[], me).unwrap(),
        NetSettings::default()
    );
    std::fs::write(&f, "mode deny\n").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(load_network(Some(&f), &[], me).unwrap().mode, NetMode::Deny);
    // Inscriptible par le groupe ou les autres : refusé.
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o664)).unwrap();
    assert!(load_network(Some(&f), &[], me).is_err());
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(load_network(Some(&f), &[], me).is_err());
    // Un autre propriétaire que celui de confiance : refusé.
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load_network(Some(&f), &[], me + 1).is_err());
    // Un lien symbolique n'est pas un fichier : refusé.
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&f, &link).unwrap();
    assert!(load_network(Some(&link), &[], me).is_err());
    // Trop gros.
    std::fs::write(&f, "#".repeat(20_000)).unwrap();
    assert!(load_network(Some(&f), &[], me).is_err());
    // Les arguments s'ajoutent au fichier (mêmes directives).
    let args = vec!["mode allowlist".to_string(), "allow pypi.org".to_string()];
    assert_eq!(
        load_network(None, &args, me).unwrap().mode,
        NetMode::Allowlist
    );
}

fn client() -> Arc<ToolClient> {
    Arc::new(ToolClient::connect(
        "/nonexistent/neo-test.sock",
        ClientCaps::default(),
    ))
}

#[tokio::test]
async fn the_shell_tool_sends_the_server_policy_and_never_the_models() {
    let args = json!({"command": "ls", "net": {"mode": "open"}});
    // Politique par défaut : un `net` du modèle est retiré.
    let t = ProxyTool::new(client(), "shell_exec").unwrap();
    let out = t.prepare_args("s", args.clone());
    assert!(out.get("net").is_none(), "{out}");
    // Politique du serveur : elle remplace ce que le modèle a écrit.
    let policy = s(NetMode::Allowlist, &["pypi.org"]);
    let t = ProxyTool::new(client(), "shell_exec")
        .unwrap()
        .with_net(policy.clone());
    let out = t.prepare_args("s", args);
    assert_eq!(out["net"], serde_json::to_value(&policy).unwrap());
    assert_eq!(out["command"], "ls");
    let t = ProxyTool::new(client(), "shell_exec")
        .unwrap()
        .with_net(s(NetMode::Deny, &[]));
    assert_eq!(
        t.prepare_args("s", json!({"command": "ls"}))["net"]["mode"],
        "deny"
    );
    // Les autres outils ne portent pas de `net`.
    let t = ProxyTool::new(client(), "read_file")
        .unwrap()
        .with_net(s(NetMode::Deny, &[]));
    assert!(t
        .prepare_args("s", json!({"path": "a"}))
        .get("net")
        .is_none());
}

#[tokio::test]
async fn an_install_card_offers_no_memory() {
    let t = ProxyTool::new(client(), "shell_exec").unwrap();
    let card = |c: &str| t.approval(&json!({"command": c})).unwrap();
    for c in [
        "pip install requests",
        "npm install left-pad",
        "cargo add serde",
    ] {
        let a = card(c);
        assert!(!a.allow_session && !a.allow_permanent, "{c}");
        assert_eq!(a.pattern_key, format!("shell_exec:{c}"));
    }
    // Une commande ordinaire garde ses choix.
    let a = card("ls -la");
    assert!(a.allow_session && a.allow_permanent);
}
