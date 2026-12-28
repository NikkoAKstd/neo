//! Linux implementation: every lookup goes through `openat2` anchored at the
//! session directory descriptor.
//!
//! Safety argument, in short:
//! - reads and directory opens use `RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS |
//!   RESOLVE_NO_XDEV`: the kernel refuses anything that leaves the session
//!   directory, atomically with the lookup;
//! - tree walks open each child relative to its parent descriptor with
//!   `RESOLVE_NO_SYMLINKS`, so a directory swapped for a link mid-walk is
//!   refused, never followed;
//! - writes create a private temporary file in the already-opened parent and
//!   `rename` it over the target: the rename replaces the directory entry and
//!   never writes through an existing link, hard link or special file.

use std::collections::HashMap;
use std::ffi::CString;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use neo_core::profile_policy::RootGrant;
use neo_core::roots::{self, RootMode, RootSpec, Virtual};
use neo_core::sensitive;

use crate::client::{CODE_WORKSPACE_PREFIX, ENV_WORKSPACE_PREFIX};
use crate::intel::{Stamp, Visit};

use rustix::fd::{AsFd, BorrowedFd, OwnedFd};
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;

mod bytes;
pub use bytes::BytesOut;

use super::{
    normalize, valid_session_id, EntryKind, FsError, Hit, ListEntry, Listing, ReadOut, SearchMode,
    SearchOut, SearchSpec, Stop, CONTEXT_MAX, DIR_ENTRIES_MAX, PATCH_FILE_MAX, PATTERN_MAX,
    READ_MAX, SEARCH_BYTES_MAX, SEARCH_FILES_MAX, SEARCH_FILE_MAX, SEARCH_HITS_MAX, WALK_MAX_DEPTH,
};

/// Bytes of an ignore file read by the walk of the code index.
const IGNORE_FILE_MAX: u64 = 64 * 1024;

const RESOLVE: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_MAGICLINKS)
    .union(ResolveFlags::NO_XDEV);
const RESOLVE_NO_LINKS: ResolveFlags = RESOLVE.union(ResolveFlags::NO_SYMLINKS);

/// Longest text kept for one search hit.
const HIT_TEXT_MAX: usize = 200;
/// Deepest directory a search descends into.
const SEARCH_DEPTH_MAX: usize = 32;
/// Matches counted before giving up on the exact number.
const MATCH_COUNT_CAP: usize = 10_000;
/// Entries read from one directory when summing the usage.
const USAGE_ENTRIES_MAX: usize = 1_000_000;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn map(e: Errno) -> FsError {
    match e {
        Errno::NOENT => FsError::NotFound,
        Errno::ISDIR => FsError::IsADirectory,
        Errno::NOTDIR => FsError::NotADirectory,
        Errno::NAMETOOLONG => FsError::NameTooLong,
        Errno::XDEV => FsError::Escape,
        Errno::LOOP => FsError::Symlink,
        Errno::NXIO => FsError::SpecialFile,
        Errno::NOSYS => FsError::Unsupported,
        e => FsError::Io(e.to_string()),
    }
}

fn io_err(e: std::io::Error) -> FsError {
    match e.raw_os_error() {
        Some(n) => map(Errno::from_raw_os_error(n)),
        None => FsError::Io(e.to_string()),
    }
}

fn open_beneath(dir: BorrowedFd<'_>, rel: &str, flags: OFlags) -> Result<OwnedFd, FsError> {
    open_beneath_r(dir, rel, flags, RESOLVE)
}

/// Like [`open_beneath`] with the resolution flags of the caller: a host root adds
/// `RESOLVE_NO_SYMLINKS` (no link is ever followed there, inside or out).
fn open_beneath_r(
    dir: BorrowedFd<'_>,
    rel: &str,
    flags: OFlags,
    resolve: ResolveFlags,
) -> Result<OwnedFd, FsError> {
    match fs::openat2(dir, rel, flags | OFlags::CLOEXEC, Mode::empty(), resolve) {
        Err(Errno::NOSYS) => fallback_open_beneath(dir, rel, flags),
        r => r.map_err(map),
    }
}

/// Component-wise stand-in for `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS
/// | RESOLVE_NO_XDEV)`, used when the sandbox answers `ENOSYS`. It is stricter:
/// no link is followed at all (`O_NOFOLLOW` on every step), `..` is refused and
/// every opened step must stay on the device of `dir`.
fn fallback_open_beneath(
    dir: BorrowedFd<'_>,
    rel: &str,
    flags: OFlags,
) -> Result<OwnedFd, FsError> {
    let root_dev = fs::fstat(dir).map_err(map)?.st_dev;
    let comps: Vec<&str> = rel
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    if comps.contains(&"..") {
        return Err(FsError::Escape);
    }
    if comps.is_empty() {
        let fd = fs::openat(dir, ".", flags | OFlags::CLOEXEC, Mode::empty()).map_err(map)?;
        check_dev(&fd, root_dev)?;
        return Ok(fd);
    }
    let mut cur: Option<OwnedFd> = None;
    for (i, comp) in comps.iter().enumerate() {
        let last = i + 1 == comps.len();
        let parent = match &cur {
            Some(fd) => fd.as_fd(),
            None => dir,
        };
        let step = if last {
            flags | OFlags::CLOEXEC | OFlags::NOFOLLOW
        } else {
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW
        };
        let next = match fs::openat(parent, *comp, step, Mode::empty()) {
            Ok(fd) => fd,
            // O_DIRECTORY | O_NOFOLLOW on a link reports ENOTDIR: tell links apart.
            Err(Errno::NOTDIR) => {
                return match fs::statat(parent, *comp, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(st) if FileType::from_raw_mode(st.st_mode) == FileType::Symlink => {
                        Err(FsError::Symlink)
                    }
                    _ => Err(FsError::NotADirectory),
                }
            }
            Err(e) => return Err(map(e)),
        };
        check_dev(&next, root_dev)?;
        cur = Some(next);
    }
    cur.ok_or(FsError::Escape)
}

fn check_dev(fd: &OwnedFd, root_dev: u64) -> Result<(), FsError> {
    let st = fs::fstat(fd).map_err(map)?;
    if st.st_dev == root_dev {
        Ok(())
    } else {
        Err(FsError::Escape)
    }
}

