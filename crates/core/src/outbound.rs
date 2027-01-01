//! The company's outbound proxy (`deployment.proxy` for the server, `proxy` in the file of the tool daemon): one
//! declaration, followed by neo's own HTTP clients and by the filtering proxy of the agent's commands. The checks on the
//! destination stay before it: neo resolves and judges the name, then asks the proxy for it. Without a declaration,
//! nothing changes (the clients follow the variables of the environment as before).
//!
//! The credentials are read from a variable, kept in memory and never written in a message.

use std::io;
use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::Duration;

use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const ANSWER_MAX: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct Outbound {
    host: String,
    port: u16,
    /// `user:password`.
    credentials: Option<String>,
    /// Hosts reached directly: a name, or `*.domain` / `.domain` for the names under it.
    direct: Vec<String>,
}

impl std::fmt::Debug for Outbound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Outbound(http://{}:{})", self.host, self.port)
    }
}

static GLOBAL: OnceLock<Outbound> = OnceLock::new();

/// Declares the proxy of this process, once, at startup.
pub fn declare(proxy: Outbound) {
    let _ = GLOBAL.set(proxy);
}

/// The declared proxy, whatever the host.
pub fn declared() -> Option<&'static Outbound> {
    GLOBAL.get()
}

/// The declared proxy, if `host` goes through it (never the loopback, the private network or a host listed as direct).
pub fn for_host(host: &str) -> Option<&'static Outbound> {
    GLOBAL.get().filter(|p| !p.is_direct(host))
}

impl Outbound {
    /// `url`: `http://host:port`, without credentials. `credentials`: `user:password`.
    pub fn new(
        url: &str,
        credentials: Option<String>,
        direct: &[String],
    ) -> Result<Outbound, String> {
        let bad = "the proxy is `http://host:port`, without credentials (they go in a variable)";
        let u = url::Url::parse(url).map_err(|_| bad.to_owned())?;
        if u.scheme() != "http"
            || !u.username().is_empty()
            || u.password().is_some()
            || u.path() != "/"
            || u.query().is_some()
        {
            return Err(bad.to_owned());
        }
        let host = u.host_str().ok_or(bad)?.to_owned();
        if credentials.as_deref().is_some_and(|c| !c.contains(':')) {
            return Err("the proxy credentials are `user:password`".to_owned());
        }
        Ok(Outbound {
            host,
            port: u.port_or_known_default().unwrap_or(80),
            credentials,
            direct: direct
                .iter()
                .map(|d| d.trim().to_ascii_lowercase())
                .filter(|d| !d.is_empty())
                .collect(),
        })
    }

    pub fn is_direct(&self, host: &str) -> bool {
        let h = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        // The machine and the private network are never asked to the proxy.
        match h.parse::<IpAddr>() {
            Ok(IpAddr::V4(a)) if a.is_loopback() || a.is_private() || a.is_link_local() => {
                return true
            }
            Ok(IpAddr::V6(a)) if a.is_loopback() || a.segments()[0] & 0xfe00 == 0xfc00 => {
                return true
            }
            _ => {}
        }
        if crate::netpolicy::is_internal_name(&h) {
            return true;
        }
        self.direct.iter().any(|d| {
            let domain = d.strip_prefix('*').unwrap_or(d);
            if domain.starts_with('.') {
                h.ends_with(domain)
            } else {
                h == domain
            }
        })
    }

    /// The proxy as an address with its credentials, for a check that connects like a client would. Never to be shown.
    pub fn address_with_credentials(&self) -> String {
        match &self.credentials {
            Some(c) => format!("http://{c}@{}:{}", self.host, self.port),
            None => format!("http://{}:{}", self.host, self.port),
        }
    }

    /// A connection to `host:port` through the proxy (`CONNECT`).
    pub async fn tunnel(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        tokio::time::timeout(TIMEOUT, self.open(host, port))
            .await
            .unwrap_or_else(|_| Err(io::Error::other("the company proxy did not answer")))
    }

