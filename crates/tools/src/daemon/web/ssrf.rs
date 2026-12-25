//! SSRF filter: which addresses and URLs `web_fetch` may reach.
//!
//! The URL is parsed by the `url` crate (WHATWG, which canonicalises numeric
//! hosts such as `2130706433` or `0x7f.1` to `127.0.0.1`), then the host is
//! checked again here: it must be a plain domain name or an IP literal that
//! is already written in its canonical form.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

/// Longest accepted URL, in bytes.
pub const MAX_URL_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsrfRefusal {
    Loopback,
    Private,
    LinkLocal,
    SharedAddressSpace,
    Unspecified,
    Multicast,
    Reserved,
}

impl fmt::Display for SsrfRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self {
            SsrfRefusal::Loopback => "loopback",
            SsrfRefusal::Private => "private network",
            SsrfRefusal::LinkLocal => "link-local (cloud metadata)",
            SsrfRefusal::SharedAddressSpace => "shared address space (CGNAT)",
            SsrfRefusal::Unspecified => "unspecified",
            SsrfRefusal::Multicast => "multicast",
            SsrfRefusal::Reserved => "reserved",
        };
        write!(f, "address refused: {what}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlRefusal {
    TooLong,
    Invalid,
    Scheme,
    Credentials,
    Port,
    NoHost,
    NonCanonicalHost,
}

impl fmt::Display for UrlRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self {
            UrlRefusal::TooLong => "URL too long (2048 bytes at most)",
            UrlRefusal::Invalid => "invalid URL",
            UrlRefusal::Scheme => "only http and https are allowed",
            UrlRefusal::Credentials => "credentials in the URL are not allowed",
            UrlRefusal::Port => "only ports 80 and 443 are allowed",
            UrlRefusal::NoHost => "the URL has no host",
            UrlRefusal::NonCanonicalHost => {
                "the host must be a domain name or a canonical IP address"
            }
        };
        f.write_str(what)
    }
}

/// `Ok` when `ip` is a public, routable address.
pub fn check_addr(ip: IpAddr) -> Result<(), SsrfRefusal> {
    match ip {
        IpAddr::V4(v4) => check_v4(v4),
        IpAddr::V6(v6) => check_v6(v6),
    }
}

