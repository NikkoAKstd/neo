//! Aperçus scellés et identifiants à clé. Rien ici ne rend jamais de texte clair à un appelant qui
//! pourrait le transmettre au relais : `seal` rend `None` au moindre échec, et l'événement part alors
//! sans contenu (la bannière du téléphone est générique).
//!
//! Format de `sealed` : base64 de `nonce(12) || chiffré AES-256-GCM || étiquette(16)` sur le JSON UTF-8
//! de l'aperçu, avec pour données associées `hermex-preview-v1:<sha256 hex de la clé d'installation>`.
//! Les identifiants sont des HMAC-SHA256 tronqués à 32 caractères hexadécimaux, dont la clé dérive de
//! la clé d'installation : le relais déduplique et regroupe sans rien apprendre du contenu.
//! Compatible avec le plugin `hermex-push` (vecteur de test dans `tests/fixtures`).

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};

const AAD_PREFIX: &str = "hermex-preview-v1:";
const NONCE_BYTES: usize = 12;
const ID_HEX_CHARS: usize = 32;

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub(super) fn preview_aad(install_key: &str) -> Vec<u8> {
    let digest = Sha256::digest(install_key.as_bytes());
    format!("{AAD_PREFIX}{}", hex(&digest)).into_bytes()
}

/// Chiffre `preview` ; `None` (jamais le texte clair) au moindre échec.
pub fn seal(preview: &Value, preview_key: &[u8], install_key: &str) -> Option<String> {
    let mut nonce = [0u8; NONCE_BYTES];
    getrandom::fill(&mut nonce).ok()?;
    seal_with_nonce(preview, preview_key, install_key, &nonce)
}

fn seal_with_nonce(
    preview: &Value,
    preview_key: &[u8],
    install_key: &str,
    nonce: &[u8; NONCE_BYTES],
) -> Option<String> {
    let cipher = Aes256Gcm::new_from_slice(preview_key).ok()?;
    let plaintext = serde_json::to_vec(preview).ok()?;
    let sealed = cipher
        .encrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: &plaintext,
                aad: &preview_aad(install_key),
            },
        )
        .ok()?;
    let mut raw = nonce.to_vec();
    raw.extend_from_slice(&sealed);
    Some(STANDARD.encode(raw))
}

/// L'inverse de [`seal`] : ce que fait le téléphone (tests).
#[cfg(test)]
pub fn unseal(sealed: &str, preview_key: &[u8], install_key: &str) -> Option<Value> {
    let raw = STANDARD.decode(sealed).ok()?;
    if raw.len() < NONCE_BYTES {
        return None;
    }
    let (nonce, ciphertext) = raw.split_at(NONCE_BYTES);
    let cipher = Aes256Gcm::new_from_slice(preview_key).ok()?;
    let plain = cipher
        .decrypt(
            &Nonce::try_from(nonce).ok()?,
            Payload {
                msg: ciphertext,
                aad: &preview_aad(install_key),
            },
        )
        .ok()?;
    serde_json::from_slice(&plain).ok()
}

fn id_key(install_key: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"hermex-ids-v1:");
    h.update(install_key.as_bytes());
    h.finalize().into()
}

/// Identifiant opaque et stable de `value` sous `label` (`event`, `thread`, `collapse`, `session`).
pub fn keyed_id(label: &str, value: &str, install_key: &str) -> String {
    let Ok(mut mac) = <Hmac<Sha256> as Mac>::new_from_slice(&id_key(install_key)) else {
        return String::new();
    };
    mac.update(format!("{label}:{value}").as_bytes());
    let mut id = hex(&mac.finalize().into_bytes());
    id.truncate(ID_HEX_CHARS);
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const INSTALL: &str = "ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01";
    const KEY: [u8; 32] = [7u8; 32];

    #[test]
    fn the_fixture_of_the_upstream_plugin_decrypts_and_reseals_identically() {
        let vec: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/hermex_sealed_preview.json"
        ))
        .unwrap();
        let install = vec["install_key"].as_str().unwrap();
        let key = STANDARD
            .decode(vec["preview_key_b64"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            String::from_utf8(preview_aad(install)).unwrap(),
            vec["aad"].as_str().unwrap()
        );
        // What the phone does with what the plugin sealed.
        let opened = unseal(vec["sealed"].as_str().unwrap(), &key, install).unwrap();
        assert_eq!(opened, vec["preview"]);
        // And the same bytes come out of ours with the same nonce.
        let nonce: [u8; 12] = (0u8..12).collect::<Vec<_>>().try_into().unwrap();
        let resealed = seal_with_nonce(&vec["preview"], &key, install, &nonce).unwrap();
        let reopened = unseal(&resealed, &key, install).unwrap();
        assert_eq!(reopened, vec["preview"]);
        assert!(resealed.starts_with(&vec["sealed"].as_str().unwrap()[..16]));
    }

    #[test]
    fn seal_round_trips_only_with_the_matching_install_key() {
        let sealed = seal(&json!({"title": "Hi", "body": "there"}), &KEY, INSTALL).unwrap();
        assert_eq!(
            unseal(&sealed, &KEY, INSTALL),
            Some(json!({"title": "Hi", "body": "there"}))
        );
        assert_eq!(unseal(&sealed, &KEY, &"cd".repeat(32)), None);
        assert_eq!(unseal(&sealed, &[8u8; 32], INSTALL), None);
    }

    #[test]
    fn the_ciphertext_never_contains_the_plaintext_and_is_fresh_each_time() {
        let a = seal(&json!({"body": "needle-in-preview"}), &KEY, INSTALL).unwrap();
        let b = seal(&json!({"body": "needle-in-preview"}), &KEY, INSTALL).unwrap();
        assert!(!a.contains("needle"));
        assert_ne!(a, b, "a new nonce for every seal");
    }

    #[test]
    fn a_bad_key_gives_none_never_plaintext() {
        assert_eq!(seal(&json!({"body": "x"}), b"short", INSTALL), None);
    }

    #[test]
    fn keyed_ids_are_stable_label_scoped_and_opaque() {
        let a = keyed_id("thread", "sess-1", INSTALL);
        assert_eq!(a, keyed_id("thread", "sess-1", INSTALL));
        assert_ne!(a, keyed_id("collapse", "sess-1", INSTALL));
        assert_ne!(a, keyed_id("thread", "sess-1", &"cd".repeat(32)));
        assert_eq!(a.len(), 32);
        assert!(!a.contains("sess") && a.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