    async fn open(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        let mut s = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|e| {
                io::Error::other(format!(
                    "the company proxy cannot be reached ({})",
                    e.kind()
                ))
            })?;
        let mut head = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
        if let Some(c) = &self.credentials {
            let b = base64::engine::general_purpose::STANDARD.encode(c);
            head.push_str(&format!("Proxy-Authorization: Basic {b}\r\n"));
        }
        head.push_str("\r\n");
        s.write_all(head.as_bytes()).await?;
        // Read up to the blank line, one byte at a time: what follows belongs to the tunnel.
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            let b = s.read_u8().await?;
            answer.push(b);
            if answer.len() > ANSWER_MAX {
                return Err(io::Error::other("the company proxy answered too much"));
            }
        }
        let line = String::from_utf8_lossy(&answer);
        match line.split_whitespace().nth(1) {
            Some(c) if c.starts_with('2') => Ok(s),
            Some("407") => Err(io::Error::other(
                "the company proxy asks for credentials, or refuses the ones given",
            )),
            Some(code) => Err(io::Error::other(format!(
                "the company proxy refused the connection (status {})",
                code.chars().take(3).collect::<String>()
            ))),
            None => Err(io::Error::other(
                "the company proxy answered something else",
            )),
        }
    }

    /// The same proxy for a `reqwest` client, with the same direct hosts.
    pub fn for_reqwest(&self) -> reqwest::Proxy {
        let me = self.clone();
        let url = format!("http://{}:{}", me.host, me.port);
        let target = url.clone();
        let proxy = reqwest::Proxy::custom(move |u| {
            let host = u.host_str()?;
            (!me.is_direct(host)).then(|| target.clone())
        });
        match self.credentials.as_deref().and_then(|c| c.split_once(':')) {
            Some((user, password)) => proxy.basic_auth(user, password),
            None => proxy,
        }
    }
}

/// A `reqwest` builder that follows the declared proxy (without one: the variables of the environment, as by default).
pub fn client_builder() -> reqwest::ClientBuilder {
    let b = reqwest::Client::builder();
    match GLOBAL.get() {
        Some(p) => b.proxy(p.for_reqwest()),
        None => b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn only_a_plain_http_proxy_and_the_listed_hosts_go_direct() {
        for bad in [
            "https://proxy:3128",
            "socks5://proxy:1",
            "http://u:p@proxy:3128",
            "proxy:3128",
        ] {
            assert!(Outbound::new(bad, None, &[]).is_err(), "{bad}");
        }
        let direct = vec!["*.corp.example".into(), "db.internal".into()];
        let p = Outbound::new("http://proxy:3128", Some("u:p".into()), &direct).unwrap();
        for h in [
            "git.corp.example",
            "db.internal",
            "vault",
            "localhost",
            "127.0.0.1",
            "10.2.0.4",
            "fd12::1",
        ] {
            assert!(p.is_direct(h), "{h}");
        }
        assert!(!p.is_direct("corp.example.evil.com"));
        assert!(!format!("{p:?}").contains("u:p"));
    }

    async fn answering(status: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = c.read(&mut buf).await.unwrap();
            c.write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes())
                .await
                .unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        (port, seen)
    }

    #[tokio::test]
    async fn a_tunnel_sends_the_credentials_and_says_why_it_is_refused() {
        let (port, seen) = answering("200 Connection established").await;
        let url = format!("http://127.0.0.1:{port}");
        let p = Outbound::new(&url, Some("u:secret".into()), &[]).unwrap();
        p.tunnel("pypi.org", 443).await.unwrap();
        let head = seen.await.unwrap();
        assert!(head.starts_with("CONNECT pypi.org:443 HTTP/1.1\r\n"));
        assert!(head.contains("Proxy-Authorization: Basic dTpzZWNyZXQ="));

        let (port, _seen) = answering("407 Proxy Authentication Required").await;
        let url = format!("http://127.0.0.1:{port}");
        let p = Outbound::new(&url, Some("u:secret".into()), &[]).unwrap();
        let err = p.tunnel("pypi.org", 443).await.unwrap_err().to_string();
        assert!(
            err.contains("credentials") && !err.contains("secret"),
            "{err}"
        );
    }
}
