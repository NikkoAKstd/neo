//! `web_fetch`: one GET (redirects followed by hand), every connection made to
//! an address that was validated first.
//!
//! Per hop: the URL is checked, the name is resolved exactly once by the
//! [`Resolver`], every returned address is validated by the [`Policy`], and
//! the connection is pinned to the first of them (`reqwest` is told the
//! name-to-address mapping, so it never resolves again). Redirects are
//! disabled in the client and followed here so each hop goes through the same
//! checks. No proxy is used (environment proxies would bypass the filter).

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use url::{Host, Url};

use super::html::html_to_text;
use super::ssrf::{check_addr, check_parsed, parse_url_with};
use crate::wire::Limits;

const MAX_REDIRECTS: usize = 5;
/// Bytes read from the network at most.
const MAX_BODY: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchOutput {
    pub content: String,
    pub truncated: bool,
}

/// Name resolution, injectable so tests can script the answers.
#[async_trait::async_trait]
pub trait Resolver: Send + Sync {
    async fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>>;
}

/// The system resolver.
pub struct SystemResolver;

#[async_trait::async_trait]
impl Resolver for SystemResolver {
    async fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, port))
            .await?
            .map(|a| a.ip())
            .collect())
    }
}

/// Which destinations are reachable. [`Policy::strict`] is the only
/// production policy: public addresses, ports 80 and 443.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// Exact destinations allowed in spite of the filter. Always empty in
    /// production.
    exempt: Vec<SocketAddr>,
    /// When set, only these host names (lowercase, exact match) may be contacted, at every hop
    /// of a redirect chain; IP literals are refused. `None`: any public host (`web_fetch`).
    allowed_hosts: Option<Vec<String>>,
    /// A human allowed a PRIVATE destination (loopback, RFC 1918, CGNAT, ULA) on any port: only
    /// [`Policy::searxng`] sets it. Metadata addresses (link-local) stay refused.
    allow_private: bool,
    /// A declared service of the private network (`tools.network.internal`): its port, its range.
    internal: Option<neo_core::netpolicy::InternalService>,
    /// The site policy (`web.policy`): judged on the host NAME of every hop, before
    /// the resolution. `None` or empty: no effect.
    site: Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
    /// A redirection to another site is refused, its address given: someone approved this site only.
    one_site: bool,
}

/// The site of a URL as a person approves it: its exact host, `www.` apart. A subdomain is another site, as it
/// can carry data to whoever answers for the domain.
pub fn site_of(url: &Url) -> Option<&str> {
    let host = url.host_str()?.trim_end_matches('.');
    Some(host.strip_prefix("www.").unwrap_or(host))
}

impl Policy {
    pub fn strict() -> Policy {
        Policy::default()
    }

    /// Refuses a redirection that leaves the site asked for ([`site_of`]).
    pub fn staying(mut self) -> Policy {
        self.one_site = true;
        self
    }

    /// The parsed address, if nothing refuses it before the network: what [`fetch_with`] judges again.
    pub(crate) fn admits(&self, raw: &str) -> Option<Url> {
        let url = parse_url_with(raw, self.any_port()).ok()?;
        self.host_allowed(&url).ok()?;
        let port = url.port_or_known_default()?;
        match url.host()? {
            Host::Ipv4(ip) => self.check(IpAddr::V4(ip), port).ok()?,
            Host::Ipv6(ip) => self.check(IpAddr::V6(ip), port).ok()?,
            Host::Domain(_) => {}
        }
        Some(url)
    }

    /// The policy of a SearXNG instance the human declared (`web.search.searxng`): the strict one,
    /// or, with `allow_private`, one that also reaches private networks on any port. Redirects and
    /// name resolution go through the same hop-by-hop checks either way.
    pub fn searxng(allow_private: bool) -> Policy {
        Policy {
            allow_private,
            ..Policy::default()
        }
    }

    /// The strict policy restricted to an exact list of host names (the skill hub: fixed hosts
    /// plus those a human declared in the configuration). Redirects are checked hop by hop.
    pub fn strict_for_hosts(hosts: Vec<String>) -> Policy {
        Policy {
            allowed_hosts: Some(hosts.into_iter().map(|h| h.to_ascii_lowercase()).collect()),
            ..Policy::default()
        }
    }

