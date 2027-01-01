//! Can this process reach `host:port`? The name, the connection, the certificate, in this order, and
//! nothing more: no request, no key. Used by `neo doctor --network` from wherever the connection is
//! made (server, tool daemon, MCP daemon), since their firewalls differ.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// How long each step may take.
pub const PATIENCE: Duration = Duration::from_secs(3);

/// The call that asks the tool daemon for a probe (never offered to a model).
pub const CHECK: &str = "net_probe";

/// The probe the arguments of [`CHECK`] ask for, as JSON.
pub async fn asked(args: &serde_json::Value) -> Option<String> {
    let host = args["host"].as_str()?;
    let port = u16::try_from(args["port"].as_u64()?).ok()?;
    let wire = serde_json::from_value(args["wire"].clone()).ok()?;
    let env = |n: &str| std::env::var(n).ok();
    serde_json::to_string(&probe(host, port, wire, PATIENCE, &env).await).ok()
}

/// What follows the TCP connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wire {
    /// A TLS handshake at once (HTTPS, WSS, SMTPS, IMAPS).
    Tls,
    /// PostgreSQL asks for TLS in its own way first.
    Postgres,
    /// Nothing: the connection is the whole check.
    Plain,
}

/// Where a probe stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Everything passed.
    Done,
    /// The name does not resolve.
    Name,
    /// The address does not answer on the port.
    Connect,
    /// The proxy of the environment refuses or does not answer.
    Proxy,
    /// The TLS handshake or the certificate.
    Certificate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    pub step: Step,
    /// What the name resolves to here (empty behind a proxy that resolves alone).
    pub addresses: Vec<String>,
    /// Whether every address is private; `None` when the name does not resolve here.
    pub private: Option<bool>,
    /// The proxy used (without its credentials).
    pub proxy: Option<String>,
    /// What the system said, for the failure.
    pub detail: String,
}

/// An address that never leaves the company: private, shared (CGNAT), link or this machine.
pub fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            a.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// The proxy `env` names for `host`, if any (`HTTPS_PROXY`, minus what `NO_PROXY` lists).
pub fn proxy_for(host: &str, env: &(dyn Fn(&str) -> Option<String> + Sync)) -> Option<url::Url> {
    let get = |n: &str| env(n).or_else(|| env(&n.to_ascii_lowercase()));
    let proxy = get("HTTPS_PROXY").filter(|v| !v.trim().is_empty())?;
    let host = host.to_ascii_lowercase();
    let local = host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    let excluded = get("NO_PROXY").is_some_and(|list| {
        list.split(',')
            .map(|e| e.trim().trim_start_matches('*').trim_start_matches('.'))
            .map(str::to_ascii_lowercase)
            .any(|e| !e.is_empty() && (host == e || host.ends_with(&format!(".{e}"))))
            || list.split(',').any(|e| e.trim() == "*")
    });
    if local || excluded {
        return None;
    }
    let with_scheme = if proxy.contains("://") {
        proxy
    } else {
        format!("http://{proxy}")
    };
    url::Url::parse(&with_scheme).ok()
}

fn shown(proxy: &url::Url) -> String {
    format!(
        "{}:{}",
        proxy.host_str().unwrap_or("?"),
        proxy.port_or_known_default().unwrap_or(0)
    )
}

/// The authorities the system trusts, and Mozilla's.
fn trusted() -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for c in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(c);
    }
    roots
}

