//! Per-session workspaces and the confined file operations of the daemon.
//!
//! Every path a tool gives is resolved relative to the descriptor of the
//! session directory with `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS |
//! RESOLVE_NO_XDEV)`: the kernel itself refuses `..` escapes, absolute paths,
//! links leaving the directory and mount crossings, with no check-then-use
//! window. Before the kernel sees a path it is normalized lexically (`.` and
//! `..` segments are folded, a `..` above the root is refused), so no `..`
//! ever reaches a lookup.
//!
//! The implementation is Linux only; elsewhere every operation returns
//! [`FsError::Unsupported`] so the crate still builds on a development host.

use tokio_util::sync::CancellationToken;

/// Largest slice `read_file` returns per call.
pub const READ_MAX: usize = 256 * 1024;
/// Longest accepted path (the Linux `PATH_MAX`).
pub const PATH_MAX: usize = 4096;
/// Longest accepted name inside a path (the Linux `NAME_MAX`).
pub const NAME_MAX: usize = 255;
/// Files bigger than this are skipped by `search_files`.
pub const SEARCH_FILE_MAX: u64 = 2 * 1024 * 1024;
/// Files bigger than this are refused by `patch_file`.
pub const PATCH_FILE_MAX: u64 = 16 * 1024 * 1024;
/// Hits returned by one search.
pub const SEARCH_HITS_MAX: usize = 200;
/// Longest pattern accepted by a search.
pub const PATTERN_MAX: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("file tools are only supported on Linux")]
    Unsupported,
    #[error("not a regular file (special files are refused)")]
    SpecialFile,
    #[error("the file has several hard links (refused)")]
    HardLinked,
    #[error("name or path too long")]
    NameTooLong,
    #[error("workspace quota exceeded ({used} of {quota} bytes)")]
    QuotaExceeded { used: u64, quota: u64 },
    #[error("old_string was not found")]
    NoMatch,
    #[error("old_string matches {0} times; it must match exactly once")]
    MultipleMatches(usize),
    #[error("{0}")]
    InvalidArgument(String),
    #[error("no such file or directory")]
    NotFound,
    #[error("is a directory")]
    IsADirectory,
    #[error("not a directory")]
    NotADirectory,
    #[error("cancelled")]
    Cancelled,
    #[error("invalid session id")]
    InvalidSession,
    #[error(
        "path leaves the workspace: use a relative path, or `@root/...` for a folder declared to the tool daemon (deploy/neo-tools.service.d/roots.conf.example)"
    )]
    Escape,
    #[error("symbolic links are not followed here")]
    Symlink,
    /// A path of a host root the deny list refuses. The text names nothing.
    #[error("refused: sensitive path (credentials or private data)")]
    Sensitive,
    #[error("this folder is read-only")]
    ReadOnly,
    #[error("write budget of this folder exceeded; retry later")]
    RootBudget,
    #[error(
        "this read-only folder is not mounted read-only for the tool daemon: commands are refused there"
    )]
    RootNotEnforced,
    #[error("i/o error: {0}")]
    Io(String),
}

/// Cooperative stop: a cancelled token, or never.
#[derive(Debug, Clone, Default)]
pub struct Stop {
    token: Option<CancellationToken>,
    stopped: bool,
}

