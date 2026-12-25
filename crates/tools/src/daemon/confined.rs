//! A long-lived program with windows or pages (a browser, a desktop) that must reach nothing but the filtering
//! proxy: its own cgroup, an empty network namespace whose only way out is [`Proxy`], no inherited
//! descriptor. Stopped with every process it started when dropped.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

use super::cgroup::{Cgroup, CgroupLimits, Delegation};
use super::netns::{self, ChildNet};
use super::netproxy::{self, Proxy, ProxyHandle};
use super::shell::linux::{child_setup, Guard, CALLS};

/// Bytes of what the program wrote on its error output kept to explain a failed start.
const STDERR_KEPT: usize = 4096;

/// How the processes are stopped.
enum Reaper {
    Cgroup(#[allow(dead_code)] Guard, Arc<Cgroup>),
    /// Test seam: no cgroup.
    Group(i32),
}

impl Drop for Reaper {
    fn drop(&mut self) {
        // `Guard` kills and removes its cgroup when dropped.
        if let Reaper::Group(pgid) = self {
            if *pgid > 0 {
                // SAFETY: a signal to a process group this module created.
                unsafe { libc::kill(-*pgid, libc::SIGKILL) };
            }
        }
    }
}

pub struct Confined {
    pub child: tokio::process::Child,
    reaper: Reaper,
    _proxy: ProxyHandle,
    stderr: Arc<Mutex<Vec<u8>>>,
}

/// What to run, and in what.
pub struct Plan<'a> {
    /// For the messages: `the browser`.
    pub what: &'static str,
    /// In the name of its cgroup.
    pub tag: &'static str,
    /// Error output piped, a new process group is made here.
    pub command: tokio::process::Command,
    /// The folder it starts in.
    pub folder: BorrowedFd<'a>,
    /// `None` runs without a cgroup: tests only, the caller refuses it otherwise.
    pub cgroups: Option<&'a Delegation>,
    pub limits: &'a CgroupLimits,
    pub proxy: Arc<Proxy>,
}

/// Without a cgroup (test seam): the rest of [`child_setup`].
fn setup_unconfined(net: ChildNet) -> std::io::Result<()> {
    use rustix::process::{setrlimit, Resource, Rlimit};
    rustix::process::setsid()?;
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(1024),
            maximum: Some(1024),
        },
    )?;
    netns::child_net(net)?;
    // SAFETY: plain integers.
    if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

impl Confined {
    pub fn start(plan: Plan<'_>) -> Result<Confined, String> {
        let what = plan.what;
        let mut cmd = plan.command;
        let mut confined = None;
        if let Some(d) = plan.cgroups {
            let name = format!(
                "{}-{}{}",
                std::process::id(),
                plan.tag,
                CALLS.fetch_add(1, Ordering::Relaxed)
            );
            let cg = Arc::new(
                d.create(&name, plan.limits)
                    .map_err(|e| format!("cannot create the cgroup of {what}: {e}"))?,
            );
            let guard = Guard {
                cg: Some(cg.clone()),
                pgid: None,
                fault: false,
            };
            let procs = std::fs::OpenOptions::new()
                .write(true)
                .open(cg.procs_file())
                .map_err(|e| format!("cannot open the cgroup of {what}: {e}"))?;
            confined = Some((guard, cg, procs));
        }
        let (ours, theirs) = std::os::unix::net::UnixStream::pair()
            .map_err(|e| format!("cannot create the network channel: {e}"))?;
        let net = ChildNet::Mapped {
            sock: theirs.as_raw_fd(),
            uid: rustix::process::geteuid().as_raw(),
            gid: rustix::process::getegid().as_raw(),
        };
        let procs = confined.as_ref().map(|(_, _, p)| p.as_raw_fd());
        let dir = plan.folder.as_raw_fd();
        cmd.stderr(std::process::Stdio::piped()).kill_on_drop(true);
        // SAFETY: only async-signal-safe system calls; the descriptors are open until `spawn` returns.
        unsafe {
            cmd.pre_exec(move || match procs {
                Some(procs) => child_setup(procs, dir, None, net),
                None => {
                    rustix::process::fchdir(BorrowedFd::borrow_raw(dir))?;
                    setup_unconfined(net)
                }
            });
        }
        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "cannot start {what} without access to the machine's network ({e}): the tool \
                 daemon must be allowed to create user, network and process namespaces \
                 (RestrictNamespaces=user net pid, see \
                 deploy/neo-tools.service.d/browser.conf.example)"
            )
        })?;
        let pid = child.id().and_then(|p| i32::try_from(p).ok()).unwrap_or(0);
        let reaper = match confined {
            Some((mut guard, cg, _)) => {
                guard.pgid = Some(pid);
                Reaper::Cgroup(guard, cg)
            }
            None => Reaper::Group(pid),
        };
        drop(theirs);
        let failed = |e: std::io::Error| format!("cannot set up the network proxy of {what}: {e}");
        let listener = netns::recv_listener(&ours).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        let listener = tokio::net::TcpListener::from_std(listener).map_err(failed)?;
        let proxy = netproxy::serve(listener, plan.proxy);

        let mut err = child.stderr.take().ok_or("internal error")?;
        let stderr: Arc<Mutex<Vec<u8>>> = Arc::default();
        let keep = stderr.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            while let Ok(n) = err.read(&mut buf).await {
                if n == 0 {
                    return;
                }
                let mut k = keep.lock().unwrap_or_else(|p| p.into_inner());
                k.extend_from_slice(&buf[..n]);
                let extra = k.len().saturating_sub(STDERR_KEPT);
                k.drain(..extra);
            }
        });
        Ok(Confined {
            child,
            reaper,
            _proxy: proxy,
            stderr,
        })
    }

    pub fn out_of_memory(&self) -> bool {
        matches!(&self.reaper, Reaper::Cgroup(_, cg) if cg.oom_kills() > 0)
    }

    /// The end of its error output.
    pub fn errors(&self) -> String {
        let raw = self.stderr.lock().unwrap_or_else(|p| p.into_inner());
        String::from_utf8_lossy(&raw).into_owned()
    }

    /// The last line it wrote, fit for a message.
    pub fn last_error(&self) -> String {
        let text = self.errors();
        let last = text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("");
        last.chars().filter(|c| !c.is_control()).take(200).collect()
    }
}

/// A folder of its own (mode 0700) under the daemon's temporary folder, removed with it.
pub struct PrivateDir(PathBuf);

impl PrivateDir {
    /// `prefix` ends the name's first part; the pid of the daemon follows ([`sweep`]).
    pub fn create(parent: &Path, prefix: &str) -> std::io::Result<PrivateDir> {
        use std::os::unix::fs::DirBuilderExt;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let p = parent.join(format!(
            "{prefix}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&p)?;
        Ok(PrivateDir(p))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        // The processes may still be writing for a moment after they were killed.
        let p = std::mem::take(&mut self.0);
        std::thread::spawn(move || {
            for _ in 0..50 {
                if std::fs::remove_dir_all(&p).is_ok() || !p.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            eprintln!("neo-toolrunner: a private folder could not be removed");
        });
    }
}

/// Removes the folders a previous daemon left (it was killed): their name holds its pid.
pub fn sweep(prefix: &str) {
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for e in dir.flatten() {
        let name = e.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix(prefix))
            .and_then(|n| n.split('-').next())
            .and_then(|n| n.parse::<u32>().ok());
        if pid
            .is_some_and(|p| p != std::process::id() && !Path::new(&format!("/proc/{p}")).exists())
        {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}
