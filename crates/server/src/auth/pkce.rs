//! PKCE S256 (RFC 7636) and loopback redirect validation (RFC 8252 §7.3).

use super::AuthError;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Maximum accepted length of a redirect URI.
pub const MAX_REDIRECT_LEN: usize = 2048;

/// RFC 7636 §4.1: 43..=128 chars of `[A-Za-z0-9-._~]`.
pub(crate) fn is_valid_verifier(v: &str) -> bool {
    (43..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// A S256 challenge is base64url (no padding) of a SHA-256: 43 chars.
pub(crate) fn is_valid_challenge(c: &str) -> bool {
    super::is_secret_shaped(c)
}

/// `BASE64URL(SHA256(verifier))`, no padding.
pub(crate) fn s256(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// `true` iff `verifier` is a syntactically valid RFC 7636 verifier whose S256
/// transform equals `challenge`. The comparison is constant time.
pub fn verify_s256(verifier: &str, challenge: &str) -> bool {
    // The syntax check only depends on attacker-known input.
    if !is_valid_verifier(verifier) {
        return false;
    }
    bool::from(s256(verifier).as_bytes().ct_eq(challenge.as_bytes()))
}

/// Accepts only `http://127.0.0.1:<port>/<path>` and
/// `http://localhost:<port>/<path>`.
///
/// Deliberately strict, exact-match parsing (no URL library, no
/// normalization), so that what is validated is byte-for-byte what will be
/// redirected to:
/// - scheme exactly `http` in lowercase (`HTTP://` and mixed case are
///   rejected, not normalized);
/// - host exactly `127.0.0.1` or `localhost` (lowercase). Other spellings of
///   loopback (`127.1`, `2130706433`, `127.0.0.2`) are rejected; IPv6
///   `[::1]` is rejected too: the app only ever uses `127.0.0.1`, and the
///   brief allows only these two hosts;
/// - an explicit decimal port 1..=65535 without leading zero or sign;
/// - authority ends at the first `/`, which must exist; no userinfo (`@`),
///   no `?`/`#` before the path, no fragment anywhere (RFC 6749 §3.1.2);
/// - only printable ASCII without space or backslash (no CR/LF injection,
///   no `\`-as-`/` parser confusion), at most [`MAX_REDIRECT_LEN`] bytes.
pub fn validate_loopback_redirect(uri: &str) -> Result<(), AuthError> {
    let bad = Err(AuthError::InvalidRedirect);
    if uri.is_empty() || uri.len() > MAX_REDIRECT_LEN {
        return bad;
    }
    if !uri
        .bytes()
        .all(|b| b.is_ascii_graphic() && b != b'\\' && b != b'#')
    {
        return bad;
    }
    let Some(rest) = uri.strip_prefix("http://") else {
        return bad;
    };
    let Some(slash) = rest.find('/') else {
        return bad;
    };
    let authority = &rest[..slash];
    if authority.bytes().any(|b| matches!(b, b'@' | b'?' | b'#')) {
        return bad;
    }
    let Some((host, port)) = authority.split_once(':') else {
        return bad;
    };
    if host != "127.0.0.1" && host != "localhost" {
        return bad;
    }
    let port_ok = !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && !port.starts_with('0')
        && port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p));
    if !port_ok {
        return bad;
    }
    Ok(())
}
