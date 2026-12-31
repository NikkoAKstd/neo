//! The part of WebAuthn (level 2) a sign-in page needs: read what the browser returns after
//! `navigator.credentials.create` and `.get`, and check it (§7.1, §7.2).
//!
//! Attestation is asked as `none` and never read: any authenticator is welcome, and what matters is that the
//! same key signs later. User verification (fingerprint, face, PIN) is always required.

use ring::{digest, signature};
use serde::Deserialize;
use std::collections::BTreeMap;

/// COSE algorithms, in the order they are offered: ES256, EdDSA, RS256 (Windows Hello).
pub const ALGORITHMS: [i64; 3] = [-7, -8, -257];

const UP: u8 = 0x01;
const UV: u8 = 0x04;
const AT: u8 = 0x40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused(pub &'static str);

/// Who the browser must say it talks to.
#[derive(Debug, Clone)]
pub struct Site {
    /// `https://neo.example.com`, without a trailing slash.
    pub origin: String,
    /// `neo.example.com`: what the passkeys are tied to.
    pub rp_id: String,
}

pub struct NewKey {
    pub id: Vec<u8>,
    /// The COSE key, as the authenticator wrote it.
    pub cose: Vec<u8>,
    pub count: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(default)]
    cross_origin: bool,
}

fn client_data(json: &[u8], kind: &str, challenge: &str, site: &Site) -> Result<(), Refused> {
    let c: ClientData = serde_json::from_slice(json).map_err(|_| Refused("client data"))?;
    if c.kind != kind {
        return Err(Refused("ceremony"));
    }
    if c.challenge != challenge {
        return Err(Refused("challenge"));
    }
    if c.origin != site.origin || c.cross_origin {
        return Err(Refused("origin"));
    }
    Ok(())
}

/// The fixed part of the authenticator data: flags and counter, once the site and the person are checked.
fn authenticator(data: &[u8], site: &Site) -> Result<(u8, u32), Refused> {
    if data.len() < 37 {
        return Err(Refused("authenticator data"));
    }
    if data[..32] != *digest::digest(&digest::SHA256, site.rp_id.as_bytes()).as_ref() {
        return Err(Refused("site"));
    }
    let flags = data[32];
    if flags & UP == 0 || flags & UV == 0 {
        return Err(Refused("user verification"));
    }
    let count = u32::from_be_bytes([data[33], data[34], data[35], data[36]]);
    Ok((flags, count))
}

/// The answer to `navigator.credentials.create`.
pub fn registered(
    client: &[u8],
    attestation: &[u8],
    challenge: &str,
    site: &Site,
) -> Result<NewKey, Refused> {
    client_data(client, "webauthn.create", challenge, site)?;
    let bad = Refused("attestation");
    let (object, _) = cbor(attestation, 0).ok_or(bad)?;
    let Cbor::Map(object) = object else {
        return Err(bad);
    };
    let Some(Cbor::Bytes(data)) = object.get(&Key::Text("authData".into())) else {
        return Err(bad);
    };
    let (flags, count) = authenticator(data, site)?;
    if flags & AT == 0 || data.len() < 55 {
        return Err(bad);
    }
    let len = usize::from(u16::from_be_bytes([data[53], data[54]]));
    let id = data.get(55..55 + len).ok_or(bad)?;
    if id.is_empty() || len > 1023 {
        return Err(bad);
    }
    let rest = &data[55 + len..];
    let (_, used) = cbor(rest, 0).ok_or(bad)?;
    let cose = rest[..used].to_vec();
    PublicKey::read(&cose)?;
    Ok(NewKey {
        id: id.to_vec(),
        cose,
        count,
    })
}

/// The answer to `navigator.credentials.get`, for the key it names. Gives the new counter.
pub fn signed_in(
    client: &[u8],
    data: &[u8],
    sig: &[u8],
    challenge: &str,
    site: &Site,
    cose: &[u8],
    count: u32,
) -> Result<u32, Refused> {
    client_data(client, "webauthn.get", challenge, site)?;
    let (_, new) = authenticator(data, site)?;
    let mut signed = data.to_vec();
    signed.extend_from_slice(digest::digest(&digest::SHA256, client).as_ref());
    PublicKey::read(cose)?.verify(&signed, sig)?;
    // A counter that does not move forward: the key was copied. Synced passkeys always say 0.
    if (new != 0 || count != 0) && new <= count {
        return Err(Refused("counter"));
    }
    Ok(new)
}

enum PublicKey {
    P256(Vec<u8>),
    Ed25519(Vec<u8>),
    Rsa { n: Vec<u8>, e: Vec<u8> },
}