/// Opens one child of an already opened directory, refusing links.
fn open_child(dir: BorrowedFd<'_>, name: &CString, flags: OFlags) -> Result<OwnedFd, FsError> {
    match fs::openat2(
        dir,
        name.as_c_str(),
        flags | OFlags::CLOEXEC,
        Mode::empty(),
        RESOLVE_NO_LINKS,
    ) {
        Err(Errno::NOSYS) => fs::openat(
            dir,
            name.as_c_str(),
            flags | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(map),
        r => r.map_err(map),
    }
}

fn or_dot(rel: &str) -> String {
    if rel.is_empty() {
        ".".to_string()
    } else {
        rel.to_string()
    }
}

fn rel_of(parts: &[&str]) -> String {
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

fn split_last<'a>(comps: &'a [&'a str]) -> Result<(&'a [&'a str], &'a str), FsError> {
    match comps.split_last() {
        Some((name, parent)) => Ok((parent, name)),
        None => Err(FsError::InvalidArgument(
            "path must name a file".to_string(),
        )),
    }
}

fn file_size(st: &fs::Stat) -> u64 {
    u64::try_from(st.st_size).unwrap_or(0)
}

/// Size of a regular, singly linked file; refuses everything else.
fn check_regular(fd: &OwnedFd) -> Result<u64, FsError> {
    let st = fs::fstat(fd).map_err(map)?;
    match FileType::from_raw_mode(st.st_mode) {
        FileType::RegularFile => {
            // `st_nlink` is u32 or u64 depending on the architecture.
            #[allow(clippy::useless_conversion)]
            let many_links = u64::from(st.st_nlink) > 1;
            if many_links {
                Err(FsError::HardLinked)
            } else {
                Ok(file_size(&st))
            }
        }
        FileType::Directory => Err(FsError::IsADirectory),
        _ => Err(FsError::SpecialFile),
    }
}

/// The stamp of an open file.
fn stamp_of(fd: &OwnedFd) -> Result<super::FileStamp, FsError> {
    let st = fs::fstat(fd).map_err(map)?;
    Ok(super::FileStamp {
        size: file_size(&st),
        mtime_ns: i128::from(st.st_mtime) * 1_000_000_000 + i128::from(st.st_mtime_nsec),
        ino: st.st_ino as u64,
    })
}

/// What a write would replace: `None` when the name is free.
fn stat_target(parent: BorrowedFd<'_>, name: &str) -> Result<Option<u64>, FsError> {
    match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => match FileType::from_raw_mode(st.st_mode) {
            FileType::RegularFile => {
                // `st_nlink` is u32 or u64 depending on the architecture.
                #[allow(clippy::useless_conversion)]
                let many_links = u64::from(st.st_nlink) > 1;
                if many_links {
                    Err(FsError::HardLinked)
                } else {
                    Ok(Some(file_size(&st)))
                }
            }
            FileType::Directory => Err(FsError::IsADirectory),
            FileType::Symlink => Err(FsError::Symlink),
            _ => Err(FsError::SpecialFile),
        },
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(map(e)),
    }
}

fn pread_all(fd: BorrowedFd<'_>, buf: &mut [u8], mut off: u64) -> Result<usize, FsError> {
    let mut done = 0;
    while done < buf.len() {
        match rustix::io::pread(fd, &mut buf[done..], off) {
            Ok(0) => break,
            Ok(n) => {
                done += n;
                off += n as u64;
            }
            Err(Errno::INTR) => {}
            Err(e) => return Err(map(e)),
        }
    }
    Ok(done)
}

/// Most entries one recursive delete removes, and its deepest level.
const TREE_DELETE_MAX: usize = 100_000;
const TREE_DELETE_DEPTH: usize = 64;

/// Empties `dir` (entries first, folders after their content). `comps` is the path of `dir`, to judge
/// the deny list of a host root on every entry.
fn remove_tree_rec(
    dir: BorrowedFd<'_>,
    comps: &[&str],
    depth: usize,
    left: &mut usize,
    stop: &Stop,
    host: bool,
) -> Result<usize, FsError> {
    if depth > TREE_DELETE_DEPTH {
        return Err(FsError::Io("directory tree too deep".to_string()));
    }
    let (names, capped) = read_names(dir, *left)?;
    if capped {
        return Err(FsError::Io("too many entries to delete".to_string()));
    }
    let mut removed = 0;
    for name in names {
        stop.check()?;
        if *left == 0 {
            return Err(FsError::Io("too many entries to delete".to_string()));
        }
        *left -= 1;
        let n = name.to_str().map_err(|_| {
            FsError::InvalidArgument("a name is not valid UTF-8; remove it by hand".into())
        })?;
        if host {
            let mut c: Vec<&str> = comps.to_vec();
            c.push(n);
            if sensitive::reason_of_components(&c).is_some() {
                return Err(FsError::Sensitive);
            }
        }
        let st = match fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(map(e)),
        };
        if FileType::from_raw_mode(st.st_mode) == FileType::Directory {
            let child = open_child(dir, &name, OFlags::RDONLY | OFlags::DIRECTORY)?;
            let mut sub: Vec<&str> = comps.to_vec();
            sub.push(n);
            removed += remove_tree_rec(child.as_fd(), &sub, depth + 1, left, stop, host)?;
            drop(child);
            fs::unlinkat(dir, name.as_c_str(), AtFlags::REMOVEDIR).map_err(map)?;
        } else {
            fs::unlinkat(dir, name.as_c_str(), AtFlags::empty()).map_err(map)?;
        }
        removed += 1;
    }
    Ok(removed)
}

/// Names of a directory, sorted, `.` and `..` excluded. Reopens `.` so the
/// read never shares an offset with another reader of the same descriptor.
fn read_names(dir: BorrowedFd<'_>, cap: usize) -> Result<(Vec<CString>, bool), FsError> {
    let fresh = open_beneath(dir, ".", OFlags::RDONLY | OFlags::DIRECTORY)?;
    let entries = Dir::read_from(&fresh).map_err(map)?;
    let mut names = Vec::new();
    let mut capped = false;
    for e in entries {
        let e = e.map_err(map)?;
        let n = e.file_name();
        let b = n.to_bytes();
        if b == b"." || b == b".." {
            continue;
        }
        if names.len() >= cap {
            capped = true;
            break;
        }
        names.push(n.to_owned());
    }
    names.sort();
    Ok((names, capped))
}

fn scan_usage(dir: BorrowedFd<'_>, depth: usize) -> Result<u64, FsError> {
    if depth > WALK_MAX_DEPTH {
        return Err(FsError::Io("directory tree too deep".to_string()));
    }
    let (names, capped) = read_names(dir, USAGE_ENTRIES_MAX)?;
    if capped {
        return Err(FsError::Io("too many entries in a directory".to_string()));
    }
    // Nothing is skipped silently: an entry that cannot be measured (a shell
    // may `chmod 000` a directory) fails the measure, so its bytes never
    // escape the quota. Only an entry that vanished meanwhile is ignored.
    let mut total = 0u64;
    for name in names {
        let st = match fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(unmeasurable(e)),
        };
        match FileType::from_raw_mode(st.st_mode) {
            FileType::RegularFile => total = total.saturating_add(file_size(&st)),
            FileType::Directory => {
                match open_child(dir, &name, OFlags::RDONLY | OFlags::DIRECTORY) {
                    Ok(child) => {
                        total = total.saturating_add(scan_usage(child.as_fd(), depth + 1)?)
                    }
                    Err(FsError::NotFound) => {}
                    Err(FsError::Io(_)) => {
                        return Err(FsError::Io(
                            "a directory of the workspace cannot be read, so its usage \
                             cannot be measured (fix its permissions)"
                                .to_string(),
                        ))
                    }
                    Err(e) => return Err(e),
                }
            }
            _ => {}
        }
    }
    Ok(total)
}

fn unmeasurable(e: Errno) -> FsError {
    FsError::Io(format!(
        "an entry of the workspace cannot be examined ({e}), so its usage cannot be \
         measured (fix its permissions)"
    ))
}

/// Below this depth, `remove_entry` moves a sub-directory up instead of
/// descending: the open descriptors and the recursion stay bounded whatever
/// the depth of the tree (a shell can build trees of any depth).
const REMOVE_HOIST_DEPTH: usize = 64;

/// Gives the owner full rights on a directory before it is opened, so a tree
/// whose modes were dropped (`chmod 000`) can still be removed. The mode is
/// changed through an `O_PATH` descriptor (no read right needed), never
/// through a name that could be swapped for a link.
fn repair_dir(parent: BorrowedFd<'_>, name: &CString, st: &fs::Stat) -> Result<(), FsError> {
    if st.st_mode & 0o700 == 0o700 {
        return Ok(());
    }
    let fd = open_child(parent, name, OFlags::PATH | OFlags::DIRECTORY)?;
    // `fchmod` refuses O_PATH descriptors; the magic link of the descriptor
    // names exactly the inode that was opened.
    let proc = format!("/proc/self/fd/{}", rustix::fd::AsRawFd::as_raw_fd(&fd));
    fs::chmod(proc.as_str(), Mode::from_raw_mode(0o700)).map_err(map)
}

/// Removes `name` under `parent`, never following a link, repairing the
/// modes of directories on the way. Works for trees of any depth.
fn remove_entry(parent: BorrowedFd<'_>, name: &CString) -> Result<(), FsError> {
    let st = match fs::statat(parent, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => st,
        Err(Errno::NOENT) => return Ok(()),
        Err(e) => return Err(map(e)),
    };
    if FileType::from_raw_mode(st.st_mode) != FileType::Directory {
        return fs::unlinkat(parent, name.as_c_str(), AtFlags::empty()).map_err(map);
    }
    repair_dir(parent, name, &st)?;
    let top = open_child(parent, name, OFlags::RDONLY | OFlags::DIRECTORY)?;
    // Each pass deletes what lies within REMOVE_HOIST_DEPTH levels and moves
    // the deeper sub-trees up into `top`; the next pass takes them on.
    loop {
        let (names, _) = read_names(top.as_fd(), usize::MAX)?;
        if names.is_empty() {
            break;
        }
        for n in names {
            remove_below(top.as_fd(), top.as_fd(), &n, 1)?;
        }
    }
    drop(top);
    fs::unlinkat(parent, name.as_c_str(), AtFlags::REMOVEDIR).map_err(map)
}

fn remove_below(
    top: BorrowedFd<'_>,
    dir: BorrowedFd<'_>,
    name: &CString,
    depth: usize,
) -> Result<(), FsError> {
    let st = match fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) => st,
        Err(Errno::NOENT) => return Ok(()),
        Err(e) => return Err(map(e)),
    };
    if FileType::from_raw_mode(st.st_mode) != FileType::Directory {
        return fs::unlinkat(dir, name.as_c_str(), AtFlags::empty()).map_err(map);
    }
    // Moving a directory to another parent needs write access to it too.
    repair_dir(dir, name, &st)?;
    if depth >= REMOVE_HOIST_DEPTH {
        return hoist(top, dir, name);
    }
    let child = open_child(dir, name, OFlags::RDONLY | OFlags::DIRECTORY)?;
    let (names, _) = read_names(child.as_fd(), usize::MAX)?;
    for n in names {
        remove_below(top, child.as_fd(), &n, depth + 1)?;
    }
    drop(child);
    fs::unlinkat(dir, name.as_c_str(), AtFlags::REMOVEDIR).map_err(map)
}

/// Moves the directory `name` of `dir` up into `top` under a fresh name.
fn hoist(top: BorrowedFd<'_>, dir: BorrowedFd<'_>, name: &CString) -> Result<(), FsError> {
    loop {
        let fresh = format!(
            ".neo-rm-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        match fs::renameat_with(
            dir,
            name.as_c_str(),
            top,
            fresh.as_str(),
            fs::RenameFlags::NOREPLACE,
        ) {
            Ok(()) => return Ok(()),
            Err(Errno::EXIST) => continue,
            Err(e) => return Err(map(e)),
        }
    }
}

