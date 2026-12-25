//! Pending native authorizations and one-time authorization codes.
//!
//! Memory only (a restart invalidates everything in flight, by design),
//! bounded ([`MAX_ENTRIES`] pending+codes in total, [`MAX_PENDING_PER_IP`]
//! pending per address), expired entries collected on every access. Entries
//! are keyed by the SHA-256 of their secret handle, never by the handle.
//! Every check-and-remove happens under one lock, in one step.

use super::pkce::{is_valid_challenge, is_valid_verifier, s256, validate_loopback_redirect};
use super::{
    digest, os_random, random_secret, AuthError, Identity, Redacted, RngFn, CODE_TTL_SECS,
    MAX_ENTRIES, MAX_LIVE_CODES_PER_LOGIN, MAX_PENDING_PER_IP, PENDING_TTL_SECS,
};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard};
use subtle::ConstantTimeEq;

/// Maximum length of the client's `state`.
pub const MAX_CLIENT_STATE_LEN: usize = 512;
/// Maximum length of a login.
pub const MAX_LOGIN_LEN: usize = 256;

/// Opaque handle of a pending authorization (256-bit secret).
#[derive(Clone)]
pub struct BrokerState(String);

impl BrokerState {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for BrokerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BrokerState(<redacted>)")
    }
}

/// A freshly minted one-time code, with where to send it.
#[derive(Clone)]
pub struct Code {
    code: String,
    redirect_uri: String,
    client_state: String,
}

impl Code {
    /// The code itself (256-bit secret), to append to the redirect.
    pub fn as_str(&self) -> &str {
        &self.code
    }
    /// The validated loopback redirect registered with the authorization.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }
    /// The app's `state`, to echo back on the redirect.
    pub fn client_state(&self) -> &str {
        &self.client_state
    }
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Code")
            .field("code", &Redacted(()))
            .field("redirect_uri", &self.redirect_uri)
            .field("client_state", &Redacted(()))
            .finish()
    }
}

struct Pending {
    challenge: String,
    redirect_uri: String,
    client_state: String,
    client_ip: IpAddr,
    created_at: i64,
    expires_at: i64,
}

struct Issued {
    challenge: String,
    login: String,
    created_at: i64,
    expires_at: i64,
}

#[derive(Default)]
struct Inner {
    pending: HashMap<[u8; 32], Pending>,
    codes: HashMap<[u8; 32], Issued>,
}

impl Inner {
    fn gc(&mut self, now: i64) {
        self.pending.retain(|_, p| now < p.expires_at);
        self.codes.retain(|_, c| now < c.expires_at);
    }

    fn len(&self) -> usize {
        self.pending.len() + self.codes.len()
    }
}

/// In-memory store of pending authorizations and issued codes.
pub struct CodeStore {
    inner: Mutex<Inner>,
    rng: RngFn,
}

impl Default for CodeStore {
    fn default() -> Self {
        CodeStore {
            inner: Mutex::default(),
            rng: os_random,
        }
    }
}

impl std::fmt::Debug for CodeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let g = self.lock();
        f.debug_struct("CodeStore")
            .field("pending", &g.pending.len())
            .field("codes", &g.codes.len())
            .finish()
    }
}

/// A challenge no real verifier maps to, compared against when the code is
/// unknown so both paths do the same work.
const DUMMY_CHALLENGE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

