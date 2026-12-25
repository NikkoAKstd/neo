//! Who may call an inbound webhook address (`/api/hooks/…`): the secret of an address and its proof. The links
//! to a conversation (`rest::shares`) use the same, with a kind of their own.
//!
//! No secret is stored: each one is derived (HMAC-SHA256) from `hooks.key`, 32 random bytes of the data
//! directory (0600, created with the first address), from the kind and id of the address and from its
//! generation. Renewing a secret is a new generation; losing the key file invalidates every address.
//!
//! A call proves it knows the secret in one of two ways, both compared in constant time:
//! - a signature of the raw body, HMAC-SHA256 in hexadecimal (what GitHub, Gitea, Grafana, Linear, Sentry
//!   and another neo send);
//! - the secret itself in a header (`Authorization: Bearer`, `X-Neo-Token`, `X-Gitlab-Token`), for the
//!   senders that cannot sign. Never in the address: it would end up in logs.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::http::{header, HeaderMap};
use subtle::ConstantTimeEq;

use crate::webhooks::hmac_sha256_hex;

/// Name of the key file in the data directory.
pub const KEY_FILE: &str = "hooks.key";
const KEY_HEX: usize = 64;
/// What every secret starts with, so that a scanner (and a person) recognises it.
pub const SECRET_PREFIX: &str = "nhk_";

/// Headers that carry an HMAC-SHA256 of the body, with or without `sha256=` in front.
const SIGNATURES: &[&str] = &[
    "x-neo-signature-256",
    "x-hub-signature-256",
    "x-grafana-alerting-signature",
    "linear-signature",
    "sentry-hook-signature",
];
/// Headers that carry the secret itself.
const TOKENS: &[&str] = &["x-neo-token", "x-gitlab-token"];

static LOCK: Mutex<()> = Mutex::new(());

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `n` random bytes in hexadecimal.
pub fn random_hex(n: usize) -> std::io::Result<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|_| std::io::Error::other("no random source"))?;
    Ok(hex(&b))
}

fn path(home: &Path) -> PathBuf {
    home.join(KEY_FILE)
}

/// The key of this installation; `None` when no address was ever opened here.
fn load(home: &Path) -> std::io::Result<Option<String>> {
    let text = match fs::read_to_string(path(home)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let key = text.trim();
    if key.len() != KEY_HEX || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(std::io::Error::other("hooks.key is malformed"));
    }
    Ok(Some(key.to_owned()))
}

/// The key, created when it is missing. A malformed file is refused, never overwritten: that would
/// silently invalidate every address.
fn load_or_create(home: &Path) -> std::io::Result<String> {
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(k) = load(home)? {
        return Ok(k);
    }
    let key = random_hex(KEY_HEX / 2)?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let tmp = home.join(format!("{KEY_FILE}.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut f = opts.open(&tmp)?;
    f.write_all(key.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, path(home))?;
    Ok(key)
}

fn derive(key: &str, kind: &str, id: &str, generation: u32) -> String {
    let msg = format!("{kind}:{id}:{generation}");
    format!(
        "{SECRET_PREFIX}{}",
        hmac_sha256_hex(key.as_bytes(), msg.as_bytes())
    )
}

/// The secret of an address, to show to the person who opens or renews it.
pub fn secret_for(home: &Path, kind: &str, id: &str, generation: u32) -> std::io::Result<String> {
    Ok(derive(&load_or_create(home)?, kind, id, generation))
}

fn same(a: &str, b: &str) -> bool {
    bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// Whether this call proves it knows the secret of the address. An unreadable key refuses everything.
pub fn proves(
    home: &Path,
    kind: &str,
    id: &str,
    generation: u32,
    headers: &HeaderMap,
    body: &[u8],
) -> bool {
    let Ok(Some(key)) = load(home) else {
        return false;
    };
    let secret = derive(&key, kind, id, generation);
    let value = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    // A signature that is present decides alone: a wrong one is never saved by another header.
    if let Some(sig) = SIGNATURES.iter().find_map(|h| value(h)) {
        let sig = sig.trim();
        let sig = sig.strip_prefix("sha256=").unwrap_or(sig);
        let want = hmac_sha256_hex(secret.as_bytes(), body);
        return same(&sig.to_ascii_lowercase(), &want);
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    TOKENS
        .iter()
        .find_map(|h| value(h))
        .or(bearer)
        .is_some_and(|t| same(t.trim(), &secret))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(list: &[(&'static str, String)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in list {
            h.insert(*k, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn a_secret_is_stable_and_changes_with_the_address_and_the_generation() {
        let d = tempfile::tempdir().unwrap();
        let a = secret_for(d.path(), "job", "x", 1).unwrap();
        assert_eq!(a, secret_for(d.path(), "job", "x", 1).unwrap());
        assert!(a.starts_with(SECRET_PREFIX) && a.len() == 68);
        for other in [("job", "x", 2), ("job", "y", 1), ("github", "x", 1)] {
            assert_ne!(a, secret_for(d.path(), other.0, other.1, other.2).unwrap());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path(d.path())).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_signature_or_the_secret_proves_and_nothing_else_does() {
        let d = tempfile::tempdir().unwrap();
        let s = secret_for(d.path(), "job", "x", 1).unwrap();
        let ok = |h: &HeaderMap, b: &[u8]| proves(d.path(), "job", "x", 1, h, b);
        let sig = hmac_sha256_hex(s.as_bytes(), b"{}");
        assert!(ok(
            &headers(&[("x-hub-signature-256", format!("sha256={sig}"))]),
            b"{}"
        ));
        assert!(ok(&headers(&[("linear-signature", sig.clone())]), b"{}"));
        assert!(ok(
            &headers(&[("authorization", format!("Bearer {s}"))]),
            b"any"
        ));
        assert!(ok(&headers(&[("x-gitlab-token", s.clone())]), b"any"));
        // Another body, no proof, a wrong one, the secret of the previous generation.
        assert!(!ok(
            &headers(&[("x-hub-signature-256", format!("sha256={sig}"))]),
            b"{ }"
        ));
        assert!(!ok(&HeaderMap::new(), b"{}"));
        assert!(!ok(
            &headers(&[("authorization", "Bearer nhk_".into())]),
            b"{}"
        ));
        assert!(!proves(
            d.path(),
            "job",
            "x",
            2,
            &headers(&[("x-neo-token", s.clone())]),
            b""
        ));
        // A wrong signature is not saved by a right token.
        assert!(!ok(
            &headers(&[("x-neo-signature-256", "00".into()), ("x-neo-token", s)]),
            b"{}"
        ));
    }

    #[test]
    fn without_a_key_or_with_a_malformed_one_every_call_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let h = headers(&[("x-neo-token", derive("", "job", "x", 1))]);
        assert!(!proves(d.path(), "job", "x", 1, &h, b""));
        assert!(!path(d.path()).exists(), "a call creates nothing");
        fs::write(path(d.path()), "short").unwrap();
        assert!(!proves(d.path(), "job", "x", 1, &h, b""));
        assert!(secret_for(d.path(), "job", "x", 1).is_err());
        assert_eq!(fs::read_to_string(path(d.path())).unwrap(), "short");
    }
}