    /// Restricts any policy to an exact list of host names (tests with a local server).
    #[doc(hidden)]
    pub fn with_allowed_hosts(mut self, hosts: Vec<String>) -> Policy {
        self.allowed_hosts = Some(hosts.into_iter().map(|h| h.to_ascii_lowercase()).collect());
        self
    }

    /// Adds the site policy (judged at every hop, before DNS). An empty policy changes nothing.
    pub fn with_site(
        mut self,
        site: Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
    ) -> Policy {
        self.site = site.filter(|p| !p.is_empty());
        self
    }

    fn host_allowed(&self, url: &Url) -> Result<(), String> {
        if let Some(site) = &self.site {
            // The parsed host is the reference: the one the connection would use.
            let verdict = match url.host() {
                Some(Host::Domain(d)) => site.check_host(d),
                Some(Host::Ipv4(ip)) => site.check_host(&ip.to_string()),
                Some(Host::Ipv6(ip)) => site.check_host(&ip.to_string()),
                None => Err(neo_core::site_policy::SiteRefusal::NotADomain),
            };
            verdict.map_err(|e| e.to_string())?;
        }
        let Some(allowed) = &self.allowed_hosts else {
            return Ok(());
        };
        match url.host() {
            Some(Host::Domain(d)) if allowed.iter().any(|a| a.eq_ignore_ascii_case(d)) => Ok(()),
            _ => Err("refused: host is not in the allowed list".to_string()),
        }
    }

    /// Lets the exact `ip:port` destinations through the filter, on any port.
    /// For tests with a local server; nothing in the daemon calls it.
    #[doc(hidden)]
    pub fn exempt_for_tests(exempt: Vec<SocketAddr>) -> Policy {
        Policy {
            exempt,
            ..Policy::default()
        }
    }

    /// The strict policy for one declared internal service: this name, this port, addresses of its range.
    pub fn internal(service: neo_core::netpolicy::InternalService) -> Policy {
        Policy {
            internal: Some(service.clone()),
            ..Policy::strict_for_hosts(vec![service.host])
        }
    }

    fn any_port(&self) -> bool {
        !self.exempt.is_empty() || self.allow_private || self.internal.is_some()
    }

    fn check(&self, ip: IpAddr, port: u16) -> Result<(), String> {
        if self.exempt.contains(&SocketAddr::new(ip, port)) {
            return Ok(());
        }
        if let Some(s) = &self.internal {
            // A bindable address is one of this machine's own.
            if port == s.port && s.permits(ip) && std::net::UdpSocket::bind((ip, 0)).is_err() {
                return Ok(());
            }
            return Err(format!(
                "refused: {ip} is not the declared internal service"
            ));
        }
        if self.allow_private {
            use super::ssrf::SsrfRefusal;
            if port == 0 {
                return Err("refused: invalid port".to_string());
            }
            return match check_addr(ip) {
                Ok(())
                | Err(
                    SsrfRefusal::Loopback | SsrfRefusal::Private | SsrfRefusal::SharedAddressSpace,
                ) => Ok(()),
                Err(e) => Err(format!("refused: {e} ({ip})")),
            };
        }
        if port != 80 && port != 443 {
            return Err("refused: only ports 80 and 443 are allowed".to_string());
        }
        check_addr(ip).map_err(|e| format!("refused: {e} ({ip})"))
    }
}

/// Fetches `url` with the strict policy and the system resolver.
pub async fn fetch(url: &str, limits: &Limits) -> Result<FetchOutput, String> {
    fetch_with(url, limits, &Policy::strict(), &SystemResolver).await
}

pub async fn fetch_with(
    url: &str,
    limits: &Limits,
    policy: &Policy,
    resolver: &dyn Resolver,
) -> Result<FetchOutput, String> {
    let deadline = Duration::from_secs(limits.timeout_s.max(1));
    tokio::time::timeout(deadline, run(url, limits.max_output, policy, resolver))
        .await
        .unwrap_or_else(|_| Err(format!("timed out after {} s", deadline.as_secs())))
}

