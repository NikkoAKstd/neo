//! La politique de sites (`web.policy`) dans `web_fetch` : jugée sur le nom AVANT
//! la résolution DNS, et de nouveau à chaque redirection.
#![cfg(unix)]

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use neo_core::site_policy::SitePolicy;
use neo_tools::daemon::web::fetch::{fetch_bytes_with, fetch_with, Policy, Resolver};
use neo_tools::wire::Limits;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn limits() -> Limits {
    Limits {
        timeout_s: 10,
        max_output: 50 * 1024,
    }
}

/// Resolves every name to the local server and remembers which names were asked.
struct Spy {
    asked: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Resolver for Spy {
    async fn resolve(&self, host: &str, _port: u16) -> io::Result<Vec<IpAddr>> {
        self.asked.lock().unwrap().push(host.to_owned());
        Ok(vec!["127.0.0.1".parse().unwrap()])
    }
}

fn spy() -> Spy {
    Spy {
        asked: Mutex::new(Vec::new()),
    }
}

struct Server {
    port: u16,
    hits: Arc<AtomicUsize>,
}

async fn serve() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            h.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let mut n = 0;
                while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf[n..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(k) => n += k,
                    }
                }
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or("/")
                    .to_owned();
                let (status, extra, body): (&str, String, &[u8]) = match path.as_str() {
                    p if p.starts_with("/to/") => {
                        // /to/<host> redirects to that host on the same port.
                        let host = &p[4..];
                        let port = s.local_addr().unwrap().port();
                        (
                            "302 Found",
                            format!("Location: http://{host}:{port}/ok\r\n"),
                            b"",
                        )
                    }
                    _ => ("200 OK", "Content-Type: text/plain\r\n".into(), b"ok"),
                };
                let out = format!(
                    "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(out.as_bytes()).await;
                let _ = s.write_all(body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    Server { port, hits }
}

fn policy(port: u16, deny: &[&str], allow: &[&str]) -> Policy {
    let d: Vec<String> = deny.iter().map(|s| s.to_string()).collect();
    let a: Vec<String> = allow.iter().map(|s| s.to_string()).collect();
    Policy::exempt_for_tests(vec![SocketAddr::new("127.0.0.1".parse().unwrap(), port)])
        .with_site(Some(Arc::new(SitePolicy::new(&d, &a).unwrap())))
}

async fn get(
    s: &Server,
    resolver: &Spy,
    url: &str,
    deny: &[&str],
    allow: &[&str],
) -> Result<String, String> {
    fetch_with(url, &limits(), &policy(s.port, deny, allow), resolver)
        .await
        .map(|o| o.content)
}

#[tokio::test]
async fn a_denied_domain_is_refused_before_any_resolution_or_connection() {
    let s = serve().await;
    let r = spy();
    for host in [
        "blocked.example",
        "BLOCKED.example",
        "blocked.example.",
        "a.b.blocked.example",
        "BLÖCKED.example",
    ] {
        let deny = if host.contains('Ö') {
            "blöcked.example"
        } else {
            "blocked.example"
        };
        let e = get(&s, &r, &format!("http://{host}:{}/", s.port), &[deny], &[])
            .await
            .unwrap_err();
        assert!(e.contains("web.policy.deny"), "{host}: {e}");
    }
    assert!(
        r.asked.lock().unwrap().is_empty(),
        "no DNS query for a blocked name"
    );
    assert_eq!(s.hits.load(Ordering::SeqCst), 0, "no connection");
    // A look-alike is a different site.
    for host in [
        "notblocked.example",
        "blocked.example.org",
        "xblocked.example",
    ] {
        let ok = get(
            &s,
            &r,
            &format!("http://{host}:{}/", s.port),
            &["blocked.example"],
            &[],
        )
        .await
        .unwrap();
        assert_eq!(ok, "ok", "{host}");
    }
}

#[tokio::test]
async fn an_allow_list_admits_only_its_domains_and_their_subdomains() {
    let s = serve().await;
    let r = spy();
    let url = |h: &str| format!("http://{h}:{}/", s.port);
    assert_eq!(
        get(&s, &r, &url("docs.good.example"), &[], &["good.example"])
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(
        get(&s, &r, &url("good.example"), &[], &["good.example"])
            .await
            .unwrap(),
        "ok"
    );
    for h in [
        "evil.example",
        "good.example.evil.example",
        "goodexample",
        "notgood.example",
    ] {
        let e = get(&s, &r, &url(h), &[], &["good.example"])
            .await
            .unwrap_err();
        assert!(e.contains("web.policy.allow"), "{h}: {e}");
    }
    // An IP literal is never in an allow list; it is not even connected to.
    let before = s.hits.load(Ordering::SeqCst);
    let e = get(
        &s,
        &r,
        &format!("http://127.0.0.1:{}/", s.port),
        &[],
        &["good.example"],
    )
    .await
    .unwrap_err();
    assert!(e.contains("domain names only"), "{e}");
    assert_eq!(s.hits.load(Ordering::SeqCst), before);
    // deny wins over allow.
    let e = get(
        &s,
        &r,
        &url("bad.good.example"),
        &["bad.good.example"],
        &["good.example"],
    )
    .await
    .unwrap_err();
    assert!(e.contains("web.policy.deny"), "{e}");
}

#[tokio::test]
async fn a_redirect_into_a_denied_site_is_refused_at_that_hop() {
    let s = serve().await;
    let r = spy();
    let e = get(
        &s,
        &r,
        &format!("http://fine.example:{}/to/blocked.example", s.port),
        &["blocked.example"],
        &[],
    )
    .await
    .unwrap_err();
    assert!(e.contains("web.policy.deny"), "{e}");
    // The first hop was resolved and fetched; the denied one never was.
    assert_eq!(r.asked.lock().unwrap().as_slice(), ["fine.example"]);
    assert_eq!(s.hits.load(Ordering::SeqCst), 1);
    // Same through the allow list: a redirect out of it stops.
    let e = get(
        &s,
        &r,
        &format!("http://fine.example:{}/to/other.example", s.port),
        &[],
        &["fine.example"],
    )
    .await
    .unwrap_err();
    assert!(e.contains("web.policy.allow"), "{e}");
    // An allowed redirect (to a subdomain) is followed.
    let ok = get(
        &s,
        &r,
        &format!("http://fine.example:{}/to/www.fine.example", s.port),
        &[],
        &["fine.example"],
    )
    .await
    .unwrap();
    assert_eq!(ok, "ok");
}

#[tokio::test]
async fn images_downloads_follow_the_same_policy() {
    let s = serve().await;
    let r = spy();
    let e = fetch_bytes_with(
        &format!("http://blocked.example:{}/x.png", s.port),
        10,
        1024,
        &policy(s.port, &["blocked.example"], &[]),
        &r,
    )
    .await
    .unwrap_err();
    assert!(e.contains("web.policy.deny"), "{e}");
    assert!(r.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn empty_lists_change_nothing() {
    let s = serve().await;
    let r = spy();
    assert_eq!(
        get(
            &s,
            &r,
            &format!("http://anything.example:{}/", s.port),
            &[],
            &[]
        )
        .await
        .unwrap(),
        "ok"
    );
}
