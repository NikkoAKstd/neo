//! `neo-gate`: the front door of the `docker compose` install (docs/installation/docker-compose.md).
//!
//! It signs people in with a passkey, without any outside service, then hands their requests to `neo-server` over
//! loopback with the identity in a header, exactly as `tailscale serve` or oauth2-proxy do (`auth.identity_header`,
//! crates/server/src/auth/identity.rs). The server does not know this mode exists.
//!
//! Threat model: docs/fr/contributing/security/threat-model-passkeys.md.

pub mod app;
mod proxy;
pub mod store;
pub mod webauthn;

use base64::Engine as _;

pub(crate) fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn unb64(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .ok()
}

/// # Panics
/// When the system has no random source: nothing here can work without one.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut out)
        .expect("system random source");
    out
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
