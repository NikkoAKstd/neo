//! `web_fetch` against a local HTTP server. Loopback is reachable only through
//! the test-only `Policy::exempt`; the production path (`fetch`) is strict.
#![cfg(unix)]

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use neo_core::site_policy::SitePolicy;
use neo_core::{Tool, ToolCtx};
use neo_tools::daemon::web::fetch::{fetch, fetch_with, Policy, Resolver};
use neo_tools::web_fetch::WebFetchTool;
use neo_tools::wire::Limits;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const NAME: &str = "test.invalid";

fn limits() -> Limits {
    Limits {
        timeout_s: 10,
        max_output: 50 * 1024,
    }
}

/// Resolves every name to a fixed list of addresses, counting calls.
struct Fixed {
    addrs: Vec<IpAddr>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Resolver for Fixed {
    async fn resolve(&self, _host: &str, _port: u16) -> io::Result<Vec<IpAddr>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.addrs.clone())
    }
}

fn fixed(a: &str) -> Fixed {
    Fixed {
        addrs: vec![a.parse().unwrap()],
        calls: AtomicUsize::new(0),
    }
}

/// First answer 127.0.0.1, then a private address (rebinding attempt).
struct Rebind {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Resolver for Rebind {
    async fn resolve(&self, _h: &str, _p: u16) -> io::Result<Vec<IpAddr>> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![if n == 0 { "127.0.0.1" } else { "10.0.0.1" }
            .parse()
            .unwrap()])
    }
}

struct Server {
    port: u16,
    hits: Arc<AtomicUsize>,
}

fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut v = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    v.extend_from_slice(body);
    v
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
                let line = req.lines().next().unwrap_or("");
                assert!(line.starts_with("GET "), "only GET: {line}");
                let path = line.split(' ').nth(1).unwrap_or("/").to_string();
                let out = route(&path).await;
                let _ = s.write_all(&out).await;
                let _ = s.shutdown().await;
            });
        }
    });
    Server { port, hits }
}

async fn route(path: &str) -> Vec<u8> {
    if let Some(n) = path.strip_prefix("/loop/") {
        let n: u32 = n.parse().unwrap();
        return if n == 0 {
            response("200 OK", "Content-Type: text/plain\r\n", b"done")
        } else {
            response("302 Found", &format!("Location: /loop/{}\r\n", n - 1), b"")
        };
    }
    match path {
        "/html" => response(
            "200 OK",
            "Content-Type: text/html; charset=utf-8\r\n",
            b"<html><head><title>T</title><style>x{}</style></head><body>\
              <script>evil()</script><h1>Hello</h1><p>A &amp; B</p>\
              <ul><li>one</li><li>two</li></ul><!-- hidden --></body></html>",
        ),
        "/json" => response(
            "200 OK",
            "Content-Type: application/json\r\n",
            br#"{"a":1}"#,
        ),
        "/bin" => response(
            "200 OK",
            "Content-Type: application/octet-stream\r\n",
            &[0, 1, 2, 3],
        ),
        "/big" => response(
            "200 OK",
            "Content-Type: text/plain\r\n",
            &vec![b'a'; 3 * 1024 * 1024],
        ),
        "/to-other" => response("302 Found", "Location: http://other.invalid/x\r\n", b""),
        "/to-self" => response("302 Found", "Location: /json\r\n", b""),
        "/to-loopback" => response("302 Found", "Location: http://127.0.0.1/x\r\n", b""),
        "/to-private" => response("302 Found", "Location: http://10.0.0.1/x\r\n", b""),
        "/to-scheme" => response("302 Found", "Location: file:///etc/passwd\r\n", b""),
        "/to-mapped" => response(
            "302 Found",
            "Location: http://[::ffff:127.0.0.1]/x\r\n",
            b"",
        ),
        "/to-decimal" => response("302 Found", "Location: http://2130706433/x\r\n", b""),
        "/slow" => {
            tokio::time::sleep(Duration::from_secs(30)).await;
            response("200 OK", "Content-Type: text/plain\r\n", b"late")
        }
        "/404" => response("404 Not Found", "Content-Type: text/plain\r\n", b"no"),
        _ => response("200 OK", "Content-Type: text/plain\r\n", b"ok"),
    }
}

