//! `neo_tools::link`: the bytes go through, and each end only talks to the other.
#![cfg(unix)]

mod pods;

use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::link;
use neo_tools::wire::Limits;
use pods::{authority, daemon, end};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const LIMITS: Limits = Limits {
    timeout_s: 5,
    max_output: 1000,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_call_goes_to_the_daemon_of_the_other_pod_and_back() {
    let d = tempfile::tempdir().unwrap();
    let at = |n: &str| d.path().join(n);
    let (tools, core) = (authority(), authority());
    end(&at("tools"), link::TOOLS_NAME, &tools, &core);
    end(&at("core"), "neo-core", &core, &tools);
    daemon(&at("daemon.sock"), "far");
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = tcp.local_addr().unwrap().to_string();
    tokio::spawn(link::serve(
        tcp,
        at("daemon.sock"),
        link::server_config(&at("tools")).unwrap(),
    ));
    let config = link::client_config(&at("core")).unwrap();
    assert!(link::answers(&address, &config).await);

    // A socket left by a previous run does not stop the next one.
    std::fs::write(at("tools.sock"), "").unwrap();
    let near = link::bind(&at("tools.sock")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(at("tools.sock"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    tokio::spawn(link::forward(near, address, config));
    let client = ToolClient::connect(at("tools.sock"), ClientCaps::default());
    let (tx, _rx) = mpsc::channel(1);
    let out = client
        .exec("chat", "1", "shell_exec", json!({}), LIMITS, tx)
        .await
        .unwrap();
    assert_eq!(out.content, "far:chat");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_end_refuses_anyone_but_the_other() {
    let d = tempfile::tempdir().unwrap();
    let at = |n: &str| d.path().join(n);
    let (tools, core, stranger) = (authority(), authority(), authority());
    end(&at("tools"), link::TOOLS_NAME, &tools, &core);
    daemon(&at("daemon.sock"), "far");
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = tcp.local_addr().unwrap().to_string();
    tokio::spawn(link::serve(
        tcp,
        at("daemon.sock"),
        link::server_config(&at("tools")).unwrap(),
    ));
    // The key of ANOTHER tools' pod, or of a stranger, opens nothing.
    for (dir, own) in [("tools-as-client", &tools), ("stranger", &stranger)] {
        end(&at(dir), "neo-core", own, &tools);
        let config = link::client_config(&at(dir)).unwrap();
        assert!(!link::answers(&address, &config).await, "{dir}");
    }
    // The server's end refuses tools that are not ours, and one of ours under another name.
    end(&at("doubting"), "neo-core", &core, &stranger);
    let config = link::client_config(&at("doubting")).unwrap();
    assert!(link::dial(&address, &config).await.is_err());
    end(&at("misnamed"), "neo-other", &tools, &core);
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = tcp.local_addr().unwrap().to_string();
    tokio::spawn(link::serve(
        tcp,
        at("daemon.sock"),
        link::server_config(&at("misnamed")).unwrap(),
    ));
    end(&at("core"), "neo-core", &core, &tools);
    let config = link::client_config(&at("core")).unwrap();
    assert!(link::dial(&other, &config).await.is_err());
    assert!(link::answers(&address, &config).await, "the right one");
}

#[test]
fn a_missing_key_is_named_not_shown() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (authority(), authority());
    end(d.path(), "x", &a, &b);
    std::fs::write(d.path().join("tls.key"), "SECRET").unwrap();
    let why = link::client_config(d.path()).unwrap_err().to_string();
    assert!(why.contains("tls.key") && !why.contains("SECRET"), "{why}");
}
