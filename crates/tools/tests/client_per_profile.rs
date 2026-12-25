//! One tool daemon per profile: the client sends each call to the socket of the session's profile.
#![cfg(unix)]

use std::path::PathBuf;
use std::time::Duration;

use neo_tools::client::BoxFuture;
use neo_tools::client::{ClientCaps, ToolClient, ToolError, WorkspaceResolver, WorkspaceRoute};
use neo_tools::wire::{Limits, Request, Response};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::mpsc;

/// `<profile>-<n>` sessions belong to `<profile>`.
struct ByPrefix;

impl WorkspaceResolver for ByPrefix {
    fn route<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Option<WorkspaceRoute>> {
        Box::pin(async move {
            let profile = session_id.split('-').next()?;
            // `<profile>-ro-<n>`: a read-only member of a workspace shared by `coder`.
            if session_id.contains("-ro-") {
                return Some(WorkspaceRoute {
                    key: "s_docs".into(),
                    daemon: "coder".into(),
                    readonly: true,
                });
            }
            Some(WorkspaceRoute {
                key: format!("p_{profile}"),
                daemon: profile.into(),
                readonly: false,
            })
        })
    }
}

/// Answers every call with the session id it was given, after the readiness handshake.
fn serve(listener: UnixListener) {
    serve_tagged(listener, "");
}

/// Like [`serve`], the answer prefixed with `tag` (to tell two daemons apart).
fn serve_tagged(listener: UnixListener, tag: &'static str) {
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let (r, mut w) = s.into_split();
                let mut rd = BufReader::new(r);
                loop {
                    let mut line = Vec::new();
                    if rd.read_until(b'\n', &mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    match Request::parse(&line) {
                        Ok(Request::Exec {
                            call_id,
                            session_id,
                            ..
                        }) => {
                            let r = Response::Result {
                                call_id,
                                ok: true,
                                content: format!("{tag}{session_id}"),
                                truncated: false,
                            };
                            let mut b = serde_json::to_vec(&r).unwrap();
                            b.push(b'\n');
                            let _ = w.write_all(&b).await;
                        }
                        _ => {
                            let _ = w.write_all(b"{\"op\":\"pong\"}\n").await;
                        }
                    }
                }
            });
        }
    });
}

async fn call(c: &ToolClient, session: &str) -> Result<String, ToolError> {
    call_tool(c, session, "read_file").await
}

async fn call_tool(c: &ToolClient, session: &str, tool: &str) -> Result<String, ToolError> {
    let (tx, _rx) = mpsc::channel(4);
    c.exec(
        session,
        "c",
        tool,
        json!({}),
        Limits {
            timeout_s: 10,
            max_output: 1024,
        },
        tx,
    )
    .await
    .map(|o| o.content)
}

#[tokio::test]
async fn each_profile_is_served_by_its_own_daemon_and_an_unprovisioned_one_is_refused() {
    let dir = tempfile::Builder::new().prefix("pp").tempdir().unwrap();
    let default_sock: PathBuf = dir.path().join("default.sock");
    let template = format!("{}/{{profile}}.sock", dir.path().display());
    serve(UnixListener::bind(&default_sock).unwrap());
    serve(UnixListener::bind(dir.path().join("coder.sock")).unwrap());

    let c = ToolClient::connect_per_profile(
        &default_sock,
        &template,
        ClientCaps::default(),
        Default::default(),
    );
    c.set_workspace_resolver(std::sync::Arc::new(ByPrefix));
    for _ in 0..200 {
        if c.is_available() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(c.is_available());

    // The workspace key a daemon receives is the profile's, whatever the session.
    assert_eq!(call(&c, "default-1").await.unwrap(), "p_default");
    // A profile's daemon: started on first use; waits for its readiness handshake.
    let mut got = Err(ToolError::Unavailable);
    for _ in 0..200 {
        got = call(&c, "coder-7").await;
        if got.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(got.unwrap(), "p_coder");
    // A read-only member of a workspace shared by `coder`: served by coder's daemon under the key of
    // the shared workspace, and only for the tools that read.
    assert_eq!(call(&c, "writer-ro-1").await.unwrap(), "s_docs");
    let e = call_tool(&c, "writer-ro-1", "write_file")
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("read-only"), "{e}");
    let e = call_tool(&c, "writer-ro-1", "shell_exec")
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("read-only"), "{e}");
    // No socket: not provisioned, with the command to run.
    let e = call(&c, "ghost-1").await.unwrap_err().to_string();
    assert!(e.contains("neo-provision-profile ghost"), "{e}");
}

/// A fake provisioning service: `provision` of an allowed name starts a fake daemon on its socket (as systemd
/// would) and answers ok; anything else is refused. Records every request.
fn fake_provisioner(
    socket: std::path::PathBuf,
    dir: std::path::PathBuf,
    refuse: &'static str,
) -> std::sync::Arc<std::sync::Mutex<Vec<String>>> {
    let log: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let l2 = log.clone();
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else {
                return;
            };
            let (r, mut w) = s.into_split();
            let mut line = String::new();
            let _ = BufReader::new(r).read_line(&mut line).await;
            let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
            let (op, name) = (
                v["op"].as_str().unwrap().to_owned(),
                v["profile"].as_str().unwrap().to_owned(),
            );
            l2.lock().unwrap().push(format!("{op} {name}"));
            let reply = if name == refuse {
                json!({"ok": false, "error": "limit_reached"})
            } else {
                if op == "provision" {
                    serve(UnixListener::bind(dir.join(format!("{name}.sock"))).unwrap());
                }
                json!({"ok": true})
            };
            let _ = w.write_all(format!("{reply}\n").as_bytes()).await;
        }
    });
    log
}