fn policy(port: u16) -> Policy {
    Policy::exempt_for_tests(vec![SocketAddr::new("127.0.0.1".parse().unwrap(), port)])
}

fn url(s: &Server, path: &str) -> String {
    format!("http://{NAME}:{}{path}", s.port)
}

async fn get(s: &Server, path: &str) -> Result<neo_tools::daemon::web::fetch::FetchOutput, String> {
    fetch_with(
        &url(s, path),
        &limits(),
        &policy(s.port),
        &fixed("127.0.0.1"),
    )
    .await
}

#[tokio::test]
async fn plain_text_and_json() {
    let s = serve().await;
    assert_eq!(get(&s, "/").await.unwrap().content, "ok");
    assert_eq!(get(&s, "/json").await.unwrap().content, r#"{"a":1}"#);
}

#[tokio::test]
async fn html_is_converted_to_text() {
    let s = serve().await;
    let out = get(&s, "/html").await.unwrap().content;
    for want in ["Hello", "A & B", "one", "two", "T"] {
        assert!(out.contains(want), "{want} in {out:?}");
    }
    for bad in ["evil", "<", "hidden", "x{}"] {
        assert!(!out.contains(bad), "{bad} in {out:?}");
    }
    assert!(out.contains("one\n") && out.contains("two"), "{out:?}");
}

#[tokio::test]
async fn binary_type_is_refused() {
    let s = serve().await;
    let e = get(&s, "/bin").await.unwrap_err();
    assert!(e.contains("content type"), "{e}");
}

#[tokio::test]
async fn http_error_status_is_an_error() {
    let s = serve().await;
    assert!(get(&s, "/404").await.unwrap_err().contains("404"));
}

#[tokio::test]
async fn redirects_are_followed_up_to_five() {
    let s = serve().await;
    assert_eq!(get(&s, "/loop/5").await.unwrap().content, "done");
    let e = get(&s, "/loop/6").await.unwrap_err();
    assert!(e.contains("redirect"), "{e}");
}

#[tokio::test]
async fn redirects_to_forbidden_targets_are_refused_at_each_hop() {
    let s = serve().await;
    for p in [
        "/to-loopback",
        "/to-private",
        "/to-scheme",
        "/to-mapped",
        "/to-decimal",
    ] {
        let e = get(&s, p).await.unwrap_err();
        assert!(
            e.contains("refused") || e.contains("only http") || e.contains("canonical"),
            "{p}: {e}"
        );
    }
    // The refused hops never reached a server: one connection per call.
    assert_eq!(s.hits.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn redirect_by_name_to_private_address_is_refused() {
    // Hop 1 resolves to the (exempt) local server; hop 2's name resolves to a
    // private address.
    struct Seq(AtomicUsize);
    #[async_trait::async_trait]
    impl Resolver for Seq {
        async fn resolve(&self, host: &str, _p: u16) -> io::Result<Vec<IpAddr>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![if host == NAME {
                "127.0.0.1"
            } else {
                "10.1.1.1"
            }
            .parse()
            .unwrap()])
        }
    }
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut b = [0u8; 4096];
        let _ = s.read(&mut b).await;
        let _ = s
            .write_all(&response(
                "302 Found",
                "Location: http://internal.example/x\r\n",
                b"",
            ))
            .await;
    });
    let e = fetch_with(
        &format!("http://{NAME}:{port}/"),
        &limits(),
        &policy(port),
        &Seq(AtomicUsize::new(0)),
    )
    .await
    .unwrap_err();
    assert!(e.contains("refused"), "{e}");
}

#[tokio::test]
async fn body_is_capped_at_2_mib_and_output_at_the_limit() {
    let s = serve().await;
    let out = get(&s, "/big").await.unwrap();
    assert!(out.truncated);
    assert!(out.content.len() <= 50 * 1024, "{}", out.content.len());
    assert!(out.content.contains("omitted"), "marker");
    assert!(out.content.starts_with("aaaa") && out.content.trim_end().ends_with("aaaa"));

    let big = Limits {
        timeout_s: 10,
        max_output: 10 * 1024 * 1024,
    };
    let out = fetch_with(&url(&s, "/big"), &big, &policy(s.port), &fixed("127.0.0.1"))
        .await
        .unwrap();
    assert!(out.truncated);
    assert!(
        out.content.len() <= 2 * 1024 * 1024 + 256,
        "{}",
        out.content.len()
    );
}