type Usage = Arc<Mutex<Option<u64>>>;

/// Byte budget of the clone of a code session, unless the daemon's own quota is larger.
const CODE_QUOTA: u64 = 2 * 1024 * 1024 * 1024;

/// The directory that holds one sub-directory per session.
pub struct WorkspaceRoot {
    dir: OwnedFd,
    quota: u64,
    usage: Mutex<HashMap<String, Usage>>,
    host: HostRoots,
}

impl WorkspaceRoot {
    /// Opens (creating it private if needed) the directory that holds the
    /// session workspaces. `quota` is the byte budget of one workspace.
    pub fn open(path: &Path, quota: u64) -> Result<WorkspaceRoot, FsError> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(io_err)?;
        let dir = fs::open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(map)?;
        Ok(WorkspaceRoot {
            dir,
            quota,
            usage: Mutex::new(HashMap::new()),
            host: HostRoots::default(),
        })
    }

    /// Serves these host roots as well (`@name/...` paths). Without it, nothing of the host is
    /// reachable and every path is a workspace path.
    pub fn with_host_roots(mut self, host: HostRoots) -> WorkspaceRoot {
        self.host = host;
        self
    }

    pub fn host_infos(&self) -> Vec<super::RootInfo> {
        self.host.infos()
    }

    /// What a tool path designates: the workspace of the session (plain path, or
    /// `@workspace/...`) or a declared host root (`@name/...`). Returns the directory, the path
    /// relative to it, and the `@name` prefix to give back in listings. `@name` with no such root
    /// is an ordinary workspace path (`@types/node` of a JavaScript project).
    pub fn target(
        &self,
        session: &str,
        path: &str,
    ) -> Result<(Workspace, String, Option<String>), FsError> {
        self.target_in(session, path, None)
    }

    /// The root `name` as granted to one call: `None` when the daemon does not serve it;
    /// without `grants` the daemon's own list applies; with them, only the granted roots, in the
    /// stricter of the daemon's mode and the granted one. A root that is served but not granted is
    /// `Err(NotFound)`: not even a hint that it exists.
    fn granted(
        &self,
        name: &str,
        grants: Option<&[RootGrant]>,
    ) -> Result<Option<(&HostRoot, RootMode)>, FsError> {
        let Some(r) = self.host.get(name) else {
            return Ok(None);
        };
        match grants {
            None => Ok(Some((r, r.mode))),
            Some(g) => match g.iter().find(|x| x.name == name) {
                Some(x) => Ok(Some((r, r.mode.min(x.mode)))),
                None => Err(FsError::NotFound),
            },
        }
    }

    /// Like [`WorkspaceRoot::target`] for a call whose server granted only some roots
    /// (`hroots`): the daemon's list and the grants are intersected, the mode is the stricter.
    pub fn target_in(
        &self,
        session: &str,
        path: &str,
        grants: Option<&[RootGrant]>,
    ) -> Result<(Workspace, String, Option<String>), FsError> {
        match roots::split_virtual(path) {
            Virtual::Plain(p) => Ok((self.workspace(session)?, p.to_string(), None)),
            Virtual::Workspace(rel) => Ok((self.workspace(session)?, or_dot(rel), None)),
            Virtual::Root { name, rel } => match self.granted(name, grants)? {
                Some((r, mode)) => {
                    Ok((r.workspace_as(mode)?, or_dot(rel), Some(format!("@{name}"))))
                }
                None => Ok((self.workspace(session)?, path.to_string(), None)),
            },
        }
    }

    /// Whether a command may start in `cwd` with these grants: a root that is not granted is
    /// refused, and a root granted `ro` over a daemon root that is `rw` needs the read-only mount
    /// too (a command there could write). The rest of the checks stay in [`Self::cwd_dir`].
    pub fn check_cwd_grants(
        &self,
        cwd: Option<&str>,
        grants: Option<&[RootGrant]>,
    ) -> Result<(), FsError> {
        let Some(Virtual::Root { name, .. }) = cwd.map(roots::split_virtual) else {
            return Ok(());
        };
        match self.granted(name, grants)? {
            Some((r, mode)) if mode == RootMode::Ro && !r.os_readonly => {
                Err(FsError::RootNotEnforced)
            }
            _ => Ok(()),
        }
    }

    /// The directory a command starts in: the session workspace, or a folder of a host root
    /// (`cwd` = `@name[/rel]`). Refused: a sensitive folder, an escape, a link, a `ro` root the
    /// daemon cannot see mounted read-only (a command there could write).
    pub fn cwd_dir(&self, session: &str, cwd: Option<&str>) -> Result<OwnedFd, FsError> {
        let ws = match cwd.map(roots::split_virtual) {
            Some(Virtual::Root { name, rel }) => match self.host.get(name) {
                Some(r) => {
                    if r.mode == RootMode::Ro && !r.os_readonly {
                        return Err(FsError::RootNotEnforced);
                    }
                    let ws = r.workspace()?;
                    let comps = normalize(rel)?;
                    ws.guard(&comps)?;
                    return ws.open_dir(&comps);
                }
                None => return Err(FsError::NotFound),
            },
            Some(Virtual::Workspace(rel)) => {
                let ws = self.workspace(session)?;
                let comps = normalize(rel)?;
                return ws.open_dir(&comps);
            }
            Some(Virtual::Plain(p)) if !p.is_empty() => {
                let ws = self.workspace(session)?;
                let comps = normalize(p)?;
                return ws.open_dir(&comps);
            }
            _ => self.workspace(session)?,
        };
        ws.dir.try_clone().map_err(io_err)
    }

    /// The workspace of a session, created on first use (mode 0700).
    pub fn workspace(&self, session: &str) -> Result<Workspace, FsError> {
        if !valid_session_id(session) {
            return Err(FsError::InvalidSession);
        }
        match fs::mkdirat(&self.dir, session, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(map(e)),
        }
        let name = CString::new(session).map_err(|_| FsError::InvalidSession)?;
        let dir = open_child(self.dir.as_fd(), &name, OFlags::RDONLY | OFlags::DIRECTORY)?;
        let usage = lock(&self.usage)
            .entry(session.to_string())
            .or_default()
            .clone();
        Ok(Workspace {
            dir,
            // A clone and installed tools weigh more than the files of a conversation.
            quota: if [CODE_WORKSPACE_PREFIX, ENV_WORKSPACE_PREFIX]
                .iter()
                .any(|p| session.starts_with(p))
            {
                self.quota.max(CODE_QUOTA)
            } else {
                self.quota
            },
            usage,
            host: None,
        })
    }

    /// Deletes a session workspace without following any link. Missing is fine.
    pub fn drop_workspace(&self, session: &str) -> Result<(), FsError> {
        if !valid_session_id(session) {
            return Err(FsError::InvalidSession);
        }
        lock(&self.usage).remove(session);
        let name = CString::new(session).map_err(|_| FsError::InvalidSession)?;
        remove_entry(self.dir.as_fd(), &name)
    }

    /// Removes everything in the root that is not a well-named session
    /// directory (stray files, links, odd names). Returns how many entries.
    pub fn purge_orphans(&self) -> Result<usize, FsError> {
        let (names, _) = read_names(self.dir.as_fd(), usize::MAX)?;
        let mut removed = 0;
        for name in names {
            let valid_name = std::str::from_utf8(name.to_bytes()).is_ok_and(valid_session_id);
            let is_dir = fs::statat(self.dir.as_fd(), name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|st| FileType::from_raw_mode(st.st_mode) == FileType::Directory);
            if valid_name && is_dir {
                continue;
            }
            remove_entry(self.dir.as_fd(), &name)?;
            removed += 1;
        }
        Ok(removed)
    }
}

impl WorkspaceRoot {
    /// Migration from the per-session model (`docs/fr/contributing/notes/workspaces.md`): removes every entry that is
    /// not a workspace of a profile or a shared one (`keep_prefixes`: `p_`, `s_`). Idempotent: nothing is left to remove at
    /// the next start. Returns how many entries.
    pub fn purge_legacy_sessions(&self, keep_prefixes: &[&str]) -> Result<usize, FsError> {
        let (names, _) = read_names(self.dir.as_fd(), usize::MAX)?;
        let mut removed = 0;
        for name in names {
            if keep_prefixes
                .iter()
                .any(|p| name.to_bytes().starts_with(p.as_bytes()))
            {
                continue;
            }
            remove_entry(self.dir.as_fd(), &name)?;
            removed += 1;
        }
        Ok(removed)
    }

