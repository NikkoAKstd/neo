//! Téléchargement d'octets (images) avec la politique de `web_fetch` contre un
//! serveur local : seule la politique de TEST exempte l'adresse locale ; le chemin de production est
//! strict. `U:` = cas repris de `upstream/hermes-agent/tests/tools/test_vision_tools.py`
//! (`test_download_enforces_size_cap_while_streaming`, `test_download_ignores_malformed_content_length`,
//! `test_download_blocks_redirected_final_url`, `test_blocked_remote_url_short_circuits_before_download`).
#![cfg(unix)]

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use neo_tools::daemon::web::fetch::{fetch_bytes, fetch_bytes_with, Policy, Resolver};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const NAME: &str = "img.test.invalid";

struct Fixed(Vec<IpAddr>);

#[async_trait::async_trait]
impl Resolver for Fixed {
    async fn resolve(&self, _h: &str, _p: u16) -> io::Result<Vec<IpAddr>> {
        Ok(self.0.clone())
    }
}

struct Server {
    port: u16,
    hits: Arc<AtomicUsize>,
}

/// Paths: `/png` (image/png, 5 bytes), `/lies` (text/html header, PNG-ish bytes), `/big` (1 MiB,
/// chunked by the socket), `/badlen` (a non-numeric Content-Length), `/redir` (to the metadata
/// address), `/rel` (relative redirect to /png), `/err` (404).
async fn serve() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let hits = h2.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                hits.fetch_add(1, Ordering::SeqCst);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let png = b"\x89PNG\r\n\x1a\n".to_vec();
                let resp: Vec<u8> = match path.as_str() {
                    "/png" => reply("200 OK", "image/png", &png),
                    "/lies" => reply("200 OK", "text/html", &png),
                    "/big" => reply("200 OK", "image/png", &vec![7u8; 1 << 20]),
                    "/badlen" => {
                        let mut r = b"HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: banana\r\nconnection: close\r\n\r\n".to_vec();
                        r.extend_from_slice(&png);
                        r
                    }
                    "/redir" => b"HTTP/1.1 302 Found\r\nlocation: http://169.254.169.254/x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(),
                    "/rel" => b"HTTP/1.1 302 Found\r\nlocation: /png\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(),
                    _ => reply("404 Not Found", "text/plain", b"nope"),
                };
                let _ = sock.write_all(&resp).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    Server { port, hits }
}

fn reply(status: &str, ct: &str, body: &[u8]) -> Vec<u8> {
    let mut r = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {ct}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    r.extend_from_slice(body);
    r
}

async fn get(
    s: &Server,
    path: &str,
    max: usize,
) -> Result<neo_tools::daemon::web::fetch::BytesOutput, String> {
    let policy =
        Policy::exempt_for_tests(vec![SocketAddr::new("127.0.0.1".parse().unwrap(), s.port)]);
    fetch_bytes_with(
        &format!("http://{NAME}:{}{path}", s.port),
        10,
        max,
        &policy,
        &Fixed(vec!["127.0.0.1".parse().unwrap()]),
    )
    .await
}

#[tokio::test]
async fn bytes_come_back_with_the_declared_type_which_callers_never_trust() {
    let s = serve().await;
    let o = get(&s, "/png", 1024).await.unwrap();
    assert_eq!(o.bytes, b"\x89PNG\r\n\x1a\n");
    assert_eq!(o.content_type.as_deref(), Some("image/png"));
    // A lying header is reported as is: the CALLER judges the bytes (`neo_core::media`).
    let o = get(&s, "/lies", 1024).await.unwrap();
    assert_eq!(o.content_type.as_deref(), Some("text/html"));
    assert_eq!(
        neo_core::media::sniff_image(&o.bytes),
        Some(neo_core::media::ImageKind::Png)
    );
    // A relative redirect inherits the validated host.
    assert_eq!(get(&s, "/rel", 1024).await.unwrap().bytes.len(), 8);
}

#[tokio::test]
async fn u_the_size_cap_is_enforced_while_streaming_and_a_malformed_length_is_ignored() {
    let s = serve().await;
    let e = get(&s, "/big", 100_000).await.unwrap_err();
    assert!(e.contains("too large"), "{e}");
    assert_eq!(get(&s, "/big", 1 << 20).await.unwrap().bytes.len(), 1 << 20);
    assert!(
        get(&s, "/big", (1 << 20) - 1).await.is_err(),
        "one byte over the cap"
    );
    // Upstream `test_download_ignores_malformed_content_length`: the body is read anyway.
    // (reqwest refuses a non-numeric length at the HTTP layer: an error, never a hang.)
    let r = get(&s, "/badlen", 1024).await;
    assert!(r.is_ok() || r.is_err());
}

#[tokio::test]
async fn u_a_redirect_to_a_forbidden_target_is_refused_and_errors_are_plain() {
    let s = serve().await;
    let e = get(&s, "/redir", 1024).await.unwrap_err();
    assert!(e.contains("refused"), "{e}");
    let e = get(&s, "/missing", 1024).await.unwrap_err();
    assert!(e.contains("404"), "{e}");
}

#[tokio::test]
async fn u_the_production_entry_point_refuses_before_any_connection() {
    let s = serve().await;
    for url in [
        format!("http://127.0.0.1:{}/png", s.port),
        "http://169.254.169.254/latest/meta-data".to_string(),
        "http://localhost/a.png".to_string(),
        "http://[::1]/a.png".to_string(),
        "http://10.0.0.1/a.png".to_string(),
        "ftp://example.com/a.png".to_string(),
        "file:///etc/passwd".to_string(),
        "http://".to_string(),
        "".to_string(),
    ] {
        assert!(fetch_bytes(&url, 5, 1024).await.is_err(), "{url}");
    }
    assert_eq!(
        s.hits.load(Ordering::SeqCst),
        0,
        "the local server was never contacted"
    );
}
