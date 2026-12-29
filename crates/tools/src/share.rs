//! The share folder (`~/neo-share`): a person lends a sub-folder of it to an agent, without root.
//!
//! The folder belongs to the person, with the group `neo-share` (the agents' accounts) and mode 0750. Each of its
//! entries is closed to others ([`Share::lock`]); [`Share::set`] opens one to an agent with a POSIX ACL, written
//! through file descriptors (never through a symbolic link). Everything runs under the person's own account
//! (`neo-share` on the command line, or its systemd service for the web interface): no privilege.
//!
//! Only the owner of a file can change its ACL, and what an agent creates belongs to the agent. Before
//! writing rights, such entries are taken back: copied into new ones owned by the person.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::fs::{self, AtFlags, FileType, Mode, OFlags, XattrFlags};
use serde_json::{json, Value};

use crate::provision::{uid_of, valid_name, USER_PREFIX};

/// Account of the daemon of the agent `neo`.
pub const ROOT_AGENT_USER: &str = "neo-tools";
/// Longest request line of the service.
pub const MAX_REQUEST_BYTES: usize = 1024;
/// Entries of one shared folder that rights are written on; more is refused.
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 64;
const ACL_ACCESS: &str = "system.posix_acl_access";
const ACL_DEFAULT: &str = "system.posix_acl_default";

const USER_OBJ: u16 = 0x01;
const USER: u16 = 0x02;
const GROUP_OBJ: u16 = 0x04;
const MASK: u16 = 0x10;
const OTHER: u16 = 0x20;
const NO_ID: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    None,
    Ro,
    Rw,
}

impl Access {
    pub fn parse(s: &str) -> Option<Access> {
        match s {
            "none" => Some(Access::None),
            "ro" => Some(Access::Ro),
            "rw" => Some(Access::Rw),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Access::None => "none",
            Access::Ro => "ro",
            Access::Rw => "rw",
        }
    }
}

/// The Linux account of an agent (`neo` and its stored name `default` share the first daemon).
pub fn account_of(agent: &str) -> Option<String> {
    match agent {
        "neo" | "default" => Some(ROOT_AGENT_USER.to_owned()),
        a if valid_name(a) => Some(format!("{USER_PREFIX}{a}")),
        _ => None,
    }
}

fn agent_of_account(user: &str) -> Option<String> {
    if user == ROOT_AGENT_USER {
        return Some("neo".to_owned());
    }
    user.strip_prefix(USER_PREFIX).map(str::to_owned)
}

/// A folder that can be lent, and the agents it is open to.
pub type Folder = (String, BTreeMap<String, Access>);

pub struct Share {
    pub root: PathBuf,
    /// `/etc/passwd`: the agents' accounts.
    pub passwd: PathBuf,
}

/// uid -> "may write" of the agents allowed in one folder.
type Grants = BTreeMap<u32, bool>;

fn errno(e: rustix::io::Errno) -> String {
    io::Error::from(e).to_string()
}

