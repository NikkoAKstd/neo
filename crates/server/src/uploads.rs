//! Envoi d'images et de fichiers depuis l'app (hermex) : `POST /api/chat/image-upload`, RPC
//! `file.attach` et la lecture de ces images par `vision_analyze`. Formes de
//! `hermes_cli/web_routers/files.py` (`/api/chat/image-upload`) et de `methods_prompt.py`
//! (`file.attach`) de hermes-agent ; rien n'a été essayé avec l'app réelle.
//!
//! - **Images** : l'envoi n'est lié à aucune session (la requête ne porte qu'un profil). Les octets
//!   vont dans `<data_dir>/images/`, sous un nom que le serveur choisit ; l'app reçoit le chemin
//!   `/uploads/<nom>` (elle exige un chemin qui commence par `/`) et le met dans le texte du message
//!   (« Examine it with the vision_analyze tool using image_url: … »). Seul `vision_analyze` sait
//!   lire ce chemin : il n'est pas dans l'espace de travail de la session.
//! - **Fichiers** (`file.attach`) : écrits dans l'espace de travail de la session, sous
//!   `uploads/<nom>`, par l'ordre `write_bytes` du démon (10 Mio au plus).
//!
//! Écarts assumés : une image n'est jamais redimensionnée ni recodée ; les images d'envoi ne sont
//! pas rattachées à un profil ni à une session (n'importe quelle session de ce serveur peut les
//! lire si elle en connaît le nom, qui contient 128 bits aléatoires).
//!
//! Aucun nombre maximal : une image qu'une conversation gardée montre n'est jamais retirée. [`sweep`] retire celles que
//! plus rien ne montre depuis [`UNSHOWN_DAYS`] jours, et dit le volume restant.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use base64::Engine;
use neo_core::media::{sniff_image, ImageKind};

/// Dossier des images envoyées, sous le dossier de données.
const IMAGES_DIR: &str = "images";
/// Préfixe du chemin que l'app reçoit.
pub const UPLOAD_PREFIX: &str = "/uploads/";
/// Octets d'une image envoyée (comme upstream).
pub const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
/// Une image que rien ne montre est gardée ce nombre de jours (brouillon pas encore envoyé, file d'attente).
pub const UNSHOWN_DAYS: u64 = 30;
/// Longueur du nom de fichier d'une pièce jointe.
const MAX_NAME_CHARS: usize = 120;

pub fn images_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(IMAGES_DIR)
}

/// Pourquoi une image n'a pas été gardée.
#[derive(Debug, PartialEq, Eq)]
pub enum UploadError {
    /// Ce n'est pas du PNG, JPEG, GIF ou WebP.
    NotAnImage,
    TooLarge,
    /// Le disque ou le générateur aléatoire a échoué.
    Storage,
}

/// `data:<type>;base64,<octets>` → `(type, octets)` (les paramètres du type sont ignorés). Le texte
/// d'erreur est fixe : il ne reprend rien de ce qu'a envoyé le client.
pub fn decode_data_url(url: &str) -> Result<(String, Vec<u8>), &'static str> {
    let rest = url
        .strip_prefix("data:")
        .ok_or("Upload payload must be a data URL")?;
    let (header, payload) = rest
        .split_once(',')
        .ok_or("Upload payload must be a data URL")?;
    let mut parts = header.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    if !parts.any(|p| p.trim().eq_ignore_ascii_case("base64")) {
        return Err("Upload payload must be base64 encoded");
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|_| "Upload payload is not valid base64")?;
    Ok((mime, data))
}

/// Nom d'un fichier envoyé : sans dossier, sans caractère de contrôle ni espace en tête, borné.
pub fn sanitize_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.');
    cleaned.chars().take(MAX_NAME_CHARS).collect()
}

/// Radical lisible d'un nom d'image : lettres, chiffres, `_`, `-` ; `pasted-image` par défaut.
fn stem_of(filename: &str) -> String {
    let name = sanitize_name(filename);
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let stem = stem.trim_matches(['_', '-']);
    if stem.is_empty() {
        "pasted-image".to_owned()
    } else {
        stem.to_owned()
    }
}

/// Un nom que [`store_image`] a pu produire : un seul composant sûr.
pub fn valid_image_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Garde `data` si ce sont bien les octets d'une image ; renvoie `(nom, type)`.
pub fn store_image(
    data_dir: &Path,
    filename: &str,
    data: &[u8],
    rng: crate::auth::RngFn,
) -> Result<(String, ImageKind), UploadError> {
    if data.len() > MAX_IMAGE_BYTES {
        return Err(UploadError::TooLarge);
    }
    // Le type est celui que disent les octets, jamais l'extension ni l'en-tête.
    let kind = sniff_image(data).ok_or(UploadError::NotAnImage)?;
    let dir = images_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|_| UploadError::Storage)?;
    let mut salt = [0u8; 16];
    rng(&mut salt).map_err(|_| UploadError::Storage)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let name = format!(
        "dashboard_{stamp}_{:032x}_{}.{}",
        u128::from_be_bytes(salt),
        stem_of(filename),
        kind.extension()
    );
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(dir.join(&name))
        .map_err(|_| UploadError::Storage)?;
    if f.write_all(data).and_then(|()| f.flush()).is_err() {
        let _ = fs::remove_file(dir.join(&name));
        return Err(UploadError::Storage);
    }
    Ok((name, kind))
}

/// Ce qu'un passage a fait : les images retirées, et les octets qui restent.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    pub removed: usize,
    pub bytes_left: u64,
}

