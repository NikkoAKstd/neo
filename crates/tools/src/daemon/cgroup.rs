//! cgroup v2 sub-cgroups that confine `shell_exec`.
//!
//! The daemon is started in a cgroup delegated to it (systemd `Delegate=yes`).
//! cgroup v2 forbids processes in a cgroup whose controllers are enabled for
//! its children ("no internal processes"), so at startup the daemon:
//! 1. moves itself into a `supervisor` child of its cgroup;
//! 2. enables `memory pids cpu` for the children of its cgroup;
//! 3. kills and removes the call cgroups a previous run left behind (a
//!    daemon killed mid-call leaves no orphan process past its restart).
//!
//! Each call then gets its own child cgroup with [`CgroupLimits`] (the MCP
//! daemon: one `mcp-<server>` child per stdio MCP server); it is
//! killed as a whole (`cgroup.kill`, Linux 5.14) and removed when the call
//! ends. Nothing here falls back to running unconfined: when the delegation
//! is not usable, the caller gets an error and `shell_exec` refuses to run.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use neo_core::call_limits::CallLimits;

/// Where the cgroup v2 hierarchy is mounted.
pub const CGROUP_MOUNT: &str = "/sys/fs/cgroup";
/// The child the daemon moves itself into.
pub const SUPERVISOR: &str = "supervisor";
/// Prefix of the per-call cgroups.
pub const CALL_PREFIX: &str = "call-";
/// Prefix of the per-server cgroups of the MCP daemon.
pub const MCP_PREFIX: &str = "mcp-";
/// Controllers the call cgroups need.
const CONTROLLERS: [&str; 3] = ["memory", "pids", "cpu"];
/// How long `remove` waits for the killed processes to be gone.
const REMOVE_WAIT: Duration = Duration::from_secs(5);
/// How long the daemon waits, at startup, for a process passing through its cgroup to leave.
const PASSER_WAIT: Duration = Duration::from_secs(5);

/// Resource limits of one call cgroup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CgroupLimits {
    /// `memory.max`, bytes (swap is disabled: `memory.swap.max = 0`).
    pub memory_max: u64,
    /// `pids.max`.
    pub pids_max: u64,
    /// CPU share in percent of one CPU (`cpu.max`, 100 ms period).
    pub cpu_percent: u64,
}

const MIB: u64 = 1024 * 1024;
/// Most memory a call gets when nobody chose.
const AUTO_MEMORY_MAX: u64 = 8 * 1024 * MIB;

/// What the daemon and its calls have together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// Bytes: the smallest of the machine's memory and the limits of the daemon's cgroups.
    pub memory: u64,
    /// The smallest `pids.max` above the calls.
    pub pids: Option<u64>,
    pub cpus: u64,
}

impl Room {
    /// Read from `base` (the cgroup holding the calls) up to `mount`.
    fn read(base: &Path, mount: &Path) -> Option<Room> {
        let info = read(Path::new("/proc/meminfo")).ok()?;
        let kib = info.lines().find_map(|l| {
            let v = l.strip_prefix("MemTotal:")?;
            v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()
        })?;
        let (mut memory, mut pids) = (kib * 1024, None);
        for dir in base.ancestors().take_while(|d| d.starts_with(mount)) {
            // "max" and an absent file (the root cgroup) are no limit.
            let limit = |f: &str| read(&dir.join(f)).ok()?.trim().parse::<u64>().ok();
            for l in [limit("memory.max"), limit("memory.high")]
                .into_iter()
                .flatten()
            {
                memory = memory.min(l);
            }
            pids = [pids, limit("pids.max")].into_iter().flatten().min();
        }
        Some(Room {
            memory,
            pids,
            cpus: std::thread::available_parallelism().map_or(1, |n| n.get() as u64),
        })
    }
}