    /// Before the renaming the daemon's own folders in a workspace were named `.hermes-*`. The
    /// checkpoints and the kernel state are renamed; the Python environments are removed (their
    /// scripts hold absolute paths, and they are created again on first use). Never overwrites.
    pub fn adopt_old_names(&self) -> Result<usize, FsError> {
        const RENAMED: [(&str, &str); 2] = [
            (".hermes-checkpoints", ".neo-checkpoints"),
            (".hermes-kernel", ".neo-kernel"),
        ];
        let (names, _) = read_names(self.dir.as_fd(), usize::MAX)?;
        let mut done = 0;
        for name in names {
            let Ok(ws) = open_child(self.dir.as_fd(), &name, OFlags::RDONLY | OFlags::DIRECTORY)
            else {
                continue;
            };
            for (old, new) in RENAMED {
                if fs::renameat_with(&ws, old, &ws, new, fs::RenameFlags::NOREPLACE).is_ok() {
                    done += 1;
                }
            }
            let envs = c".hermes-envs".to_owned();
            if fs::statat(&ws, envs.as_c_str(), AtFlags::SYMLINK_NOFOLLOW).is_ok() {
                remove_entry(ws.as_fd(), &envs)?;
                done += 1;
            }
        }
        Ok(done)
    }
}

/// Rolling window of the bytes written to one host root.
const BUDGET_WINDOW: Duration = Duration::from_secs(3600);

struct Budget {
    since: Instant,
    written: u64,
}

/// What distinguishes a host root from a session workspace: no link is followed, the deny list
/// applies before every access, `ro` refuses every write, and the bytes written are budgeted
/// (a rolling hour) instead of measured (the folder is not the daemon's own).
struct HostPolicy {
    readonly: bool,
    limit: u64,
    budget: Arc<Mutex<Budget>>,
}

/// One session directory (or one host root), held by descriptor.
pub struct Workspace {
    dir: OwnedFd,
    quota: u64,
    usage: Usage,
    host: Option<HostPolicy>,
}

/// One declared root, opened once at start: the descriptor pins the directory whatever happens
/// to the path above it afterwards.
pub struct HostRoot {
    name: String,
    mode: RootMode,
    dir: OwnedFd,
    os_readonly: bool,
    limit: u64,
    budget: Arc<Mutex<Budget>>,
}

/// The roots this daemon serves (its own list, never the server's).
#[derive(Default)]
pub struct HostRoots {
    roots: Vec<HostRoot>,
}

impl HostRoots {
    /// Opens the declared roots. A root that cannot be served (missing, not a directory, a link
    /// to a system path, inside or around the workspaces) is skipped with a warning naming only
    /// the root's NAME. `limit`: bytes writable per root per hour.
    pub fn open(
        specs: &[RootSpec],
        limit: u64,
        workspaces: Option<&Path>,
    ) -> (HostRoots, Vec<String>) {
        let mut out = HostRoots::default();
        let mut warnings = Vec::new();
        if let Err(e) = roots::check_roots(specs) {
            warnings.push(format!("no root is served: {e}"));
            return (out, warnings);
        }
        let ws_canon = workspaces.and_then(|w| std::fs::canonicalize(w).ok());
        for spec in specs {
            let skip = |why: &str, w: &mut Vec<String>| {
                w.push(format!("root `{}` is not served: {why}", spec.name));
            };
            let Ok(canon) = std::fs::canonicalize(&spec.path) else {
                skip("the directory cannot be resolved", &mut warnings);
                continue;
            };
            let Some(canon_str) = canon.to_str() else {
                skip("its real path is not valid UTF-8", &mut warnings);
                continue;
            };
            if roots::is_forbidden_root_path(canon_str) {
                skip(
                    "its real path is a system or state directory",
                    &mut warnings,
                );
                continue;
            }
            if let Some(w) = &ws_canon {
                if canon.starts_with(w) || w.starts_with(&canon) {
                    skip("it overlaps the workspaces directory", &mut warnings);
                    continue;
                }
            }
            let dir = match fs::open(
                canon.as_path(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => fd,
                Err(e) => {
                    skip(&format!("cannot open it ({e})"), &mut warnings);
                    continue;
                }
            };
            let os_readonly = fs::fstatvfs(&dir)
                .map(|v| v.f_flag.contains(fs::StatVfsMountFlags::RDONLY))
                .unwrap_or(false);
            if spec.mode == RootMode::Ro && !os_readonly {
                warnings.push(format!(
                    "root `{}` is `ro` but its mount is writable for the daemon: file tools \
                     refuse writes, commands are refused there (add ReadOnlyPaths= or \
                     BindReadOnlyPaths= to the unit)",
                    spec.name
                ));
            }
            out.roots.push(HostRoot {
                name: spec.name.clone(),
                mode: spec.mode,
                dir,
                os_readonly,
                limit,
                budget: Arc::new(Mutex::new(Budget {
                    since: Instant::now(),
                    written: 0,
                })),
            });
        }
        (out, warnings)
    }

    pub fn infos(&self) -> Vec<super::RootInfo> {
        self.roots
            .iter()
            .map(|r| super::RootInfo {
                name: r.name.clone(),
                mode: r.mode,
                os_readonly: r.os_readonly,
            })
            .collect()
    }

    fn get(&self, name: &str) -> Option<&HostRoot> {
        self.roots.iter().find(|r| r.name == name)
    }
}

impl HostRoot {
    fn workspace(&self) -> Result<Workspace, FsError> {
        self.workspace_as(self.mode)
    }

    /// The root opened with `mode` (the stricter of the daemon's and a call's grant).
    fn workspace_as(&self, mode: RootMode) -> Result<Workspace, FsError> {
        Ok(Workspace {
            dir: self.dir.try_clone().map_err(io_err)?,
            quota: self.limit,
            usage: Arc::default(),
            host: Some(HostPolicy {
                readonly: mode == RootMode::Ro,
                limit: self.limit,
                budget: self.budget.clone(),
            }),
        })
    }
}

impl Workspace {
    /// The session directory, as opened (`shell_exec` enters it with `fchdir`).
    pub fn dir_fd(&self) -> BorrowedFd<'_> {
        self.dir.as_fd()
    }

    /// Forgets the cached usage: the next write measures the tree again.
    pub fn invalidate_usage(&self) {
        *lock(&self.usage) = None;
    }

    fn current_usage(&self, slot: &mut Option<u64>) -> Result<u64, FsError> {
        if let Some(u) = *slot {
            return Ok(u);
        }
        let u = scan_usage(self.dir.as_fd(), 0)?;
        *slot = Some(u);
        Ok(u)
    }

    /// Resolution flags of this directory: no link at all on a host root.
    fn resolve(&self) -> ResolveFlags {
        if self.host.is_some() {
            RESOLVE_NO_LINKS
        } else {
            RESOLVE
        }
    }

    fn open_dir(&self, parts: &[&str]) -> Result<OwnedFd, FsError> {
        open_beneath_r(
            self.dir.as_fd(),
            &rel_of(parts),
            OFlags::RDONLY | OFlags::DIRECTORY,
            self.resolve(),
        )
    }

    /// Host root only: the deny list, judged on the NORMALIZED components before anything is
    /// opened (`a/../.ssh/id_rsa` is `.ssh/id_rsa`; links are never followed, so a name cannot
    /// lead somewhere else than it says).
    fn guard(&self, comps: &[&str]) -> Result<(), FsError> {
        if self.host.is_some() && sensitive::reason_of_components(comps).is_some() {
            return Err(FsError::Sensitive);
        }
        Ok(())
    }

    fn check_writable(&self) -> Result<(), FsError> {
        match &self.host {
            Some(h) if h.readonly => Err(FsError::ReadOnly),
            _ => Ok(()),
        }
    }

    /// Host root only: counts `bytes` against the rolling-hour budget of the root.
    fn charge(&self, bytes: u64) -> Result<(), FsError> {
        let Some(h) = &self.host else {
            return Ok(());
        };
        let mut b = lock(&h.budget);
        if b.since.elapsed() >= BUDGET_WINDOW {
            b.since = Instant::now();
            b.written = 0;
        }
        let total = b.written.saturating_add(bytes);
        if total > h.limit {
            return Err(FsError::RootBudget);
        }
        b.written = total;
        Ok(())
    }

    /// Opens the parent directory, creating the missing levels (mode 0700).
    fn open_parent_creating(&self, parts: &[&str]) -> Result<OwnedFd, FsError> {
        match self.open_dir(parts) {
            Err(FsError::NotFound) => {}
            other => return other,
        }
        // Deepest existing ancestor, found one level at a time.
        let mut have = 0;
        let mut cur = self.open_dir(&[])?;
        for i in 1..=parts.len() {
            match self.open_dir(&parts[..i]) {
                Ok(fd) => {
                    cur = fd;
                    have = i;
                }
                Err(FsError::NotFound) => break,
                Err(e) => return Err(e),
            }
        }
        for part in &parts[have..] {
            let name = CString::new(*part)
                .map_err(|_| FsError::InvalidArgument("path contains a NUL byte".to_string()))?;
            let created = match fs::mkdirat(&cur, name.as_c_str(), Mode::from_raw_mode(0o700)) {
                Ok(()) => true,
                Err(Errno::EXIST) => false,
                Err(e) => return Err(map(e)),
            };
            // Created by us, or raced: either way never through a link.
            cur = open_child(cur.as_fd(), &name, OFlags::RDONLY | OFlags::DIRECTORY)?;
            if created && self.host.is_some() {
                // A host folder the human must be able to use too (group of the daemon).
                let _ = fs::fchmod(&cur, Mode::from_raw_mode(0o770));
            }
        }
        Ok(cur)
    }

