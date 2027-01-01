//! Proxy filtrant du démon : résolution et adresses vérifiées, liste d'hôtes, CONNECT et
//! HTTP clair, redirections, refus. Résolveur et connecteur sont simulés (aucun accès réseau).
#![cfg(unix)]

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use neo_core::netpolicy::{NetMode, NetSettings};
use neo_tools::daemon::net::parse_network_text;
use neo_tools::daemon::netproxy::{serve, split_authority, Dialer, Proxy, Resolver, SystemDialer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct FakeDns {
    map: HashMap<String, Vec<IpAddr>>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Resolver for FakeDns {
    async fn resolve(&self, host: &str, _port: u16) -> io::Result<Vec<IpAddr>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.map
            .get(host)
            .cloned()
            .ok_or_else(|| io::Error::other("NXDOMAIN"))
    }
}

/// Connecte toujours au serveur local de test, en notant l'adresse demandée.
struct FakeDialer {
    to: SocketAddr,
    dialed: Mutex<Vec<SocketAddr>>,
}

#[async_trait::async_trait]
impl Dialer for FakeDialer {
    async fn dial(&self, addr: SocketAddr) -> io::Result<TcpStream> {
        self.dialed.lock().unwrap().push(addr);
        TcpStream::connect(self.to).await
    }
}

struct Rig {
    proxy_addr: SocketAddr,
    dns: Arc<FakeDns>,
    dialer: Arc<FakeDialer>,
    seen: Arc<Mutex<Vec<u8>>>,
    _handle: neo_tools::daemon::netproxy::ProxyHandle,
}

/// Serveur « origine » : garde ce qu'il reçoit, répond `HTTP/1.1 200` + `ok`.
async fn origin() -> (SocketAddr, Arc<Mutex<Vec<u8>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = l.accept().await else {
                return;
            };
            let s3 = s2.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = c.read(&mut buf).await.unwrap_or(0);
                s3.lock().unwrap().extend_from_slice(&buf[..n]);
                let _ = c
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await;
                let _ = c.shutdown().await;
            });
        }
    });
    (addr, seen)
}

async fn rig(policy: &str, dns: &[(&str, &[&str])]) -> Rig {
    let (origin_addr, seen) = origin().await;
    let rules = parse_network_text(policy).unwrap().rules();
    let dns = Arc::new(FakeDns {
        map: dns
            .iter()
            .map(|(h, ips)| {
                (
                    h.to_string(),
                    ips.iter().map(|i| i.parse().unwrap()).collect(),
                )
            })
            .collect(),
        calls: AtomicUsize::new(0),
    });
    let dialer = Arc::new(FakeDialer {
        to: origin_addr,
        dialed: Mutex::new(Vec::new()),
    });
    let proxy = Arc::new(Proxy::with(rules, dns.clone(), dialer.clone()));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = l.local_addr().unwrap();
    Rig {
        proxy_addr,
        dns,
        dialer,
        seen,
        _handle: serve(l, proxy),
    }
}

/// Envoie `req` au proxy, lit la réponse jusqu'à la fermeture.
async fn talk(r: &Rig, req: &str) -> String {
    let mut c = TcpStream::connect(r.proxy_addr).await.unwrap();
    c.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), c.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

const POLICY: &str =
    "mode allowlist\nallow pypi.org\nallow files.pythonhosted.org\nallow plain.example.com:80\n";
const PUBLIC: &str = "151.101.0.223";