impl CgroupLimits {
    /// The limits of a call nobody chose limits for: half of the memory and of the processors, and
    /// never less than the default. A small server keeps the default; a workstation can build.
    pub fn auto(room: &Room) -> CgroupLimits {
        let least = CgroupLimits::default();
        let memory_max = (room.memory / 2).clamp(least.memory_max, AUTO_MEMORY_MAX);
        // One per 8 MiB, and a quarter of what the service has (4 calls at once).
        let pids = (memory_max / (8 * MIB)).min(room.pids.map_or(u64::MAX, |p| p / 4));
        CgroupLimits {
            memory_max,
            pids_max: pids.max(least.pids_max),
            cpu_percent: (room.cpus * 50).max(least.cpu_percent),
        }
    }

    /// With what the server asks for (`tools.limits`, 0: unchanged), within `room`.
    pub fn with(self, asked: &CallLimits, room: Option<&Room>) -> CgroupLimits {
        let or = |v: u64, own: u64| if v == 0 { own } else { v };
        CgroupLimits {
            memory_max: or(asked.memory_mb.saturating_mul(MIB), self.memory_max)
                .min(room.map_or(u64::MAX, |r| r.memory)),
            pids_max: or(asked.processes, self.pids_max),
            cpu_percent: or(asked.cpu_percent, self.cpu_percent),
        }
    }
}

/// The limits of the calls of one daemon: its own, and what bounds them.
#[derive(Debug, Clone, Copy, Default)]
pub struct CallCaps {
    own: CgroupLimits,
    room: Option<Room>,
}

impl CallCaps {
    /// Chosen from what the daemon has; the default where that cannot be read.
    pub fn of(cgroups: Option<&Delegation>) -> CallCaps {
        let room = cgroups.and_then(|d| Room::read(&d.base, Path::new(CGROUP_MOUNT)));
        CallCaps {
            own: room.as_ref().map(CgroupLimits::auto).unwrap_or_default(),
            room,
        }
    }

    pub fn limits(&self, asked: Option<&CallLimits>) -> CgroupLimits {
        self.own
            .with(&asked.copied().unwrap_or_default(), self.room.as_ref())
    }

    /// What a call killed for its memory is told. The model repeats it to the person, who must learn
    /// that the limit is a setting of neo.
    pub fn over_memory(&self, limits: &CgroupLimits, what: &str) -> String {
        let mut s = format!(
            "[the memory limit ({} MiB) was exceeded: the {what} was killed. neo sets this limit; an \
             administrator can raise it with `tools.limits.memory_mb` in config.yaml",
            limits.memory_max / MIB
        );
        if let Some(r) = &self.room {
            s.push_str(&format!(
                ", up to the {} MiB of the tool service",
                r.memory / MIB
            ));
        }
        s + "]"
    }

    /// The same for processes that could not start.
    pub fn over_processes(limits: &CgroupLimits) -> String {
        format!(
            "[the process limit ({}) was reached: some processes could not start. neo sets this \
             limit; an administrator can raise it with `tools.limits.processes` in config.yaml]",
            limits.pids_max
        )
    }
}

impl Default for CgroupLimits {
    /// `MemoryMax` 256 MiB, `TasksMax` 64, `CPUQuota` 100 %: the least a call gets.
    fn default() -> Self {
        CgroupLimits {
            memory_max: 256 * 1024 * 1024,
            pids_max: 64,
            cpu_percent: 100,
        }
    }
}

/// Runs `enable` again while the kernel answers EBUSY: another process is in the cgroup. In a pod,
/// the readiness probe is started in the container's cgroup, possibly at this very moment; it is
/// gone a few milliseconds later. Without this wait, commands stayed refused until a restart.
fn when_empty(wait: Duration, mut enable: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let end = Instant::now() + wait;
    loop {
        match enable() {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r,
        }
    }
}

fn write(path: &Path, value: &str) -> io::Result<()> {
    fs::write(path, value)
}

fn read(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

/// Value of `key` in a flat-keyed cgroup file (`cgroup.events`, `*.events`).
fn keyed(path: &Path, key: &str) -> Option<u64> {
    let text = read(path).ok()?;
    text.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        (it.next() == Some(key))
            .then(|| it.next()?.parse().ok())
            .flatten()
    })
}

/// `usage_usec` of a `cpu.stat` text: CPU time used by the cgroup and its
/// descendants, microseconds.
pub fn parse_usage_usec(stat: &str) -> Option<u64> {
    stat.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        (it.next() == Some("usage_usec"))
            .then(|| it.next()?.parse().ok())
            .flatten()
    })
}