    /// Writes `data` to a private temporary file next to the target and
    /// renames it into place.
    fn commit(
        &self,
        parent: &OwnedFd,
        name: &str,
        data: &[u8],
        mode: u32,
        stop: &Stop,
    ) -> Result<(), FsError> {
        let tmp = format!(
            ".neo-tmp-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let fd = fs::openat(
            parent,
            tmp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(map)?;
        let result = (|| {
            // The umask must not widen or narrow the mode.
            let _ = fs::fchmod(&fd, Mode::from_raw_mode(mode));
            let mut done = 0;
            while done < data.len() {
                stop.check()?;
                let end = (done + 1024 * 1024).min(data.len());
                match rustix::io::write(&fd, &data[done..end]) {
                    Ok(0) => return Err(FsError::Io("short write".to_string())),
                    Ok(n) => done += n,
                    Err(Errno::INTR) => {}
                    Err(e) => return Err(map(e)),
                }
            }
            stop.check()?;
            fs::renameat(parent, tmp.as_str(), parent, name).map_err(map)
        })();
        if result.is_err() {
            let _ = fs::unlinkat(parent, tmp.as_str(), AtFlags::empty());
        }
        result
    }

    /// Mode of the file a commit leaves: a session workspace keeps 0600; on a host root an
    /// existing file keeps its mode and a new one is 0660 (readable by the daemon's group).
    fn target_mode(&self, parent: &OwnedFd, name: &str) -> u32 {
        if self.host.is_none() {
            return 0o600;
        }
        match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st.st_mode & 0o777,
            Err(_) => 0o660,
        }
    }

    /// Creates or replaces a file atomically, creating the parent directories.
    pub fn write_atomic(&self, path: &str, data: &[u8], stop: &Stop) -> Result<(), FsError> {
        stop.check()?;
        self.check_writable()?;
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let (parent_parts, name) = split_last(&comps)?;
        let mut slot = lock(&self.usage);
        // A host root is not measured (it is not the daemon's own): its writes are budgeted.
        let used = if self.host.is_some() {
            0
        } else {
            self.current_usage(&mut slot)?
        };
        // Look before creating anything, so a refused write leaves no folders.
        let (existing, old_size) = match self.open_dir(parent_parts) {
            Ok(fd) => {
                let old = stat_target(fd.as_fd(), name)?.unwrap_or(0);
                (Some(fd), old)
            }
            Err(FsError::NotFound) => (None, 0),
            Err(e) => return Err(e),
        };
        let new_used = used
            .saturating_sub(old_size)
            .saturating_add(data.len() as u64);
        if self.host.is_none() && new_used > self.quota {
            return Err(FsError::QuotaExceeded {
                used,
                quota: self.quota,
            });
        }
        self.charge(data.len() as u64)?;
        let parent = match existing {
            Some(fd) => fd,
            None => self.open_parent_creating(parent_parts)?,
        };
        let mode = self.target_mode(&parent, name);
        self.commit(&parent, name, data, mode, stop)?;
        if self.host.is_none() {
            *slot = Some(new_used);
        }
        Ok(())
    }

