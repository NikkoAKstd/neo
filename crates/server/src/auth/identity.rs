//! User identity from `tailscale serve`.
//!
//! # Threat model
//!
//! The server listens on 127.0.0.1 only (enforced by the configuration,
//! which rejects a non-loopback `server.listen`) and is reached from the
//! tailnet through `tailscale serve`, which proxies over loopback and injects
//! `Tailscale-User-Login` with the authenticated tailnet user (replacing any
//! client-supplied value).
//!
//! The header is therefore trusted **only when the TCP peer is loopback**:
//! `tailscale serve` is the only intended local client. Any request from a
//! non-loopback peer carrying the header is rejected, so a remote attacker
//! cannot forge it. Requests marked `Tailscale-Funnel-Request` (public
//! Funnel traffic, not tailnet) are rejected too.
//!
//! With `auth.identity_header` (single sign-on, the Kubernetes `ingress` mode) the same rules apply to
//! another header: the one an authenticating proxy (oauth2-proxy) next to the server sets after the
//! login at the identity provider, replacing any client-supplied value. The server still listens on
//! loopback only; the proxy must be its only way in (same pod, same network namespace).
//!
//! Residual risk: any other local process able to connect to
//! `127.0.0.1:<port>` can forge the header. This is accepted for a
//! single-user VPS: a process running there already has the user's
//! privileges (it can read the configuration, the database and the API
//! keys directly), so the header grants it nothing it does not already have.
//! It would NOT be acceptable on a shared multi-user host. For the same
//! reason the server must never listen on a non-loopback address.
//!
//! The header must appear exactly once (no duplicates, no comma lists), be
//! printable ASCII without whitespace, and match an entry of the allowlist
//! ASCII-case-insensitively, with no trimming. An empty allowlist denies
//! everyone: authentication is never disabled.

use super::AuthError;
use http::HeaderMap;
use std::net::SocketAddr;

pub const LOGIN_HEADER: &str = "tailscale-user-login";
pub const FUNNEL_HEADER: &str = "tailscale-funnel-request";

/// The identity of a request, from the source `auth` names: `Tailscale-User-Login` by default, or the
/// header of a single sign-on proxy (`auth.identity_header`). The same rules apply to both: loopback peer,
/// exactly one value, allowlisted.
pub fn request_identity(
    headers: &HeaderMap,
    peer: SocketAddr,
    auth: &neo_store::config::AuthSettings,
) -> Result<String, AuthError> {
    identity_from(
        headers,
        peer,
        &auth.allowed_logins,
        auth.identity_header.as_deref(),
    )
}

/// Returns the allowlist entry (its canonical spelling) matching the
/// `Tailscale-User-Login` header of a loopback request.
pub fn tailscale_identity(
    headers: &HeaderMap,
    peer: SocketAddr,
    allowed: &[String],
) -> Result<String, AuthError> {
    identity_from(headers, peer, allowed, None)
}

fn identity_from(
    headers: &HeaderMap,
    peer: SocketAddr,
    allowed: &[String],
    header: Option<&str>,
) -> Result<String, AuthError> {
    // `::ffff:127.0.0.1` is loopback too (dual-stack listener).
    if !peer.ip().to_canonical().is_loopback() {
        return Err(AuthError::NonLoopbackPeer);
    }
    if headers.contains_key(FUNNEL_HEADER) {
        return Err(AuthError::FunnelRequest);
    }
    let mut values = headers.get_all(header.unwrap_or(LOGIN_HEADER)).iter();
    let value = values.next().ok_or(AuthError::MissingIdentity)?;
    if values.next().is_some() {
        return Err(AuthError::MultipleIdentities);
    }
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return Err(AuthError::MissingIdentity);
    }
    if bytes.contains(&b',') {
        return Err(AuthError::MultipleIdentities);
    }
    if !bytes.iter().all(|b| b.is_ascii_graphic()) {
        return Err(AuthError::MalformedIdentity);
    }
    let login = std::str::from_utf8(bytes).map_err(|_| AuthError::MalformedIdentity)?;
    let entry = allowed
        .iter()
        .find(|a| login_matches(a, login))
        .ok_or(AuthError::LoginNotAllowed)?;
    // A wildcard entry names a domain, not a person: the identity is the login itself.
    Ok(if entry.starts_with("*@") {
        login.to_ascii_lowercase()
    } else {
        entry.clone()
    })
}

use neo_store::config::login_matches;

/// The single allowlist rule: `login` is allowed only if a non-empty entry
/// equals it ASCII-case-insensitively (no trimming). An empty allowlist
/// denies everyone.
pub(crate) fn login_allowed(allowed: &[String], login: &str) -> bool {
    allowed.iter().any(|a| login_matches(a, login))
}

#[cfg(test)]
mod tests {
    use super::login_allowed;

    fn list(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn login_allowed_rules() {
        assert!(!login_allowed(&[], "alice"));
        assert!(!login_allowed(&list(&[""]), ""));
        assert!(!login_allowed(&list(&[""]), "alice"));
        assert!(login_allowed(&list(&["Alice@X.com"]), "alice@x.COM"));
        assert!(login_allowed(&list(&["bob", "alice"]), "alice"));
        assert!(!login_allowed(&list(&["alice"]), " alice"));
        assert!(!login_allowed(&list(&["alice "]), "alice"));
        assert!(!login_allowed(&list(&["alice"]), "bob"));
        assert!(!login_allowed(&list(&["alice"]), "alice2"));
    }

    #[test]
    fn a_domain_wildcard_matches_the_logins_of_that_domain_only() {
        let w = list(&["*@Example.com"]);
        assert!(login_allowed(&w, "alice@example.com"));
        assert!(login_allowed(&w, "Bob.Smith@EXAMPLE.COM"));
        assert!(!login_allowed(&w, "alice@evil-example.com"));
        assert!(!login_allowed(&w, "alice@sub.example.com"));
        assert!(!login_allowed(&w, "@example.com"));
        assert!(!login_allowed(&w, "a@b@example.com"));
        assert!(!login_allowed(&w, "alice"));
        assert!(!login_allowed(&w, "example.com"));
        // Only the exact `*@domain` form is a wildcard.
        assert!(!login_allowed(&list(&["*"]), "alice@example.com"));
        assert!(!login_allowed(&list(&["*@"]), "alice@"));
        assert!(!login_allowed(
            &list(&["*example.com"]),
            "alice@example.com"
        ));
    }
}
