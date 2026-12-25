//! Authentication token rows (`auth_tokens`).
//!
//! Only SHA-256 digests (64 lowercase hex chars) of tokens are stored; every
//! lookup is by digest. The raw token never reaches this module. Time is
//! passed in (`now`, unix seconds); a token is valid for
//! `issued_at <= now < expires_at`.

use crate::sql::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use crate::{Result, Store, StoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Access,
    Refresh,
}

impl TokenKind {
    fn as_str(self) -> &'static str {
        match self {
            TokenKind::Access => "access",
            TokenKind::Refresh => "refresh",
        }
    }

    fn parse(s: &str) -> Option<TokenKind> {
        match s {
            "access" => Some(TokenKind::Access),
            "refresh" => Some(TokenKind::Refresh),
            _ => None,
        }
    }
}

/// A token row to insert. `hash` is the SHA-256 hex of the token.
#[derive(Debug, Clone)]
pub struct NewToken {
    pub hash: String,
    pub kind: TokenKind,
    pub family_id: String,
    pub login: String,
    pub issued_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRecord {
    pub hash: String,
    pub kind: TokenKind,
    pub family_id: String,
    pub login: String,
    pub issued_at: i64,
    pub expires_at: i64,
    /// The refresh token was exchanged already (presenting it again is reuse).
    pub rotated: bool,
    /// The whole family was revoked.
    pub revoked: bool,
}

/// The pair replacing a rotated refresh token (digests and expiries; issued
/// at the rotation's `now`, same family and login as the old token).
#[derive(Debug, Clone)]
pub struct RotatedTokens {
    pub access_hash: String,
    pub access_expires_at: i64,
    pub refresh_hash: String,
    pub refresh_expires_at: i64,
}

/// Outcome of [`Store::rotate_refresh_token`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rotation {
    /// Old token marked rotated, new pair inserted.
    Rotated { login: String, family_id: String },
    /// No refresh token with that digest.
    NotFound,
    /// The family was revoked earlier.
    Revoked,
    /// The token had already been rotated: the whole family has just been
    /// revoked (in the same transaction) and nothing was inserted.
    Reused { family_id: String },
    /// `now < issued_at`.
    NotYetValid,
    /// `now >= expires_at`.
    Expired,
}

const COLS: &str = "hash, kind, family_id, login, issued_at, expires_at, rotated, revoked";

fn check_hash(h: &str) -> Result<()> {
    if h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(StoreError::InvalidContent(
            "token hash must be 64 lowercase hex characters".into(),
        ))
    }
}

fn check_new(t: &NewToken) -> Result<()> {
    check_hash(&t.hash)?;
    if t.login.is_empty() || t.family_id.is_empty() {
        return Err(StoreError::InvalidContent(
            "token login and family must not be empty".into(),
        ));
    }
    Ok(())
}

fn record_from_row(r: &Row<'_>) -> crate::sql::Result<TokenRecord> {
    let kind: String = r.get("kind")?;
    let kind = TokenKind::parse(&kind).ok_or_else(|| {
        crate::sql::Error::FromSqlConversionFailure(
            1,
            crate::sql::types::Type::Text,
            "unknown token kind".into(),
        )
    })?;
    Ok(TokenRecord {
        hash: r.get("hash")?,
        kind,
        family_id: r.get("family_id")?,
        login: r.get("login")?,
        issued_at: r.get("issued_at")?,
        expires_at: r.get("expires_at")?,
        rotated: r.get("rotated")?,
        revoked: r.get("revoked")?,
    })
}

fn insert(tx: &Transaction<'_>, t: &NewToken) -> Result<()> {
    tx.execute(
        "INSERT INTO auth_tokens (hash, kind, family_id, login, issued_at, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            t.hash,
            t.kind.as_str(),
            t.family_id,
            t.login,
            t.issued_at,
            t.expires_at
        ],
    )?;
    Ok(())
}