impl Stop {
    /// Never stops.
    pub fn none() -> Stop {
        Stop::default()
    }
    /// Already stopped: every operation that checks it gives up at once.
    pub fn cancelled() -> Stop {
        Stop {
            token: None,
            stopped: true,
        }
    }
    pub fn from_token(token: CancellationToken) -> Stop {
        Stop {
            token: Some(token),
            stopped: false,
        }
    }
    pub fn is_stopped(&self) -> bool {
        self.stopped || self.token.as_ref().is_some_and(|t| t.is_cancelled())
    }
    pub fn check(&self) -> Result<(), FsError> {
        if self.is_stopped() {
            Err(FsError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// A workspace key names a directory: `[A-Za-z0-9_-]{1,66}` (a session id, or `p_<profile>`: a profile
/// id has up to 64 characters).
pub fn valid_session_id(id: &str) -> bool {
    (1..=66).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// What identifies the state of a file for the read-before-write guard: its size, its
/// modification time and its inode. A file replaced or modified by anyone (a command, a host
/// tool) has another stamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub size: u64,
    pub mtime_ns: i128,
    pub ino: u64,
}

#[derive(Debug)]
pub struct ReadOut {
    pub text: String,
    /// Offset to pass to read on.
    pub next_offset: u64,
    /// Size of the file when it was read.
    pub size: u64,
    /// Some bytes were not valid UTF-8 and were replaced.
    pub lossy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Special,
}

#[derive(Debug)]
pub struct ListEntry {
    /// Path from the workspace root (lossy when the name is not UTF-8).
    pub path: String,
    pub non_utf8: bool,
    pub kind: EntryKind,
    pub size: u64,
}

#[derive(Debug)]
pub struct Listing {
    pub entries: Vec<ListEntry>,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct Hit {
    pub path: String,
    /// Line number; in [`SearchMode::Count`] the number of matching lines; 0 in the file modes.
    pub line: u64,
    pub text: String,
    /// A context line around a match (not a match itself).
    pub context: bool,
    /// Modification time, seconds since the epoch (only set by [`SearchMode::Names`]).
    pub mtime: i64,
}

/// What a search reports (`search_files`, `output_mode` and `target` of upstream).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    /// Matching lines (with context lines when asked).
    #[default]
    Lines,
    /// One entry per file that has a match.
    FilesWithMatch,
    /// One entry per file that has a match, with its number of matching lines.
    Count,
    /// File NAMES matching a glob (the file contents are not read).
    Names,
}

/// A search: the literal text (or regular expression) to look for, and how to report it.
#[derive(Debug, Clone, Default)]
pub struct SearchSpec {
    pub pattern: String,
    /// `pattern` is a regular expression (linear-time engine, bounded size) instead of a literal.
    pub regex: bool,
    pub icase: bool,
    /// Only files whose name (no `/` in the glob) or path (`/` in it) matches.
    pub glob: Option<String>,
    pub mode: SearchMode,
    /// Context lines before and after each match (at most [`CONTEXT_MAX`]).
    pub context: usize,
    /// Hits at most. `None`: [`SEARCH_HITS_MAX`].
    pub most: Option<usize>,
}

pub const CONTEXT_MAX: usize = 10;

/// Shell-style glob: `*` (not across `/`), `**` (across), `?`, `[abc]`, `[a-z]`, `[!x]`, `{a,b}`.
/// A glob without `/` is matched against the file name, one with `/` against the whole path.
pub fn glob_matches(glob: &str, path: &str) -> bool {
    let mut alts: Vec<String> = vec![glob.to_string()];
    // Brace expansion (at most 64 alternatives, no nesting).
    while let Some(i) = alts.iter().position(|a| a.contains('{')) {
        let a = alts.swap_remove(i);
        let (Some(open), Some(close)) = (a.find('{'), a.find('}')) else {
            alts.push(a.replace(['{', '}'], ""));
            continue;
        };
        if close < open || alts.len() > 64 {
            alts.push(a.replace(['{', '}'], ""));
            continue;
        }
        for part in a[open + 1..close].split(',') {
            alts.push(format!("{}{}{}", &a[..open], part, &a[close + 1..]));
        }
    }
    alts.iter().any(|g| {
        let subject = if g.contains('/') {
            path
        } else {
            path.rsplit('/').next().unwrap_or(path)
        };
        glob_one(g.as_bytes(), subject.as_bytes())
    })
}

fn glob_one(g: &[u8], t: &[u8]) -> bool {
    // Memoised on (glob index, text index): a state that was visited and did not match is never
    // explored again, so the work is bounded by len(glob) * len(text) whatever the pattern.
    fn rec(g: &[u8], t: &[u8], gi: usize, ti: usize, seen: &mut Vec<bool>) -> bool {
        let w = t.len() + 1;
        if std::mem::replace(&mut seen[gi * w + ti], true) {
            return false;
        }
        let Some(&c) = g.get(gi) else {
            return ti == t.len();
        };
        match c {
            b'*' => {
                let cross = g.get(gi + 1) == Some(&b'*');
                let mut n = gi;
                while g.get(n) == Some(&b'*') {
                    n += 1;
                }
                // `**/` also matches zero directories.
                if cross && g.get(n) == Some(&b'/') && rec(g, t, n + 1, ti, seen) {
                    return true;
                }
                if rec(g, t, n, ti, seen) {
                    return true;
                }
                let mut k = ti;
                while k < t.len() && (cross || t[k] != b'/') {
                    k += 1;
                    if rec(g, t, n, k, seen) {
                        return true;
                    }
                    if cross && t.get(k - 1) == Some(&b'/') && g.get(n) == Some(&b'/') {
                        // `**/` after a directory: the `/` is the one just consumed.
                        if rec(g, t, n + 1, k, seen) {
                            return true;
                        }
                    }
                }
                false
            }
            b'?' => ti < t.len() && t[ti] != b'/' && rec(g, t, gi + 1, ti + 1, seen),
            b'[' if ti < t.len() => match glob_class(g, gi, t[ti]) {
                Some((true, next)) => rec(g, t, next, ti + 1, seen),
                _ => false,
            },
            _ => ti < t.len() && t[ti] == c && rec(g, t, gi + 1, ti + 1, seen),
        }
    }
    let mut seen = vec![false; (g.len() + 1) * (t.len() + 1)];
    rec(g, t, 0, 0, &mut seen)
}

/// `[...]` at `g[at]`: whether `c` is in the class and the index after the `]`.
fn glob_class(g: &[u8], at: usize, c: u8) -> Option<(bool, usize)> {
    let mut i = at + 1;
    let negate = matches!(g.get(i), Some(b'!') | Some(b'^'));
    if negate {
        i += 1;
    }
    let start = i;
    let mut hit = false;
    while i < g.len() && (g[i] != b']' || i == start) {
        if g.get(i + 1) == Some(&b'-') && g.get(i + 2).is_some_and(|e| *e != b']') {
            hit |= g[i] <= c && c <= g[i + 2];
            i += 3;
        } else {
            hit |= g[i] == c;
            i += 1;
        }
    }
    if i >= g.len() {
        return None;
    }
    Some((hit != negate && c != b'/', i + 1))
}

#[derive(Debug)]
pub struct SearchOut {
    pub hits: Vec<Hit>,
    pub truncated: bool,
    /// Files not searched: too big, binary, or hard linked.
    pub skipped: usize,
}

/// Limits on the work of one search or tree walk.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const WALK_MAX_DEPTH: usize = 256;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const DIR_ENTRIES_MAX: usize = 20_000;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const SEARCH_FILES_MAX: usize = 5_000;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const SEARCH_BYTES_MAX: u64 = 64 * 1024 * 1024;

/// Most components of an accepted path. Well below `WALK_MAX_DEPTH`, so no
/// tree the file tools can build is too deep to measure, list or delete.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const PATH_COMPONENTS_MAX: usize = 128;

/// Splits `path` into normalized components: `.` and empty segments dropped,
/// `..` folded lexically. Refuses absolute paths, a `..` above the root, NUL
/// bytes and over-long or over-deep paths or names.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn normalize(path: &str) -> Result<Vec<&str>, FsError> {
    if path.len() > PATH_MAX {
        return Err(FsError::NameTooLong);
    }
    if path.contains('\0') {
        return Err(FsError::InvalidArgument(
            "path contains a NUL byte".to_string(),
        ));
    }
    if path.starts_with('/') {
        return Err(FsError::Escape);
    }
    let mut comps: Vec<&str> = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if comps.pop().is_none() {
                    return Err(FsError::Escape);
                }
            }
            c => {
                if c.len() > NAME_MAX {
                    return Err(FsError::NameTooLong);
                }
                if comps.len() >= PATH_COMPONENTS_MAX {
                    return Err(FsError::InvalidArgument(format!(
                        "path has more than {PATH_COMPONENTS_MAX} components"
                    )));
                }
                comps.push(c);
            }
        }
    }
    Ok(comps)
}

/// What the daemon says about one host root (never a path): its name, its mode and whether the
/// mount really is read-only for the daemon (`os_readonly`, from `statvfs`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RootInfo {
    pub name: String,
    pub mode: neo_core::roots::RootMode,
    pub os_readonly: bool,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{BytesOut, HostRoots, Workspace, WorkspaceRoot};

#[cfg(not(target_os = "linux"))]
mod stub;
#[cfg(not(target_os = "linux"))]
pub use stub::{BytesOut, HostRoots, Workspace, WorkspaceRoot};
