//! A Microsoft that signs with a key of the tests: what Teams sends to neo, and the key it is checked with.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use ring::signature::{KeyPair, RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};

/// Made for the tests, by `openssl genpkey`: opens nothing.
pub fn signing_key() -> RsaKeyPair {
    let pem = include_str!("../fixtures/teams_test_key.pem");
    let b: String = pem.lines().filter(|l| !l.starts_with("--")).collect();
    RsaKeyPair::from_pkcs8(&STANDARD.decode(b).unwrap()).unwrap()
}

/// The public half, as Microsoft publishes its own.
pub fn public_key(id: &str, endorsed: &str) -> Value {
    let key = signing_key();
    let c = ring::rsa::PublicKeyComponents::<Vec<u8>>::from(key.public_key());
    json!({
        "kty": "RSA", "kid": id, "endorsements": [endorsed],
        "n": URL_SAFE_NO_PAD.encode(c.n), "e": URL_SAFE_NO_PAD.encode(c.e),
    })
}

pub fn token(head: Value, claims: Value) -> String {
    let part = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let signed = format!("{}.{}", part(head), part(claims));
    let key = signing_key();
    let mut sig = vec![0; key.public().modulus_len()];
    let random = ring::rand::SystemRandom::new();
    key.sign(&RSA_PKCS1_SHA256, &random, signed.as_bytes(), &mut sig)
        .unwrap();
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig))
}