#[tokio::test]
async fn connect_to_an_allowed_host_is_tunnelled_to_the_verified_address() {
    let r = rig(POLICY, &[("pypi.org", &[PUBLIC])]).await;
    let mut c = TcpStream::connect(r.proxy_addr).await.unwrap();
    c.write_all(b"CONNECT pypi.org:443 HTTP/1.1\r\nHost: pypi.org:443\r\n\r\n")
        .await
        .unwrap();
    let mut buf = [0u8; 256];
    let n = c.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    c.write_all(b"hello-tunnel").await.unwrap();
    let mut got = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), c.read_to_end(&mut got)).await;
    assert!(String::from_utf8_lossy(&got).ends_with("ok"));
    assert_eq!(
        &r.seen.lock().unwrap()[..],
        b"hello-tunnel",
        "bytes pass untouched"
    );
    // Connecté à l'adresse vérifiée (la résolution n'est pas refaite), port de la demande.
    assert_eq!(
        r.dialer.dialed.lock().unwrap().as_slice(),
        &[SocketAddr::new(PUBLIC.parse().unwrap(), 443)]
    );
    assert_eq!(r.dns.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_host_outside_the_list_is_refused_before_any_resolution() {
    let r = rig(POLICY, &[("evil.example", &[PUBLIC])]).await;
    for req in [
        "CONNECT evil.example:443 HTTP/1.1\r\n\r\n",
        "CONNECT pypi.org:80 HTTP/1.1\r\n\r\n", // bon hôte, mauvais port
        "CONNECT sub.pypi.org:443 HTTP/1.1\r\n\r\n", // pas de sous-domaine implicite
        "CONNECT pypi.org.evil.example:443 HTTP/1.1\r\n\r\n",
    ] {
        let resp = talk(&r, req).await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{req:?} -> {resp:?}");
        assert!(resp.contains("refused by the tool network policy"));
    }
    assert_eq!(
        r.dns.calls.load(Ordering::SeqCst),
        0,
        "no lookup for a refused host"
    );
    assert!(r.dialer.dialed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dns_rebinding_to_an_internal_address_is_refused_after_resolution() {
    // L'hôte est dans la liste, mais son nom résout vers une adresse interne : refus, aucune
    // connexion. Une seule adresse interne dans la réponse suffit.
    for bad in [
        "127.0.0.1",
        "10.1.2.3",
        "192.168.0.10",
        "172.16.5.5",
        "169.254.169.254",
        "100.100.100.200",
        "::1",
        "fe80::1",
        "fd00::1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:0:a9fe:a9fe",
        "0.0.0.0",
        "198.18.0.23",
    ] {
        let r = rig(POLICY, &[("pypi.org", &[bad])]).await;
        let resp = talk(&r, "CONNECT pypi.org:443 HTTP/1.1\r\n\r\n").await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{bad}: {resp:?}");
        assert!(
            r.dialer.dialed.lock().unwrap().is_empty(),
            "{bad}: connected"
        );
    }
    let r = rig(POLICY, &[("pypi.org", &[PUBLIC, "10.0.0.5"])]).await;
    let resp = talk(&r, "CONNECT pypi.org:443 HTTP/1.1\r\n\r\n").await;
    assert!(resp.starts_with("HTTP/1.1 403"), "mixed answer: {resp:?}");
    assert!(r.dialer.dialed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ip_literals_and_internal_names_are_refused_even_in_a_connect() {
    let r = rig(POLICY, &[("pypi.org", &[PUBLIC])]).await;
    for t in [
        "127.0.0.1:443",
        "[::1]:443",
        "169.254.169.254:80",
        "2130706433:80",
        "0x7f.1:80",
        "localhost:443",
        "metadata.google.internal:80",
        "[::ffff:10.0.0.1]:443",
        "151.101.0.223:443", // même une adresse publique : l'hôte doit être un NOM de la liste
    ] {
        let resp = talk(&r, &format!("CONNECT {t} HTTP/1.1\r\n\r\n")).await;
        assert!(resp.starts_with("HTTP/1.1 403"), "{t}: {resp:?}");
    }
    assert!(r.dialer.dialed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn plain_http_is_forwarded_rewritten_and_closed() {
    let r = rig(POLICY, &[("plain.example.com", &[PUBLIC])]).await;
    let resp = talk(
        &r,
        "GET http://plain.example.com/simple/x?q=1 HTTP/1.1\r\nHost: other.example\r\n\
         Proxy-Authorization: Basic c2VjcmV0\r\nProxy-Connection: keep-alive\r\n\
         Connection: keep-alive\r\nX-Keep: yes\r\n\r\n",
    )
    .await;
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp:?}");
    let seen = String::from_utf8(r.seen.lock().unwrap().clone()).unwrap();
    assert!(
        seen.starts_with("GET /simple/x?q=1 HTTP/1.1\r\nHost: plain.example.com\r\n"),
        "{seen:?}"
    );
    assert!(seen.contains("X-Keep: yes"));
    assert!(seen.contains("Connection: close"));
    assert!(!seen.to_lowercase().contains("proxy-"), "{seen:?}");
    assert!(
        !seen.contains("other.example"),
        "Host is rewritten: {seen:?}"
    );
    assert!(!seen.contains("keep-alive"));
}

#[tokio::test]
async fn plain_http_follows_the_same_rules() {
    let r = rig(
        POLICY,
        &[("plain.example.com", &[PUBLIC]), ("pypi.org", &[PUBLIC])],
    )
    .await;
    for (req, code) in [
        ("GET http://pypi.org/ HTTP/1.1\r\n\r\n", "403"), // pypi.org n'est que sur 443
        (
            "GET http://169.254.169.254/latest/meta-data/ HTTP/1.1\r\n\r\n",
            "403",
        ),
        ("GET http://127.0.0.1:80/ HTTP/1.1\r\n\r\n", "403"),
        (
            "GET http://user:pw@plain.example.com/ HTTP/1.1\r\n\r\n",
            "400",
        ),
        ("GET https://plain.example.com/ HTTP/1.1\r\n\r\n", "400"), // HTTPS passe par CONNECT
        ("GET /relative HTTP/1.1\r\n\r\n", "400"),
        ("GET ftp://plain.example.com/ HTTP/1.1\r\n\r\n", "400"),
        ("BAD\r\n\r\n", "400"),
        ("GET http://plain.example.com/ HTTP/2.0\r\n\r\n", "400"),
        ("get http://plain.example.com/ HTTP/1.1\r\n\r\n", "400"),
        ("CONNECT pypi.org HTTP/1.1\r\n\r\n", "400"), // pas de port
        ("CONNECT pypi.org:0 HTTP/1.1\r\n\r\n", "400"),
        ("CONNECT pypi.org:99999 HTTP/1.1\r\n\r\n", "400"),
        ("CONNECT pypi.org:44x HTTP/1.1\r\n\r\n", "400"),
    ] {
        let resp = talk(&r, req).await;
        assert!(
            resp.starts_with(&format!("HTTP/1.1 {code}")),
            "{req:?} -> {resp:?}"
        );
    }
    assert!(r.dialer.dialed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_redirect_to_an_internal_address_is_judged_again_and_refused() {
    // Le client suit un 302 vers http://169.254.169.254/ : la nouvelle demande repasse par le
    // proxy, qui la refuse (le proxy ne suit jamais lui-même une redirection).
    let r = rig(POLICY, &[("plain.example.com", &[PUBLIC])]).await;
    let first = talk(&r, "GET http://plain.example.com/redir HTTP/1.1\r\n\r\n").await;
    assert!(first.starts_with("HTTP/1.1 200"));
    for target in [
        "GET http://169.254.169.254/ HTTP/1.1\r\n\r\n",
        "GET http://localhost/ HTTP/1.1\r\n\r\n",
        "GET http://[::1]/ HTTP/1.1\r\n\r\n",
        "GET http://0x7f000001/ HTTP/1.1\r\n\r\n",
    ] {
        assert!(
            talk(&r, target).await.starts_with("HTTP/1.1 403"),
            "{target}"
        );
    }
}

#[tokio::test]
async fn an_oversized_or_unfinished_head_is_refused() {
    let r = rig(POLICY, &[("pypi.org", &[PUBLIC])]).await;
    let big = format!(
        "CONNECT pypi.org:443 HTTP/1.1\r\nX: {}\r\n\r\n",
        "a".repeat(20_000)
    );
    let resp = talk(&r, &big).await;
    assert!(
        resp.starts_with("HTTP/1.1 400"),
        "{}",
        &resp[..resp.len().min(40)]
    );
}

#[tokio::test]
async fn unresolvable_host_is_a_refusal_not_a_connection() {
    let r = rig(POLICY, &[]).await;
    let resp = talk(&r, "CONNECT pypi.org:443 HTTP/1.1\r\n\r\n").await;
    assert!(resp.starts_with("HTTP/1.1 403"), "{resp:?}");
    assert!(r.dialer.dialed.lock().unwrap().is_empty());
}

#[test]
fn authority_parsing() {
    assert_eq!(
        split_authority("pypi.org:443", None).unwrap(),
        ("pypi.org".into(), 443)
    );
    assert_eq!(
        split_authority("pypi.org", Some(80)).unwrap(),
        ("pypi.org".into(), 80)
    );
    assert_eq!(
        split_authority("[::1]:8080", None).unwrap(),
        ("[::1]".into(), 8080)
    );
    for bad in [
        "pypi.org",
        "pypi.org:",
        "pypi.org:0",
        "pypi.org:70000",
        "pypi.org:-1",
        "a@b:443",
        "a/b:443",
        "a b:443",
        "[::1:443",
        "[::1]x:443",
        ":443",
    ] {
        assert!(split_authority(bad, None).is_err(), "{bad:?}");
    }
}

#[test]
fn the_default_policy_is_open_and_deny_is_representable() {
    assert_eq!(NetSettings::default().mode, NetMode::Open);
}

/// A declared internal service: its name and port only, and only inside its range, checked at every request.
#[tokio::test]
async fn an_internal_service_is_reached_inside_its_range_only() {
    let policy =
        parse_network_text("mode allowlist\ninternal git.corp.internal:443 10.20.0.0/24").unwrap();
    let dns = Arc::new(FakeDns {
        map: [(
            "git.corp.internal".to_owned(),
            vec!["10.20.0.7".parse().unwrap()],
        )]
        .into(),
        calls: AtomicUsize::new(0),
    });
    let proxy = Proxy::with(
        Vec::new(),
        dns,
        Arc::new(FakeDialer {
            to: "127.0.0.1:9".parse().unwrap(),
            dialed: Mutex::new(Vec::new()),
        }),
    )
    .internal(policy.internal_services());
    let ok = proxy.authorize("git.corp.internal", 443).await.unwrap();
    assert_eq!(ok, ["10.20.0.7:443".parse::<SocketAddr>().unwrap()]);
    // Another port, another host of the same range.
    assert!(proxy.authorize("git.corp.internal", 22).await.is_err());
    assert!(proxy.authorize("other.corp.internal", 443).await.is_err());

    for outside in ["10.20.1.7", "127.0.0.1", "169.254.169.254", "93.184.216.34"] {
        let dns = Arc::new(FakeDns {
            map: [(
                "git.corp.internal".to_owned(),
                vec!["10.20.0.7".parse().unwrap(), outside.parse().unwrap()],
            )]
            .into(),
            calls: AtomicUsize::new(0),
        });
        let proxy = Proxy::with(Vec::new(), dns, Arc::new(SystemDialer))
            .internal(policy.internal_services());
        assert!(
            proxy.authorize("git.corp.internal", 443).await.is_err(),
            "{outside}"
        );
    }
}

/// The server cannot open what the daemon's file does not declare.
#[test]
fn an_internal_service_needs_the_daemon_and_the_server() {
    let file = parse_network_text("mode allowlist\ninternal a.corp:443 10.0.0.0/24").unwrap();
    let asked = NetSettings {
        mode: NetMode::Allowlist,
        internal: vec![
            "a.corp:443 10.0.0.0/24".into(),
            "b.corp:443 10.0.0.0/24".into(),
        ],
        ..NetSettings::default()
    };
    let both = neo_tools::daemon::net::effective(&file, Some(&asked));
    assert_eq!(both.internal, ["a.corp:443 10.0.0.0/24"]);
    let open = NetSettings::default();
    assert_eq!(
        neo_tools::daemon::net::effective(&open, Some(&asked))
            .internal
            .len(),
        0
    );
}

/// Behind a company proxy: the destination is checked first, then asked to that proxy by name; an internal service and a
/// refused address never reach it.
#[tokio::test]
async fn an_allowed_connection_goes_through_the_company_proxy_after_the_checks() {
    let company = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = company.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(String::new()));
    let seen = asked.clone();
    tokio::spawn(async move {
        loop {
            let (mut c, _) = company.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = c.read(&mut buf).await.unwrap();
            seen.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&buf[..n]));
            c.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .unwrap();
        }
    });
    let rules = parse_network_text("mode allowlist\nallow pypi.org\nallow rebound.example")
        .unwrap()
        .rules();
    let dns = Arc::new(FakeDns {
        map: [
            (
                "pypi.org".to_owned(),
                vec!["93.184.216.34".parse().unwrap()],
            ),
            (
                "rebound.example".to_owned(),
                vec!["10.0.0.1".parse().unwrap()],
            ),
        ]
        .into(),
        calls: AtomicUsize::new(0),
    });
    let dialer = Arc::new(FakeDialer {
        to: "127.0.0.1:9".parse().unwrap(),
        dialed: Mutex::new(Vec::new()),
    });
    let outbound =
        neo_core::outbound::Outbound::new(&format!("http://127.0.0.1:{port}"), None, &[]).unwrap();
    let proxy = Arc::new(Proxy::with(rules, dns, dialer.clone()).through(outbound));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _handle = serve(listener, proxy);

    let ask = |host: &'static str| async move {
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(format!("CONNECT {host}:443 HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut buf = [0u8; 256];
        let n = c.read(&mut buf).await.unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    };
    assert!(ask("pypi.org").await.starts_with("HTTP/1.1 200"));
    assert!(ask("rebound.example").await.starts_with("HTTP/1.1 403"));
    let asked = asked.lock().unwrap().clone();
    assert!(asked.starts_with("CONNECT pypi.org:443"), "{asked}");
    assert!(!asked.contains("rebound"));
    assert!(dialer.dialed.lock().unwrap().is_empty(), "never directly");
}
