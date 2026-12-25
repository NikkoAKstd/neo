//! Pièces jointes d'une tâche : les octets vivent dans `<data_dir>/kanban/attachments/<id de tâche>/`,
//! sous un nom choisi par le serveur ; la base ne garde que leur description (`kanban_attachments`).
//!
//! Règles de sécurité : le chemin d'un fichier n'est JAMAIS fourni par le client. Le nom du client
//! devient un nom d'affichage assaini (basename, sans caractères de contrôle ni `/` `\`, sans point
//! initial, 200 caractères au plus) ; le nom stocké est `<8 hex aléatoires>-<ASCII sûr>` ; le dossier
//! est dérivé de l'identifiant de la tâche (`t_<hex>`, vérifié). La taille est bornée
//! (`kanban.attachment_max_bytes`) et le nombre par tâche aussi. Le téléchargement force
//! `Content-Disposition: attachment` et `nosniff` : un fichier déposé n'est jamais interprété par
//! le navigateur.
//!
//! Écarts assumés : pas d'envoi par chemin (`kanban_attach` avec un fichier de l'hôte) ni par URL, pas
//! de `stored_path` dans les réponses ; un worker lit une pièce jointe par `kanban_attachments`.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Pièces jointes par tâche, au plus.
pub const MAX_PER_TASK: usize = 100;
const MAX_NAME: usize = 200;

/// `<data_dir>/kanban/attachments`.
pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("kanban").join("attachments")
}

/// A task id is `t_` and lowercase hex; anything else never becomes a directory name.
pub fn valid_task_id(id: &str) -> bool {
    id.strip_prefix("t_")
        .is_some_and(|h| !h.is_empty() && h.len() <= 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn task_dir(data_dir: &Path, task_id: &str) -> Option<PathBuf> {
    valid_task_id(task_id).then(|| root(data_dir).join(task_id))
}

/// A client file name as a display name: the last path component, printable, no leading dots.
pub fn safe_name(raw: &str) -> Option<String> {
    let base = raw.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or("").trim();
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim();
    if cleaned.is_empty() {
        return None;
    }
    Some(cleaned.chars().take(MAX_NAME).collect())
}

/// `foo.pdf` -> `foo (1).pdf`... the first display name not in `taken`.
pub fn unique_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == name) {
        return name.to_owned();
    }
    let (stem, ext) = match name.split_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    (1..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|c| !taken.contains(c))
        .unwrap_or_else(|| name.to_owned())
}

/// The name a file is stored under: 8 random hex characters and the display name reduced to ASCII.
pub fn stored_name(display: &str) -> Option<String> {
    let mut b = [0u8; 4];
    crate::auth::os_random(&mut b).ok()?;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let ascii: String = display
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    Some(format!("{hex}-{ascii}"))
}

/// A stored name is `<hex>-<ASCII>`: no separator, no `..` component.
pub fn valid_stored_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 120
        && n != ".."
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Writes `data` to `dir/name` (the directory is created, the file private, written then renamed).
pub fn write_file(dir: &Path, name: &str, data: &[u8]) -> std::io::Result<()> {
    if !valid_stored_name(name) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bad name",
        ));
    }
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{name}.part"));
    let dest = dir.join(name);
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, &dest)
}

/// Reads a stored file; `None` when the name is not a stored name or the file is not there.
pub fn read_file(dir: &Path, name: &str) -> Option<Vec<u8>> {
    if !valid_stored_name(name) {
        return None;
    }
    let path = dir.join(name);
    // Never follow a link planted in the directory.
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    std::fs::read(path).ok()
}

pub fn remove_file(dir: &Path, name: &str) {
    if valid_stored_name(name) {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

pub fn remove_dir(data_dir: &Path, task_id: &str) {
    if let Some(d) = task_dir(data_dir, task_id) {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// A `Content-Disposition` file name: quotes, separators and non-ASCII turned to `_`.
pub fn header_name(display: &str) -> String {
    display
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '/') || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `(filename, content type, bytes, uploaded_by)` of a multipart upload.
pub type Upload = (Option<String>, Option<String>, Vec<u8>, Option<String>);

/// The `file` part of a `multipart/form-data` body: `(filename, content type, bytes)`, and the
/// `uploaded_by` text field. A small parser for the one shape clients send; `None` when malformed.
pub fn parse_multipart(content_type: &str, body: &[u8]) -> Option<Upload> {
    let boundary = content_type
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("boundary="))?
        .trim_matches('"');
    if boundary.is_empty() || boundary.len() > 200 {
        return None;
    }
    let delim = format!("--{boundary}").into_bytes();
    let find = |hay: &[u8], needle: &[u8], from: usize| -> Option<usize> {
        hay.get(from..)?
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|i| i + from)
    };
    let (mut file, mut uploaded_by) = (None, None);
    let mut pos = find(body, &delim, 0)?;
    loop {
        pos += delim.len();
        if body.get(pos..pos + 2) == Some(b"--") {
            break;
        }
        let head_start = find(body, b"\r\n", pos)? + 2;
        let head_end = find(body, b"\r\n\r\n", head_start.saturating_sub(2))?;
        let headers = std::str::from_utf8(body.get(head_start..head_end)?).ok()?;
        let data_start = head_end + 4;
        let next = find(body, &[b"\r\n".as_slice(), &delim].concat(), data_start)?;
        let data = body.get(data_start..next)?;
        let mut name = None;
        let mut filename = None;
        let mut ctype = None;
        for line in headers.lines() {
            let lower = line.to_ascii_lowercase();
            if lower.starts_with("content-disposition:") {
                for part in line.split(';').map(str::trim) {
                    if let Some(v) = part.strip_prefix("name=") {
                        name = Some(v.trim_matches('"').to_owned());
                    } else if let Some(v) = part.strip_prefix("filename=") {
                        filename = Some(v.trim_matches('"').to_owned());
                    }
                }
            } else if lower.starts_with("content-type:") {
                ctype = Some(line["content-type:".len()..].trim().to_owned());
            }
        }
        match name.as_deref() {
            Some("file") if file.is_none() => file = Some((filename, ctype, data.to_vec())),
            Some("uploaded_by") => {
                uploaded_by = Some(String::from_utf8_lossy(data).trim().to_owned())
            }
            _ => {}
        }
        pos = next + 2;
    }
    let (filename, ctype, data) = file?;
    Some((filename, ctype, data, uploaded_by))
}