/// The cgroup this process belongs to (cgroup v2 only).
fn own_cgroup() -> Result<PathBuf, String> {
    let text = read(Path::new("/proc/self/cgroup"))
        .map_err(|e| format!("cannot read /proc/self/cgroup: {e}"))?;
    let rel = text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .ok_or("cgroup v2 is not in use (no unified hierarchy entry)")?;
    let rel = rel.trim_start_matches('/');
    if rel.contains("..") {
        return Err("unexpected cgroup path".to_string());
    }
    Ok(Path::new(CGROUP_MOUNT).join(rel))
}

/// A cgroup in which the daemon may create call cgroups: controllers enabled
/// for its children, no process of its own.
#[derive(Debug, Clone)]
pub struct Delegation {
    base: PathBuf,
}

impl Delegation {
    /// Production setup, from the cgroup the daemon was started in: moves
    /// this process into `supervisor`, then prepares the cgroup with
    /// [`Delegation::at`]. Idempotent: called again from `supervisor`, it
    /// works on the parent.
    pub fn setup_own() -> Result<Delegation, String> {
        let mut base = own_cgroup()?;
        if base.file_name().is_some_and(|n| n == SUPERVISOR) {
            base.pop();
        } else {
            let sup = base.join(SUPERVISOR);
            match fs::create_dir(&sup) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("cannot create the supervisor cgroup: {e}")),
            }
            // The whole process (every thread) moves.
            write(&sup.join("cgroup.procs"), &std::process::id().to_string())
                .map_err(|e| format!("cannot move the daemon into its supervisor cgroup: {e}"))?;
        }
        Delegation::at(&base)
    }

    /// Uses `base` (which must hold no process) for call cgroups: enables
    /// `memory pids cpu` for its children, then kills and removes any call
    /// cgroup left there by a previous run.
    pub fn at(base: &Path) -> Result<Delegation, String> {
        let available = read(&base.join("cgroup.controllers"))
            .map_err(|e| format!("not a usable cgroup v2 directory: {e}"))?;
        for c in CONTROLLERS {
            if !available.split_whitespace().any(|a| a == c) {
                return Err(format!(
                    "the cgroup controller `{c}` is not delegated to the daemon"
                ));
            }
        }
        if !base.join("cgroup.kill").exists() {
            return Err("cgroup.kill is missing (Linux 5.14 or later is required)".to_string());
        }
        let enable = CONTROLLERS
            .iter()
            .map(|c| format!("+{c}"))
            .collect::<Vec<_>>()
            .join(" ");
        let control = base.join("cgroup.subtree_control");
        when_empty(PASSER_WAIT, || write(&control, &enable)).map_err(|e| {
            format!("cannot enable the cgroup controllers (is a process left in the daemon's cgroup?): {e}")
        })?;
        let d = Delegation {
            base: base.to_path_buf(),
        };
        d.reap_stale()?;
        Ok(d)
    }

    /// The cgroup that holds the call cgroups.
    pub fn base(&self) -> &Path {
        &self.base
    }

    /// Creates the cgroup of one call.
    pub fn create(&self, name: &str, limits: &CgroupLimits) -> io::Result<Cgroup> {
        Cgroup::create(&self.base, &format!("{CALL_PREFIX}{name}"), limits)
    }

    /// Creates the cgroup `mcp-<server>` of one stdio MCP server. One left
    /// behind under that name (its removal timed out) is killed and removed
    /// first.
    pub fn create_mcp(&self, server: &str, limits: &CgroupLimits) -> io::Result<Cgroup> {
        let name = format!("{MCP_PREFIX}{server}");
        match Cgroup::create(&self.base, &name, limits) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let stale = Cgroup {
                    path: self.base.join(&name),
                };
                stale.kill_all()?;
                stale.remove()?;
                Cgroup::create(&self.base, &name, limits)
            }
            other => other,
        }
    }

    fn reap_stale(&self) -> Result<(), String> {
        let entries = fs::read_dir(&self.base).map_err(|e| format!("cannot list cgroups: {e}"))?;
        for e in entries.flatten() {
            let name = e.file_name();
            let is_call = name
                .to_str()
                .is_some_and(|n| n.starts_with(CALL_PREFIX) || n.starts_with(MCP_PREFIX));
            if is_call && e.file_type().is_ok_and(|t| t.is_dir()) {
                let cg = Cgroup { path: e.path() };
                cg.kill_all()
                    .and_then(|()| cg.remove())
                    .map_err(|err| format!("cannot remove a stale call cgroup: {err}"))?;
            }
        }
        Ok(())
    }
}

