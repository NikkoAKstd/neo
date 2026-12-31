//! What a program of this machine has started, to stop all of it.
//!
//! Without the daemon there is no cgroup: a process that leaves its group (`setsid`, `start_new_session`)
//! would outlive the call. A [`Family`] knows its members three ways:
//! - the session and group the program starts in ([`own_session`]);
//! - its descendants, looked up in the process table while it runs ([`Family::look`]): once known, a process
//!   is remembered even when its parent is gone;
//! - a variable given to the program ([`Family::mark`]) that its children inherit, read at the end from the
//!   processes the table no longer links to it.
//!
//! What escapes: a program run under another account (`sudo`), and work handed to a service of the system
//! (`launchctl`, `at`, `systemd-run`, a container engine), which starts it itself. On macOS the variables of
//! Apple's own programs cannot be read: one that detached itself between two looks is missed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

/// The variable that marks what a call started. Not a setting: its value means nothing outside this process.
const MARK: &str = "AGENT_CALL_MARK";
/// How often the descendants of a running program are looked up.
pub const LOOK_EVERY: Duration = Duration::from_millis(100);
/// Rounds of killing, for what forks meanwhile, and the pause between two.
const ROUNDS: usize = 200;
const PAUSE: Duration = Duration::from_millis(10);
/// The same when nothing may be awaited (the call was dropped, the process leaves).
const SHORT_ROUNDS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Process {
    pid: i32,
    parent: i32,
    group: i32,
    /// When it started: a number given again to another process is not taken for the first one.
    start: u64,
    /// Ended, not yet reaped.
    dead: bool,
}

/// The process started for a call, and what it started.
#[derive(Debug)]
pub struct Family {
    mark: String,
    /// Every member seen: its number, and when it started.
    known: Mutex<HashMap<i32, u64>>,
    /// When the first one started.
    since: Mutex<u64>,
}

/// The families whose call has not ended, for [`stop_all`].
static LIVE: Mutex<Vec<Weak<Family>>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Puts the program in a session of its own: a group to kill, and no terminal to read a password from, which
/// would stop it until the time limit.
pub fn own_session(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    let alone = || {
        // SAFETY: a system call without pointers, allowed between fork and exec.
        if unsafe { libc::setsid() } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    };
    // SAFETY: the closure only makes that system call.
    unsafe { command.pre_exec(alone) };
}

impl Family {
    /// `command` will be the first of the family. To call before it is started.
    pub fn mark(command: &mut std::process::Command) -> Arc<Family> {
        use std::hash::{BuildHasher, Hasher};
        static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Different from one process to the next: `RandomState` is seeded by the system.
        let random = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        let mark = format!("{}-{n}-{random:016x}", std::process::id());
        command.env(MARK, &mark);
        Arc::new(Family {
            mark,
            known: Mutex::default(),
            since: Mutex::new(u64::MAX),
        })
    }

    /// The program runs, under this number.
    pub fn started(self: &Arc<Family>, pid: Option<u32>) {
        let Some(p) = pid
            .and_then(|p| i32::try_from(p).ok())
            .and_then(one_process)
        else {
            return;
        };
        lock(&self.known).insert(p.pid, p.start);
        *lock(&self.since) = p.start;
        let mut live = lock(&LIVE);
        live.retain(|f| f.strong_count() > 0);
        live.push(Arc::downgrade(self));
    }

    /// Looks up the descendants there are now.
    pub fn look(&self) {
        self.members(&table());
    }

    /// The members among `all`, remembered.
    fn members(&self, all: &[Process]) -> Vec<Process> {
        let mut known = lock(&self.known);
        // A number that now belongs to another process says nothing any more.
        for p in all {
            if known.get(&p.pid).is_some_and(|start| *start != p.start) {
                known.remove(&p.pid);
            }
        }
        loop {
            let before = known.len();
            for p in all {
                let related = known.contains_key(&p.parent) || known.contains_key(&p.group);
                if related && p.pid > 1 && p.pid != std::process::id() as i32 {
                    known.insert(p.pid, p.start);
                }
            }
            if known.len() == before {
                break;
            }
        }
        all.iter()
            .filter(|p| known.get(&p.pid) == Some(&p.start))
            .copied()
            .collect()
    }

    /// One round: kills every member there is; `true` when none was alive.
    fn kill(&self) -> bool {
        let all = table();
        let since = *lock(&self.since);
        if since == u64::MAX {
            return true;
        }
        {
            // Started since, and not known: only its variables tell.
            let mut known = lock(&self.known);
            for p in &all {
                if p.start >= since
                    && !p.dead
                    && !known.contains_key(&p.pid)
                    && has_mark(p.pid, &self.mark)
                {
                    known.insert(p.pid, p.start);
                }
            }
        }
        let mut none = true;
        for p in self.members(&all).iter().filter(|p| !p.dead) {
            none = false;
            // SAFETY: a system call without pointers.
            unsafe { libc::kill(p.pid, libc::SIGKILL) };
        }
        none
    }