pub(crate) fn valid_client_state(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_CLIENT_STATE_LEN
        && s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

pub(crate) fn valid_login(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_LOGIN_LEN && s.bytes().all(|b| b.is_ascii_graphic())
}

impl CodeStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the random source. A TEST SEAM: it cannot be `cfg(test)`
    /// because the integration tests (a separate crate) use it; production
    /// keeps `getrandom`.
    #[doc(hidden)]
    pub fn with_rng(mut self, rng: RngFn) -> Self {
        self.rng = rng;
        self
    }

    /// Number of entries (pending authorizations + codes), expired ones
    /// included until the next garbage collection.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A poisoned lock means a panic mid-operation; maps stay consistent
        // because every mutation is a single insert/remove.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stashes a pending authorization for the app's S256 `challenge` and
    /// returns its opaque handle. Fails closed at capacity.
    pub fn register_pending(
        &self,
        challenge: &str,
        redirect_uri: &str,
        client_state: &str,
        client_ip: IpAddr,
        now: i64,
    ) -> Result<BrokerState, AuthError> {
        if !is_valid_challenge(challenge) {
            return Err(AuthError::InvalidChallenge);
        }
        validate_loopback_redirect(redirect_uri)?;
        if !valid_client_state(client_state) {
            return Err(AuthError::InvalidClientState);
        }
        let handle = random_secret(self.rng)?;
        let mut g = self.lock();
        g.gc(now);
        if g.len() >= MAX_ENTRIES {
            return Err(AuthError::Capacity);
        }
        let per_ip = g
            .pending
            .values()
            .filter(|p| p.client_ip == client_ip)
            .count();
        if per_ip >= MAX_PENDING_PER_IP {
            return Err(AuthError::TooManyPending);
        }
        g.pending.insert(
            digest(&handle),
            Pending {
                challenge: challenge.to_owned(),
                redirect_uri: redirect_uri.to_owned(),
                client_state: client_state.to_owned(),
                client_ip,
                created_at: now,
                expires_at: now.saturating_add(PENDING_TTL_SECS),
            },
        );
        Ok(BrokerState(handle))
    }

    /// Consumes a pending authorization (single use) and mints a one-time
    /// code bound to its challenge and to `login`.
    pub fn complete(&self, broker_state: &str, login: &str, now: i64) -> Result<Code, AuthError> {
        if !valid_login(login) {
            return Err(AuthError::InvalidLogin);
        }
        let key = digest(broker_state);
        let mut g = self.lock();
        g.gc(now);
        if !g.pending.contains_key(&key) {
            return Err(AuthError::UnknownAuthorization);
        }
        // Per-login quota, decided BEFORE any randomness is minted. The
        // refused handle is consumed (never usable twice, no pending entry
        // left behind); no code is stored.
        let live = g
            .codes
            .values()
            .filter(|c| c.login.eq_ignore_ascii_case(login))
            .count();
        if live >= MAX_LIVE_CODES_PER_LOGIN {
            g.pending.remove(&key);
            return Err(AuthError::TooManyCodes);
        }
        // A failing RNG leaves the pending entry untouched.
        let code = random_secret(self.rng)?;
        // Removed before any other check: a handle is never usable twice.
        let p = g
            .pending
            .remove(&key)
            .ok_or(AuthError::UnknownAuthorization)?;
        if now < p.created_at {
            return Err(AuthError::UnknownAuthorization);
        }
        // Removing the pending entry freed a slot; keep the check anyway.
        if g.len() >= MAX_ENTRIES {
            return Err(AuthError::Capacity);
        }
        g.codes.insert(
            digest(&code),
            Issued {
                challenge: p.challenge,
                login: login.to_owned(),
                created_at: now,
                expires_at: now.saturating_add(CODE_TTL_SECS),
            },
        );
        Ok(Code {
            code,
            redirect_uri: p.redirect_uri,
            client_state: p.client_state,
        })
    }

    /// Redeems a code with the PKCE verifier. The code is removed BEFORE the
    /// verifier is checked (in the same locked step as the lookup), so a
    /// wrong verifier burns it: no retry, no oracle, no replay. Unknown,
    /// expired and mismatched codes all yield [`AuthError::InvalidCode`]
    /// after the same S256 + constant-time comparison work.
    ///
    /// Reusing an already redeemed code fails like any unknown code, but it
    /// does NOT revoke the tokens already issued from it (RFC 6749 §4.1.2
    /// says a server SHOULD). Accepted: the code is bound to a PKCE verifier
    /// only the app knows, and any failed redemption burns the code, so a
    /// replay cannot yield tokens and revocation would only add a way to
    /// log the legitimate user out.
    ///
    /// The code is BURNED here, before any randomness is drawn for the tokens
    /// (issuance happens afterwards, in the caller): an RNG failure at token
    /// issuance therefore forces a new login. It fails closed.
    pub fn redeem(&self, code: &str, verifier: &str, now: i64) -> Result<Identity, AuthError> {
        let key = digest(code);
        let entry = {
            let mut g = self.lock();
            g.gc(now);
            g.codes.remove(&key)
        };
        let (challenge, valid_time) = match &entry {
            Some(c) => (
                c.challenge.as_str(),
                now >= c.created_at && now < c.expires_at,
            ),
            None => (DUMMY_CHALLENGE, false),
        };
        // Same work on every path: S256 of the verifier, constant-time compare.
        let computed = s256(verifier);
        let syntax_ok = is_valid_verifier(verifier);
        let pkce_ok = bool::from(computed.as_bytes().ct_eq(challenge.as_bytes()));
        match entry {
            Some(c) if valid_time && syntax_ok && pkce_ok => Ok(Identity { login: c.login }),
            _ => Err(AuthError::InvalidCode),
        }
    }
}