fn open_dir(parent: BorrowedFd<'_>, name: &CString) -> rustix::io::Result<OwnedFd> {
    fs::openat(
        parent,
        name.as_c_str(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

fn entries(dir: BorrowedFd<'_>) -> Result<Vec<CString>, String> {
    let mut out = Vec::new();
    for e in fs::Dir::read_from(dir).map_err(errno)? {
        let e = e.map_err(errno)?;
        let name = e.file_name();
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

fn acl_bytes(list: &[(u16, u16, u32)]) -> Vec<u8> {
    let mut b = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in list {
        b.extend(tag.to_le_bytes());
        b.extend(perm.to_le_bytes());
        b.extend(id.to_le_bytes());
    }
    b
}

fn parse_acl(b: &[u8]) -> Vec<(u16, u16, u32)> {
    b.get(4..)
        .unwrap_or_default()
        .chunks_exact(8)
        .map(|c| {
            (
                u16::from_le_bytes([c[0], c[1]]),
                u16::from_le_bytes([c[2], c[3]]),
                u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
            )
        })
        .collect()
}

/// The ACL of one entry: the person, then each agent; nobody else.
fn acl_for(owner: u32, grants: &Grants, exec: bool) -> Vec<u8> {
    let x = u16::from(exec);
    let full = 6 | x;
    let mut users: BTreeMap<u32, u16> = grants
        .iter()
        .map(|(uid, write)| (*uid, if *write { full } else { 4 | x }))
        .collect();
    users.insert(owner, full);
    let mut list = vec![(USER_OBJ, full, NO_ID)];
    list.extend(users.iter().map(|(uid, p)| (USER, *p, *uid)));
    list.push((GROUP_OBJ, 0, NO_ID));
    list.push((MASK, full, NO_ID));
    list.push((OTHER, 0, NO_ID));
    acl_bytes(&list)
}

impl Share {
    fn open_root(&self) -> Result<OwnedFd, String> {
        fs::open(
            &self.root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| format!("cannot open the share folder: {}", errno(e)))
    }

    fn open_folder(&self, root: &OwnedFd, folder: &str) -> Result<OwnedFd, String> {
        if folder.is_empty() || folder == "." || folder == ".." || folder.contains(['/', '\0']) {
            return Err("not a folder of the share folder".into());
        }
        let name = CString::new(folder).map_err(|e| e.to_string())?;
        open_dir(root.as_fd(), &name)
            .map_err(|_| format!("`{folder}` is not a folder of the share folder"))
    }

    /// Closes every entry of the share folder to the accounts it was not opened to. A folder moved in keeps
    /// its mode (often readable by all): run after anything arrives.
    pub fn lock(&self) -> Result<(), String> {
        let root = self.open_root()?;
        for name in entries(root.as_fd())? {
            let st = match fs::statat(&root, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(st) => st,
                Err(_) => continue,
            };
            let kind = FileType::from_raw_mode(st.st_mode);
            if !matches!(kind, FileType::Directory | FileType::RegularFile)
                || st.st_mode & 0o007 == 0
            {
                continue;
            }
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
            if let Ok(fd) = fs::openat(&root, name.as_c_str(), flags, Mode::empty()) {
                let _ = fs::fchmod(&fd, Mode::from_raw_mode(st.st_mode & 0o7770));
            }
        }
        Ok(())
    }

    fn grants(&self, dir: &OwnedFd) -> Grants {
        let owner = rustix::process::geteuid().as_raw();
        let mut buf = [0u8; 4096];
        let Ok(n) = fs::fgetxattr(dir, ACL_ACCESS, &mut buf) else {
            return Grants::new();
        };
        parse_acl(&buf[..n])
            .into_iter()
            .filter(|(tag, _, id)| *tag == USER && *id != owner)
            .map(|(_, perm, id)| (id, perm & 2 != 0))
            .collect()
    }

    /// The folders that can be lent, each with the agents it is open to.
    pub fn list(&self) -> Result<Vec<Folder>, String> {
        self.lock()?;
        let root = self.open_root()?;
        let passwd = std::fs::read_to_string(&self.passwd).unwrap_or_default();
        let names: BTreeMap<u32, String> = passwd
            .lines()
            .filter_map(|l| {
                let mut f = l.split(':');
                let (user, uid) = (f.next()?, f.nth(1)?.parse().ok()?);
                Some((uid, agent_of_account(user)?))
            })
            .collect();
        let mut out = Vec::new();
        for name in entries(root.as_fd())? {
            let (Ok(folder), Ok(dir)) = (name.to_str(), open_dir(root.as_fd(), &name)) else {
                continue;
            };
            let agents = self
                .grants(&dir)
                .into_iter()
                .filter_map(|(uid, write)| {
                    let access = if write { Access::Rw } else { Access::Ro };
                    Some((names.get(&uid)?.clone(), access))
                })
                .collect();
            out.push((folder.to_owned(), agents));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// Opens `folder` to `agent` (or closes it, [`Access::None`]), over all that it holds.
    pub fn set(&self, folder: &str, agent: &str, access: Access) -> Result<(), String> {
        let user = account_of(agent).ok_or_else(|| format!("`{agent}` is not an agent's name"))?;
        let passwd = std::fs::read_to_string(&self.passwd).map_err(|e| e.to_string())?;
        let uid = uid_of(&passwd, &user).ok_or_else(|| {
            format!("the agent `{agent}` has no account yet: let it use a tool once, then retry")
        })?;
        self.lock()?;
        let root = self.open_root()?;
        let dir = self.open_folder(&root, folder)?;
        let mut grants = self.grants(&dir);
        match access {
            Access::None => grants.remove(&uid),
            a => grants.insert(uid, a == Access::Rw),
        };
        let mut seen = 0;
        self.apply(&dir, &grants, 0, &mut seen)
    }

    /// Writes the rights on `dir` and everything under it, taking back first what an agent owns.
    fn apply(
        &self,
        dir: &OwnedFd,
        grants: &Grants,
        depth: usize,
        seen: &mut usize,
    ) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("the folder is too deep".into());
        }
        let me = rustix::process::geteuid().as_raw();
        let acl = acl_for(me, grants, true);
        let set = |fd: &OwnedFd, name: &str, acl: &[u8]| {
            fs::fsetxattr(fd, name, acl, XattrFlags::empty())
                .map_err(|e| format!("cannot write the rights: {}", errno(e)))
        };
        set(dir, ACL_ACCESS, &acl)?;
        set(dir, ACL_DEFAULT, &acl)?;
        for name in entries(dir.as_fd())? {
            *seen += 1;
            if *seen > MAX_ENTRIES {
                return Err(format!("the folder holds more than {MAX_ENTRIES} entries"));
            }
            let shown = name.to_string_lossy().into_owned();
            let failed = |e: rustix::io::Errno| format!("{shown}: {}", errno(e));
            let st = fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(failed)?;
            match FileType::from_raw_mode(st.st_mode) {
                FileType::Directory => {
                    let mut child = open_dir(dir.as_fd(), &name).map_err(failed)?;
                    if st.st_uid != me {
                        child = take_back_dir(dir, &name, &child, st.st_mode)
                            .map_err(|e| format!("{shown}: {e}"))?;
                    }
                    self.apply(&child, grants, depth + 1, seen)?;
                }
                FileType::RegularFile => {
                    // A hard link may be a file of elsewhere: it gets a copy of its own here.
                    if st.st_uid != me || st.st_nlink > 1 {
                        take_back_file(dir, &name, st.st_mode)
                            .map_err(|e| format!("{shown}: {e}"))?;
                    }
                    let fd = fs::openat(
                        dir,
                        name.as_c_str(),
                        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                        Mode::empty(),
                    )
                    .map_err(failed)?;
                    let exec = st.st_mode & 0o100 != 0;
                    set(&fd, ACL_ACCESS, &acl_for(me, grants, exec))?;
                }
                // Links, sockets, pipes: nothing to open.
                _ => {}
            }
        }
        Ok(())
    }

    /// One request of the service: `{"op":"list"}` or `{"op":"set","folder":..,"agent":..,"access":..}`.
    pub fn handle(&self, line: &[u8]) -> Value {
        match self.run(line) {
            Ok(v) => v,
            Err(e) => json!({"ok": false, "error": e}),
        }
    }

    fn run(&self, line: &[u8]) -> Result<Value, String> {
        if line.len() > MAX_REQUEST_BYTES {
            return Err("the request is too long".into());
        }
        let v: Value = serde_json::from_slice(line).map_err(|_| "not a request".to_string())?;
        let field = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
        match field("op") {
            "list" => {}
            "set" => {
                let access = Access::parse(field("access")).ok_or("access is none, ro or rw")?;
                self.set(field("folder"), field("agent"), access)?;
            }
            _ => return Err("unknown request".into()),
        }
        let folders: Vec<Value> = self
            .list()?
            .into_iter()
            .map(|(name, agents)| {
                let agents: BTreeMap<String, &str> =
                    agents.into_iter().map(|(a, x)| (a, x.as_str())).collect();
                json!({"name": name, "agents": agents})
            })
            .collect();
        let shown = self.root.to_string_lossy();
        Ok(json!({"ok": true, "path": shown, "folders": folders}))
    }
}

/// Replaces a file by a copy owned by the caller (the content, and whether it runs).
fn take_back_file(dir: &OwnedFd, name: &CString, mode: u32) -> Result<(), String> {
    let from = fs::openat(
        dir,
        name.as_c_str(),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(|_| "cannot read it: the agent that made it removed your access".to_string())?;
    let tmp = temp_name();
    let to = fs::openat(
        dir,
        tmp.as_c_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )
    .map_err(errno)?;
    let copied = io::copy(&mut std::fs::File::from(from), &mut std::fs::File::from(to))
        .map_err(|e| e.to_string())
        .and_then(|_| {
            fs::chmodat(
                dir,
                tmp.as_c_str(),
                Mode::from_raw_mode(mode & 0o700),
                AtFlags::empty(),
            )
            .map_err(errno)?;
            fs::renameat(dir, tmp.as_c_str(), dir, name.as_c_str()).map_err(errno)
        });
    if copied.is_err() {
        let _ = fs::unlinkat(dir, tmp.as_c_str(), AtFlags::empty());
    }
    copied
}

/// Replaces a folder by one owned by the caller, its entries moved into it.
fn take_back_dir(
    parent: &OwnedFd,
    name: &CString,
    old: &OwnedFd,
    mode: u32,
) -> Result<OwnedFd, String> {
    let tmp = temp_name();
    fs::mkdirat(parent, tmp.as_c_str(), Mode::from_raw_mode(0o700)).map_err(errno)?;
    let new = open_dir(parent.as_fd(), &tmp).map_err(errno)?;
    for child in entries(old.as_fd())? {
        // Moving a folder writes in it: it must be ours first.
        let st = fs::statat(old, child.as_c_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(errno)?;
        if FileType::from_raw_mode(st.st_mode) == FileType::Directory
            && st.st_uid != rustix::process::geteuid().as_raw()
        {
            let inner = open_dir(old.as_fd(), &child).map_err(errno)?;
            take_back_dir(old, &child, &inner, st.st_mode)?;
        }
        fs::renameat(old, child.as_c_str(), &new, child.as_c_str()).map_err(errno)?;
    }
    fs::unlinkat(parent, name.as_c_str(), AtFlags::REMOVEDIR).map_err(errno)?;
    fs::renameat(parent, tmp.as_c_str(), parent, name.as_c_str()).map_err(errno)?;
    fs::fchmod(&new, Mode::from_raw_mode(mode & 0o070 | 0o700)).map_err(errno)?;
    Ok(new)
}

fn temp_name() -> CString {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    CString::new(format!(".neo-share-{}-{n}", std::process::id())).expect("no NUL")
}

/// The share folder of the person who runs the command: `~/neo-share`.
pub fn default_root(home: &Path) -> PathBuf {
    home.join("neo-share")
}