async fn run(
    raw: &str,
    max_output: usize,
    policy: &Policy,
    resolver: &dyn Resolver,
) -> Result<FetchOutput, String> {
    let resp = follow(raw, policy, resolver, TEXT_ACCEPT).await?;
    read_body(resp, max_output).await
}

/// What `web_fetch` asks for.
const TEXT_ACCEPT: &str = "text/html,text/plain,application/json;q=0.9,*/*;q=0.1";

/// The final successful response of a GET, every hop of a redirect chain going through the same
/// checks (URL, one name resolution, every address validated, connection pinned).
async fn follow(
    raw: &str,
    policy: &Policy,
    resolver: &dyn Resolver,
    accept: &str,
) -> Result<reqwest::Response, String> {
    let mut url = parse_url_with(raw, policy.any_port()).map_err(|e| e.to_string())?;
    for hop in 0..=MAX_REDIRECTS {
        let resp = request(&url, policy, resolver, accept).await?;
        let status = resp.status();
        if status.is_redirection() {
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("HTTP {status} without a usable Location"))?;
            if hop == MAX_REDIRECTS {
                return Err(format!("too many redirects (more than {MAX_REDIRECTS})"));
            }
            // An absolute target is validated as written; a relative one
            // inherits the (already validated) host.
            let next = match Url::parse(loc) {
                Ok(_) => parse_url_with(loc, policy.any_port()).map_err(|e| e.to_string())?,
                Err(_) => {
                    let next = url.join(loc).map_err(|_| "invalid redirect".to_string())?;
                    check_parsed(&next, policy.any_port()).map_err(|e| e.to_string())?;
                    next
                }
            };
            if policy.one_site && site_of(&next) != site_of(&url) {
                return Err(format!(
                    "this page moved to another site, which was not asked for: call the tool again with {next}"
                ));
            }
            url = next;
            continue;
        }
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }
        return Ok(resp);
    }
    Err(format!("too many redirects (more than {MAX_REDIRECTS})"))
}

/// A downloaded body (an image) and its declared type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BytesOutput {
    pub bytes: Vec<u8>,
    /// The `Content-Type` as sent, lowercase, without parameters.
    pub content_type: Option<String>,
}

