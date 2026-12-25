//! Access/refresh tokens (SHA-256 digests in SQLite) and WebSocket tickets
//! (memory only).
//!
//! A token is valid for `issued_at <= now < expires_at`; `now < issued_at`
//! is reported as clock skew. Refresh tokens rotate on every use; presenting
//! an already-rotated refresh token revokes its whole family (all access and
//! refresh tokens descending from the same login).

use super::codes::valid_login;
use super::identity::login_allowed;
use super::{
    digest, hex, is_secret_shaped, os_random, random_secret, AuthError, Identity, Redacted, RngFn,
    ACCESS_TOKEN_TTL_SECS, MAX_ENTRIES, REFRESH_TOKEN_TTL_SECS, TICKET_TTL_SECS,
};
use neo_store::{NewToken, RotatedTokens, Rotation, Store, TokenKind};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use subtle::ConstantTimeEq;

/// The token response: `access_token`, `refresh_token`, `expires_at` (access
/// token expiry, unix seconds), `user_id` (= `login`).
#[derive(Clone, PartialEq, Eq)]
pub struct TokenPair {
    pub access: String,
    pub refresh: String,
    pub expires_at: i64,
    pub login: String,
}

impl std::fmt::Debug for TokenPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenPair")
            .field("access", &Redacted(()))
            .field("refresh", &Redacted(()))
            .field("expires_at", &self.expires_at)
            .field("login", &self.login)
            .finish()
    }
}

/// A single-use WebSocket ticket (256-bit secret).
#[derive(Clone)]
pub struct Ticket(String);

impl Ticket {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// `ttl_seconds` of the ws-ticket response.
    pub fn ttl_seconds(&self) -> i64 {
        TICKET_TTL_SECS
    }
}

impl std::fmt::Debug for Ticket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ticket(<redacted>)")
    }
}

struct TicketEntry {
    login: String,
    /// The profile a `webapp/socket-ticket` ticket was minted for.
    profile: Option<String>,
    created_at: i64,
    expires_at: i64,
}

/// Issues and checks tokens; holds the in-memory ticket table, so a new
/// instance (a restart) never accepts a ticket minted by a previous one.
pub struct TokenService {
    store: Store,
    tickets: Mutex<HashMap<[u8; 32], TicketEntry>>,
    /// Digest of the token of [`crate::local_api`], when this process opened it.
    local: std::sync::OnceLock<[u8; 32]>,
    rng: RngFn,
}

/// The login of [`crate::local_api`]. No sign-in can carry it: a login has no space.
pub(crate) const LOCAL_LOGIN: &str = "this process";

impl std::fmt::Debug for TokenService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenService")
            .field("tickets", &self.lock_tickets().len())
            .finish_non_exhaustive()
    }
}

fn family_id(rng: RngFn) -> Result<String, AuthError> {
    let mut buf = [0u8; 16];
    rng(&mut buf)?;
    let mut wide = [0u8; 32];
    wide[..16].copy_from_slice(&buf);
    Ok(hex(&wide)[..32].to_owned())
}

fn storage<E>(_: E) -> AuthError {
    AuthError::Storage
}

impl TokenService {
    pub fn new(store: Store) -> Self {
        TokenService {
            store,
            tickets: Mutex::new(HashMap::new()),
            local: std::sync::OnceLock::new(),
            rng: os_random,
        }
    }

    /// Replaces the random source. A TEST SEAM: it cannot be `cfg(test)`
    /// because the integration tests (a separate crate) use it; production
    /// keeps `getrandom`.
    #[doc(hidden)]
    pub fn with_rng(mut self, rng: RngFn) -> Self {
        self.rng = rng;
        self
    }

    fn lock_tickets(&self) -> MutexGuard<'_, HashMap<[u8; 32], TicketEntry>> {
        self.tickets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A token for this process alone: never stored, valid until it ends. Once per process.
    pub(crate) fn open_local(&self) -> Result<String, AuthError> {
        let token = random_secret(self.rng)?;
        self.local
            .set(digest(&token))
            .map_err(|_| AuthError::Capacity)?;
        Ok(token)
    }

    /// Whether `token` is the one of [`Self::open_local`]. Digests are compared, as for the stored tokens.
    pub(crate) fn is_local(&self, token: &str) -> bool {
        self.local.get().is_some_and(|d| *d == digest(token))
    }

    /// Issues a new token family for `login`.
    pub async fn issue(&self, login: &str, now: i64) -> Result<TokenPair, AuthError> {
        if !valid_login(login) {
            return Err(AuthError::InvalidLogin);
        }
        // All randomness first: a failure leaves nothing behind.
        let access = random_secret(self.rng)?;
        let refresh = random_secret(self.rng)?;
        let family = family_id(self.rng)?;
        let expires_at = now.saturating_add(ACCESS_TOKEN_TTL_SECS);
        let row = |secret: &str, kind, expires_at| NewToken {
            hash: hex(&digest(secret)),
            kind,
            family_id: family.clone(),
            login: login.to_owned(),
            issued_at: now,
            expires_at,
        };
        self.store
            .insert_auth_tokens(vec![
                row(&access, TokenKind::Access, expires_at),
                row(
                    &refresh,
                    TokenKind::Refresh,
                    now.saturating_add(REFRESH_TOKEN_TTL_SECS),
                ),
            ])
            .await
            .map_err(storage)?;
        Ok(TokenPair {
            access,
            refresh,
            expires_at,
            login: login.to_owned(),
        })
    }