impl PublicKey {
    /// RFC 9053: 1 = type, 3 = algorithm, -1 = curve (or n), -2 = x (or e), -3 = y.
    fn read(cose: &[u8]) -> Result<PublicKey, Refused> {
        let bad = Refused("key");
        let (Cbor::Map(m), used) = cbor(cose, 0).ok_or(bad)? else {
            return Err(bad);
        };
        if used != cose.len() {
            return Err(bad);
        }
        let int = |k: i64| match m.get(&Key::Int(k)) {
            Some(Cbor::Int(v)) => Some(*v),
            _ => None,
        };
        let bytes = |k: i64| match m.get(&Key::Int(k)) {
            Some(Cbor::Bytes(v)) => Ok(v.clone()),
            _ => Err(bad),
        };
        match (int(1), int(3)) {
            (Some(2), Some(-7)) if int(-1) == Some(1) => {
                let (x, y) = (bytes(-2)?, bytes(-3)?);
                if x.len() != 32 || y.len() != 32 {
                    return Err(bad);
                }
                Ok(PublicKey::P256([&[4u8][..], &x, &y].concat()))
            }
            (Some(1), Some(-8)) if int(-1) == Some(6) => {
                let x = bytes(-2)?;
                if x.len() != 32 {
                    return Err(bad);
                }
                Ok(PublicKey::Ed25519(x))
            }
            (Some(3), Some(-257)) => Ok(PublicKey::Rsa {
                n: bytes(-1)?,
                e: bytes(-2)?,
            }),
            _ => Err(bad),
        }
    }

    fn verify(&self, message: &[u8], sig: &[u8]) -> Result<(), Refused> {
        match self {
            PublicKey::P256(k) => {
                signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, k)
                    .verify(message, sig)
            }
            PublicKey::Ed25519(k) => {
                signature::UnparsedPublicKey::new(&signature::ED25519, k).verify(message, sig)
            }
            PublicKey::Rsa { n, e } => signature::RsaPublicKeyComponents { n, e }.verify(
                &signature::RSA_PKCS1_2048_8192_SHA256,
                message,
                sig,
            ),
        }
        .map_err(|_| Refused("signature"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Int(i64),
    Text(String),
}

enum Cbor {
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    Map(BTreeMap<Key, Cbor>),
    /// Read to know where it ends, never looked at.
    Other,
}

/// One CBOR item and its length. Only what CTAP2 allows (RFC 8949 with definite lengths): anything else is `None`.
fn cbor(b: &[u8], depth: u8) -> Option<(Cbor, usize)> {
    if depth > 6 {
        return None;
    }
    let first = *b.first()?;
    let (n, mut at): (u64, usize) = match first & 0x1f {
        n @ 0..=23 => (u64::from(n), 1),
        24 => (u64::from(*b.get(1)?), 2),
        25 => (
            u64::from(u16::from_be_bytes(b.get(1..3)?.try_into().ok()?)),
            3,
        ),
        26 => (
            u64::from(u32::from_be_bytes(b.get(1..5)?.try_into().ok()?)),
            5,
        ),
        27 => (u64::from_be_bytes(b.get(1..9)?.try_into().ok()?), 9),
        _ => return None,
    };
    let item = match first >> 5 {
        0 => Cbor::Int(i64::try_from(n).ok()?),
        1 => Cbor::Int(-1 - i64::try_from(n).ok()?),
        kind @ (2 | 3) => {
            let end = at.checked_add(usize::try_from(n).ok()?)?;
            let v = b.get(at..end)?.to_vec();
            at = end;
            if kind == 2 {
                Cbor::Bytes(v)
            } else {
                Cbor::Text(String::from_utf8(v).ok()?)
            }
        }
        4 => {
            for _ in 0..n {
                at += cbor(b.get(at..)?, depth + 1)?.1;
            }
            Cbor::Other
        }
        5 => {
            let mut m = BTreeMap::new();
            for _ in 0..n {
                let (k, used) = cbor(b.get(at..)?, depth + 1)?;
                at += used;
                let (v, used) = cbor(b.get(at..)?, depth + 1)?;
                at += used;
                let k = match k {
                    Cbor::Int(i) => Key::Int(i),
                    Cbor::Text(t) => Key::Text(t),
                    _ => return None,
                };
                // The same name twice: two readers could see two different things.
                if m.insert(k, v).is_some() {
                    return None;
                }
            }
            Cbor::Map(m)
        }
        7 => Cbor::Other,
        _ => return None,
    };
    Some((item, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cbor_refuses_what_it_cannot_bound() {
        // A map that says 2^63 entries, a string longer than the data, an indefinite length, nested arrays.
        for bad in [
            &[0xbb, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff][..],
            &[0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            &[0x42, 1],
            &[0x5f, 0xff],
            &[0x81; 40],
            &[0xa2, 1, 1, 1, 2],
            &[],
        ] {
            assert!(cbor(bad, 0).is_none(), "{bad:02x?}");
        }
        let (Cbor::Map(m), 8) = cbor(&[0xa2, 1, 2, 0x61, b'a', 0x42, 9, 9, 7], 0).unwrap() else {
            panic!("a map of 8 bytes");
        };
        assert!(matches!(m.get(&Key::Int(1)), Some(Cbor::Int(2))));
        assert!(matches!(m.get(&Key::Text("a".into())), Some(Cbor::Bytes(b)) if b == &[9, 9]));
    }
}
