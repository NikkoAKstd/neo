//! Écriture atomique privée (fichier temporaire `O_EXCL` 0600 dans le même dossier, fsync, rename)
//! et verrou de fichier inter-processus.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Remplace `path` par `bytes` d'un bloc : un lecteur voit l'ancienne ou la nouvelle version entière.
pub(crate) fn write_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let tmp = dir.join(format!(
        ".{}.tmp.{}.{}",
        name.to_string_lossy(),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Verrou exclusif sur un fichier frère `.<nom>.lock` (le rename change l'inode de la cible, pas
/// celui du verrou) ; relâché à la fin de la portée.
pub(crate) struct FileLock {
    #[allow(dead_code)]
    file: fs::File,
}

impl FileLock {
    pub(crate) fn acquire(path: &Path) -> io::Result<FileLock> {
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(dir.join(format!(".{name}.lock")))?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY : descripteur valide pour la durée de l'appel.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(FileLock { file })
    }
}
