//! A command of this machine kept to what it is given: no network, only the listed files, no way to
//! signal or read the memory of other processes. Linux only (a user and network namespace, then
//! Landlock); elsewhere [`Sandbox::apply`] says it cannot, and the caller decides.
//!
//! What it does not stop: connecting to a Unix socket by its path (the file permissions decide), and
//! using the machine (processor, memory, disk of the writable folders).

use std::path::{Path, PathBuf};

/// The folders a sandboxed command may use.
#[derive(Debug, Clone, Default)]
pub struct Sandbox {
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
}

impl Sandbox {
    /// The system and the toolchains on the `PATH`, read only; nothing of the home but those.
    pub fn new() -> Sandbox {
        let mut read: Vec<PathBuf> = [
            "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt",
            "/proc", "/sys", "/dev", "/nix",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        read.extend(toolchains(
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            std::env::var_os("CARGO_HOME").map(PathBuf::from),
            std::env::var_os("RUSTUP_HOME").map(PathBuf::from),
        ));
        let write = [
            "/dev/null",
            "/dev/zero",
            "/dev/full",
            "/dev/random",
            "/dev/urandom",
            "/dev/shm",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        Sandbox { read, write }
    }

    /// Also readable.
    pub fn read(mut self, path: &Path) -> Sandbox {
        self.read.push(path.to_owned());
        self
    }

    /// Also readable and writable.
    pub fn write(mut self, path: &Path) -> Sandbox {
        self.write.push(path.to_owned());
        self
    }

    /// Whether commands can be confined here; `Err`: why not.
    pub fn check() -> Result<(), String> {
        let mut command = std::process::Command::new("/bin/sh");
        command
            .args(["-c", "exit 0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        Sandbox::new().apply(&mut command)?;
        match command.status() {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(format!("a confined command ended with {s}")),
            Err(e) => Err(format!(
                "this system does not let an ordinary user confine a command ({e})"
            )),
        }
    }

    /// The program `command` starts is confined. Folders that do not exist give nothing.
    #[cfg(target_os = "linux")]
    pub fn apply(&self, command: &mut std::process::Command) -> Result<(), String> {
        linux::apply(self, command)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn apply(&self, _command: &mut std::process::Command) -> Result<(), String> {
        Err("commands can only be confined on Linux".into())
    }
}

/// The folders of the programs found on the `PATH`, and of Rust, whose tools live in the home. Never
/// the home itself, nor a folder above it, nor the files where credentials are kept.
fn toolchains(
    path: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    cargo: Option<PathBuf>,
    rustup: Option<PathBuf>,
) -> Vec<PathBuf> {
    let holds_home = |p: &Path| home.is_some_and(|h| h.starts_with(p));
    let mut out = Vec::new();
    for dir in path.map(std::env::split_paths).into_iter().flatten() {
        if !dir.is_absolute() || holds_home(&dir) {
            continue;
        }
        // A toolchain unpacked in its own folder keeps its libraries beside `bin`.
        if dir.ends_with("bin") {
            if let Some(lib) = dir.parent().map(|p| p.join("lib")) {
                out.push(lib);
            }
        }
        out.push(dir);
    }
    if let Some(dir) = rustup.or_else(|| home.map(|h| h.join(".rustup"))) {
        out.push(dir);
    }
    if let Some(cargo) = cargo.or_else(|| home.map(|h| h.join(".cargo"))) {
        for part in ["bin", "registry", "git", "config.toml"] {
            out.push(cargo.join(part));
        }
    }
    out
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::process::CommandExt;
    use std::path::Path;

    use super::Sandbox;
    use crate::daemon::netns::{lo_up, write_file};

    const EXECUTE: u64 = 1 << 0;
    const WRITE_FILE: u64 = 1 << 1;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    const TRUNCATE: u64 = 1 << 14;
    const IOCTL_DEV: u64 = 1 << 15;
    /// To read, list and run.
    pub(crate) const READ: u64 = EXECUTE | READ_FILE | READ_DIR;
    /// The rights that make sense on a file, not on a folder.
    const ON_A_FILE: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
    const SCOPE_SIGNAL: u64 = 1 << 1;
    const VERSION_QUERY: u32 = 1;
    const RULE_PATH_BENEATH: u32 = 1;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    /// The version of Landlock of this kernel; 0: none.
    pub(crate) fn abi() -> i64 {
        // SAFETY: a query, no pointer is read.
        let v = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<RulesetAttr>(),
                0usize,
                VERSION_QUERY,
            )
        };
        v.max(0) as i64
    }

    /// Every access to files this version of Landlock knows: what is not granted afterwards is refused.
    pub(crate) fn all_rights(abi: i64) -> u64 {
        match abi {
            1 => (1 << 13) - 1,
            2 => (1 << 14) - 1,
            3 | 4 => (1 << 15) - 1,
            _ => (1 << 16) - 1,
        }
    }

    /// Rules that grant nothing yet; from version 6, no signal and no abstract socket out of the domain.
    pub(crate) fn empty_ruleset(abi: i64) -> Result<OwnedFd, String> {
        if abi < 1 {
            return Err("this kernel has no Landlock".into());
        }
        let attr = RulesetAttr {
            handled_access_fs: all_rights(abi),
            handled_access_net: 0,
            scoped: if abi >= 6 {
                SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL
            } else {
                0
            },
        };
        // SAFETY: `attr` is valid for the size given.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const RulesetAttr,
                std::mem::size_of::<RulesetAttr>(),
                0u32,
            )
        };
        if fd < 0 {
            return Err(format!("Landlock: {}", io::Error::last_os_error()));
        }
        // SAFETY: a new descriptor that nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    fn ruleset(sandbox: &Sandbox) -> Result<OwnedFd, String> {
        let abi = abi();
        let fd = empty_ruleset(abi)?;
        let grant = |paths: &[std::path::PathBuf], rights: u64| {
            for path in paths {
                if let Ok(at) = open_path(path) {
                    allow(&fd, &at, rights).map_err(|e| format!("{}: {e}", path.display()))?;
                }
            }
            Ok::<(), String>(())
        };
        grant(&sandbox.read, READ)?;
        grant(&sandbox.write, all_rights(abi))?;
        Ok(fd)
    }

    /// A reference to `path` (links followed), whatever its permissions.
    pub(crate) fn open_path(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_CLOEXEC)
            .open(path)
    }