/// Probes `host:port`, each step within `patience`.
pub async fn probe(
    host: &str,
    port: u16,
    wire: Wire,
    patience: Duration,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Probe {
    probe_with(host, port, wire, patience, env, trusted()).await
}

async fn probe_with(
    host: &str,
    port: u16,
    wire: Wire,
    patience: Duration,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
    roots: rustls::RootCertStore,
) -> Probe {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let found: Result<Vec<SocketAddr>, String> =
        match tokio::time::timeout(patience, tokio::net::lookup_host((host, port))).await {
            Ok(Ok(a)) => Ok(a.collect()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("no answer from the resolver".into()),
        };
    // PostgreSQL does not speak through an HTTP proxy.
    let proxy = (wire != Wire::Postgres)
        .then(|| proxy_for(host, env))
        .flatten();
    let addresses: Vec<SocketAddr> = found.as_ref().cloned().unwrap_or_default();
    let mut ips: Vec<String> = addresses.iter().map(|a| a.ip().to_string()).collect();
    ips.dedup();
    let out = Probe {
        step: Step::Done,
        private: (!addresses.is_empty()).then(|| addresses.iter().all(|a| is_private(a.ip()))),
        addresses: ips,
        proxy: proxy.as_ref().map(shown),
        detail: String::new(),
    };
    let fail = |mut out: Probe, step: Step, detail: String| {
        out.step = step;
        out.detail = detail;
        out
    };
    let stream = match &proxy {
        Some(proxy) => match through(proxy, host, port, patience).await {
            Ok(s) => s,
            Err(e) => return fail(out, Step::Proxy, e),
        },
        None => {
            if let Err(e) = found {
                return fail(out, Step::Name, e);
            }
            if addresses.is_empty() {
                return fail(out, Step::Name, "the name has no address".into());
            }
            match tokio::time::timeout(patience, TcpStream::connect(&addresses[..])).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => return fail(out, Step::Connect, e.to_string()),
                Err(_) => return fail(out, Step::Connect, "no answer".into()),
            }
        }
    };
    if wire == Wire::Plain {
        return out;
    }
    match tokio::time::timeout(patience, handshake(stream, host, wire, roots)).await {
        Ok(Ok(())) => out,
        Ok(Err(e)) => fail(out, Step::Certificate, e),
        Err(_) => fail(
            out,
            Step::Certificate,
            "no answer to the TLS handshake".into(),
        ),
    }
}

/// A tunnel to `host:port` through an HTTP proxy.
async fn through(
    proxy: &url::Url,
    host: &str,
    port: u16,
    patience: Duration,
) -> Result<TcpStream, String> {
    let at = (
        proxy.host_str().ok_or("the proxy has no host")?.to_owned(),
        proxy.port_or_known_default().unwrap_or(3128),
    );
    let open = async {
        let mut s = TcpStream::connect(at).await.map_err(|e| e.to_string())?;
        let mut ask = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
        if !proxy.username().is_empty() {
            use base64::Engine as _;
            let pair = format!("{}:{}", proxy.username(), proxy.password().unwrap_or(""));
            let basic = base64::engine::general_purpose::STANDARD.encode(pair);
            ask.push_str(&format!("Proxy-Authorization: Basic {basic}\r\n"));
        }
        ask.push_str("\r\n");
        s.write_all(ask.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        // One byte at a time: what follows the answer belongs to the tunnel.
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() > 8192 {
                return Err("the proxy's answer is too long".to_owned());
            }
            head.push(s.read_u8().await.map_err(|e| e.to_string())?);
        }
        let head = String::from_utf8_lossy(&head);
        let status = head.split_whitespace().nth(1).unwrap_or("?");
        if status != "200" {
            return Err(format!("the proxy answered {status}"));
        }
        Ok(s)
    };
    tokio::time::timeout(patience, open)
        .await
        .map_err(|_| "no answer from the proxy".to_owned())?
}

/// `ring`, like the rest of neo: it only lacks post-quantum key exchange.
#[expect(deprecated, reason = "ring like the rest of neo")]
fn ring() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

async fn handshake(
    mut stream: TcpStream,
    host: &str,
    wire: Wire,
    roots: rustls::RootCertStore,
) -> Result<(), String> {
    if wire == Wire::Postgres {
        // SSLRequest: eight bytes, answered by `S` (yes) or `N`.
        stream
            .write_all(&[0, 0, 0, 8, 4, 210, 22, 47])
            .await
            .map_err(|e| e.to_string())?;
        match stream.read_u8().await {
            Ok(b'S') => {}
            Ok(_) => return Err("the server does not offer TLS".into()),
            Err(e) => return Err(e.to_string()),
        }
    }
    let config = rustls::ClientConfig::builder_with_provider(ring())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|e| format!("invalid name: {e}"))?;
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    const SHORT: Duration = Duration::from_millis(1500);

    fn none(_: &str) -> Option<String> {
        None
    }

    async fn listener() -> (TcpListener, u16) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = l.local_addr().unwrap().port();
        (l, p)
    }

    #[tokio::test]
    async fn a_name_that_does_not_exist_stops_at_the_name() {
        let p = probe("nothing.invalid", 443, Wire::Tls, SHORT, &none).await;
        assert_eq!(p.step, Step::Name, "{p:?}");
        assert_eq!(p.private, None);
    }

    #[tokio::test]
    async fn a_closed_port_stops_at_the_connection() {
        let (l, port) = listener().await;
        drop(l);
        let p = probe("127.0.0.1", port, Wire::Tls, SHORT, &none).await;
        assert_eq!(p.step, Step::Connect, "{p:?}");
        assert_eq!(p.private, Some(true));
    }

    #[tokio::test]
    async fn an_unknown_authority_stops_at_the_certificate() {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let key = rustls::pki_types::PrivateKeyDer::try_from(cert.signing_key.serialize_der());
        let server = rustls::ServerConfig::builder_with_provider(ring())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key.unwrap())
            .unwrap();
        let (l, port) = listener().await;
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let _ = acceptor.accept(s).await;
            }
        });
        let p = probe("localhost", port, Wire::Tls, SHORT, &none).await;
        assert_eq!(p.step, Step::Certificate, "{p:?}");
        assert!(p.detail.contains("UnknownIssuer"), "{p:?}");
        // With its authority, the same address passes.
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let p = probe_with("localhost", port, Wire::Tls, SHORT, &none, roots).await;
        assert_eq!(p.step, Step::Done, "{p:?}");
    }

    #[tokio::test]
    async fn a_proxy_that_refuses_is_said_to_be_the_one() {
        let (l, port) = listener().await;
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
            }
        });
        let env = move |n: &str| {
            (n == "HTTPS_PROXY").then(|| format!("http://user:secret@127.0.0.1:{port}"))
        };
        let p = probe("blocked.invalid", 443, Wire::Tls, SHORT, &env).await;
        assert_eq!(p.step, Step::Proxy, "{p:?}");
        assert!(p.detail.contains("403"), "{p:?}");
        assert_eq!(p.proxy, Some(format!("127.0.0.1:{port}")), "no credential");
    }

    #[test]
    fn private_and_public_addresses_are_told_apart() {
        for a in [
            "10.1.2.3",
            "172.31.0.1",
            "192.168.1.1",
            "100.100.1.1",
            "127.0.0.1",
            "fd00::1",
        ] {
            assert!(is_private(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "100.128.0.1", "172.32.0.1", "2606:4700::1"] {
            assert!(!is_private(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn no_proxy_is_followed() {
        let env = |n: &str| match n {
            "HTTPS_PROXY" => Some("proxy.corp:8080".to_owned()),
            "NO_PROXY" => Some(".corp.example.com, db".to_owned()),
            _ => None,
        };
        assert!(proxy_for("api.openai.com", &env).is_some());
        assert!(proxy_for("models.corp.example.com", &env).is_none());
        assert!(proxy_for("db", &env).is_none());
        assert!(proxy_for("127.0.0.1", &env).is_none());
    }
}