    /// Replaces exactly one occurrence of `old` by `new` in a file.
    pub fn patch(&self, path: &str, old: &str, new: &str, stop: &Stop) -> Result<(), FsError> {
        stop.check()?;
        self.check_writable()?;
        if old.is_empty() {
            return Err(FsError::InvalidArgument(
                "old_string must not be empty".to_string(),
            ));
        }
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let (parent_parts, name) = split_last(&comps)?;
        // The usage lock covers the whole read-modify-write: the size we
        // subtract is the size of the file we replace, whatever other calls of
        // the session do meanwhile.
        let mut slot = lock(&self.usage);
        let used = if self.host.is_some() {
            0
        } else {
            self.current_usage(&mut slot)?
        };
        let parent = self.open_dir(parent_parts)?;
        let fd = fs::openat(
            &parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(map)?;
        let size = check_regular(&fd)?;
        if size > PATCH_FILE_MAX {
            return Err(FsError::InvalidArgument(
                "file too large to patch".to_string(),
            ));
        }
        let mut data = vec![0u8; size as usize];
        let got = pread_all(fd.as_fd(), &mut data, 0)?;
        data.truncate(got);

        // Budget first, assuming one replacement: a patch that cannot fit is
        // refused whatever it matches.
        let grow = (new.len() as u64).saturating_sub(old.len() as u64);
        if self.host.is_none() && used.saturating_add(grow) > self.quota {
            return Err(FsError::QuotaExceeded {
                used,
                quota: self.quota,
            });
        }
        let (count, first) = count_matches(&data, old.as_bytes());
        let at = match (count, first) {
            (0, _) | (_, None) => return Err(FsError::NoMatch),
            (1, Some(at)) => at,
            (n, _) => return Err(FsError::MultipleMatches(n)),
        };
        let mut out = Vec::with_capacity(data.len() - old.len() + new.len());
        out.extend_from_slice(&data[..at]);
        out.extend_from_slice(new.as_bytes());
        out.extend_from_slice(&data[at + old.len()..]);
        let new_used = used
            .saturating_sub(data.len() as u64)
            .saturating_add(out.len() as u64);
        if self.host.is_none() && new_used > self.quota {
            return Err(FsError::QuotaExceeded {
                used,
                quota: self.quota,
            });
        }
        self.charge(out.len() as u64)?;
        let mode = self.target_mode(&parent, name);
        self.commit(&parent, name, &out, mode, stop)?;
        if self.host.is_none() {
            *slot = Some(new_used);
        }
        Ok(())
    }

    /// Whether writes here are refused (a host root granted read-only).
    pub fn is_read_only(&self) -> bool {
        matches!(&self.host, Some(h) if h.readonly)
    }

    /// The stamp of a regular file, `None` when it does not exist.
    pub fn stamp(&self, path: &str) -> Result<Option<super::FileStamp>, FsError> {
        let comps = normalize(path)?;
        self.guard(&comps)?;
        match open_beneath_r(
            self.dir.as_fd(),
            &rel_of(&comps),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
            self.resolve(),
        ) {
            Ok(fd) => {
                check_regular(&fd)?;
                Ok(Some(stamp_of(&fd)?))
            }
            Err(FsError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The whole content of a regular file (at most `max` bytes, else `InvalidArgument`) and the
    /// stamp it had when read.
    pub fn read_whole(&self, path: &str, max: u64) -> Result<(Vec<u8>, super::FileStamp), FsError> {
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let fd = open_beneath_r(
            self.dir.as_fd(),
            &rel_of(&comps),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
            self.resolve(),
        )?;
        let size = check_regular(&fd)?;
        if size > max {
            return Err(FsError::InvalidArgument(format!(
                "file too large for this operation ({size} bytes, at most {max})"
            )));
        }
        let stamp = stamp_of(&fd)?;
        let mut data = vec![0u8; size as usize];
        let got = pread_all(fd.as_fd(), &mut data, 0)?;
        data.truncate(got);
        Ok((data, stamp))
    }

    /// Removes a regular file (never a directory, never through a link).
    pub fn remove_file(&self, path: &str, stop: &Stop) -> Result<(), FsError> {
        stop.check()?;
        self.check_writable()?;
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let (parent_parts, name) = split_last(&comps)?;
        let parent = self.open_dir(parent_parts)?;
        if stat_target(parent.as_fd(), name)?.is_none() {
            return Err(FsError::NotFound);
        }
        fs::unlinkat(&parent, name, AtFlags::empty()).map_err(map)?;
        self.invalidate_usage();
        Ok(())
    }

    /// Removes an EMPTY directory (never the workspace itself, never through a link).
    pub fn remove_dir(&self, path: &str, stop: &Stop) -> Result<(), FsError> {
        stop.check()?;
        self.check_writable()?;
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let (parent_parts, name) = split_last(&comps)?;
        let parent = self.open_dir(parent_parts)?;
        match fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) if FileType::from_raw_mode(st.st_mode) == FileType::Directory => {}
            Ok(st) if FileType::from_raw_mode(st.st_mode) == FileType::Symlink => {
                return Err(FsError::Symlink)
            }
            Ok(_) => return Err(FsError::NotADirectory),
            Err(Errno::NOENT) => return Err(FsError::NotFound),
            Err(e) => return Err(map(e)),
        }
        match fs::unlinkat(&parent, name, AtFlags::REMOVEDIR) {
            Ok(()) => {}
            Err(Errno::NOTEMPTY) => {
                return Err(FsError::InvalidArgument("the folder is not empty".into()))
            }
            Err(e) => return Err(map(e)),
        }
        self.invalidate_usage();
        Ok(())
    }

    /// Creates ONE folder (the parents are created when missing, like a write does). It must not exist.
    pub fn make_dir(&self, path: &str, stop: &Stop) -> Result<(), FsError> {
        stop.check()?;
        self.check_writable()?;
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let (parent_parts, name) = split_last(&comps)?;
        let parent = self.open_parent_creating(parent_parts)?;
        let cname = CString::new(name)
            .map_err(|_| FsError::InvalidArgument("path contains a NUL byte".to_string()))?;
        match fs::mkdirat(&parent, cname.as_c_str(), Mode::from_raw_mode(0o700)) {
            Ok(()) => {}
            Err(Errno::EXIST) => return Err(FsError::InvalidArgument("it already exists".into())),
            Err(e) => return Err(map(e)),
        }
        if self.host.is_some() {
            if let Ok(fd) = open_child(parent.as_fd(), &cname, OFlags::RDONLY | OFlags::DIRECTORY) {
                let _ = fs::fchmod(&fd, Mode::from_raw_mode(0o770));
            }
        }
        self.invalidate_usage();
        Ok(())
    }

    /// Renames or moves a file or folder inside the workspace (or root). Never replaces anything,
    /// never through a link; the source is the entry itself (a link is moved, not followed).
    pub fn rename(&self, from: &str, to: &str, stop: &Stop) -> Result<(), FsError> {
        stop.check()?;
        self.check_writable()?;
        let a = normalize(from)?;
        let b = normalize(to)?;
        self.guard(&a)?;
        self.guard(&b)?;
        let (ap, an) = split_last(&a)?;
        let (bp, bn) = split_last(&b)?;
        let src_parent = self.open_dir(ap)?;
        match fs::statat(&src_parent, an, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => {}
            Err(Errno::NOENT) => return Err(FsError::NotFound),
            Err(e) => return Err(map(e)),
        }
        let dst_parent = self.open_parent_creating(bp)?;
        match fs::renameat_with(&src_parent, an, &dst_parent, bn, fs::RenameFlags::NOREPLACE) {
            Ok(()) => {}
            Err(Errno::EXIST) | Err(Errno::NOTEMPTY) => {
                return Err(FsError::InvalidArgument(
                    "the destination already exists".into(),
                ))
            }
            Err(Errno::INVAL) => {
                return Err(FsError::InvalidArgument(
                    "a folder cannot be moved into itself".into(),
                ))
            }
            Err(e) => return Err(map(e)),
        }
        self.invalidate_usage();
        Ok(())
    }

    /// Removes a folder and everything in it. Links are unlinked, never followed; the walk is bounded
    /// (depth and entries) and refuses a tree it cannot finish rather than leaving it half done silently.
    pub fn remove_tree(&self, path: &str, stop: &Stop) -> Result<usize, FsError> {
        stop.check()?;
        self.check_writable()?;
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let (parent_parts, name) = split_last(&comps)?;
        let parent = self.open_dir(parent_parts)?;
        let cname = CString::new(name)
            .map_err(|_| FsError::InvalidArgument("path contains a NUL byte".to_string()))?;
        match fs::statat(&parent, cname.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) if FileType::from_raw_mode(st.st_mode) == FileType::Directory => {}
            Ok(_) => return Err(FsError::NotADirectory),
            Err(Errno::NOENT) => return Err(FsError::NotFound),
            Err(e) => return Err(map(e)),
        }
        let dir = open_child(parent.as_fd(), &cname, OFlags::RDONLY | OFlags::DIRECTORY)?;
        let mut left = TREE_DELETE_MAX;
        let guard_host = self.host.is_some();
        let res = remove_tree_rec(dir.as_fd(), &comps, 0, &mut left, stop, guard_host);
        drop(dir);
        self.invalidate_usage();
        let removed = res?;
        fs::unlinkat(&parent, cname.as_c_str(), AtFlags::REMOVEDIR).map_err(map)?;
        Ok(removed + 1)
    }

    /// Reads up to `limit` bytes from `offset` as text. The page ends on a
    /// UTF-8 boundary and its text never exceeds `budget` bytes.
    pub fn read(
        &self,
        path: &str,
        offset: u64,
        limit: usize,
        budget: usize,
    ) -> Result<ReadOut, FsError> {
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let fd = open_beneath_r(
            self.dir.as_fd(),
            &rel_of(&comps),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
            self.resolve(),
        )?;
        let size = check_regular(&fd)?;
        let budget = budget.max(8);
        if offset >= size {
            return Ok(ReadOut {
                text: String::new(),
                next_offset: size,
                size,
                lossy: false,
            });
        }
        let want = limit
            .min(READ_MAX)
            .min(usize::try_from(size - offset).unwrap_or(usize::MAX));
        let mut buf = vec![0u8; want];
        let got = pread_all(fd.as_fd(), &mut buf, offset)?;
        buf.truncate(got);
        let at_eof = offset + buf.len() as u64 >= size;

        // Do not cut a character in two at the end of the page.
        let mut tail = if at_eof { 0 } else { incomplete_tail(&buf) };
        if tail > 0 && tail == buf.len() {
            // The limit is smaller than one character: complete it so the
            // reader still makes progress.
            let need = utf8_len(buf[0]).saturating_sub(buf.len());
            let mut more = vec![0u8; need];
            let n = pread_all(fd.as_fd(), &mut more, offset + buf.len() as u64)?;
            buf.extend_from_slice(&more[..n]);
            tail = 0;
        }
        buf.truncate(buf.len() - tail);

        let (text, consumed, lossy) = decode(&buf, budget);
        Ok(ReadOut {
            text,
            next_offset: offset + consumed as u64,
            size,
            lossy,
        })
    }

    /// Lists a directory, `depth` levels deep (at most `max` entries), in
    /// name order. Links are listed, never followed.
    pub fn list(
        &self,
        path: &str,
        depth: u32,
        max: usize,
        stop: &Stop,
    ) -> Result<Listing, FsError> {
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let dir = self.open_dir(&comps)?;
        let mut out = Listing {
            entries: Vec::new(),
            truncated: false,
        };
        list_rec(
            dir.as_fd(),
            &comps.join("/"),
            depth.clamp(1, 8),
            max,
            stop,
            self.host.is_some(),
            &mut out,
        )?;
        Ok(out)
    }

    /// Literal search in a file or a tree. Skips links, special, hard linked,
    /// binary and big files; stops at [`SEARCH_HITS_MAX`] hits.
    pub fn search(
        &self,
        path: &str,
        pattern: &str,
        ignore_case: bool,
        stop: &Stop,
    ) -> Result<SearchOut, FsError> {
        self.search_with(
            path,
            &SearchSpec {
                pattern: pattern.to_string(),
                icase: ignore_case,
                ..SearchSpec::default()
            },
            stop,
        )
    }

    /// The files under `path`, for the code index: the rules of `.gitignore` and `.ignore` honoured (those of
    /// the folders above too), `.git`, `node_modules` and cargo target folders left out, no link followed, and
    /// the refusals of a search. `true`: the walk was cut.
    pub fn walk_sources(
        &self,
        path: &str,
        stop: &Stop,
        visit: &mut Visit<'_>,
    ) -> Result<bool, FsError> {
        stop.check()?;
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let mut walk = SourceWalk {
            host: self.host.is_some(),
            stop,
            visit,
            ignores: Vec::new(),
            entries: 0,
            truncated: false,
        };
        // Down to `path`, keeping the ignore rules met on the way.
        let mut dir = open_beneath_r(
            self.dir.as_fd(),
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY,
            self.resolve(),
        )?;
        let mut prefix = String::new();
        for (i, part) in comps.iter().enumerate() {
            walk.rules(dir.as_fd(), &prefix);
            prefix = join(&prefix, part);
            let name = CString::new(*part).map_err(|_| FsError::NotFound)?;
            let st =
                fs::statat(dir.as_fd(), name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(map)?;
            match FileType::from_raw_mode(st.st_mode) {
                FileType::Directory => {
                    dir = open_child(dir.as_fd(), &name, OFlags::RDONLY | OFlags::DIRECTORY)?;
                }
                // A file named by hand is read whatever the rules say.
                FileType::RegularFile if i + 1 == comps.len() => {
                    walk.file(dir.as_fd(), &name, &prefix, &st);
                    return Ok(false);
                }
                _ => return Err(FsError::SpecialFile),
            }
        }
        walk.dir(dir.as_fd(), &prefix, 0)?;
        Ok(walk.truncated)
    }

    /// The general search: literal or regular expression, glob filter, context lines, and the
    /// four reports of [`SearchMode`]. Same walk, same limits and same refusals as [`search`].
    pub fn search_with(
        &self,
        path: &str,
        spec: &SearchSpec,
        stop: &Stop,
    ) -> Result<SearchOut, FsError> {
        stop.check()?;
        if spec.pattern.is_empty() || spec.pattern.len() > PATTERN_MAX {
            return Err(FsError::InvalidArgument(format!(
                "pattern must be 1 to {PATTERN_MAX} bytes"
            )));
        }
        let matcher = if spec.mode == SearchMode::Names {
            Matcher::Literal(Vec::new())
        } else if spec.regex {
            // Linear-time engine (no backtracking, no look-around, no back-references), with a
            // bounded compiled size: a hostile pattern costs a bounded amount of time and memory.
            let re = regex::bytes::RegexBuilder::new(&spec.pattern)
                .case_insensitive(spec.icase)
                .size_limit(1 << 20)
                .dfa_size_limit(8 << 20)
                .nest_limit(64)
                .build()
                .map_err(|e| {
                    FsError::InvalidArgument(format!(
                        "invalid regular expression: {}",
                        e.to_string().lines().last().unwrap_or("syntax error")
                    ))
                })?;
            Matcher::Regex(re)
        } else if spec.icase {
            Matcher::LiteralNoCase(spec.pattern.as_bytes().to_ascii_lowercase())
        } else {
            Matcher::Literal(spec.pattern.as_bytes().to_vec())
        };
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let fd = open_beneath_r(
            self.dir.as_fd(),
            &rel_of(&comps),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
            self.resolve(),
        )?;
        let st = fs::fstat(&fd).map_err(map)?;
        let mut s = Searcher {
            host: self.host.is_some(),
            matcher,
            glob: spec.glob.clone(),
            mode: spec.mode,
            context: spec.context.min(CONTEXT_MAX),
            most: spec.most.unwrap_or(SEARCH_HITS_MAX),
            stop,
            out: SearchOut {
                hits: Vec::new(),
                truncated: false,
                skipped: 0,
            },
            files: 0,
            bytes: 0,
            done: false,
        };
        let prefix = comps.join("/");
        match FileType::from_raw_mode(st.st_mode) {
            FileType::Directory => s.walk_dir(fd.as_fd(), &prefix, 0)?,
            // By name, there is nothing to look for inside.
            FileType::RegularFile if spec.mode == SearchMode::Names => {
                let named = spec.glob.as_deref();
                if named.is_none_or(|g| super::glob_matches(g, &prefix)) {
                    s.push(Hit {
                        path: prefix,
                        line: 0,
                        text: String::new(),
                        context: false,
                        #[allow(clippy::unnecessary_cast)]
                        mtime: st.st_mtime as i64,
                    });
                }
            }
            FileType::RegularFile => s.search_fd(&fd, &prefix)?,
            _ => return Err(FsError::SpecialFile),
        }
        Ok(s.out)
    }
}

/// The walk of [`Workspace::walk_sources`].
struct SourceWalk<'a, 'v> {
    host: bool,
    stop: &'a Stop,
    visit: &'a mut Visit<'v>,
    ignores: Vec<Gitignore>,
    entries: usize,
    truncated: bool,
}

fn read_small(dir: BorrowedFd<'_>, name: &CString, max: u64) -> Option<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY;
    let fd = open_child(dir, name, flags).ok()?;
    let st = fs::fstat(&fd).ok()?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile || file_size(&st) > max {
        return None;
    }
    let mut data = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(std::fs::File::from(fd), max),
        &mut data,
    )
    .ok()?;
    Some(data)
}

fn walk_stamp(st: &fs::Stat) -> Stamp {
    #[allow(clippy::unnecessary_cast)]
    let (s, ns) = (st.st_mtime as i64, st.st_mtime_nsec as i64);
    Stamp {
        modified_ns: (s.max(0) as u128) * 1_000_000_000 + ns.max(0) as u128,
        size: file_size(st),
    }
}

impl SourceWalk<'_, '_> {
    /// The ignore rules written in `dir`, whose path from the workspace is `prefix`.
    fn rules(&mut self, dir: BorrowedFd<'_>, prefix: &str) -> bool {
        let mut b = GitignoreBuilder::new(prefix);
        let mut any = false;
        for name in [c".gitignore", c".ignore"] {
            let Some(data) = read_small(dir, &name.to_owned(), IGNORE_FILE_MAX) else {
                continue;
            };
            for line in String::from_utf8_lossy(&data).lines() {
                any |= b.add_line(None, line).is_ok();
            }
        }
        match b.build() {
            Ok(rules) if any => {
                self.ignores.push(rules);
                true
            }
            _ => false,
        }
    }