    /// Stops them all. `false`: some are still there.
    pub async fn stop(&self) -> bool {
        for _ in 0..ROUNDS {
            if self.kill() {
                return true;
            }
            tokio::time::sleep(PAUSE).await;
        }
        false
    }

    /// The same without waiting for long, where nothing can be awaited.
    pub fn stop_now(&self) {
        for _ in 0..SHORT_ROUNDS {
            if self.kill() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Stops what the calls under way have started: for a process about to leave without ending them.
pub fn stop_all() {
    let live: Vec<_> = lock(&LIVE).iter().filter_map(Weak::upgrade).collect();
    for family in live {
        family.stop_now();
    }
}

fn one_process(pid: i32) -> Option<Process> {
    sys::process(pid)
}

fn table() -> Vec<Process> {
    sys::pids().into_iter().filter_map(sys::process).collect()
}

/// Was this process given `mark`, or one of its parents before it?
fn has_mark(pid: i32, mark: &str) -> bool {
    let wanted = format!("{MARK}={mark}");
    sys::variables(pid)
        .is_some_and(|v| v.split(|b| *b == 0).any(|entry| entry == wanted.as_bytes()))
}

#[cfg(target_os = "linux")]
mod sys {
    use super::Process;

    pub fn pids() -> Vec<i32> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect()
    }

    pub fn process(pid: i32) -> Option<Process> {
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        // The name, between parentheses, may hold anything.
        let rest: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        Some(Process {
            pid,
            parent: rest.get(1)?.parse().ok()?,
            group: rest.get(2)?.parse().ok()?,
            start: rest.get(19)?.parse().ok()?,
            dead: matches!(*rest.first()?, "Z" | "X"),
        })
    }

    pub fn variables(pid: i32) -> Option<Vec<u8>> {
        std::fs::read(format!("/proc/{pid}/environ")).ok()
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::Process;

    pub fn pids() -> Vec<i32> {
        let size = std::mem::size_of::<libc::pid_t>();
        // SAFETY: without a buffer, only the number of processes is returned.
        let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Room for those started meanwhile.
        let mut pids = vec![0 as libc::pid_t; n.max(0) as usize + 64];
        // SAFETY: the buffer has the size given.
        let n = unsafe {
            libc::proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * size) as libc::c_int)
        };
        pids.truncate(n.max(0) as usize);
        pids
    }

    pub fn process(pid: i32) -> Option<Process> {
        // SAFETY: a structure of numbers, for which zero is a value.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` has the size given.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        (got == size).then_some(Process {
            pid,
            parent: info.pbi_ppid as i32,
            group: info.pbi_pgid as i32,
            start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
            dead: info.pbi_status == libc::SZOMB,
        })
    }

    /// The arguments then the variables, separated by NUL, after their count.
    pub fn variables(pid: i32) -> Option<Vec<u8>> {
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut data = vec![0u8; 1 << 20];
        let mut size = data.len();
        // SAFETY: `name` has three entries, `data` has `size` bytes.
        let done = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as libc::c_uint,
                data.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if done != 0 {
            return None;
        }
        data.truncate(size);
        Some(data)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod sys {
    use super::Process;

    pub fn pids() -> Vec<i32> {
        Vec::new()
    }

    pub fn process(_pid: i32) -> Option<Process> {
        None
    }

    pub fn variables(_pid: i32) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, parent: i32, group: i32, start: u64) -> Process {
        Process {
            pid,
            parent,
            group,
            start,
            dead: false,
        }
    }

    fn family(root: i32, start: u64) -> Family {
        Family {
            mark: "m".into(),
            known: Mutex::new([(root, start)].into()),
            since: Mutex::new(start),
        }
    }

    fn pids(of: Vec<Process>) -> Vec<i32> {
        of.iter().map(|p| p.pid).collect()
    }

    #[test]
    fn descendants_are_members_and_stay_so_once_orphans() {
        let f = family(100, 5);
        // 102, under 101, is in a session of its own; 200 has nothing to do with it.
        let all = [
            p(102, 101, 102, 7),
            p(101, 100, 100, 6),
            p(100, 1, 100, 5),
            p(200, 1, 200, 6),
        ];
        assert_eq!(pids(f.members(&all)), [102, 101, 100]);
        // Its parents gone, and what it starts afterwards.
        let all = [p(102, 1, 102, 7), p(103, 102, 102, 9), p(200, 1, 200, 6)];
        assert_eq!(pids(f.members(&all)), [102, 103]);
    }

    #[test]
    fn a_number_given_to_another_process_is_not_a_member() {
        let f = family(100, 5);
        assert!(f
            .members(&[p(100, 1, 100, 50), p(101, 100, 100, 51)])
            .is_empty());
    }

    #[test]
    fn this_process_is_in_the_table() {
        let me = std::process::id() as i32;
        let found = table().into_iter().find(|p| p.pid == me).unwrap();
        assert_eq!(Some(found), one_process(me));
        assert!(!found.dead);
    }
}