fn get(conn: &Connection, hash: &str) -> Result<Option<TokenRecord>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM auth_tokens WHERE hash = ?1"),
            [hash],
            record_from_row,
        )
        .optional()?)
}

fn revoke_family(tx: &Transaction<'_>, family_id: &str) -> Result<usize> {
    Ok(tx.execute(
        "UPDATE auth_tokens SET revoked = 1 WHERE family_id = ?1",
        [family_id],
    )?)
}

impl Store {
    /// Inserts token rows, all or nothing.
    pub async fn insert_auth_tokens(&self, tokens: Vec<NewToken>) -> Result<()> {
        for t in &tokens {
            check_new(t)?;
        }
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for t in &tokens {
                insert(&tx, t)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Looks a token up by its digest.
    pub async fn get_auth_token(&self, hash: &str) -> Result<Option<TokenRecord>> {
        check_hash(hash)?;
        let hash = hash.to_owned();
        self.read(move |conn| get(conn, &hash)).await
    }

    /// Exchanges a refresh token, in ONE transaction under the write lock:
    /// checks it, marks it rotated and inserts its replacement pair. If it
    /// was already rotated, revokes its whole family instead.
    pub async fn rotate_refresh_token(
        &self,
        old_hash: &str,
        now: i64,
        new: RotatedTokens,
    ) -> Result<Rotation> {
        check_hash(old_hash)?;
        check_hash(&new.access_hash)?;
        check_hash(&new.refresh_hash)?;
        let old_hash = old_hash.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let old = match get(&tx, &old_hash)? {
                Some(r) if r.kind == TokenKind::Refresh => r,
                _ => return Ok(Rotation::NotFound),
            };
            let outcome = if old.revoked {
                Rotation::Revoked
            } else if old.rotated {
                revoke_family(&tx, &old.family_id)?;
                Rotation::Reused {
                    family_id: old.family_id,
                }
            } else if now < old.issued_at {
                Rotation::NotYetValid
            } else if now >= old.expires_at {
                Rotation::Expired
            } else {
                let marked = tx.execute(
                    "UPDATE auth_tokens SET rotated = 1 \
                     WHERE hash = ?1 AND rotated = 0 AND revoked = 0",
                    [&old_hash],
                )?;
                if marked != 1 {
                    // Unreachable under the write lock; fail closed regardless.
                    return Err(StoreError::Corrupt(
                        "refresh token changed mid-rotation".into(),
                    ));
                }
                for (hash, kind, expires_at) in [
                    (new.access_hash, TokenKind::Access, new.access_expires_at),
                    (new.refresh_hash, TokenKind::Refresh, new.refresh_expires_at),
                ] {
                    insert(
                        &tx,
                        &NewToken {
                            hash,
                            kind,
                            family_id: old.family_id.clone(),
                            login: old.login.clone(),
                            issued_at: now,
                            expires_at,
                        },
                    )?;
                }
                Rotation::Rotated {
                    login: old.login,
                    family_id: old.family_id,
                }
            };
            tx.commit()?;
            Ok(outcome)
        })
        .await
    }

    /// Revokes every token of a family; returns the number of rows touched.
    pub async fn revoke_token_family(&self, family_id: &str) -> Result<usize> {
        let family_id = family_id.to_owned();
        self.write(move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let n = revoke_family(&tx, &family_id)?;
            tx.commit()?;
            Ok(n)
        })
        .await
    }

    /// Deletes rows with `expires_at <= now`; returns the number deleted. The links to a conversation that are
    /// over go too, with the copy they hold.
    pub async fn purge_expired_tokens(&self, now: i64) -> Result<usize> {
        self.write(move |conn| {
            conn.execute("DELETE FROM session_shares WHERE expires_at <= ?1", [now])?;
            Ok(conn.execute("DELETE FROM auth_tokens WHERE expires_at <= ?1", [now])?)
        })
        .await
    }
}