    /// The innermost rule that speaks of the path decides.
    fn ignored(&self, path: &str, is_dir: bool) -> bool {
        for rules in self.ignores.iter().rev() {
            let m = rules.matched(path, is_dir);
            if !m.is_none() {
                return m.is_ignore();
            }
        }
        false
    }

    fn file(&mut self, dir: BorrowedFd<'_>, name: &CString, path: &str, st: &fs::Stat) {
        let mut read = || read_small(dir, name, crate::intel::index::FILE_BYTES_MAX);
        (self.visit)(path, walk_stamp(st), &mut read);
    }

    fn dir(&mut self, dir: BorrowedFd<'_>, prefix: &str, depth: usize) -> Result<(), FsError> {
        if depth > SEARCH_DEPTH_MAX {
            self.truncated = true;
            return Ok(());
        }
        let (names, capped) = read_names(dir, DIR_ENTRIES_MAX)?;
        self.truncated |= capped;
        // A cargo target folder says what it is.
        if depth > 0 && names.iter().any(|n| n.as_c_str() == c"CACHEDIR.TAG") {
            return Ok(());
        }
        let pushed = self.rules(dir, prefix);
        for name in names {
            self.stop.check()?;
            self.entries += 1;
            if self.entries > SEARCH_FILES_MAX {
                self.truncated = true;
                break;
            }
            if matches!(name.to_bytes(), b".git" | b"node_modules") {
                continue;
            }
            let Ok(st) = fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            let path = join(prefix, &String::from_utf8_lossy(name.to_bytes()));
            if self.host && sensitive::is_sensitive_path(&path) {
                continue;
            }
            let kind = FileType::from_raw_mode(st.st_mode);
            if self.ignored(&path, kind == FileType::Directory) {
                continue;
            }
            match kind {
                FileType::Directory => {
                    if let Ok(child) = open_child(dir, &name, OFlags::RDONLY | OFlags::DIRECTORY) {
                        self.dir(child.as_fd(), &path, depth + 1)?;
                    }
                }
                FileType::RegularFile => self.file(dir, &name, &path, &st),
                _ => {}
            }
        }
        if pushed {
            self.ignores.pop();
        }
        Ok(())
    }
}

fn list_rec(
    dir: BorrowedFd<'_>,
    prefix: &str,
    depth_left: u32,
    max: usize,
    stop: &Stop,
    host: bool,
    out: &mut Listing,
) -> Result<(), FsError> {
    stop.check()?;
    let (names, capped) = read_names(dir, DIR_ENTRIES_MAX)?;
    if capped {
        out.truncated = true;
    }
    for name in names {
        if out.entries.len() >= max {
            out.truncated = true;
            return Ok(());
        }
        stop.check()?;
        let Ok(st) = fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) else {
            continue; // vanished meanwhile
        };
        let (kind, size) = match FileType::from_raw_mode(st.st_mode) {
            FileType::RegularFile => (EntryKind::File, file_size(&st)),
            FileType::Directory => (EntryKind::Dir, 0),
            FileType::Symlink => (EntryKind::Symlink, 0),
            _ => (EntryKind::Special, 0),
        };
        let non_utf8 = std::str::from_utf8(name.to_bytes()).is_err();
        let path = join(prefix, &String::from_utf8_lossy(name.to_bytes()));
        // Host root: a sensitive entry does not exist for the model (not even its name).
        if host && sensitive::is_sensitive_path(&path) {
            continue;
        }
        out.entries.push(ListEntry {
            path: path.clone(),
            non_utf8,
            kind,
            size,
        });
        if kind == EntryKind::Dir && depth_left > 1 {
            if let Ok(child) = open_child(dir, &name, OFlags::RDONLY | OFlags::DIRECTORY) {
                list_rec(child.as_fd(), &path, depth_left - 1, max, stop, host, out)?;
            }
            if out.truncated {
                return Ok(());
            }
        }
    }
    Ok(())
}

enum Matcher {
    Literal(Vec<u8>),
    /// Lowercased.
    LiteralNoCase(Vec<u8>),
    Regex(regex::bytes::Regex),
}

impl Matcher {
    fn is_match(&self, line: &[u8]) -> bool {
        match self {
            Matcher::Literal(p) => contains(line, p, false),
            Matcher::LiteralNoCase(p) => contains(line, p, true),
            Matcher::Regex(r) => r.is_match(line),
        }
    }
}

struct Searcher<'a> {
    /// Host root: sensitive entries are skipped without a word.
    host: bool,
    matcher: Matcher,
    glob: Option<String>,
    mode: SearchMode,
    context: usize,
    most: usize,
    stop: &'a Stop,
    out: SearchOut,
    files: usize,
    bytes: u64,
    done: bool,
}

