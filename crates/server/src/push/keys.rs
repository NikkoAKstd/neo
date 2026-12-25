//! Clés d'installation et d'aperçu, créées une fois et jamais renouvelées derrière un téléphone appairé.
//!
//! Elles vivent dans `<home>/plugin-data/hermex-push/` (même disposition que le plugin de l'upstream),
//! en mode 0600 :
//! - `install_key` : 64 caractères hexadécimaux. La capacité qui adresse l'installation au relais ;
//!   le téléphone l'envoie à chaque appel.
//! - `preview_key` : 32 octets. Clé AES-256-GCM des aperçus scellés ; le téléphone en garde une copie,
//!   le relais ne la voit jamais.
//!
//! Elles ne sont ni journalisées ni rendues ailleurs que par `GET /api/plugins/hermex-push/pairing`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;

use super::privacy::hex;

pub const INSTALL_KEY_HEX_CHARS: usize = 64;
pub const PREVIEW_KEY_BYTES: usize = 32;

#[derive(Clone, PartialEq, Eq)]
pub struct Keys {
    pub install_key: String,
    pub preview_key: [u8; PREVIEW_KEY_BYTES],
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(<redacted>)")
    }
}

impl Keys {
    pub fn preview_key_b64(&self) -> String {
        STANDARD.encode(self.preview_key)
    }

    #[cfg(test)]
    pub fn for_tests() -> Keys {
        Keys {
            install_key: "ab01".repeat(16),
            preview_key: [9u8; PREVIEW_KEY_BYTES],
        }
    }
}

pub fn key_dir(home: &Path) -> PathBuf {
    home.join("plugin-data").join("hermex-push")
}

/// Un seul processus écrit les clés ; ce verrou sérialise ses propres fils.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub enum KeysError {
    Io,
    Malformed,
    Random,
}

fn random(len: usize) -> Result<Vec<u8>, KeysError> {
    let mut b = vec![0u8; len];
    getrandom::fill(&mut b).map_err(|_| KeysError::Random)?;
    Ok(b)
}

/// Écriture atomique en 0600 : un fichier temporaire au mode final, puis renommage.
pub(super) fn write_private(path: &Path, data: &[u8]) -> Result<(), KeysError> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).map_err(|_| KeysError::Io)?;
    f.write_all(data).map_err(|_| KeysError::Io)?;
    f.sync_all().map_err(|_| KeysError::Io)?;
    fs::rename(&tmp, path).map_err(|_| KeysError::Io)
}

fn read_or_create(
    path: &Path,
    make: impl FnOnce() -> Result<Vec<u8>, KeysError>,
) -> Result<Vec<u8>, KeysError> {
    match fs::read(path) {
        Ok(b) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
            }
            Ok(b)
        }
        Err(_) => {
            let data = make()?;
            write_private(path, &data)?;
            Ok(data)
        }
    }
}

/// Les clés de l'hôte, créées si elles manquent. Des fichiers mal formés ne sont jamais écrasés :
/// ce serait désappairer tous les téléphones ; l'administrateur les retire lui-même.
pub fn load_or_create(home: &Path) -> Result<Keys, KeysError> {
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let dir = key_dir(home);
    fs::create_dir_all(&dir).map_err(|_| KeysError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    let install = read_or_create(&dir.join("install_key"), || {
        Ok(hex(&random(INSTALL_KEY_HEX_CHARS / 2)?).into_bytes())
    })?;
    let preview = read_or_create(&dir.join("preview_key"), || random(PREVIEW_KEY_BYTES))?;
    let install = String::from_utf8(install).map_err(|_| KeysError::Malformed)?;
    let install = install.trim().to_owned();
    let preview: [u8; PREVIEW_KEY_BYTES] = preview.try_into().map_err(|_| KeysError::Malformed)?;
    if install.len() != INSTALL_KEY_HEX_CHARS
        || !install
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(KeysError::Malformed);
    }
    Ok(Keys {
        install_key: install,
        preview_key: preview,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_created_once_private_and_stable() {
        let home = tempfile::tempdir().unwrap();
        let a = load_or_create(home.path()).unwrap();
        let b = load_or_create(home.path()).unwrap();
        assert_eq!(a, b, "never rotated behind a paired device");
        assert_eq!(a.install_key.len(), 64);
        assert_eq!(STANDARD.decode(a.preview_key_b64()).unwrap().len(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in ["install_key", "preview_key"] {
                let mode = fs::metadata(key_dir(home.path()).join(f))
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(mode & 0o777, 0o600, "{f}");
            }
        }
        // A new home has other keys.
        let other = tempfile::tempdir().unwrap();
        assert_ne!(
            load_or_create(other.path()).unwrap().install_key,
            a.install_key
        );
    }

    #[test]
    fn malformed_key_files_are_refused_and_left_alone() {
        let home = tempfile::tempdir().unwrap();
        load_or_create(home.path()).unwrap();
        let path = key_dir(home.path()).join("install_key");
        fs::write(&path, "not-a-key").unwrap();
        assert!(matches!(
            load_or_create(home.path()),
            Err(KeysError::Malformed)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "not-a-key");
    }

    #[test]
    fn debug_never_shows_a_key() {
        assert_eq!(format!("{:?}", Keys::for_tests()), "Keys(<redacted>)");
    }
}