#[tokio::test]
async fn a_profile_without_daemon_is_provisioned_on_its_first_call_and_a_refusal_is_remembered() {
    let dir = tempfile::Builder::new().prefix("pv").tempdir().unwrap();
    let default_sock: PathBuf = dir.path().join("default.sock");
    let template = format!("{}/{{profile}}.sock", dir.path().display());
    serve(UnixListener::bind(&default_sock).unwrap());
    let service = dir.path().join("prov.sock");
    let log = fake_provisioner(service.clone(), dir.path().to_path_buf(), "toomany");

    let c = ToolClient::connect_per_profile_with(
        &default_sock,
        &template,
        Some(service),
        ClientCaps::default(),
        Default::default(),
    );
    c.set_workspace_resolver(std::sync::Arc::new(ByPrefix));
    for _ in 0..200 {
        if c.is_available() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // No socket yet: the service is asked once, the call then goes through.
    let mut got = Err(ToolError::Unavailable);
    for _ in 0..200 {
        got = call(&c, "newbie-1").await;
        if got.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(got.unwrap(), "p_newbie");
    assert_eq!(call(&c, "newbie-2").await.unwrap(), "p_newbie");
    assert_eq!(*log.lock().unwrap(), ["provision newbie"], "asked once");

    // A refusal is explained, and not asked again for a minute.
    for _ in 0..3 {
        let e = call(&c, "toomany-1").await.unwrap_err().to_string();
        assert!(
            e.contains("could not be provisioned") && e.contains("limit"),
            "{e}"
        );
    }
    assert_eq!(
        log.lock()
            .unwrap()
            .iter()
            .filter(|l| l.ends_with("toomany"))
            .count(),
        1
    );

    // `default` never asks; an invalid name is refused before reaching the service.
    assert_eq!(call(&c, "default-9").await.unwrap(), "p_default");
    let e = call(&c, "Bad_Name-1").await.unwrap_err().to_string();
    assert!(!e.is_empty());
    assert!(!log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.contains("default") || l.contains("Bad")));

    // Retiring a deleted profile disables its daemon (nothing else).
    c.retire_profile("newbie").await.unwrap();
    assert_eq!(log.lock().unwrap().last().unwrap(), "disable newbie");
}

/// The first call to a profile's daemon (its client is created by that very call) waits for the
/// connection instead of failing at once with `Unavailable`: a room member working in a workspace
/// shared by another profile reached that profile's daemon for the first time since the server
/// started, and was told the daemon was down.
#[tokio::test]
async fn the_first_call_to_a_profile_daemon_waits_for_its_connection() {
    let dir = tempfile::Builder::new().prefix("pf").tempdir().unwrap();
    let default_sock: PathBuf = dir.path().join("default.sock");
    let template = format!("{}/{{profile}}.sock", dir.path().display());
    serve(UnixListener::bind(&default_sock).unwrap());
    serve(UnixListener::bind(dir.path().join("coder.sock")).unwrap());

    let c = ToolClient::connect_per_profile(
        &default_sock,
        &template,
        ClientCaps::default(),
        Default::default(),
    );
    c.set_workspace_resolver(std::sync::Arc::new(ByPrefix));

    // No retry: the very first call, to `coder`'s daemon through the shared workspace, succeeds.
    assert_eq!(call(&c, "introspection-ro-1").await.unwrap(), "s_docs");
}

#[tokio::test]
async fn only_the_root_profiles_reach_the_root_daemon() {
    let dir = tempfile::Builder::new().prefix("pr").tempdir().unwrap();
    let default_sock: PathBuf = dir.path().join("default.sock");
    let root_sock: PathBuf = dir.path().join("root.sock");
    serve_tagged(UnixListener::bind(&default_sock).unwrap(), "plain:");
    serve_tagged(UnixListener::bind(&root_sock).unwrap(), "ROOT:");

    // Sans mode par profil : un seul démon pour tous, sauf les profils racine.
    let c = ToolClient::connect(&default_sock, ClientCaps::default()).with_root_route(
        &root_sock,
        vec!["default".into()],
        ClientCaps::default(),
        Default::default(),
    );
    c.set_workspace_resolver(std::sync::Arc::new(ByPrefix));
    for _ in 0..200 {
        if c.is_available() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(call(&c, "default-1").await.unwrap(), "ROOT:p_default");
    assert_eq!(call(&c, "coder-1").await.unwrap(), "plain:p_coder");

    // Sans profil racine déclaré, le routage n'existe pas, même si un socket est donné.
    let c = ToolClient::connect(&default_sock, ClientCaps::default()).with_root_route(
        &root_sock,
        Vec::new(),
        ClientCaps::default(),
        Default::default(),
    );
    c.set_workspace_resolver(std::sync::Arc::new(ByPrefix));
    assert_eq!(call(&c, "default-1").await.unwrap(), "plain:p_default");
}