impl Searcher<'_> {
    fn walk_dir(&mut self, dir: BorrowedFd<'_>, prefix: &str, depth: usize) -> Result<(), FsError> {
        if depth > SEARCH_DEPTH_MAX {
            self.out.truncated = true;
            return Ok(());
        }
        let (names, capped) = read_names(dir, DIR_ENTRIES_MAX)?;
        if capped {
            self.out.truncated = true;
        }
        for name in names {
            if self.done {
                return Ok(());
            }
            self.stop.check()?;
            let Ok(st) = fs::statat(dir, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            let path = join(prefix, &String::from_utf8_lossy(name.to_bytes()));
            if self.host && sensitive::is_sensitive_path(&path) {
                continue;
            }
            match FileType::from_raw_mode(st.st_mode) {
                FileType::Directory => {
                    if let Ok(child) = open_child(dir, &name, OFlags::RDONLY | OFlags::DIRECTORY) {
                        self.walk_dir(child.as_fd(), &path, depth + 1)?;
                    }
                }
                FileType::RegularFile => {
                    if let Some(g) = &self.glob {
                        if !super::glob_matches(g, &path) {
                            continue;
                        }
                    }
                    if self.mode == SearchMode::Names {
                        self.files += 1;
                        if self.files > SEARCH_FILES_MAX {
                            self.out.truncated = true;
                            self.done = true;
                            return Ok(());
                        }
                        self.push(Hit {
                            path,
                            line: 0,
                            text: String::new(),
                            context: false,
                            #[allow(clippy::unnecessary_cast)]
                            mtime: st.st_mtime as i64,
                        });
                        continue;
                    }
                    // Non-blocking and link-free, then judged on the opened file.
                    if let Ok(f) = open_child(
                        dir,
                        &name,
                        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
                    ) {
                        self.search_fd(&f, &path)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn search_fd(&mut self, fd: &OwnedFd, path: &str) -> Result<(), FsError> {
        let size = match check_regular(fd) {
            Ok(s) => s,
            Err(FsError::HardLinked) => {
                self.out.skipped += 1;
                return Ok(());
            }
            Err(_) => return Ok(()), // special file or directory: not searched
        };
        if size > SEARCH_FILE_MAX {
            self.out.skipped += 1;
            return Ok(());
        }
        if self.files >= SEARCH_FILES_MAX || self.bytes.saturating_add(size) > SEARCH_BYTES_MAX {
            self.out.truncated = true;
            self.done = true;
            return Ok(());
        }
        self.files += 1;
        self.bytes += size;
        let mut data = vec![0u8; size as usize];
        let got = pread_all(fd.as_fd(), &mut data, 0)?;
        data.truncate(got);
        if data.contains(&0) {
            self.out.skipped += 1;
            return Ok(());
        }
        let lines: Vec<&[u8]> = data.split(|b| *b == b'\n').collect();
        let matched: u64;
        if self.mode == SearchMode::FilesWithMatch {
            matched = u64::from(lines.iter().any(|l| self.matcher.is_match(l)));
        } else {
            let flags: Vec<bool> = lines.iter().map(|l| self.matcher.is_match(l)).collect();
            matched = flags.iter().filter(|f| **f).count() as u64;
            if self.mode == SearchMode::Lines {
                // Each match with `context` lines on both sides; overlapping windows are merged.
                let mut next = 0usize;
                for i in (0..lines.len()).filter(|i| flags[*i]) {
                    let from = i.saturating_sub(self.context).max(next);
                    let to = (i + self.context).min(lines.len() - 1);
                    for j in from..=to {
                        self.push(Hit {
                            path: path.to_string(),
                            line: j as u64 + 1,
                            text: cut_text(lines[j], HIT_TEXT_MAX),
                            context: !flags[j],
                            mtime: 0,
                        });
                    }
                    next = to + 1;
                    if self.done {
                        return Ok(());
                    }
                }
            }
        }
        if matched > 0 && matches!(self.mode, SearchMode::FilesWithMatch | SearchMode::Count) {
            self.push(Hit {
                path: path.to_string(),
                line: if self.mode == SearchMode::Count {
                    matched
                } else {
                    0
                },
                text: String::new(),
                context: false,
                mtime: 0,
            });
        }
        Ok(())
    }

    /// Adds a hit, or stops the search at the cap.
    fn push(&mut self, hit: Hit) {
        if self.out.hits.len() >= self.most {
            self.out.truncated = true;
            self.done = true;
        } else {
            self.out.hits.push(hit);
        }
    }
}

fn contains(hay: &[u8], needle: &[u8], icase: bool) -> bool {
    if needle.len() > hay.len() {
        return false;
    }
    if icase {
        hay.windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
    } else {
        hay.windows(needle.len()).any(|w| w == needle)
    }
}

/// A line as text, cut to `max` bytes on a character boundary.
fn cut_text(line: &[u8], max: usize) -> String {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let s = String::from_utf8_lossy(line);
    if s.len() <= max {
        return s.into_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Non-overlapping occurrences (counted up to a cap) and the first position.
fn count_matches(hay: &[u8], needle: &[u8]) -> (usize, Option<usize>) {
    let mut count = 0;
    let mut first = None;
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        match hay[i..].windows(needle.len()).position(|w| w == needle) {
            Some(p) => {
                first.get_or_insert(i + p);
                count += 1;
                if count >= MATCH_COUNT_CAP {
                    break;
                }
                i += p + needle.len();
            }
            None => break,
        }
    }
    (count, first)
}

/// Length of the UTF-8 sequence a lead byte starts (1 for anything else).
fn utf8_len(lead: u8) -> usize {
    match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 1,
    }
}

/// Number of trailing bytes that are the start of a character whose end is
/// missing (0 when the buffer ends on a boundary or on invalid bytes).
fn incomplete_tail(buf: &[u8]) -> usize {
    let n = buf.len();
    for back in 1..=3.min(n) {
        let b = buf[n - back];
        if b & 0xC0 == 0x80 {
            continue; // continuation byte: the lead is further back
        }
        return if utf8_len(b) > back { back } else { 0 };
    }
    0
}

/// Decodes `buf` lossily into at most `budget` bytes of text. Returns the
/// text, how many input bytes it accounts for, and whether any byte was
/// replaced.
fn decode(buf: &[u8], budget: usize) -> (String, usize, bool) {
    let mut out = String::new();
    let mut consumed = 0;
    let mut lossy = false;
    for chunk in buf.utf8_chunks() {
        let valid = chunk.valid();
        let room = budget - out.len();
        if valid.len() > room {
            let mut cut = room;
            while !valid.is_char_boundary(cut) {
                cut -= 1;
            }
            out.push_str(&valid[..cut]);
            return (out, consumed + cut, lossy);
        }
        out.push_str(valid);
        consumed += valid.len();
        let bad = chunk.invalid();
        if !bad.is_empty() {
            if out.len() + '\u{FFFD}'.len_utf8() > budget {
                return (out, consumed, lossy);
            }
            out.push('\u{FFFD}');
            consumed += bad.len();
            lossy = true;
        }
    }
    (out, consumed, lossy)
}

#[cfg(test)]
mod fallback_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn root(t: &tempfile::TempDir) -> OwnedFd {
        fs::open(
            t.path(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap()
    }

    #[test]
    fn dotdot_is_escape() {
        let t = tempfile::tempdir().unwrap();
        let d = root(&t);
        for p in ["..", "a/../..", "../x"] {
            assert!(matches!(
                fallback_open_beneath(d.as_fd(), p, OFlags::RDONLY),
                Err(FsError::Escape)
            ));
        }
    }

    #[test]
    fn symlinks_are_refused() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("real")).unwrap();
        std::fs::write(t.path().join("real/f"), b"x").unwrap();
        symlink("real", t.path().join("dirlink")).unwrap();
        symlink("real/f", t.path().join("filelink")).unwrap();
        let d = root(&t);
        assert!(matches!(
            fallback_open_beneath(d.as_fd(), "dirlink/f", OFlags::RDONLY),
            Err(FsError::Symlink)
        ));
        assert!(matches!(
            fallback_open_beneath(d.as_fd(), "filelink", OFlags::RDONLY),
            Err(FsError::Symlink)
        ));
    }

    #[test]
    fn nested_open_and_dot() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("a/b")).unwrap();
        std::fs::write(t.path().join("a/b/f"), b"hello").unwrap();
        let d = root(&t);
        let fd = fallback_open_beneath(d.as_fd(), "./a//b/f", OFlags::RDONLY).unwrap();
        let mut buf = [0u8; 5];
        assert_eq!(rustix::io::read(&fd, &mut buf).unwrap(), 5);
        assert_eq!(&buf, b"hello");
        let dot =
            fallback_open_beneath(d.as_fd(), ".", OFlags::RDONLY | OFlags::DIRECTORY).unwrap();
        assert!(Dir::read_from(&dot).is_ok());
        assert!(matches!(
            fallback_open_beneath(d.as_fd(), "a/nope", OFlags::RDONLY),
            Err(FsError::NotFound)
        ));
    }
}