    /// Grants `rights` on `at` and all it holds.
    pub(crate) fn allow(ruleset: &OwnedFd, at: &File, rights: u64) -> Result<(), String> {
        let folder = at.metadata().is_ok_and(|m| m.is_dir());
        let rights = if folder { rights } else { rights & ON_A_FILE };
        // SAFETY: both descriptors are open.
        unsafe { allow_raw(ruleset.as_raw_fd(), at.as_raw_fd(), rights) }
            .map_err(|e| format!("Landlock: {e}"))
    }

    /// Only a system call: usable between fork and exec.
    ///
    /// # Safety
    /// Both descriptors must be open.
    pub(crate) unsafe fn allow_raw(ruleset: RawFd, at: RawFd, rights: u64) -> io::Result<()> {
        let rule = PathBeneathAttr {
            allowed_access: rights,
            parent_fd: at,
        };
        let done = libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset,
            RULE_PATH_BENEATH,
            &rule as *const PathBeneathAttr,
            0u32,
        );
        if done != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// This process, and all it starts, for good. Only system calls: usable between fork and exec.
    ///
    /// # Safety
    /// `ruleset` must be an open ruleset.
    pub(crate) unsafe fn enter(ruleset: RawFd) -> io::Result<()> {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            || libc::syscall(libc::SYS_landlock_restrict_self, ruleset, 0u32) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn apply(
        sandbox: &Sandbox,
        command: &mut std::process::Command,
    ) -> Result<(), String> {
        let rules = ruleset(sandbox)?;
        // SAFETY: no argument, cannot fail.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        // Made before the fork: nothing is allocated after it.
        let uid_map = format!("{uid} {uid} 1").into_bytes();
        let gid_map = format!("{gid} {gid} 1").into_bytes();
        let confine = move || -> io::Result<()> {
            // SAFETY: system calls without pointers.
            if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) } != 0 {
                return Err(io::Error::last_os_error());
            }
            write_file(c"/proc/self/setgroups", b"deny")?;
            write_file(c"/proc/self/uid_map", &uid_map)?;
            write_file(c"/proc/self/gid_map", &gid_map)?;
            lo_up()?;
            // SAFETY: `rules` is an open ruleset.
            unsafe { enter(rules.as_raw_fd()) }
        };
        // SAFETY: the closure only makes system calls on data made before the fork.
        unsafe { command.pre_exec(confine) };
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_home_and_what_holds_it_are_never_readable_through_the_path() {
        let home = Path::new("/home/ada");
        let path =
            std::env::join_paths(["/home", "/", "/home/ada", "/home/ada/.local/bin"]).unwrap();
        let out = toolchains(Some(&path), Some(home), None, None);
        for never in [
            "/",
            "/home",
            "/home/ada",
            "/home/ada/.local",
            "/home/ada/.cargo",
        ] {
            assert!(!out.contains(&PathBuf::from(never)), "{never}");
        }
        assert!(out.contains(&PathBuf::from("/home/ada/.local/bin")));
        assert!(out.contains(&PathBuf::from("/home/ada/.cargo/registry")));
    }
}