    /// Like [`TokenService::refresh`], but first checks the login of the
    /// presented token against the allowlist. A live (neither rotated nor
    /// revoked) refresh token whose login is no longer allowed has its whole
    /// family revoked WITHOUT being rotated, so no valid successor ever
    /// exists; the answer is [`AuthError::LoginNotAllowed`]. Rotated or
    /// revoked tokens fall through unchanged to the strict reuse detection.
    pub async fn refresh_checked(
        &self,
        refresh_token: &str,
        now: i64,
        allowed: &[String],
    ) -> Result<TokenPair, AuthError> {
        if is_secret_shaped(refresh_token) {
            let row = self
                .store
                .get_auth_token(&hex(&digest(refresh_token)))
                .await
                .map_err(storage)?;
            if let Some(r) = row {
                if r.kind == TokenKind::Refresh
                    && !r.revoked
                    && !r.rotated
                    && !login_allowed(allowed, &r.login)
                {
                    self.store
                        .revoke_token_family(&r.family_id)
                        .await
                        .map_err(storage)?;
                    return Err(AuthError::LoginNotAllowed);
                }
            }
        }
        self.refresh(refresh_token, now).await
    }

    /// Rotates a refresh token (atomically, in the store). Reuse of an
    /// already-rotated token revokes the family and fails.
    pub async fn refresh(&self, refresh_token: &str, now: i64) -> Result<TokenPair, AuthError> {
        if !is_secret_shaped(refresh_token) {
            return Err(AuthError::InvalidToken);
        }
        // Before touching the store: a failure must not rotate the token.
        let access = random_secret(self.rng)?;
        let refresh = random_secret(self.rng)?;
        let expires_at = now.saturating_add(ACCESS_TOKEN_TTL_SECS);
        let outcome = self
            .store
            .rotate_refresh_token(
                &hex(&digest(refresh_token)),
                now,
                RotatedTokens {
                    access_hash: hex(&digest(&access)),
                    access_expires_at: expires_at,
                    refresh_hash: hex(&digest(&refresh)),
                    refresh_expires_at: now.saturating_add(REFRESH_TOKEN_TTL_SECS),
                },
            )
            .await
            .map_err(storage)?;
        match outcome {
            Rotation::Rotated { login, .. } => Ok(TokenPair {
                access,
                refresh,
                expires_at,
                login,
            }),
            Rotation::NotFound => Err(AuthError::InvalidToken),
            Rotation::Revoked => Err(AuthError::TokenRevoked),
            Rotation::Reused { .. } => Err(AuthError::RefreshTokenReused),
            Rotation::NotYetValid => Err(AuthError::ClockSkew),
            Rotation::Expired => Err(AuthError::TokenExpired),
        }
    }

    /// Checks an access token (Bearer).
    pub async fn verify_access(&self, token: &str, now: i64) -> Result<Identity, AuthError> {
        if !is_secret_shaped(token) {
            return Err(AuthError::InvalidToken);
        }
        let hash = hex(&digest(token));
        let row = self
            .store
            .get_auth_token(&hash)
            .await
            .map_err(storage)?
            .ok_or(AuthError::InvalidToken)?;
        // Defense in depth: the lookup was by digest; confirm in constant time.
        if !bool::from(row.hash.as_bytes().ct_eq(hash.as_bytes())) || row.kind != TokenKind::Access
        {
            return Err(AuthError::InvalidToken);
        }
        if row.revoked {
            return Err(AuthError::TokenRevoked);
        }
        if now < row.issued_at {
            return Err(AuthError::ClockSkew);
        }
        if now >= row.expires_at {
            return Err(AuthError::TokenExpired);
        }
        Ok(Identity { login: row.login })
    }

    /// Deletes expired token rows (housekeeping).
    pub async fn purge_expired(&self, now: i64) -> Result<usize, AuthError> {
        self.store.purge_expired_tokens(now).await.map_err(storage)
    }

    /// Mints a single-use ticket valid [`TICKET_TTL_SECS`] seconds. Fails
    /// closed with [`AuthError::Capacity`] when [`MAX_ENTRIES`] are live.
    pub fn mint_ticket(&self, identity: &Identity, now: i64) -> Result<Ticket, AuthError> {
        self.mint_ticket_for(identity, None, now)
    }

    /// Like [`TokenService::mint_ticket`], naming the profile the socket answers for when a request
    /// names none.
    pub fn mint_ticket_for(
        &self,
        identity: &Identity,
        profile: Option<&str>,
        now: i64,
    ) -> Result<Ticket, AuthError> {
        let ticket = random_secret(self.rng)?;
        let mut t = self.lock_tickets();
        t.retain(|_, e| now < e.expires_at);
        if t.len() >= MAX_ENTRIES {
            return Err(AuthError::Capacity);
        }
        t.insert(
            digest(&ticket),
            TicketEntry {
                login: identity.login.clone(),
                profile: profile.map(str::to_owned),
                created_at: now,
                expires_at: now.saturating_add(TICKET_TTL_SECS),
            },
        );
        Ok(Ticket(ticket))
    }

    /// Consumes a ticket: lookup and removal are one step under one lock.
    pub fn consume_ticket(&self, ticket: &str, now: i64) -> Result<Identity, AuthError> {
        self.consume_ticket_with_profile(ticket, now)
            .map(|(i, _)| i)
    }

    /// Like [`TokenService::consume_ticket`], also giving the profile the ticket names.
    pub fn consume_ticket_with_profile(
        &self,
        ticket: &str,
        now: i64,
    ) -> Result<(Identity, Option<String>), AuthError> {
        let key = digest(ticket);
        let entry = {
            let mut t = self.lock_tickets();
            t.retain(|_, e| now < e.expires_at);
            t.remove(&key)
        };
        match entry {
            Some(e) if now >= e.created_at && now < e.expires_at => {
                Ok((Identity { login: e.login }, e.profile))
            }
            _ => Err(AuthError::InvalidTicket),
        }
    }
}
