//! The archive of `neo backup`: a tar of regular files and folders, closed by a manifest that says what it
//! must contain. Written once, and read back entry by entry: nothing in it is trusted before it is
//! judged, and an archive cut short or altered is refused.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{cli_err, CliError, Result};

/// Plafond de l'archive (octets, avant compression) et d'un fichier.
const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;
const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;
/// Entrées au plus d'une archive.
const MAX_ENTRIES: usize = 200_000;
/// What may follow the end of the archive (tar rounds its size up).
const MAX_TAIL: u64 = 1024 * 1024;
/// The manifest itself.
const MAX_MANIFEST: u64 = 64 * 1024 * 1024;
/// Dossier racine de l'archive.
pub(crate) const ROOT: &str = "neo-backup";
/// Le même dans une sauvegarde d'avant le renommage.
const OLD_ROOT: &str = "hermes-backup";
/// Last entry of the archive: an archive without it is older than the manifest, or was cut.
pub(crate) const MANIFEST: &str = "MANIFEST.json";
/// Raised when a neo that does not know the new form would restore it wrongly.
const FORMAT: u32 = 1;

/// What the archive must contain, and where it comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Manifest {
    pub format: u32,
    /// Version of the neo that wrote it.
    pub neo: String,
    pub created_at_ms: i64,
    pub with_secrets: bool,
    /// `None`: no SQLite database in the archive.
    pub database: Option<DatabaseCard>,
    /// The conversations are in PostgreSQL: they are not here.
    pub postgres: bool,
    /// What was in the data folder and is not in the archive.
    pub skipped: Vec<String>,
    pub files: Vec<FileCard>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DatabaseCard {
    pub schema: u32,
    pub sessions: u64,
    pub messages: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct FileCard {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// Passes bytes through, and remembers their size and digest.
struct Hashing<T> {
    inner: T,
    digest: Sha256,
    bytes: u64,
}

impl<T> Hashing<T> {
    fn new(inner: T) -> Self {
        Self {
            inner,
            digest: Sha256::new(),
            bytes: 0,
        }
    }
    fn end(self) -> (u64, String) {
        (self.bytes, hex(&self.digest.finalize()))
    }
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.digest.update(&buf[..n]);
        self.bytes += n as u64;
        Ok(n)
    }
}

// ------------------------------------------------------------------------------------- writing

fn put_octal(buf: &mut [u8], v: u64) {
    let s = format!("{:0width$o}\0", v, width = buf.len() - 1);
    buf.copy_from_slice(s.as_bytes());
}

/// Découpe un chemin en (préfixe, nom) du format ustar (100 + 155 octets) ; `None` s'il est trop long.
fn split_name(path: &str) -> Option<(String, String)> {
    if path.len() <= 100 {
        return Some((String::new(), path.to_owned()));
    }
    let mut at = path.len().min(156);
    while at > 0 {
        if path.as_bytes()[at - 1] == b'/' {
            let (p, n) = (&path[..at - 1], &path[at..]);
            if p.len() <= 155 && !n.is_empty() && n.len() <= 100 {
                return Some((p.to_owned(), n.to_owned()));
            }
        }
        at -= 1;
    }
    None
}

fn header(path: &str, size: u64, mode: u32, mtime: u64, dir: bool) -> Option<[u8; 512]> {
    let (prefix, name) = split_name(path)?;
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    put_octal(&mut h[100..108], u64::from(mode & 0o7777));
    put_octal(&mut h[108..116], 0);
    put_octal(&mut h[116..124], 0);
    put_octal(&mut h[124..136], size);
    put_octal(&mut h[136..148], mtime);
    h[148..156].copy_from_slice(b"        ");
    h[156] = if dir { b'5' } else { b'0' };
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    Some(h)
}

pub(crate) struct Writer<W: Write> {
    out: W,
    pub total: u64,
    pub entries: usize,
    pub manifest: Manifest,
}

impl<W: Write> Writer<W> {
    pub fn new(out: W, manifest: Manifest) -> Self {
        Self {
            out,
            total: 0,
            entries: 0,
            manifest: Manifest {
                format: FORMAT,
                ..manifest
            },
        }
    }

    /// Something of the data folder that is not in the archive: said on the screen and in the manifest.
    pub fn skip(&mut self, path: &str, why: &str) {
        let path = path.strip_prefix(&format!("{ROOT}/")).unwrap_or(path);
        self.manifest.skipped.push(format!("{path} ({why})"));
    }

    pub fn dir(&mut self, path: &str) -> Result<()> {
        let Some(h) = header(&format!("{path}/"), 0, 0o755, 0, true) else {
            self.skip(path, "name too long");
            return Ok(());
        };
        self.out.write_all(&h).map_err(cli_err)?;
        self.entries += 1;
        Ok(())
    }

    pub fn file(&mut self, path: &str, src: &Path) -> Result<()> {
        let meta = match fs::symlink_metadata(src) {
            Ok(m) => m,
            // Removed since the folder was listed: neo goes on working during a backup.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(cli_err(format!("{}: {e}", src.display()))),
        };
        if !meta.file_type().is_file() {
            return Ok(());
        }
        let size = meta.len();
        if size > MAX_FILE || self.total + size > MAX_TOTAL || self.entries >= MAX_ENTRIES {
            self.skip(path, "too large for the archive");
            return Ok(());
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode()
        };
        #[cfg(not(unix))]
        let mode = 0o644;
        let Some(h) = header(path, size, mode & 0o755 | 0o600, mtime, false) else {
            self.skip(path, "name too long");
            return Ok(());
        };
        let f = fs::File::open(src).map_err(cli_err)?;
        self.out.write_all(&h).map_err(cli_err)?;
        let mut from = Hashing::new(f.take(size));
        std::io::copy(&mut from, &mut self.out).map_err(cli_err)?;
        let (copied, sha256) = from.end();
        if copied != size {
            return Err(CliError(format!("{path} changed while it was read")));
        }
        self.pad(size)?;
        self.total += size;
        self.entries += 1;
        self.manifest.files.push(FileCard {
            path: path
                .strip_prefix(&format!("{ROOT}/"))
                .unwrap_or(path)
                .to_owned(),
            size,
            sha256,
        });
        Ok(())
    }

    fn pad(&mut self, size: u64) -> Result<()> {
        let pad = (512 - (size % 512) as usize) % 512;
        self.out.write_all(&[0u8; 512][..pad]).map_err(cli_err)
    }

    /// Writes the manifest and the end of the archive.
    pub fn finish(mut self) -> Result<(W, Manifest)> {
        let text = serde_json::to_vec_pretty(&self.manifest).map_err(cli_err)?;
        let h = header(
            &format!("{ROOT}/{MANIFEST}"),
            text.len() as u64,
            0o600,
            0,
            false,
        )
        .ok_or_else(|| CliError("the manifest has no valid name".into()))?;
        self.out.write_all(&h).map_err(cli_err)?;
        self.out.write_all(&text).map_err(cli_err)?;
        self.pad(text.len() as u64)?;
        self.out.write_all(&[0u8; 1024]).map_err(cli_err)?;
        self.out.flush().map_err(cli_err)?;
        Ok((self.out, self.manifest))
    }
}

// ------------------------------------------------------------------------------------- reading

fn field_str(b: &[u8]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn field_octal(b: &[u8]) -> Option<u64> {
    let s = field_str(b);
    u64::from_str_radix(s.trim(), 8).ok()
}

/// Un chemin d'archive jugé sûr, sans le dossier racine : relatif, sans `..`, `.` ni antislash.
fn safe_rel(name: &str) -> Option<PathBuf> {
    if name.contains('\\') || name.contains('\0') {
        return None;
    }
    let p = Path::new(name);
    let mut comps = p.components();
    match comps.next() {
        Some(Component::Normal(c)) if c == ROOT || c == OLD_ROOT => {}
        _ => return None,
    }
    let mut out = PathBuf::new();
    for c in comps {
        match c {
            Component::Normal(n) => out.push(n),
            _ => return None,
        }
    }
    Some(out)
}

pub(crate) fn truncated(e: std::io::Error) -> CliError {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        CliError("the archive is cut short: copy it again, or take another one".into())
    } else {
        CliError(format!("the archive cannot be read: {e}"))
    }
}

fn damaged(what: impl std::fmt::Display) -> CliError {
    CliError(format!(
        "the archive is damaged ({what}): copy it again, or take another one"
    ))
}

/// One entry judged safe, given to the caller of [`read`].
pub(crate) enum Entry<'a> {
    Dir(&'a Path),
    /// The reader gives the bytes of the file. What is not read is still checked.
    File(&'a Path, bool, &'a mut dyn Read),
}

/// What an archive that was read to its end contains.
pub(crate) struct Contents {
    /// Folders and files, the manifest left out.
    pub entries: usize,
    pub files: Vec<FileCard>,
    /// `None`: an archive written before there was one.
    pub manifest: Option<Manifest>,
}

/// Reads a whole archive: judges each entry, gives it to `sink`, then compares what was read with the
/// manifest. `Ok` means that nothing is missing, added or changed; the caller must not use what `sink`
/// received before.
pub(crate) fn read<R: Read>(
    mut r: R,
    mut sink: impl FnMut(Entry) -> Result<()>,
) -> Result<Contents> {
    let mut entries = 0usize;
    let mut files: Vec<FileCard> = Vec::new();
    let mut manifest: Option<Manifest> = None;
    let mut total = 0u64;
    loop {
        let mut h = [0u8; 512];
        r.read_exact(&mut h).map_err(truncated)?;
        if h.iter().all(|b| *b == 0) {
            break;
        }
        let sum: u64 = h
            .iter()
            .enumerate()
            .map(|(i, b)| u64::from(if (148..156).contains(&i) { b' ' } else { *b }))
            .sum();
        if field_octal(&h[148..156]) != Some(sum) {
            return Err(damaged("the header of an entry"));
        }
        let name = {
            let n = field_str(&h[..100]);
            let p = field_str(&h[345..500]);
            if p.is_empty() {
                n
            } else {
                format!("{p}/{n}")
            }
        };
        let kind = h[156];
        let size = field_octal(&h[124..136]).ok_or_else(|| damaged("the size of an entry"))?;
        let name = name.trim_end_matches('/');
        let short = || name.chars().take(80).collect::<String>();
        if entries >= MAX_ENTRIES || size > MAX_FILE || total + size > MAX_TOTAL {
            return Err(CliError("the archive is larger than the limits".into()));
        }
        if !matches!(kind, b'0' | 0 | b'5') {
            return Err(CliError(format!(
                "entry `{}` is not a regular file or folder (links and special files are refused)",
                short()
            )));
        }
        let Some(rel) = safe_rel(name) else {
            return Err(CliError(format!(
                "entry `{}` leaves the backup folder: refused",
                short()
            )));
        };
        if manifest.is_some() {
            return Err(damaged("something follows the manifest"));
        }
        let is_dir = kind == b'5';
        if is_dir && size != 0 {
            return Err(damaged("a folder with a content"));
        }
        total += size;
        let mut body = Hashing::new((&mut r).take(size));
        if rel == Path::new(MANIFEST) && !is_dir {
            if size > MAX_MANIFEST {
                return Err(damaged("its manifest"));
            }
            let mut text = Vec::new();
            body.read_to_end(&mut text).map_err(truncated)?;
            if text.len() as u64 != size {
                return Err(truncated(std::io::ErrorKind::UnexpectedEof.into()));
            }
            let m: Manifest =
                serde_json::from_slice(&text).map_err(|e| damaged(format!("its manifest: {e}")))?;
            if m.format > FORMAT {
                return Err(CliError(format!(
                    "this archive was written by neo {}, more recent than this one: update neo first",
                    m.neo.chars().take(40).collect::<String>()
                )));
            }
            manifest = Some(m);
        } else if is_dir {
            if !rel.as_os_str().is_empty() {
                sink(Entry::Dir(&rel))?;
                entries += 1;
            }
        } else {
            if rel.as_os_str().is_empty() {
                return Err(damaged("a file without a name"));
            }
            let executable = field_octal(&h[100..108]).is_some_and(|m| m & 0o100 != 0);
            sink(Entry::File(&rel, executable, &mut body))?;
            std::io::copy(&mut body, &mut std::io::sink()).map_err(truncated)?;
            let (bytes, sha256) = body.end();
            if bytes != size {
                return Err(truncated(std::io::ErrorKind::UnexpectedEof.into()));
            }
            entries += 1;
            files.push(FileCard {
                path: rel.to_string_lossy().into_owned(),
                size,
                sha256,
            });
        }
        let pad = (512 - (size % 512) as usize) % 512;
        r.read_exact(&mut [0u8; 512][..pad]).map_err(truncated)?;
    }
    // To the end of the file: the checksum of the compression comes last.
    let tail = std::io::copy(&mut (&mut r).take(MAX_TAIL), &mut std::io::sink())
        .map_err(|e| damaged(format!("its end: {e}")))?;
    if tail == MAX_TAIL {
        return Err(damaged("something follows its end"));
    }
    if let Some(m) = &manifest {
        compare(&m.files, &files)?;
    }
    Ok(Contents {
        entries,
        files,
        manifest,
    })
}

/// The files read must be those announced, all of them, unchanged.
fn compare(announced: &[FileCard], read: &[FileCard]) -> Result<()> {
    let by_path: std::collections::BTreeMap<&str, &FileCard> =
        read.iter().map(|f| (f.path.as_str(), f)).collect();
    if by_path.len() != read.len() {
        return Err(damaged("the same file twice"));
    }
    for a in announced {
        match by_path.get(a.path.as_str()) {
            None => return Err(damaged(format!("{} is missing", a.path))),
            Some(f) if f.size != a.size || f.sha256 != a.sha256 => {
                return Err(damaged(format!("{} is not what was saved", a.path)))
            }
            Some(_) => {}
        }
    }
    if announced.len() != read.len() {
        return Err(damaged("a file that was not saved with the others"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_split_for_ustar_and_unsafe_ones_are_refused() {
        assert_eq!(split_name("a/b"), Some((String::new(), "a/b".into())));
        let long = format!("{}/{}", "d".repeat(120), "f".repeat(20));
        let (p, n) = split_name(&long).unwrap();
        assert_eq!((p.len(), n.len()), (120, 20));
        assert!(split_name(&"x".repeat(300)).is_none());
        assert_eq!(
            safe_rel("hermes-backup/skills/a.md"),
            Some(PathBuf::from("skills/a.md"))
        );
        assert_eq!(
            safe_rel("neo-backup/skills/a.md"),
            Some(PathBuf::from("skills/a.md"))
        );
        for bad in [
            "/etc/passwd",
            "neo-backup/../x",
            "other/x",
            "neo-backup/a\\b",
            "../x",
        ] {
            assert!(safe_rel(bad).is_none(), "{bad}");
        }
    }
}