/// Retire les images absentes de `shown` et plus vieilles que `keep_unshown` (au mieux : une erreur laisse l'image).
pub fn sweep(data_dir: &Path, shown: &HashSet<String>, keep_unshown: Duration) -> Swept {
    let mut out = Swept::default();
    let Ok(read) = fs::read_dir(images_dir(data_dir)) else {
        return out;
    };
    let now = SystemTime::now();
    for e in read.filter_map(Result::ok) {
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > keep_unshown);
        let kept = e.file_name().to_str().is_some_and(|n| shown.contains(n));
        if old && !kept && fs::remove_file(e.path()).is_ok() {
            out.removed += 1;
        } else {
            out.bytes_left += meta.len();
        }
    }
    out
}

/// Lit une image envoyée, au plus `max` octets. Le nom doit être un composant sûr et désigner un
/// fichier ordinaire (jamais un lien).
pub fn read_image(data_dir: &Path, name: &str, max: u64) -> Result<Vec<u8>, String> {
    if !valid_image_name(name) {
        return Err("invalid upload name".to_owned());
    }
    let path = images_dir(data_dir).join(name);
    let meta = fs::symlink_metadata(&path).map_err(|_| "no such upload".to_owned())?;
    if !meta.is_file() {
        return Err("no such upload".to_owned());
    }
    if meta.len() > max {
        return Err(format!("the image is larger than {max} bytes"));
    }
    fs::read(&path).map_err(|_| "the upload could not be read".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    fn rng(buf: &mut [u8]) -> Result<(), crate::auth::AuthError> {
        buf.fill(0xAB);
        Ok(())
    }

    #[test]
    fn a_data_url_is_decoded_or_refused_with_a_fixed_message() {
        let (mime, data) = decode_data_url("data:Image/PNG;charset=x;base64,aGk=").unwrap();
        assert_eq!((mime.as_str(), data.as_slice()), ("image/png", &b"hi"[..]));
        assert_eq!(
            decode_data_url("data:text/plain,hi"),
            Err("Upload payload must be base64 encoded")
        );
        assert_eq!(
            decode_data_url("hello"),
            Err("Upload payload must be a data URL")
        );
        assert_eq!(
            decode_data_url("data:image/png;base64"),
            Err("Upload payload must be a data URL")
        );
        assert_eq!(
            decode_data_url("data:image/png;base64,@@@"),
            Err("Upload payload is not valid base64")
        );
    }

    #[test]
    fn names_lose_their_folders_and_control_characters() {
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("C:\\Users\\me\\photo.png"), "photo.png");
        assert_eq!(sanitize_name(".hidden"), "hidden");
        assert_eq!(sanitize_name("a\nb\0c"), "a_b_c");
        assert_eq!(sanitize_name("  x  "), "x");
        assert_eq!(sanitize_name(&"n".repeat(500)).len(), MAX_NAME_CHARS);
        assert_eq!(sanitize_name(""), "");
    }

    #[test]
    fn an_image_is_kept_under_a_name_the_server_chose() {
        let dir = tempfile::tempdir().unwrap();
        let (name, kind) = store_image(dir.path(), "My Photo!.jpeg", PNG, rng).unwrap();
        // The type comes from the bytes (PNG), not from the `.jpeg` the client wrote.
        assert_eq!(kind, ImageKind::Png);
        assert!(
            name.starts_with("dashboard_")
                && name.ends_with(&format!("_{}_My_Photo.png", "ab".repeat(16))),
            "{name}"
        );
        assert!(valid_image_name(&name));
        assert_eq!(read_image(dir.path(), &name, 1024).unwrap(), PNG);
        assert!(read_image(dir.path(), &name, 3).is_err(), "bounded read");
    }

    #[test]
    fn only_images_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            store_image(dir.path(), "a.png", b"not an image", rng).unwrap_err(),
            UploadError::NotAnImage
        );
        let big = vec![0u8; MAX_IMAGE_BYTES + 1];
        assert_eq!(
            store_image(dir.path(), "a.png", &big, rng).unwrap_err(),
            UploadError::TooLarge
        );
        assert!(
            !images_dir(dir.path()).exists()
                || fs::read_dir(images_dir(dir.path()))
                    .unwrap()
                    .next()
                    .is_none()
        );
    }

    #[test]
    fn reading_refuses_anything_but_a_plain_file_of_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (name, _) = store_image(dir.path(), "a.png", PNG, rng).unwrap();
        for bad in [
            "", ".", "..", "../x.png", "a/b.png", ".hidden", "a b.png", "x\0.png",
        ] {
            assert!(read_image(dir.path(), bad, 1024).is_err(), "{bad:?}");
        }
        assert!(read_image(dir.path(), "missing.png", 1024).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hosts", images_dir(dir.path()).join("link.png"))
                .unwrap();
            assert!(
                read_image(dir.path(), "link.png", 1 << 20).is_err(),
                "a link is not read"
            );
        }
        assert!(read_image(dir.path(), &name, 1024).is_ok());
    }

    #[test]
    fn a_shown_image_stays_however_old_and_however_many_there_are() {
        let dir = tempfile::tempdir().unwrap();
        let d = images_dir(dir.path());
        fs::create_dir_all(&d).unwrap();
        for i in 0..250 {
            let p = d.join(format!("f{i}.png"));
            fs::write(&p, PNG).unwrap();
            fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH)
                .unwrap();
        }
        fs::write(d.join("fresh.png"), PNG).unwrap();
        let shown: HashSet<String> = (0..240).map(|i| format!("f{i}.png")).collect();
        let swept = sweep(dir.path(), &shown, Duration::from_secs(3600));
        assert_eq!(swept.removed, 10);
        assert_eq!(swept.bytes_left, 241 * PNG.len() as u64);
        assert!(d.join("f0.png").exists() && d.join("fresh.png").exists());
    }
}