/// One call cgroup.
#[derive(Debug)]
pub struct Cgroup {
    path: PathBuf,
}

impl Cgroup {
    /// Creates `parent/name` with `limits`. Fails if it already exists.
    pub fn create(parent: &Path, name: &str, limits: &CgroupLimits) -> io::Result<Cgroup> {
        let path = parent.join(name);
        fs::create_dir(&path)?;
        let cg = Cgroup { path };
        let set = || -> io::Result<()> {
            write(&cg.path.join("memory.max"), &limits.memory_max.to_string())?;
            // Without swap the memory limit is a hard limit; absent when the
            // kernel has no swap accounting.
            match write(&cg.path.join("memory.swap.max"), "0") {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                other => other?,
            }
            // An out-of-memory kill takes the whole call, not one process.
            write(&cg.path.join("memory.oom.group"), "1")?;
            write(&cg.path.join("pids.max"), &limits.pids_max.to_string())?;
            write(
                &cg.path.join("cpu.max"),
                &format!("{} 100000", limits.cpu_percent.max(1) * 1000),
            )
        };
        if let Err(e) = set() {
            let _ = fs::remove_dir(&cg.path);
            return Err(e);
        }
        Ok(cg)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `cgroup.procs` of this cgroup, for a child to join it before exec.
    pub fn procs_file(&self) -> PathBuf {
        self.path.join("cgroup.procs")
    }

    /// Kills every process of the cgroup, descendants included.
    pub fn kill_all(&self) -> io::Result<()> {
        write(&self.path.join("cgroup.kill"), "1")
    }

    /// Freezes the cgroup: its processes stop running (and forking) but
    /// still die on SIGKILL.
    pub fn freeze(&self) -> io::Result<()> {
        write(&self.path.join("cgroup.freeze"), "1")
    }

    /// Pids of the processes directly in the cgroup.
    pub fn pids(&self) -> io::Result<Vec<i32>> {
        Ok(read(&self.procs_file())?
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect())
    }

    /// Whether a process of the cgroup still lives (true when unknown).
    pub fn populated(&self) -> bool {
        keyed(&self.path.join("cgroup.events"), "populated") != Some(0)
    }

    /// CPU time used by the processes of the cgroup so far, microseconds
    /// (`cpu.stat`); `None` when it cannot be read.
    pub fn cpu_usage_usec(&self) -> Option<u64> {
        parse_usage_usec(&read(&self.path.join("cpu.stat")).ok()?)
    }

    /// Times the memory limit killed a process.
    pub fn oom_kills(&self) -> u64 {
        keyed(&self.path.join("memory.events"), "oom_kill").unwrap_or(0)
    }

    /// Times a fork failed on the process limit.
    pub fn pids_limit_hits(&self) -> u64 {
        keyed(&self.path.join("pids.events"), "max").unwrap_or(0)
    }

    /// Removes the cgroup, waiting (blocking, bounded) for its processes to
    /// be gone. Call [`Cgroup::kill_all`] first.
    pub fn remove(&self) -> io::Result<()> {
        let deadline = Instant::now() + REMOVE_WAIT;
        loop {
            match fs::remove_dir(&self.path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_passing_through_the_cgroup_is_waited_for() {
        let busy = || io::Error::from_raw_os_error(libc::EBUSY);
        let mut left = 3;
        let r = when_empty(Duration::from_secs(5), || {
            left -= 1;
            if left > 0 {
                Err(busy())
            } else {
                Ok(())
            }
        });
        assert!(r.is_ok() && left == 0);

        // One that stays is reported, and any other error is immediate.
        let r = when_empty(Duration::from_millis(50), || Err(busy()));
        assert_eq!(r.unwrap_err().raw_os_error(), Some(libc::EBUSY));
        let mut calls = 0;
        let r = when_empty(Duration::from_secs(5), || {
            calls += 1;
            Err(io::Error::from_raw_os_error(libc::EACCES))
        });
        assert!(r.is_err() && calls == 1);
    }

    #[test]
    fn a_call_gets_a_share_of_what_the_daemon_has() {
        let room = |mib: u64, pids, cpus| Room {
            memory: mib * MIB,
            pids,
            cpus,
        };
        // The service of a small server (deploy/neo-tools.service): nothing changes.
        let small = CgroupLimits::auto(&room(360, Some(320), 2));
        assert_eq!((small.memory_max, small.cpu_percent), (256 * MIB, 100));
        assert_eq!(small.pids_max, 64);
        // A workstation, or a service that was given more: enough for a build.
        let large = CgroupLimits::auto(&room(6144, None, 8));
        assert_eq!((large.memory_max, large.pids_max), (3072 * MIB, 384));
        assert_eq!(large.cpu_percent, 400);
        let huge = CgroupLimits::auto(&room(512 * 1024, Some(1000), 64));
        assert_eq!((huge.memory_max, huge.pids_max), (8192 * MIB, 250));

        // What the server asks for replaces it, within what the daemon has.
        let asked = CallLimits {
            memory_mb: 2048,
            ..CallLimits::default()
        };
        let got = large.with(&asked, Some(&room(6144, None, 8)));
        assert_eq!(got.memory_max, 2048 * MIB);
        assert_eq!((got.pids_max, got.cpu_percent), (384, 400));
        let got = small.with(&asked, Some(&room(360, None, 2)));
        assert_eq!(got.memory_max, 360 * MIB);
    }

    #[test]
    fn the_room_is_the_tightest_limit_up_to_the_mount() {
        let tmp = tempfile::tempdir().unwrap();
        let (mount, service) = (tmp.path().join("cg"), tmp.path().join("cg/a/tools"));
        fs::create_dir_all(&service).unwrap();
        let set = |dir: &Path, f: &str, v: &str| fs::write(dir.join(f), v).unwrap();
        set(tmp.path(), "memory.max", "1\n"); // above the mount: not read
        set(&mount.join("a"), "memory.max", "50000000\n");
        set(&mount.join("a"), "pids.max", "900\n");
        set(&service, "memory.max", "max\n");
        set(&service, "memory.high", "40000000\n");
        let r = Room::read(&service, &mount).unwrap();
        assert_eq!((r.memory, r.pids), (40_000_000, Some(900)));
    }

    #[test]
    fn a_killed_call_says_whose_limit_it_is_and_how_to_raise_it() {
        let caps = CallCaps {
            own: CgroupLimits::default(),
            room: Some(Room {
                memory: 360 * MIB,
                pids: None,
                cpus: 1,
            }),
        };
        let said = caps.over_memory(&caps.limits(None), "command");
        for part in ["(256 MiB)", "neo sets", "tools.limits.memory_mb", "360 MiB"] {
            assert!(said.contains(part), "{said}");
        }
    }

    #[test]
    fn cpu_usage_is_read_from_cpu_stat() {
        let stat = "usage_usec 2500000\nuser_usec 2000000\nsystem_usec 500000\n\
                    nr_periods 10\nnr_throttled 0\nthrottled_usec 0\n";
        assert_eq!(parse_usage_usec(stat), Some(2_500_000));
        assert_eq!(parse_usage_usec("user_usec 1\n"), None);
        assert_eq!(parse_usage_usec("usage_usec x\n"), None);
        assert_eq!(parse_usage_usec(""), None);
    }

    #[test]
    fn a_missing_cpu_stat_reads_as_unknown() {
        let cg = Cgroup {
            path: PathBuf::from("/nonexistent/neo-cgroup"),
        };
        assert_eq!(cg.cpu_usage_usec(), None);
    }
}
