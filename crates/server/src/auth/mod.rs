//! Authentication logic (pure: no HTTP, time injected as `now`, unix seconds).
//!
//! The server is the OAuth2 authorization server of the native app (RFC 8252
//! loopback redirect + PKCE S256), the user being proven by the
//! `Tailscale-User-Login` header that `tailscale serve` injects.
//!
//! - [`pkce`]: S256 verification and loopback redirect validation.
//! - [`codes`]: in-memory pending authorizations and one-time codes.
//! - [`tokens`]: access/refresh tokens (hashed in SQLite) and WS tickets
//!   (in memory).
//! - [`identity`]: Tailscale identity and its threat model.
//!
//! Secrets (codes, broker states, tokens, tickets) are 32 bytes from the OS
//! CSPRNG, base64url without padding (43 chars). They are only ever kept as
//! SHA-256 digests (in memory as map keys, in SQLite as hex), compared in
//! constant time, and never appear in `Debug`/`Display` output.

pub mod codes;
pub mod identity;
pub mod pkce;
pub mod tokens;

pub use codes::{BrokerState, Code, CodeStore};
pub use identity::{request_identity, tailscale_identity};
pub use pkce::{validate_loopback_redirect, verify_s256};
pub(crate) use tokens::LOCAL_LOGIN;
pub use tokens::{Ticket, TokenPair, TokenService};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sha2::{Digest, Sha256};

/// Lifetime of a pending authorization (whole interactive login), seconds.
pub const PENDING_TTL_SECS: i64 = 600;
/// Lifetime of a one-time authorization code, seconds.
pub const CODE_TTL_SECS: i64 = 120;
/// Lifetime of a WebSocket ticket, seconds (`ttl_seconds` in the response).
pub const TICKET_TTL_SECS: i64 = 30;
/// Lifetime of an access token, seconds (12 h, as the Python server).
pub const ACCESS_TOKEN_TTL_SECS: i64 = 12 * 60 * 60;
/// Lifetime of a refresh token, seconds (30 days, as the Python server).
pub const REFRESH_TOKEN_TTL_SECS: i64 = 30 * 24 * 60 * 60;
/// Global cap on in-memory entries (per store: codes+pending, tickets).
pub const MAX_ENTRIES: usize = 256;
/// Cap on pending authorizations per client address.
pub const MAX_PENDING_PER_IP: usize = 8;
/// Cap on live (issued, unexpired, unredeemed) authorization codes per login.
///
/// Why: `GET /auth/native/authorize` mints a code for an allowlisted user
/// without any click, so a cross-site page can make that user's browser mint
/// codes (each one is only ever sent to the victim's own loopback redirect)
/// and exhaust the global [`MAX_ENTRIES`] slots. The cap bounds the damage
/// to this many codes per login.
pub const MAX_LIVE_CODES_PER_LOGIN: usize = 8;
/// Number of random bytes in every secret (256 bits).
pub const SECRET_BYTES: usize = 32;
/// Length of an encoded secret: base64url, no padding, of 32 bytes.
pub const SECRET_LEN: usize = 43;

/// An authenticated user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub login: String,
}

/// Authentication failure. `Display` never includes caller input or secrets.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    #[error("redirect_uri is not an allowed loopback redirect")]
    InvalidRedirect,
    #[error("code_challenge is not a valid S256 challenge")]
    InvalidChallenge,
    #[error("state is missing, too long or contains invalid characters")]
    InvalidClientState,
    #[error("login is empty or invalid")]
    InvalidLogin,
    #[error("too many pending authorizations from this address")]
    TooManyPending,
    #[error("authorization store at capacity")]
    Capacity,
    #[error("too many live authorization codes for this login")]
    TooManyCodes,
    #[error("unknown or expired authorization")]
    UnknownAuthorization,
    /// Unknown, expired, already redeemed or PKCE-mismatched code (one
    /// variant on purpose: no oracle telling these cases apart).
    #[error("invalid authorization code")]
    InvalidCode,
    /// Unknown, malformed, or wrong-kind token.
    #[error("invalid token")]
    InvalidToken,
    #[error("token expired")]
    TokenExpired,
    #[error("token not yet valid (clock skew)")]
    ClockSkew,
    #[error("token revoked")]
    TokenRevoked,
    #[error("refresh token reuse detected; token family revoked")]
    RefreshTokenReused,
    #[error("invalid or expired ticket")]
    InvalidTicket,
    #[error("identity header accepted only from a loopback peer")]
    NonLoopbackPeer,
    #[error("identity header accepted only for tailnet traffic, not Funnel")]
    FunnelRequest,
    #[error("missing identity header")]
    MissingIdentity,
    #[error("multiple identity headers")]
    MultipleIdentities,
    #[error("malformed identity header")]
    MalformedIdentity,
    #[error("login not allowed")]
    LoginNotAllowed,
    /// Storage failure. The underlying error is deliberately not carried so
    /// that nothing from the database can leak through `Display`/`Debug`.
    #[error("storage failure")]
    Storage,
    /// The OS random source failed. Callers fail closed (no secret is ever
    /// derived from anything else); the cause is not carried.
    #[error("random source unavailable")]
    Rng,
}

/// Fills a buffer with random bytes, or fails with [`AuthError::Rng`].
/// Production uses [`os_random`]; tests inject a failing one.
pub type RngFn = fn(&mut [u8]) -> Result<(), AuthError>;

/// The OS CSPRNG (`getrandom`), the production [`RngFn`].
pub fn os_random(buf: &mut [u8]) -> Result<(), AuthError> {
    getrandom::fill(buf).map_err(|_| AuthError::Rng)
}

/// Generates a 256-bit secret from the OS CSPRNG, base64url without padding.
///
/// Fails with [`AuthError::Rng`] if the random source does: there is no safe
/// fallback, and nothing is derived from partial output.
pub(crate) fn random_secret(rng: RngFn) -> Result<String, AuthError> {
    let mut buf = [0u8; SECRET_BYTES];
    rng(&mut buf)?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// SHA-256 of a secret, the only form in which secrets are kept.
pub(crate) fn digest(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

/// Lowercase hex of a digest (storage form).
pub(crate) fn hex(d: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for b in d {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// `true` if `s` has the exact shape of an encoded secret (43 base64url chars).
pub(crate) fn is_secret_shaped(s: &str) -> bool {
    s.len() == SECRET_LEN
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Wrapper whose `Debug` never prints its content.
#[derive(Clone)]
pub(crate) struct Redacted<T>(pub T);

impl<T> std::fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}
