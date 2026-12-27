//! Isolation réseau réelle d'un appel : espace de noms vide, proxy dans l'espace de
//! noms, capacités perdues. Il faut que le noyau accorde `unshare(CLONE_NEWUSER|CLONE_NEWNET)` à
//! ce processus ; sinon le test le DIT et s'arrête (le démon, lui, refuserait l'appel : échec
//! fermé, voir `spawn_error`). Les tests d'imposition par l'unité systemd (RestrictNamespaces,
//! IPAddressDeny) sont dans scripts/verify-isolation.sh, sur la machine cible.
#![cfg(target_os = "linux")]

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use neo_tools::daemon::netns::{child_net, recv_listener, ChildNet};
use neo_tools::daemon::netproxy::{serve, Dialer, Proxy, Resolver};

fn python() -> Option<&'static str> {
    ["/usr/bin/python3", "/usr/local/bin/python3", "/bin/python3"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
}

/// Lance `python3 -c script` avec le réseau demandé. `None` : le noyau refuse l'isolement.
fn run(net: ChildNet, script: &str) -> Option<Output> {
    let py = python()?;
    let mut cmd = Command::new(py);
    cmd.arg("-c").arg(script).stdin(Stdio::null());
    // SAFETY: `child_net` ne fait que des appels système.
    unsafe {
        cmd.pre_exec(move || child_net(net));
    }
    match cmd.output() {
        Ok(o) => Some(o),
        Err(e)
            if e.kind() == std::io::ErrorKind::PermissionDenied
                || e.raw_os_error() == Some(libc::EINVAL) =>
        {
            neo_testkit::skip(format!(
                "unprivileged user namespaces are not available here ({e})"
            ));
            None
        }
        Err(e) => panic!("spawn failed: {e}"),
    }
}

const PROBE: &str = r#"
import socket, sys, json
def tryc(host, port, fam=socket.AF_INET):
    try:
        s = socket.socket(fam, socket.SOCK_STREAM); s.settimeout(2)
        s.connect((host, port)); return "connected"
    except Exception as e:
        return type(e).__name__ + ":" + str(getattr(e, "errno", ""))
res = {
  "dev": [l.split(":")[0].strip() for l in open("/proc/net/dev").read().splitlines()[2:]],
  "caps": [l.split()[1] for l in open("/proc/self/status") if l.startswith("CapEff")][0],
  "host_loopback": tryc("127.0.0.1", int(sys.argv[1]) if len(sys.argv) > 1 else 1),
  "internet": tryc("1.1.1.1", 53),
  "metadata": tryc("169.254.169.254", 80),
  "v6": tryc("::1", 80, socket.AF_INET6),
}
print(json.dumps(res))
"#;

#[test]
fn an_isolated_call_reaches_nothing() {
    // Un serveur du côté de l'hôte, sur son loopback : l'appel isolé ne doit pas l'atteindre.
    let host = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = host.local_addr().unwrap().port();
    let script = PROBE.replace("sys.argv[1]", &port.to_string());
    let Some(out) = run(ChildNet::Isolated, &script) else {
        return;
    };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["dev"],
        serde_json::json!(["lo"]),
        "only the empty loopback: {v}"
    );
    assert_eq!(
        v["caps"], "0000000000000000",
        "capabilities are gone after exec: {v}"
    );
    for k in ["host_loopback", "internet", "metadata", "v6"] {
        let r = v[k].as_str().unwrap();
        assert!(!r.starts_with("connected"), "{k}: {r}");
    }
    // Rien n'est arrivé au serveur de l'hôte.
    host.set_nonblocking(true).unwrap();
    assert!(
        host.accept().is_err(),
        "the isolated call reached the host loopback"
    );
}

#[test]
fn the_parent_is_not_isolated() {
    // Contrôle : le processus de test lui-même garde ses interfaces (l'isolement est par appel).
    let dev = std::fs::read_to_string("/proc/net/dev").unwrap();
    assert!(dev
        .lines()
        .skip(2)
        .any(|l| l.trim_start().starts_with("lo:")));
}

struct Fixed(Vec<std::net::IpAddr>);
#[async_trait::async_trait]
impl Resolver for Fixed {
    async fn resolve(&self, _h: &str, _p: u16) -> std::io::Result<Vec<std::net::IpAddr>> {
        Ok(self.0.clone())
    }
}
struct ToOrigin(std::net::SocketAddr);
#[async_trait::async_trait]
impl Dialer for ToOrigin {
    async fn dial(&self, _a: std::net::SocketAddr) -> std::io::Result<tokio::net::TcpStream> {
        tokio::net::TcpStream::connect(self.0).await
    }
}

const VIA_PROXY: &str = r#"
import socket, json
def connect(target):
    s = socket.create_connection(("127.0.0.53", 3128), timeout=5)
    s.sendall(("CONNECT %s HTTP/1.1\r\n\r\n" % target).encode())
    return s.recv(200).decode().split("\r\n")[0]
print(json.dumps({
  "allowed": connect("pypi.org:443"),
  "other": connect("evil.example:443"),
  "metadata": connect("169.254.169.254:80"),
  "ip": connect("1.1.1.1:443"),
}))
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_only_way_out_is_the_filtering_proxy() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let net = ChildNet::Proxied {
        sock: theirs.as_raw_fd(),
    };
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((_c, _)) = origin.accept().await else {
                return;
            };
            std::mem::forget(_c); // garde le tunnel ouvert
        }
    });
    let script = VIA_PROXY.to_string();
    let child = tokio::task::spawn_blocking(move || {
        let r = run(net, &script);
        drop(theirs);
        r
    });
    // Le démon reçoit le socket d'écoute créé DANS l'espace de noms de l'enfant, puis le sert.
    let listener = loop {
        match recv_listener(&ours) {
            Ok(l) => break Some(l),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if child.is_finished() {
                    break None;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            // The child ended without sending anything (the socket was closed: no control message). That is
            // what a refused isolation looks like; the check below insists the child really did not run.
            Err(_) => break None,
        }
    };
    let Some(listener) = listener else {
        assert!(
            child.await.unwrap().is_none(),
            "no listener but the child ran"
        );
        return;
    };
    listener.set_nonblocking(true).unwrap();
    let rules = neo_tools::daemon::net::parse_network_text("mode allowlist\nallow pypi.org\n")
        .unwrap()
        .rules();
    let proxy = Arc::new(Proxy::with(
        rules,
        Arc::new(Fixed(vec!["151.101.0.223".parse().unwrap()])),
        Arc::new(ToOrigin(origin_addr)),
    ));
    let _h = serve(tokio::net::TcpListener::from_std(listener).unwrap(), proxy);
    let out = child.await.unwrap().expect("child ran");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["allowed"].as_str().unwrap().contains("200"), "{v}");
    for k in ["other", "metadata", "ip"] {
        assert!(v[k].as_str().unwrap().contains("403"), "{k}: {v}");
    }
}
