//! A folder of secrets, one file per name (`vault.secrets_folder`): what Kubernetes, Docker and the vault tools of a
//! company know how to fill. Read at each use, so a renewed value counts without a restart. While the folder cannot be
//! read, the values last read are kept, in memory only.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

use crate::secrets::{valid_secret_name, MAX_SECRET_BYTES};

pub struct Folder {
    path: PathBuf,
    last: Mutex<BTreeMap<String, String>>,
    /// Since when the folder cannot be read.
    down: Mutex<Option<SystemTime>>,
}

static FOLDERS: RwLock<BTreeMap<PathBuf, Arc<Folder>>> = RwLock::new(BTreeMap::new());

/// Declares the folder of `home` (an empty path declares none).
pub fn register_folder(home: &Path, path: &str) {
    let mut all = FOLDERS.write().unwrap_or_else(|p| p.into_inner());
    match path.trim() {
        "" => all.remove(home),
        p => all.insert(home.to_path_buf(), Arc::new(Folder::new(Path::new(p)))),
    };
}

pub fn folder_for(home: &Path) -> Option<Arc<Folder>> {
    let all = FOLDERS.read().unwrap_or_else(|p| p.into_inner());
    all.get(home).cloned()
}

impl Folder {
    pub fn new(path: &Path) -> Folder {
        Folder {
            path: path.to_path_buf(),
            last: Mutex::new(BTreeMap::new()),
            down: Mutex::new(None),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The folder cannot be read since then.
    pub fn down_since(&self) -> Option<SystemTime> {
        *self.down.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn mark(&self, up: bool) {
        let mut down = self.down.lock().unwrap_or_else(|p| p.into_inner());
        if up {
            *down = None;
        } else if down.is_none() {
            *down = Some(SystemTime::now());
            eprintln!(
                "neo: the secrets folder {} cannot be read: the values last read are kept",
                self.path.display()
            );
        }
    }

    /// The value of `name`. A file removed from a readable folder is gone; an unreadable folder keeps the last values.
    pub fn get(&self, name: &str) -> Option<String> {
        if !valid_secret_name(name) {
            return None;
        }
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(root) = fs::canonicalize(&self.path) else {
            self.mark(false);
            return last.get(name).cloned();
        };
        self.mark(true);
        match read(&root, name) {
            Ok(Some(v)) => {
                last.insert(name.to_owned(), v.clone());
                Some(v)
            }
            Ok(None) => {
                last.remove(name);
                None
            }
            Err(()) => last.get(name).cloned(),
        }
    }

    /// The names the folder gives now.
    pub fn names(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.path) else {
            self.mark(false);
            let last = self.last.lock().unwrap_or_else(|p| p.into_inner());
            return last.keys().cloned().collect();
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| valid_secret_name(n) && self.path.join(n).is_file())
            .collect();
        names.sort();
        names
    }
}

/// `Ok(None)`: no such secret. `Err`: it is there and cannot be read.
fn read(root: &Path, name: &str) -> Result<Option<String>, ()> {
    // Mounted secrets are links (`..data/NAME`): followed, but never out of the folder.
    let file = match fs::canonicalize(root.join(name)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if !file.starts_with(root) || !file.is_file() {
        return Ok(None);
    }
    let mut text = String::new();
    fs::File::open(&file)
        .map_err(|_| ())?
        .take(MAX_SECRET_BYTES as u64 + 2)
        .read_to_string(&mut text)
        .map_err(|_| ())?;
    let value = text.trim_end_matches(['\n', '\r']);
    if value.is_empty() || value.len() > MAX_SECRET_BYTES || value.contains('\0') {
        return Ok(None);
    }
    Ok(Some(value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renewed_value_is_read_and_an_unreadable_folder_keeps_the_last_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("API_KEY"), "one\n").unwrap();
        let folder = Folder::new(&path);
        assert_eq!(folder.get("API_KEY").as_deref(), Some("one"));
        assert_eq!(folder.names(), ["API_KEY"]);
        fs::write(path.join("API_KEY"), "two").unwrap();
        assert_eq!(folder.get("API_KEY").as_deref(), Some("two"));

        fs::rename(&path, dir.path().join("gone")).unwrap();
        assert_eq!(folder.get("API_KEY").as_deref(), Some("two"));
        assert!(folder.down_since().is_some());
        fs::rename(dir.path().join("gone"), &path).unwrap();
        fs::remove_file(path.join("API_KEY")).unwrap();
        assert_eq!(folder.get("API_KEY"), None);
        assert!(folder.down_since().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_mounted_link_is_followed_but_not_out_of_the_folder() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets");
        fs::create_dir_all(path.join("..data")).unwrap();
        fs::write(path.join("..data/API_KEY"), "mounted").unwrap();
        symlink("..data/API_KEY", path.join("API_KEY")).unwrap();
        fs::write(dir.path().join("outside"), "no").unwrap();
        symlink(dir.path().join("outside"), path.join("OUT")).unwrap();
        let folder = Folder::new(&path);
        assert_eq!(folder.get("API_KEY").as_deref(), Some("mounted"));
        assert_eq!(folder.get("OUT"), None);
        assert_eq!(folder.get("../outside"), None);
    }
}