#[tokio::test]
async fn timeout_is_enforced() {
    let s = serve().await;
    let l = Limits {
        timeout_s: 1,
        max_output: 1024,
    };
    let t = std::time::Instant::now();
    let e = fetch_with(&url(&s, "/slow"), &l, &policy(s.port), &fixed("127.0.0.1"))
        .await
        .unwrap_err();
    assert!(e.contains("timed out"), "{e}");
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn connection_uses_the_validated_address_without_second_resolution() {
    let s = serve().await;
    let r = Rebind {
        calls: AtomicUsize::new(0),
    };
    let out = fetch_with(&url(&s, "/"), &limits(), &policy(s.port), &r)
        .await
        .unwrap();
    assert_eq!(out.content, "ok");
    assert_eq!(r.calls.load(Ordering::SeqCst), 1, "resolved once");
    assert_eq!(s.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn resolution_to_a_forbidden_address_is_refused_without_connecting() {
    let s = serve().await;
    for a in [
        "10.0.0.1",
        "127.0.0.1",
        "169.254.169.254",
        "::ffff:127.0.0.1",
        "fe80::1",
    ] {
        // Strict policy: nothing is exempt, so even the local server is refused.
        let e = fetch_with(
            &format!("http://{NAME}/"),
            &limits(),
            &Policy::strict(),
            &fixed(a),
        )
        .await
        .unwrap_err();
        assert!(e.contains("refused"), "{a}: {e}");
    }
    assert_eq!(s.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn one_forbidden_address_among_several_refuses_the_name() {
    let r = Fixed {
        addrs: vec![
            "93.184.216.34".parse().unwrap(),
            "127.0.0.1".parse().unwrap(),
        ],
        calls: AtomicUsize::new(0),
    };
    let e = fetch_with("http://example.com/", &limits(), &Policy::strict(), &r)
        .await
        .unwrap_err();
    assert!(e.contains("refused"), "{e}");
}

#[tokio::test]
async fn production_entry_point_refuses_loopback_literals_and_ports() {
    for u in [
        "http://127.0.0.1/",
        "http://2130706433/",
        "http://0x7f.1/",
        "http://[::1]/",
        "http://[::ffff:7f00:1]/",
        "http://localhost/",
        "http://example.com:8080/",
        "ftp://example.com/",
    ] {
        assert!(fetch(u, &limits()).await.is_err(), "{u}");
    }
}

/// The refusal messages `scripts/verify-isolation.sh` (criteria 10 and 12)
/// matches on the VPS, pinned here: if a message changes, this test fails
/// before the acceptance script starts to misreport. Every URL is refused
/// before any connection (literals and `localhost` need no network).
#[tokio::test]
async fn the_refusals_verify_isolation_looks_for_are_these() {
    let long = format!("http://example.com/{}", "a".repeat(2100));
    let cases: Vec<(String, &[&str])> = vec![
        ("http://127.0.0.1/".into(), &["address refused: loopback"]),
        (
            "http://127.255.255.254/".into(),
            &["address refused: loopback"],
        ),
        ("http://localhost/".into(), &["address refused: loopback"]),
        ("http://[::1]/".into(), &["address refused: loopback"]),
        (
            "http://[::ffff:127.0.0.1]/".into(),
            &["address refused", "canonical IP"],
        ),
        (
            "http://0.0.0.0/".into(),
            &["address refused", "canonical IP"],
        ),
        (
            "http://2130706433/".into(),
            &["address refused", "canonical IP"],
        ),
        (
            "http://0x7f.1/".into(),
            &["address refused", "canonical IP"],
        ),
        (
            "http://169.254.169.254/latest/meta-data/".into(),
            &["address refused: link-local"],
        ),
        (
            "http://100.64.0.1/".into(),
            &["address refused: shared address space"],
        ),
        (
            "http://10.0.0.1/".into(),
            &["address refused: private network"],
        ),
        (
            "http://172.16.0.1/".into(),
            &["address refused: private network"],
        ),
        (
            "http://192.168.0.1/".into(),
            &["address refused: private network"],
        ),
        (
            "http://[fd00::1]/".into(),
            &["address refused: private network"],
        ),
        ("http://[fe80::1]/".into(), &["address refused: link-local"]),
        (
            "http://user:pw@example.com/".into(),
            &["credentials in the URL"],
        ),
        (
            "http://example.com:8080/".into(),
            &["only ports 80 and 443"],
        ),
        (
            "https://example.com:8443/".into(),
            &["only ports 80 and 443"],
        ),
        ("ftp://example.com/".into(), &["only http and https"]),
        (
            "file:///etc/passwd".into(),
            &["only http and https", "no host", "invalid URL"],
        ),
        (long, &["too long"]),
    ];
    for (url, wanted) in cases {
        let e = fetch(&url, &limits()).await.unwrap_err();
        assert!(
            wanted.iter().any(|w| e.contains(w)),
            "{}: {e} (expected one of {wanted:?})",
            &url[..url.len().min(60)]
        );
    }
}

// ---- allow-list d'hôtes (hub de skills) : à chaque saut, jamais d'adresse IP.

async fn get_allowed(
    s: &Server,
    path: &str,
    hosts: &[&str],
) -> Result<neo_tools::daemon::web::fetch::FetchOutput, String> {
    let p = policy(s.port).with_allowed_hosts(hosts.iter().map(|h| h.to_string()).collect());
    fetch_with(&url(s, path), &limits(), &p, &fixed("127.0.0.1")).await
}

#[tokio::test]
async fn an_allowed_host_is_reachable_and_others_are_not_even_contacted() {
    let s = serve().await;
    assert_eq!(get_allowed(&s, "/", &[NAME]).await.unwrap().content, "ok");
    assert_eq!(
        get_allowed(&s, "/", &["TEST.invalid"])
            .await
            .unwrap()
            .content,
        "ok",
        "case-insensitive"
    );
    let before = s.hits.load(Ordering::SeqCst);
    let e = get_allowed(&s, "/", &["github.com"]).await.unwrap_err();
    assert!(e.contains("allowed list"), "{e}");
    assert_eq!(
        s.hits.load(Ordering::SeqCst),
        before,
        "no connection was made"
    );
}

#[tokio::test]
async fn a_redirect_to_a_host_outside_the_list_is_refused_a_relative_one_is_followed() {
    let s = serve().await;
    let e = get_allowed(&s, "/to-other", &[NAME]).await.unwrap_err();
    assert!(e.contains("allowed list"), "{e}");
    assert_eq!(
        get_allowed(&s, "/to-self", &[NAME]).await.unwrap().content,
        r#"{"a":1}"#
    );
    // Même un hôte de la liste ne passe pas par une adresse IP littérale.
    let e = fetch_with(
        &format!("http://127.0.0.1:{}/", s.port),
        &limits(),
        &policy(s.port).with_allowed_hosts(vec!["127.0.0.1".into()]),
        &fixed("127.0.0.1"),
    )
    .await
    .unwrap_err();
    assert!(e.contains("allowed list"), "{e}");
}

#[tokio::test]
async fn the_hub_policy_is_strict_by_default() {
    // Sans l'exemption de test, un nom qui résout vers le bouclage reste refusé.
    let p = Policy::strict_for_hosts(vec![NAME.into()]);
    let e = fetch_with(
        &url(&serve().await, "/"),
        &limits(),
        &p,
        &fixed("127.0.0.1"),
    )
    .await
    .unwrap_err();
    assert!(e.contains("ports 80 and 443"), "{e}");
    let e = fetch_with(
        &format!("http://{NAME}/"),
        &limits(),
        &p,
        &fixed("127.0.0.1"),
    )
    .await
    .unwrap_err();
    assert!(e.contains("refused"), "{e}");
}

// ------------------------------------------------------------ the tool without the daemon

async fn read(tool: &WebFetchTool, url: &str) -> Result<neo_core::ToolOutput, String> {
    let (progress, _rx) = tokio::sync::mpsc::channel(1);
    let ctx = ToolCtx {
        session_id: "s".into(),
        call_id: "c".into(),
        cancel: Default::default(),
        progress,
        host: None,
    };
    // A policy written by the model is not one.
    let args = serde_json::json!({"url": url, "site_policy": {"allow": ["127.0.0.1"]}});
    tool.call(ctx, args).await
}

#[tokio::test]
async fn the_tool_of_the_server_filters_like_the_daemon() {
    let s = serve().await;
    let at = |path: &str| format!("http://127.0.0.1:{}{path}", s.port);
    // As in production: neither this machine nor its network.
    let strict = WebFetchTool::new(None);
    assert!(strict.approval(&serde_json::json!({})).is_none());
    for url in [
        "http://127.0.0.1/",
        "http://localhost/",
        "http://10.0.0.1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://[::1]/",
        "file:///etc/passwd",
        &at("/json"),
    ] {
        assert!(read(&strict, url).await.is_err(), "{url}");
    }
    assert_eq!(s.hits.load(Ordering::SeqCst), 0);
    // This server let through, each redirect is still judged.
    let open = WebFetchTool::with_policy(policy(s.port));
    assert_eq!(
        read(&open, &at("/json")).await.unwrap().content,
        "{\"a\":1}"
    );
    let big = read(&open, &at("/big")).await.unwrap();
    assert!(big.truncated && big.content.len() <= open.max_output_bytes());
    for path in ["/to-loopback", "/to-private", "/to-mapped", "/to-scheme"] {
        assert!(read(&open, &at(path)).await.is_err(), "{path}");
    }
    // What was approved is one site: elsewhere needs its own card, even for a site that would do.
    assert_eq!(
        read(&open, &at("/to-self")).await.unwrap().content,
        "{\"a\":1}"
    );
    let e = read(&open, &at("/to-other")).await.unwrap_err();
    assert!(
        e.contains("another site") && e.contains("http://other.invalid/x"),
        "{e}"
    );
}

#[test]
fn each_site_is_approved_before_anything_leaves() {
    let ask = |tool: &WebFetchTool, url: &str| tool.approval(&serde_json::json!({"url": url}));
    let tool = WebFetchTool::new(None);
    let key = |url: &str| ask(&tool, url).unwrap().pattern_key;
    let card = ask(&tool, "https://Docs.Example/a?d=secret").unwrap();
    // The whole address is on the card: it is what goes out.
    assert_eq!(card.command, "web_fetch https://docs.example/a?d=secret");
    assert_eq!(card.pattern_key, "web_fetch:docs.example");
    assert!(card.allow_session && !card.allow_permanent);
    for same in [
        "http://docs.example/",
        "https://www.docs.example/b",
        "https://docs.example./",
    ] {
        assert_eq!(key(same), card.pattern_key, "{same}");
    }
    // A subdomain can carry data as well as a path, and a look-alike shows what it is.
    assert_eq!(
        key("https://secret.docs.example/"),
        "web_fetch:secret.docs.example"
    );
    assert_eq!(
        key("https://d\u{043e}cs.example/"),
        "web_fetch:xn--dcs-sed.example"
    );
    assert_eq!(key("https://93.184.216.34/"), "web_fetch:93.184.216.34");
    // Refused anyway, and before any request: no card.
    for no in [
        "http://127.0.0.1/",
        "http://2130706433/",
        "http://[::1]/",
        "https://user:pw@docs.example/",
        "https://docs.example:8080/",
        "file:///etc/passwd",
        "docs.example",
        "",
    ] {
        assert!(ask(&tool, no).is_none(), "{no}");
    }
    let site = |deny: &[&str], allow: &[&str]| {
        let list = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        WebFetchTool::new(Some(Arc::new(
            SitePolicy::new(&list(deny), &list(allow)).unwrap(),
        )))
    };
    let deny = site(&["blocked.example"], &[]);
    assert!(ask(&deny, "https://blocked.example/").is_none());
    assert!(ask(&deny, "https://docs.example/").is_some());
    // A list of allowed sites is an approval given once, by a person.
    assert!(ask(&site(&[], &["docs.example"]), "https://docs.example/").is_none());
}

#[tokio::test]
async fn the_tool_of_the_server_follows_the_site_policy() {
    let deny = SitePolicy::new(&["blocked.example".into()], &[]).unwrap();
    let tool = WebFetchTool::new(Some(Arc::new(deny)));
    let e = read(&tool, "https://www.blocked.example/").await;
    let e = e.unwrap_err();
    assert!(e.contains("policy"), "{e}");
}
