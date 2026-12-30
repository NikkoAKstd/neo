//! One MCP server kept from the others, though all of them run under the uid of the MCP daemon.
//!
//! Each process gets a Landlock domain of its own between fork and exec, for good and for all it
//! starts. No privilege and no namespace is needed. It can:
//! - write in its own folder (`HOME`, with its `TMPDIR` in it) and in the folders its policy adds;
//! - read what the daemon's account can read, or only the system and the folders of its policy, but
//!   never the state of the daemon (so the folder of another server), nor another cgroup than its own;
//! - not open the memory or the environment of a process out of its domain (Landlock refuses `ptrace`
//!   there), nor send it a signal (Linux 6.12), nor leave its cgroup or change its limits (cgroupfs
//!   is not writable).
//!
//! A filter of system calls closes what the shared uid still opens and Landlock does not see: the
//! limits of another process (`prlimit`), System V and POSIX queues and memory, the kernel's keyrings.
//!
//! What stays: a server that knows the path of a Unix socket made by another can connect to it, and it
//! can change the mode or the dates of files it can neither read nor write.

use crate::wire::McpIsolation;

/// The version of Landlock of this kernel; 0: none, or not Linux.
pub(super) fn landlock_version() -> i64 {
    #[cfg(target_os = "linux")]
    {
        crate::sandbox::linux::abi()
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// What this version of Landlock gives.
pub(super) fn level(landlock: i64) -> McpIsolation {
    match landlock {
        i64::MIN..=0 => McpIsolation::Shared,
        6.. if cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) => McpIsolation::Full,
        _ => McpIsolation::Partial,
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::{prepare, Wanted};

#[cfg(target_os = "linux")]
mod linux {
    use std::io;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::path::{Path, PathBuf};

    use crate::sandbox::linux::{
        all_rights, allow, allow_raw, empty_ruleset, enter, open_path, READ,
    };
    use crate::wire::McpFiles;

    /// What a server is started with.
    pub struct Wanted<'a> {
        /// The daemon's state directory (canonical): never granted, but for `home`.
        pub state_dir: &'a Path,
        pub home: &'a Path,
        pub program: &'a Path,
        pub cgroup: Option<&'a Path>,
        pub files: &'a McpFiles,
    }

    /// Where the kernel shows all processes, and all cgroups: only a part of each is granted.
    const PROC: &str = "/proc";
    const CGROUPS: &str = "/sys/fs/cgroup";
    /// Terminals of the same uid.
    const TERMINALS: &str = "/dev/pts";

    /// Never granted, nor a folder that holds one of them.
    fn reserved(state_dir: &Path) -> [&Path; 4] {
        [
            state_dir,
            Path::new(PROC),
            Path::new(CGROUPS),
            Path::new(TERMINALS),
        ]
    }

    /// Whether `path` (resolved) can be granted: neither in a reserved folder, nor above one.
    fn grantable(path: &Path, reserved: &[&Path]) -> bool {
        !reserved
            .iter()
            .any(|r| path.starts_with(r) || r.starts_with(path))
    }

    /// The largest folders and files that hold none of `reserved`, links left out (what they lead to is
    /// found under its own name).
    fn all_but(reserved: &[&Path]) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut open = vec![PathBuf::from("/")];
        while let Some(dir) = open.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if e.file_type().is_ok_and(|t| t.is_symlink()) {
                    continue;
                }
                let path = e.path();
                if grantable(&path, reserved) {
                    out.push(path);
                } else if !reserved.contains(&path.as_path()) {
                    open.push(path);
                }
            }
        }
        out
    }

    /// Read only, when the policy names its folders: what programs need to run.
    const SYSTEM: [&str; 10] = [
        "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix",
    ];
    const DEVICES: [&str; 5] = [
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/random",
        "/dev/urandom",
    ];

    /// The rules of one start, made before the fork.
    pub struct Domain {
        rules: OwnedFd,
        /// `/proc` shows every process of the uid: only its own folder there is granted.
        own_proc_only: bool,
    }

    /// `Err`: the daemon's code. The detail is logged here.
    pub fn prepare(landlock: i64, w: &Wanted<'_>) -> Result<Domain, &'static str> {
        let failed = |what: &Path, e: String| {
            eprintln!(
                "neo-toolrunner: cannot isolate an MCP server: {}: {e}",
                what.display()
            );
            "mcp_spawn_failed"
        };
        let rules = empty_ruleset(landlock).map_err(|e| failed(w.home, e))?;
        let all = all_rights(landlock);
        let reserved = reserved(w.state_dir);

        let home = open_path(w.home).map_err(|e| failed(w.home, e.to_string()))?;
        allow(&rules, &home, all).map_err(|e| failed(w.home, e))?;
        for d in DEVICES {
            if let Ok(at) = open_path(Path::new(d)) {
                allow(&rules, &at, all).map_err(|e| failed(Path::new(d), e))?;
            }
        }

        // The folders of the policy: checked on what was opened, so a link changed meanwhile
        // grants nothing else.
        let named = |list: &[String], rights: u64| {
            for p in list {
                let refused = |why: &str| {
                    eprintln!("neo-toolrunner: files of an MCP server refused: {p}: {why}");
                    "mcp_files_refused"
                };
                if !Path::new(p).is_absolute() {
                    return Err(refused("not an absolute path"));
                }
                let at = open_path(Path::new(p)).map_err(|e| refused(&e.to_string()))?;
                let real = std::fs::read_link(format!("/proc/self/fd/{}", at.as_raw_fd()))
                    .map_err(|e| refused(&e.to_string()))?;
                if !grantable(&real, &reserved) {
                    return Err(refused("holds what a server may never use"));
                }
                allow(&rules, &at, rights).map_err(|e| refused(&e))?;
            }
            Ok(())
        };
        named(&w.files.write, all)?;

        // A path that cannot be granted only gives less.
        let quietly = |path: &Path| {
            if let Ok(at) = open_path(path) {
                let _ = allow(&rules, &at, READ);
            }
        };
        match &w.files.read {
            None => all_but(&reserved).iter().for_each(|p| quietly(p)),
            Some(list) => {
                named(list, READ)?;
                SYSTEM.iter().for_each(|p| quietly(Path::new(p)));
                let sys = Path::new("/sys");
                all_but(&reserved)
                    .iter()
                    .filter(|p| p.starts_with(sys))
                    .for_each(|p| quietly(p));
                // The program itself, and the resolvers `/etc/resolv.conf` leads to.
                for p in [w.program, Path::new("/etc/resolv.conf")] {
                    if let Ok(real) = std::fs::canonicalize(p) {
                        if grantable(&real, &reserved) {
                            quietly(&real);
                        }
                    }
                }
            }
        }
        if let Some(cg) = w.cgroup.filter(|c| c.starts_with(CGROUPS)) {
            quietly(cg);
        }

        let own_proc_only = !proc_hides_the_others();
        if own_proc_only {
            for e in std::fs::read_dir(PROC).into_iter().flatten().flatten() {
                let process = e.file_name().as_encoded_bytes()[0].is_ascii_digit();
                if !process && !e.file_type().is_ok_and(|t| t.is_symlink()) {
                    quietly(&e.path());
                }
            }
        } else {
            quietly(Path::new(PROC));
        }
        Ok(Domain {
            rules,
            own_proc_only,
        })
    }

    impl Domain {
        /// Between fork and exec, last: system calls only, no allocation.
        pub fn enter(&self) -> io::Result<()> {
            // SAFETY: system calls on a static string and open descriptors.
            unsafe {
                if self.own_proc_only {
                    let own = libc::open(
                        c"/proc/self".as_ptr(),
                        libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
                    );
                    if own < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    allow_raw(self.rules.as_raw_fd(), own, READ)?;
                    libc::close(own);
                }
                enter(self.rules.as_raw_fd())?;
            }
            filter_calls()
        }
    }

    /// `/proc` mounted with `hidepid=ptraceable` (`ProtectProc=ptraceable` of the unit): a process only
    /// sees those of its own domain, its children included.
    fn proc_hides_the_others() -> bool {
        std::fs::read_to_string("/proc/self/mountinfo").is_ok_and(|m| hides_the_others(&m))
    }

    fn hides_the_others(mountinfo: &str) -> bool {
        // The last mount on `/proc` is the one that is seen.
        mountinfo
            .lines()
            .rfind(|l| l.split(' ').nth(4) == Some(PROC))
            .and_then(|l| l.split_once(" - "))
            .and_then(|(_, fs)| fs.split(' ').nth(2))
            .is_some_and(|options| {
                options
                    .split(',')
                    .any(|o| matches!(o, "hidepid=ptraceable" | "hidepid=4"))
            })
    }

    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;

    /// Calls that reach what belongs to the uid as a whole. They answer as on a kernel without them.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    const SHARED_BY_UID: [libc::c_long; 16] = [
        libc::SYS_shmget,
        libc::SYS_shmat,
        libc::SYS_shmctl,
        libc::SYS_semget,
        libc::SYS_semop,
        libc::SYS_semtimedop,
        libc::SYS_semctl,
        libc::SYS_msgget,
        libc::SYS_msgsnd,
        libc::SYS_msgrcv,
        libc::SYS_msgctl,
        libc::SYS_mq_open,
        libc::SYS_mq_unlink,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_keyctl,
    ];

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn filter_calls() -> io::Result<()> {
        const N: usize = SHARED_BY_UID.len();
        const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
        const EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
        const AT_LEAST: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
        const RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
        const fn op(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
            libc::sock_filter { code, jt, jf, k }
        }
        // seccomp_data: nr at 0, arch at 4, args at 16 (the low half first: little endian).
        // Positions: 0..=6 below, then the calls, then the three answers.
        const ALLOW: usize = 7 + N;
        const NO_CALL: usize = ALLOW + 1;
        const NOT_YOURS: usize = ALLOW + 2;
        const fn to(from: usize, at: usize) -> u8 {
            (at - from - 1) as u8
        }
        let mut code = [op(RETURN, libc::SECCOMP_RET_ALLOW, 0, 0); ALLOW + 3];
        code[0] = op(LOAD, 4, 0, 0);
        code[1] = op(EQUAL, ARCH, 0, to(1, NO_CALL));
        code[2] = op(LOAD, 0, 0, 0);
        // The x32 calls of x86_64, another numbering.
        code[3] = op(AT_LEAST, 0x4000_0000, to(3, NO_CALL), 0);
        code[4] = op(EQUAL, libc::SYS_prlimit64 as u32, 0, to(4, 7));
        code[5] = op(LOAD, 16, 0, 0);
        // Its own limits only (0: the caller).
        code[6] = op(EQUAL, 0, to(6, ALLOW), to(6, NOT_YOURS));
        for (i, nr) in SHARED_BY_UID.iter().enumerate() {
            code[7 + i] = op(EQUAL, *nr as u32, to(7 + i, NO_CALL), 0);
        }
        code[NO_CALL] = op(RETURN, libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32, 0, 0);
        code[NOT_YOURS] = op(RETURN, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32, 0, 0);
        let program = libc::sock_fprog {
            len: code.len() as u16,
            filter: code.as_mut_ptr(),
        };
        // SAFETY: `program` points to `code`, alive during the call.
        if unsafe {
            libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &program as *const libc::sock_fprog,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    fn filter_calls() -> io::Result<()> {
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_reserved_folder_what_it_holds_and_what_holds_it_are_never_granted() {
            let r = reserved(Path::new("/var/lib/neo-mcp"));
            for never in [
                "/",
                "/var",
                "/var/lib",
                "/var/lib/neo-mcp",
                "/var/lib/neo-mcp/servers/other",
                "/proc",
                "/proc/1",
                "/sys",
                "/sys/fs/cgroup/x",
                "/dev",
            ] {
                assert!(!grantable(Path::new(never), &r), "{never}");
            }
            for may in [
                "/srv",
                "/var/lib/neo-mcp-data",
                "/dev/shm",
                "/tmp",
                "/sys/class",
            ] {
                assert!(grantable(Path::new(may), &r), "{may}");
            }
        }

        #[test]
        fn the_default_reading_goes_around_the_reserved_folders() {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            let state = root.join("state");
            for d in ["state/servers", "beside"] {
                std::fs::create_dir_all(root.join(d)).unwrap();
            }
            std::os::unix::fs::symlink(&state, root.join("link")).unwrap();
            let r = reserved(&state);
            let all = all_but(&r);
            assert!(all.contains(&root.join("beside")));
            assert!(!all.contains(&root.join("link")));
            assert!(all.iter().all(|p| grantable(p, &r)));
            assert!(all.iter().any(|p| p == Path::new("/usr")));
        }

        #[test]
        fn a_proc_that_hides_the_other_domains_is_recognised() {
            let line = |o: &str| format!("36 25 0:21 / /proc rw,nosuid - proc proc {o}\n");
            assert!(hides_the_others(&line("rw,hidepid=ptraceable")));
            assert!(hides_the_others(&line("rw,hidepid=4,subset=pid")));
            assert!(!hides_the_others(&line("rw,hidepid=invisible")));
            assert!(!hides_the_others(&line("rw")));
            // The mount on top decides.
            assert!(!hides_the_others(&format!(
                "{}{}",
                line("rw,hidepid=4"),
                line("rw")
            )));
            assert!(!hides_the_others(""));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_follows_the_kernel() {
        assert_eq!(level(0), McpIsolation::Shared);
        assert_eq!(level(-1), McpIsolation::Shared);
        assert_eq!(level(1), McpIsolation::Partial);
        assert_eq!(level(5), McpIsolation::Partial);
        if cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) {
            assert_eq!(level(6), McpIsolation::Full);
            assert_eq!(level(99), McpIsolation::Full);
        }
    }
}