/// Downloads `url` as bytes (`max_bytes` at most; a bigger body, announced or not, is refused)
/// with the SAME checks as `web_fetch`: [`follow`], so URL rules, one pinned resolution, every
/// address validated and every redirect hop judged again. For images (`vision_analyze`,
/// `image_generate`): the caller validates the type by the bytes, never by this header.
pub async fn fetch_bytes_with(
    url: &str,
    timeout_s: u64,
    max_bytes: usize,
    policy: &Policy,
    resolver: &dyn Resolver,
) -> Result<BytesOutput, String> {
    let deadline = Duration::from_secs(timeout_s.max(1));
    let work = async {
        let mut resp = follow(
            url,
            policy,
            resolver,
            "image/png,image/jpeg,image/gif,image/webp,*/*;q=0.1",
        )
        .await?;
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            });
        if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
            return Err(format!(
                "the download is too large ({max_bytes} bytes at most)"
            ));
        }
        let mut bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("download failed: {}", short(e)))?
        {
            if bytes.len() + chunk.len() > max_bytes {
                return Err(format!(
                    "the download is too large ({max_bytes} bytes at most)"
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(BytesOutput {
            bytes,
            content_type,
        })
    };
    tokio::time::timeout(deadline, work)
        .await
        .unwrap_or_else(|_| Err(format!("timed out after {} s", deadline.as_secs())))
}

/// [`fetch_bytes_with`] with the strict policy and the system resolver.
pub async fn fetch_bytes(
    url: &str,
    timeout_s: u64,
    max_bytes: usize,
) -> Result<BytesOutput, String> {
    fetch_bytes_with(
        url,
        timeout_s,
        max_bytes,
        &Policy::strict(),
        &SystemResolver,
    )
    .await
}

/// One validated, pinned GET.
async fn request(
    url: &Url,
    policy: &Policy,
    resolver: &dyn Resolver,
    accept: &str,
) -> Result<reqwest::Response, String> {
    let client = pinned_client(url, policy, resolver).await?;
    client
        .get(url.clone())
        .header(reqwest::header::ACCEPT, accept)
        .send()
        .await
        .map_err(|e| format!("request failed: {}", short(e)))
}

/// A client whose only reachable destination is the one validated here: the host list, the URL's
/// literal address or the single name resolution (every answer judged by the policy), pinned.
async fn pinned_client(
    url: &Url,
    policy: &Policy,
    resolver: &dyn Resolver,
) -> Result<reqwest::Client, String> {
    policy.host_allowed(url)?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "no port".to_string())?;
    // A declared company proxy: the destination is judged here as always, then asked to the proxy by name.
    let through = url
        .host_str()
        .filter(|_| policy.internal.is_none())
        .and_then(crate::outbound::for_host);
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    let mut builder = match through {
        Some(p) => client.proxy(p.for_reqwest()),
        None => client.no_proxy(),
    };
    builder = builder
        .user_agent("neo-web-fetch/1")
        .connect_timeout(Duration::from_secs(10));
    match url.host() {
        Some(Host::Ipv4(ip)) => policy.check(IpAddr::V4(ip), port)?,
        Some(Host::Ipv6(ip)) => policy.check(IpAddr::V6(ip), port)?,
        Some(Host::Domain(name)) => {
            let addrs = resolver
                .resolve(name, port)
                .await
                .map_err(|e| format!("cannot resolve {name}: {e}"))?;
            if addrs.is_empty() {
                return Err(format!("cannot resolve {name}"));
            }
            // Every answer must be acceptable: a name that also points at a
            // forbidden address is refused, whichever one a client picks.
            for a in &addrs {
                policy.check(*a, port)?;
            }
            if through.is_none() {
                builder = builder.resolve(name, SocketAddr::new(addrs[0], port));
            }
        }
        None => return Err("the URL has no host".to_string()),
    }
    builder.build().map_err(|e| format!("client error: {e}"))
}

/// The answer of [`post_json_with`]: the status and the (bounded) start of the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostOutput {
    pub status: u16,
    pub body: String,
}

/// ONE JSON POST under the same checks as `web_fetch` (URL rules, host list, one pinned name
/// resolution, every address judged). A redirect is NOT followed (the status is returned: the
/// caller treats it as a failure), so a signed body or a key never follows a `Location`. `https_only`
/// refuses any other scheme. The error text never carries the URL or the headers.
#[allow(clippy::too_many_arguments)]
pub async fn post_json_with(
    url: &str,
    headers: &[(String, String)],
    body: String,
    timeout_s: u64,
    max_response: usize,
    https_only: bool,
    policy: &Policy,
    resolver: &dyn Resolver,
) -> Result<PostOutput, String> {
    let deadline = Duration::from_secs(timeout_s.max(1));
    let work = async {
        let parsed = parse_url_with(url, policy.any_port()).map_err(|e| e.to_string())?;
        if https_only && parsed.scheme() != "https" {
            return Err("refused: only https is allowed".to_string());
        }
        let client = pinned_client(&parsed, policy, resolver).await?;
        let mut req = client
            .post(parsed)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let mut resp = req
            .send()
            .await
            .map_err(|e| format!("request failed: {}", short(e)))?;
        let status = resp.status().as_u16();
        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("download failed: {}", short(e)))?
        {
            if buf.len() + chunk.len() > max_response {
                buf.extend_from_slice(&chunk[..max_response - buf.len()]);
                break;
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(PostOutput {
            status,
            body: String::from_utf8_lossy(&buf).into_owned(),
        })
    };
    tokio::time::timeout(deadline, work)
        .await
        .unwrap_or_else(|_| Err(format!("timed out after {} s", deadline.as_secs())))
}

/// The answer of [`http_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpOutput {
    pub status: u16,
    /// `Content-Type` as sent, lowercase, without parameters.
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// ONE request (GET, or POST with `body` of type `content_type`) under the same checks as
/// `web_fetch` (URL rules, host list, one pinned name resolution, every address judged). Never
/// follows a redirect (the status is returned). A body above `max_response` is an error (never
/// silently cut: a truncated JSON document must not be parsed). `https_only` refuses other schemes.
/// The error text carries neither the URL nor the headers. Used by the MCP OAuth flows.
#[allow(clippy::too_many_arguments)]
pub async fn http_with(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<(String, Vec<u8>)>,
    timeout_s: u64,
    max_response: usize,
    https_only: bool,
    policy: &Policy,
    resolver: &dyn Resolver,
) -> Result<HttpOutput, String> {
    let deadline = Duration::from_secs(timeout_s.max(1));
    let work = async {
        let parsed = parse_url_with(url, policy.any_port()).map_err(|e| e.to_string())?;
        if https_only && parsed.scheme() != "https" {
            return Err("refused: only https is allowed".to_string());
        }
        let client = pinned_client(&parsed, policy, resolver).await?;
        let m = match method {
            "GET" => reqwest::Method::GET,
            "POST" => reqwest::Method::POST,
            "DELETE" => reqwest::Method::DELETE,
            _ => return Err("unsupported method".to_string()),
        };
        let mut req = client.request(m, parsed);
        if let Some((ct, b)) = body {
            req = req.header(reqwest::header::CONTENT_TYPE, ct).body(b);
        }
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let mut resp = req
            .send()
            .await
            .map_err(|e| format!("request failed: {}", short(e)))?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            });
        if resp
            .content_length()
            .is_some_and(|n| n > max_response as u64)
        {
            return Err("the response is too large".to_string());
        }
        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("download failed: {}", short(e)))?
        {
            if buf.len() + chunk.len() > max_response {
                return Err("the response is too large".to_string());
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(HttpOutput {
            status,
            content_type,
            body: buf,
        })
    };
    tokio::time::timeout(deadline, work)
        .await
        .unwrap_or_else(|_| Err(format!("timed out after {} s", deadline.as_secs())))
}