fn check_v4(a: Ipv4Addr) -> Result<(), SsrfRefusal> {
    let o = a.octets();
    if a.is_unspecified() || o[0] == 0 {
        Err(SsrfRefusal::Unspecified)
    } else if a.is_loopback() {
        Err(SsrfRefusal::Loopback)
    } else if a.is_private() {
        Err(SsrfRefusal::Private)
    } else if a.is_link_local() {
        Err(SsrfRefusal::LinkLocal)
    } else if o[0] == 100 && (o[1] & 0xc0) == 64 {
        Err(SsrfRefusal::SharedAddressSpace)
    } else if a.is_multicast() || a.is_broadcast() {
        Err(SsrfRefusal::Multicast)
    } else if (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
        || a.is_documentation()
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15
        || o[0] >= 240
    {
        Err(SsrfRefusal::Reserved)
    } else {
        Ok(())
    }
}

fn check_v6(a: Ipv6Addr) -> Result<(), SsrfRefusal> {
    let s = a.segments();
    // Forms that embed an IPv4 address are judged on that address.
    if let Some(v4) = a.to_ipv4_mapped() {
        return check_v4(v4);
    }
    // IPv4-compatible (::a.b.c.d, deprecated).
    if s[..6] == [0; 6] && !a.is_unspecified() && !a.is_loopback() {
        return check_v4(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    // NAT64 64:ff9b::/96.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return check_v4(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    // 6to4 2002::/16.
    if s[0] == 0x2002 {
        return check_v4(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        ));
    }
    // IPv4-translated (RFC 2765) `::ffff:0:a.b.c.d`: judged on the IPv4 address it wraps.
    if s[..4] == [0; 4] && s[4] == 0xffff && s[5] == 0 {
        return check_v4(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            s[6] as u8,
            (s[7] >> 8) as u8,
            s[7] as u8,
        ));
    }
    if a.is_unspecified() {
        Err(SsrfRefusal::Unspecified)
    } else if a.is_loopback() {
        Err(SsrfRefusal::Loopback)
    } else if (s[0] & 0xfe00) == 0xfc00 {
        Err(SsrfRefusal::Private)
    } else if (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xffc0) == 0xfec0 {
        Err(SsrfRefusal::LinkLocal)
    } else if a.is_multicast() {
        Err(SsrfRefusal::Multicast)
    } else if (s[0] == 0x2001 && (s[1] == 0 || s[1] == 0x0db8)) // Teredo, documentation
        || (s[0] == 0x2001 && s[1] == 2 && s[2] == 0) // 2001:2::/48 benchmarking
        || (s[0] == 0x2001 && (s[1] & 0xfff0) == 0x20) // 2001:20::/28 ORCHIDv2
        || s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0
    {
        Err(SsrfRefusal::Reserved)
    } else {
        Ok(())
    }
}

/// Parses and validates a URL for `web_fetch` (everything except name
/// resolution, which the fetcher validates address by address).
pub fn parse_url(raw: &str) -> Result<Url, UrlRefusal> {
    parse_url_with(raw, false)
}

/// [`parse_url`], optionally leaving the port to the caller (the fetcher
/// checks it together with the address; only tests allow other ports).
pub(crate) fn parse_url_with(raw: &str, any_port: bool) -> Result<Url, UrlRefusal> {
    if raw.len() > MAX_URL_BYTES {
        return Err(UrlRefusal::TooLong);
    }
    // The WHATWG parser silently drops tabs and line breaks inside a URL (`exa\tmple.com` reads as
    // `example.com`): another client may read it differently, so any control character inside the
    // text is a refusal (upstream `test_url_safety_authority`). Surrounding whitespace is fine.
    if raw.trim().chars().any(char::is_control) {
        return Err(UrlRefusal::Invalid);
    }
    let url = Url::parse(raw).map_err(|_| UrlRefusal::Invalid)?;
    check_url(&url, Some(raw), any_port)?;
    Ok(url)
}

/// Same checks for a URL that is already parsed (a redirect target).
pub(crate) fn check_parsed(url: &Url, any_port: bool) -> Result<(), UrlRefusal> {
    if url.as_str().len() > MAX_URL_BYTES {
        return Err(UrlRefusal::TooLong);
    }
    check_url(url, None, any_port)
}

fn check_url(url: &Url, raw: Option<&str>, any_port: bool) -> Result<(), UrlRefusal> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(UrlRefusal::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlRefusal::Credentials);
    }
    // `port()` is `None` for the scheme default; an explicit `:0` is refused.
    match url.port() {
        None | Some(80) | Some(443) => {}
        Some(p) if any_port && p != 0 => {}
        Some(_) => return Err(UrlRefusal::Port),
    }
    if raw.is_some_and(|r| authority(r).contains('@')) {
        return Err(UrlRefusal::Credentials);
    }
    if raw.is_some_and(|r| raw_host(r).is_none_or(|h| h.is_empty())) {
        return Err(UrlRefusal::NoHost);
    }
    match url.host() {
        None => Err(UrlRefusal::NoHost),
        Some(Host::Domain(d)) => check_domain(d),
        Some(Host::Ipv4(v4)) => match raw {
            // Canonical dotted-decimal only: the text the caller wrote must
            // be exactly what `Ipv4Addr` prints.
            Some(r) if raw_host(r).is_some_and(|h| h == v4.to_string()) => Ok(()),
            Some(_) => Err(UrlRefusal::NonCanonicalHost),
            None => Ok(()),
        },
        Some(Host::Ipv6(v6)) => match raw {
            Some(r)
                if raw_host(r)
                    .and_then(|h| h.strip_prefix('[')?.strip_suffix(']').map(str::to_owned))
                    .is_some_and(|h| h.parse::<Ipv6Addr>() == Ok(v6)) =>
            {
                Ok(())
            }
            Some(_) => Err(UrlRefusal::NonCanonicalHost),
            None => Ok(()),
        },
    }
}

/// The authority of an absolute URL as written: between `://` and the first
/// `/`, `?` or `#`. Empty when there is none.
fn authority(raw: &str) -> &str {
    raw.trim_start()
        .split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .unwrap_or("")
}

/// The host text of an absolute URL as written (without port).
fn raw_host(raw: &str) -> Option<String> {
    let auth = authority(raw);
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = if auth.starts_with('[') {
        &auth[..=auth.find(']')?]
    } else {
        auth.rsplit_once(':').map_or(auth, |(h, _)| h)
    };
    Some(host.to_string())
}

/// A plain domain: ASCII letters, digits, hyphens and dots, not ending in a
/// numeric label (which some resolvers read as a legacy IPv4 form).
fn check_domain(d: &str) -> Result<(), UrlRefusal> {
    let ok = !d.is_empty()
        && d.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_');
    let last = d.trim_end_matches('.').rsplit('.').next().unwrap_or("");
    let numeric_tail = last.bytes().all(|b| b.is_ascii_digit())
        || last.starts_with("0x")
        || last.starts_with("0X");
    if ok && !numeric_tail {
        Ok(())
    } else {
        Err(UrlRefusal::NonCanonicalHost)
    }
}

/// An IP address as a client may write it in a host: optional `[...]`, optional `%scope` (an
/// IPv6 zone, `fe80::1%eth0`), which is dropped (the zone changes nothing to the verdict).
/// `None` when it is not an address.
pub fn parse_ip_lenient(raw: &str) -> Option<IpAddr> {
    let t = raw
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .unwrap_or(raw);
    let t = t.split('%').next().unwrap_or(t);
    t.parse().ok()
}
