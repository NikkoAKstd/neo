//! The archive is encrypted before it leaves: AES-256-GCM in chunks, under a key derived from the
//! secret of `backup.full.key_env` and a salt drawn for each file. The last chunk is marked, so a
//! copy cut in the middle does not open.
//!
//! Layout: `MAGIC`, 16 bytes of salt, then chunks of [`CHUNK`] bytes of clear text, each followed by
//! its 16-byte tag; the last one is shorter (possibly empty).

use std::io::{Read, Write};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::{err, Error, Result};

pub const MAGIC: &[u8; 8] = b"NEOBAK1\n";
const CHUNK: usize = 1024 * 1024;
const TAG: usize = 16;
/// A shorter secret can be guessed.
pub const MIN_SECRET: usize = 32;

/// HKDF-SHA256, one block of output.
fn derive(secret: &str, salt: &[u8]) -> Result<Aes256Gcm> {
    if secret.len() < MIN_SECRET {
        return Err(Error(format!(
            "the backup key is too short: {MIN_SECRET} characters at least (`openssl rand -base64 32`)"
        )));
    }
    let mac = |key: &[u8], data: &[u8]| -> Result<Vec<u8>> {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(err)?;
        m.update(data);
        Ok(m.finalize().into_bytes().to_vec())
    };
    let prk = mac(salt, secret.as_bytes())?;
    let key = mac(&prk, b"neo full backup\x01")?;
    Aes256Gcm::new_from_slice(&key).map_err(err)
}

fn nonce(counter: u64, last: bool) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[..8].copy_from_slice(&counter.to_be_bytes());
    n[11] = u8::from(last);
    n
}

/// Fills `buf` as far as the input goes.
fn fill(from: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match from.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(m) => n += m,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

pub fn encrypt(secret: &str, mut from: impl Read, mut to: impl Write) -> Result<()> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(err)?;
    let cipher = derive(secret, &salt)?;
    to.write_all(MAGIC).map_err(err)?;
    to.write_all(&salt).map_err(err)?;
    let mut buf = vec![0u8; CHUNK];
    for counter in 0u64.. {
        let n = fill(&mut from, &mut buf).map_err(err)?;
        let last = n < CHUNK;
        let sealed = cipher
            .encrypt(
                &Nonce::from(nonce(counter, last)),
                Payload {
                    msg: &buf[..n],
                    aad: MAGIC,
                },
            )
            .map_err(|_| Error("the archive could not be encrypted".into()))?;
        to.write_all(&sealed).map_err(err)?;
        if last {
            break;
        }
    }
    to.flush().map_err(err)
}

pub fn decrypt(secret: &str, mut from: impl Read, mut to: impl Write) -> Result<()> {
    let mut head = [0u8; 24];
    from.read_exact(&mut head)
        .map_err(|_| Error("this is not an encrypted backup of neo".into()))?;
    if &head[..8] != MAGIC {
        return Err(Error("this is not an encrypted backup of neo".into()));
    }
    let cipher = derive(secret, &head[8..])?;
    let mut buf = vec![0u8; CHUNK + TAG];
    for counter in 0u64.. {
        let n = fill(&mut from, &mut buf).map_err(err)?;
        let last = n < CHUNK + TAG;
        let clear = cipher
            .decrypt(
                &Nonce::from(nonce(counter, last)),
                Payload {
                    msg: &buf[..n],
                    aad: MAGIC,
                },
            )
            .map_err(|_| {
                Error("the copy does not open: wrong key, or a copy cut or altered".into())
            })?;
        to.write_all(&clear).map_err(err)?;
        if last {
            break;
        }
    }
    to.flush().map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn a_copy_opens_with_its_key_only_and_not_when_cut() {
        for len in [0, 10, CHUNK, CHUNK + 1, 2 * CHUNK + 5] {
            let clear: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let mut sealed = Vec::new();
            encrypt(KEY, clear.as_slice(), &mut sealed).unwrap();
            let mut back = Vec::new();
            decrypt(KEY, sealed.as_slice(), &mut back).unwrap();
            assert_eq!(back, clear, "{len}");
            let other = KEY.replace('0', "9");
            assert!(decrypt(&other, sealed.as_slice(), std::io::sink()).is_err());
            let cut = &sealed[..sealed.len() - 1];
            assert!(decrypt(KEY, cut, std::io::sink()).is_err(), "{len}");
            if len > CHUNK {
                let at_a_chunk = &sealed[..24 + CHUNK + TAG];
                assert!(decrypt(KEY, at_a_chunk, std::io::sink()).is_err());
            }
        }
        assert!(encrypt("short", &[][..], std::io::sink()).is_err());
    }
}