/// The error chain without the URL (which carries nothing new for the model).
fn short(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut s = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s
}

async fn read_body(mut resp: reqwest::Response, max_output: usize) -> Result<FetchOutput, String> {
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        });
    let is_html = matches!(
        ctype.as_deref(),
        Some("text/html") | Some("application/xhtml+xml")
    );
    let allowed = match ctype.as_deref() {
        None | Some("") => true,
        Some(t) => {
            t.starts_with("text/")
                || t == "application/json"
                || t.ends_with("+json")
                || t == "application/xhtml+xml"
        }
    };
    if !allowed {
        return Err(format!(
            "unsupported content type {} (text, HTML and JSON only)",
            ctype.unwrap_or_default()
        ));
    }
    let mut body: Vec<u8> = Vec::new();
    let mut cut = false;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("download failed: {}", short(e)))?
    {
        if body.len() + chunk.len() > MAX_BODY {
            body.extend_from_slice(&chunk[..MAX_BODY - body.len()]);
            cut = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    // Off the runtime workers: a slow conversion must not stall other calls,
    // and the timeout/cancel on the async side stays effective.
    let text = if is_html {
        tokio::task::spawn_blocking(move || html_to_text(&text))
            .await
            .map_err(|_| "conversion failed".to_string())?
    } else {
        text
    };
    let (content, shortened) = head_tail(text, max_output);
    Ok(FetchOutput {
        content,
        truncated: cut || shortened,
    })
}

/// Keeps the start and the end of `s` within `max` bytes, with a marker.
fn head_tail(s: String, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let marker = format!("\n[... {} bytes omitted ...]\n", s.len());
    let room = max.saturating_sub(marker.len());
    let mut head = room / 2;
    while !s.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = s.len() - (room - room / 2);
    while !s.is_char_boundary(tail) {
        tail += 1;
    }
    let omitted = tail - head;
    let marker = format!("\n[... {omitted} bytes omitted ...]\n");
    let mut out = String::with_capacity(max);
    out.push_str(&s[..head]);
    out.push_str(&marker);
    out.push_str(&s[tail..]);
    // The second marker can differ in length by a few digits.
    while out.len() > max {
        out.pop();
    }
    (out, true)
}
