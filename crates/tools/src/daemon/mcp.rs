//! The MCP daemon (`neo-toolrunner --mcp`): runs the stdio MCP servers in
//! a process of its own, under its own uid (`neo-mcp`), one sub-cgroup
//! `mcp-<server>` per server.
//!
//! It is a pipe of bounded JSON messages and nothing more: it never
//! reads, answers or rewrites an MCP message. A message from the server
//! (`McpSend`) becomes one line on the process's stdin; one line of its
//! stdout becomes one `McpMessage`. A stdout line longer than
//! [`MCP_MAX_MESSAGE_BYTES`], not UTF-8 or not JSON is dropped and counted
//! (`dropped_lines`); the reader never holds more than that limit, whatever
//! the process writes.
//!
//! A server process: an absolute, executable path, never a package launcher
//! (`npx`, `uvx`, ...) unless `--allow-launchers`; its own session and
//! process group; `HOME` and working directory `<state>/servers/<server>`
//! (0700); an environment of exactly `PATH`, `LANG`, `HOME`, `TMPDIR`
//! (`tmp` in `HOME`) and the variables of the request (secrets included, which are never logged);
//! stdin and stdout pipes; stderr kept in a ring of [`MCP_STDERR_TAIL`]
//! bytes; no descriptor above 2; no core dump; its cgroup joined before
//! exec. At most `max_live` servers at once (defence in depth: the
//! server applies it too). Servers share the daemon's uid, so each is also
//! kept from the others by the kernel ([`super::mcp_isolation`]); what this
//! kernel gives is said at the start of the daemon and in `McpStarted`.
//!
//! Stopping (`McpStop`, the connection closing): `SIGTERM` to the process
//! group, `stop_grace` (5 s) for the process to exit, then `cgroup.kill`,
//! then the wait until the cgroup is empty; the process is always reaped.
//! `McpExited` is the last frame about a server: its name is free again.
//!
//! Without a usable delegated cgroup nothing is ever started
//! (`mcp_cgroup_failed`); `Confinement::UnconfinedForTests` exists for the
//! portable tests only and is never chosen by the binary.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Child;
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::cgroup::{Cgroup, CgroupLimits, Delegation};
use super::mcp_isolation;
use super::server::{call_id_of, clamp, error, refuse, send, Out};
use crate::wire::{
    encode, read_frame, FrameError, McpFiles, McpIsolation, McpLimits, Request, Response,
    MAX_FRAME, MCP_MAX_MESSAGE_BYTES, MCP_STDERR_TAIL,
};

/// How long a stopped server gets between `SIGTERM` and the kill.
pub const MCP_STOP_GRACE: Duration = Duration::from_secs(5);
/// Servers alive at once, by default (`--max-live`).
pub const MCP_MAX_LIVE: usize = 2;
/// Package launchers refused as commands (they download code at each start).
pub const MCP_LAUNCHERS: [&str; 6] = ["npx", "uvx", "pipx", "bunx", "pnpm", "pnpx"];
/// The environment of a server, besides `HOME` and its declared variables.
pub const MCP_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
pub const MCP_LANG: &str = "C.UTF-8";

/// Bounds of a start request (defence in depth; the server's configuration
/// is stricter).
const MAX_ARGS: usize = 64;
const MAX_ARG_BYTES: usize = 4096;
const MAX_ENV: usize = 64;
const MAX_ENV_VALUE: usize = 32 * 1024;
const MAX_COMMAND_BYTES: usize = 4096;
const MEMORY_MIN: u64 = 16 * 1024 * 1024;
const MEMORY_MAX: u64 = 256 * 1024 * 1024;
const TASKS_MAX: u32 = 64;
/// Messages waiting to be written to one server's stdin.
const STDIN_QUEUE: usize = 8;
/// Frames waiting for the connection writer.
pub(super) const OUT_QUEUE: usize = 16;
/// How long the process is waited for once killed.
pub(super) const KILL_WAIT: Duration = Duration::from_secs(3);
/// How long stdout and stderr are drained once everything is killed.
pub(super) const DRAIN_MAX: Duration = Duration::from_secs(2);
/// How long the `McpExited` frame may wait for the connection writer.
pub(super) const EXITED_SEND_MAX: Duration = Duration::from_secs(5);
/// How long the processes of a killed cgroup get to be gone.
const EMPTY_WAIT: Duration = Duration::from_secs(3);

/// Makes this process non-dumpable: its `/proc/<pid>/mem`, `environ` and
/// `ptrace` are then out of reach of the servers, which run under the same
/// uid (the daemon's memory holds the `env` of every start). The servers
/// themselves become dumpable again at exec. Linux only.
pub fn make_undumpable() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: plain system call.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(io::Error::other("PR_SET_DUMPABLE is Linux only"))
    }
}

/// How the servers are confined.
#[derive(Debug, Clone)]
pub enum Confinement {
    /// One sub-cgroup per server in this delegation (production).
    Cgroups(Delegation),
    /// No usable delegation: every start is refused (`mcp_cgroup_failed`).
    None,
    /// Tests only: no cgroup, the process group alone is signalled. Never
    /// chosen by `neo-toolrunner`.
    #[doc(hidden)]
    UnconfinedForTests,
}

#[derive(Debug, Clone)]
pub struct McpOptions {
    /// The daemon's state directory; servers get `servers/<name>` in it.
    pub state_dir: PathBuf,
    pub max_live: usize,
    pub allow_launchers: bool,
    pub stop_grace: Duration,
    /// The version of Landlock used, this kernel's at most (0: none). Tests lower it to play an older kernel.
    #[doc(hidden)]
    pub landlock: i64,
}

impl McpOptions {
    /// The production values: [`MCP_MAX_LIVE`], launchers refused,
    /// [`MCP_STOP_GRACE`].
    pub fn new(state_dir: impl Into<PathBuf>) -> McpOptions {
        McpOptions {
            state_dir: state_dir.into(),
            max_live: MCP_MAX_LIVE,
            allow_launchers: false,
            stop_grace: MCP_STOP_GRACE,
            landlock: mcp_isolation::landlock_version(),
        }
    }
}

struct Live {
    stdin: mpsc::Sender<Vec<u8>>,
    stop: CancellationToken,
}

pub struct McpDaemon {
    opts: McpOptions,
    servers_dir: PathBuf,
    confinement: Confinement,
    live: Mutex<HashMap<String, Live>>,
}

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `^[a-z0-9][a-z0-9_-]{0,31}$`, the rule of the configuration.
pub fn valid_server_name(n: &str) -> bool {
    let b = n.as_bytes();
    (1..=32).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// The folder of `HOME` that is a server's `TMPDIR`: `/tmp` is shared, so not writable.
const TMP: &str = "tmp";

/// `^[A-Z_][A-Z0-9_]{0,63}$`, and none of `PATH`, `HOME`, `LANG`, `LD_*`.
pub fn valid_env_name(n: &str) -> bool {
    let b = n.as_bytes();
    (1..=64).contains(&b.len())
        && (b[0].is_ascii_uppercase() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
        && !matches!(n, "PATH" | "HOME" | "LANG")
        && !n.starts_with("LD_")
}

fn is_launcher(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| MCP_LAUNCHERS.contains(&n))
}

struct StartReq {
    server: String,
    command: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    limits: McpLimits,
    network: bool,
    files: McpFiles,
    require_isolation: bool,
}

/// Bounds of `files` (defence in depth).
const MAX_FILES: usize = 32;

fn check_request(r: &StartReq) -> Result<(), &'static str> {
    const BAD: &str = "mcp_bad_request";
    if !valid_server_name(&r.server) {
        return Err(BAD);
    }
    if r.args.len() > MAX_ARGS
        || r.args
            .iter()
            .any(|a| a.len() > MAX_ARG_BYTES || a.contains('\0'))
        || r.command.len() > MAX_COMMAND_BYTES
        || r.command.contains('\0')
    {
        return Err(BAD);
    }
    if r.env.len() > MAX_ENV
        || r.env
            .iter()
            .any(|(k, v)| !valid_env_name(k) || v.len() > MAX_ENV_VALUE || v.contains('\0'))
    {
        return Err(BAD);
    }
    let named = r.files.read.iter().flatten().chain(&r.files.write);
    if named.clone().count() > MAX_FILES
        || named
            .into_iter()
            .any(|p| p.len() > MAX_ARG_BYTES || p.contains('\0'))
    {
        return Err(BAD);
    }
    if !(MEMORY_MIN..=MEMORY_MAX).contains(&r.limits.memory_max_bytes)
        || !(1..=TASKS_MAX).contains(&r.limits.tasks_max)
    {
        return Err(BAD);
    }
    Ok(())
}

/// Every name `p` goes by: itself, each link of its symlink chain (at most
/// 40 hops), and its canonical path.
fn link_chain(p: &Path) -> Vec<PathBuf> {
    let mut names = vec![p.to_path_buf()];
    let mut cur = p.to_path_buf();
    for _ in 0..40 {
        let Ok(target) = std::fs::read_link(&cur) else {
            break;
        };
        cur = match cur.parent() {
            Some(dir) if target.is_relative() => dir.join(target),
            _ => target,
        };
        names.push(cur.clone());
    }
    if let Ok(c) = std::fs::canonicalize(p) {
        names.push(c);
    }
    names
}

fn names_a_launcher(p: &Path) -> bool {
    link_chain(p).iter().any(|n| is_launcher(n))
}

/// The command checks: absolute, an executable regular file, and
/// not a package launcher: by the name of the command, of any link of its
/// symlink chain or of what it resolves to, nor through `env` (any word of
/// its arguments). A best effort against configuration mistakes, not a
/// boundary: an interpreter running the launcher's script (`node
/// .../npx-cli.js`, `sh -c "npx ..."`, `npm exec`) is not recognised.
fn check_command(
    command: &str,
    args: &[String],
    allow_launchers: bool,
) -> Result<PathBuf, &'static str> {
    let p = Path::new(command);
    if !p.is_absolute() {
        return Err("mcp_not_absolute");
    }
    // `npx -y <paquet>@x.y.z` passe sans l'option : la liste des paquets permis est tenue par le serveur
    // (`neo_core::mcp_builtin::PACKAGES` et `mcp.npm_packages`) ; le démon n'accepte que cette forme exacte
    // (aucun autre drapeau, aucun autre lanceur), un seul paquet épinglé par lancement.
    if !allow_launchers && neo_core::mcp_builtin::npx_launch(command, args).is_none() {
        let chain = link_chain(p);
        if chain.iter().any(|n| is_launcher(n)) {
            return Err("mcp_launcher_refused");
        }
        let via_env = chain
            .iter()
            .any(|n| n.file_name().is_some_and(|f| f == "env"));
        if via_env
            && args
                .iter()
                .flat_map(|a| a.split_whitespace())
                .any(|w| names_a_launcher(Path::new(w)))
        {
            return Err("mcp_launcher_refused");
        }
    }
    match std::fs::metadata(p) {
        Ok(m) if m.is_file() && m.permissions().mode() & 0o111 != 0 => Ok(p.to_path_buf()),
        _ => Err("mcp_not_executable"),
    }
}

/// Creates `dir` (0700) if needed and checks it is a real directory.
pub(super) fn private_dir(dir: &Path) -> io::Result<()> {
    match std::fs::create_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = std::fs::symlink_metadata(dir)?;
    if !m.file_type().is_dir() {
        return Err(io::Error::other("not a directory"));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

impl McpDaemon {
    /// Prepares `<state_dir>/servers` (0700; `state_dir` is created when
    /// missing).
    pub fn new(opts: McpOptions, confinement: Confinement) -> Result<McpDaemon, String> {
        std::fs::create_dir_all(&opts.state_dir)
            .map_err(|e| format!("cannot create the MCP state directory: {e}"))?;
        let state = std::fs::canonicalize(&opts.state_dir)
            .map_err(|e| format!("cannot resolve the MCP state directory: {e}"))?;
        let servers_dir = state.join("servers");
        private_dir(&servers_dir)
            .map_err(|e| format!("cannot prepare {}: {e}", servers_dir.display()))?;
        Ok(McpDaemon {
            opts: McpOptions {
                state_dir: state,
                ..opts
            },
            servers_dir,
            confinement,
            live: Mutex::new(HashMap::new()),
        })
    }

    /// Servers whose name is reserved: starting, running or stopping (until
    /// their `McpExited`). What `max_live` is checked against.
    pub fn live_count(&self) -> usize {
        lock(&self.live).len()
    }

    /// What keeps the servers from each other here.
    pub fn isolation(&self) -> McpIsolation {
        mcp_isolation::level(self.opts.landlock)
    }

    /// Starts a server; on success its name is reserved until its exit.
    async fn start(self: &Arc<Self>, r: StartReq) -> Result<Running, &'static str> {
        check_request(&r)?;
        // Asked for and not possible here: refused, never started with less.
        let level = self.isolation();
        if (r.require_isolation && level != McpIsolation::Full)
            || (!r.files.is_default() && level == McpIsolation::Shared)
        {
            return Err("mcp_isolation_refused");
        }
        let program = check_command(&r.command, &r.args, self.opts.allow_launchers)?;
        let stop = CancellationToken::new();
        let (stdin_tx, stdin_rx) = mpsc::channel(STDIN_QUEUE);
        {
            let mut live = lock(&self.live);
            if live.contains_key(&r.server) {
                return Err("mcp_exists");
            }
            if live.len() >= self.opts.max_live {
                return Err("mcp_limit");
            }
            live.insert(
                r.server.clone(),
                Live {
                    stdin: stdin_tx,
                    stop: stop.clone(),
                },
            );
        }
        match self.spawn(&r, &program).await {
            Ok((child, cgroup)) => {
                eprintln!(
                    "neo-toolrunner: MCP server `{}` started ({}, isolation: {})",
                    r.server,
                    program.display(),
                    level.as_str()
                );
                Ok(Running {
                    name: r.server,
                    child,
                    cgroup: CgGuard(cgroup),
                    stdin_rx,
                    stop,
                })
            }
            Err(code) => {
                lock(&self.live).remove(&r.server);
                Err(code)
            }
        }
    }

    async fn spawn(
        &self,
        r: &StartReq,
        program: &Path,
    ) -> Result<(Child, Option<Arc<Cgroup>>), &'static str> {
        let cgroup = match &self.confinement {
            Confinement::None => return Err("mcp_cgroup_failed"),
            Confinement::UnconfinedForTests => None,
            Confinement::Cgroups(d) => {
                let (d, name) = (d.clone(), r.server.clone());
                let limits = CgroupLimits {
                    memory_max: r.limits.memory_max_bytes,
                    pids_max: u64::from(r.limits.tasks_max),
                    cpu_percent: 100,
                };
                let cg = tokio::task::spawn_blocking(move || d.create_mcp(&name, &limits))
                    .await
                    .map_err(|_| "mcp_cgroup_failed")?;
                match cg {
                    Ok(cg) => Some(Arc::new(cg)),
                    Err(e) => {
                        eprintln!(
                            "neo-toolrunner: cannot create the cgroup of MCP server `{}`: {e}",
                            r.server
                        );
                        return Err("mcp_cgroup_failed");
                    }
                }
            }
        };
        // From here on, a failure removes the cgroup.
        let guard = CgGuard(cgroup);
        let home = self.servers_dir.join(&r.server);
        let tmp = home.join(TMP);
        if let Err(e) = private_dir(&home).and_then(|()| private_dir(&tmp)) {
            eprintln!(
                "neo-toolrunner: cannot prepare the directory of MCP server `{}`: {e}",
                r.server
            );
            return Err("mcp_spawn_failed");
        }
        #[cfg(target_os = "linux")]
        let domain = match self.isolation() {
            McpIsolation::Shared => None,
            _ => Some(mcp_isolation::prepare(
                self.opts.landlock,
                &mcp_isolation::Wanted {
                    state_dir: &self.opts.state_dir,
                    home: &home,
                    program,
                    cgroup: guard.0.as_ref().map(|c| c.path()),
                    files: &r.files,
                },
            )?),
        };
        let procs = match &guard.0 {
            Some(cg) => match std::fs::OpenOptions::new()
                .write(true)
                .open(cg.procs_file())
            {
                Ok(f) => Some(f),
                Err(_) => return Err("mcp_cgroup_failed"),
            },
            None => None,
        };
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(&r.args)
            .env_clear()
            .env("PATH", MCP_PATH)
            .env("LANG", MCP_LANG)
            .env("HOME", &home)
            .env("TMPDIR", &tmp)
            .envs(&r.env)
            .current_dir(&home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let procs_fd = procs.as_ref().map(std::os::fd::AsRawFd::as_raw_fd);
        let network = r.network;
        // SAFETY: `child_setup`, `child_net` and `Domain::enter` only make async-signal-safe
        // system calls and do not allocate.
        unsafe {
            cmd.pre_exec(move || {
                child_setup(procs_fd)?;
                if !network {
                    without_network()?;
                }
                #[cfg(target_os = "linux")]
                if let Some(d) = &domain {
                    d.enter()?;
                }
                Ok(())
            });
        }
        let spawned = cmd.spawn();
        drop(cmd);
        drop(procs);
        match spawned {
            Ok(child) => Ok((child, guard.take())),
            Err(e) => {
                eprintln!(
                    "neo-toolrunner: cannot start MCP server `{}`: {e}",
                    r.server
                );
                // The one failure an administrator causes by a setting: named apart.
                let refused = matches!(e.raw_os_error(), Some(libc::EPERM | libc::ENOSPC));
                Err(if !network && refused {
                    "mcp_network_refused"
                } else {
                    "mcp_spawn_failed"
                })
            }
        }
    }

    fn send(&self, server: &str, message: &Value) -> Result<(), &'static str> {
        let tx = match lock(&self.live).get(server) {
            Some(l) => l.stdin.clone(),
            None => return Err("mcp_unknown"),
        };
        // Compact JSON never holds a raw newline: one message, one line.
        let mut line = serde_json::to_vec(message).map_err(|_| "mcp_bad_request")?;
        if line.len() > MCP_MAX_MESSAGE_BYTES {
            return Err("mcp_bad_request");
        }
        line.push(b'\n');
        match tx.try_send(line) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => Err("mcp_backlog"),
            // The server is exiting; its `McpExited` follows.
            Err(mpsc::error::TrySendError::Closed(_)) => Ok(()),
        }
    }

    fn stop(&self, server: &str) -> Result<(), &'static str> {
        match lock(&self.live).get(server) {
            Some(l) => {
                l.stop.cancel();
                Ok(())
            }
            None => Err("mcp_unknown"),
        }
    }

    fn stop_all(&self) {
        for l in lock(&self.live).values() {
            l.stop.cancel();
        }
    }
}

/// Nothing to reach, not even the host's loopback: an empty network namespace. Between fork and exec.
#[cfg(target_os = "linux")]
fn without_network() -> io::Result<()> {
    super::netns::child_net(super::netns::ChildNet::Isolated)
}

#[cfg(not(target_os = "linux"))]
fn without_network() -> io::Result<()> {
    Err(io::Error::from_raw_os_error(libc::EPERM))
}

/// `close_range` flag (linux/close_range.h).
#[cfg(target_os = "linux")]
const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;

/// Between fork and exec: async-signal-safe system calls only.
pub(super) fn child_setup(procs: Option<std::os::fd::RawFd>) -> io::Result<()> {
    // SAFETY: plain system calls on integers and a static buffer.
    unsafe {
        if let Some(fd) = procs {
            // Join the server's cgroup first: everything below is confined.
            if libc::write(fd, b"0".as_ptr().cast(), 1) != 1 {
                return Err(io::Error::last_os_error());
            }
        }
        // Own session and process group, no controlling terminal.
        if libc::setsid() < 0 {
            return Err(io::Error::last_os_error());
        }
        // No core dump: the process's memory holds its secrets.
        let zero = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::setrlimit(libc::RLIMIT_CORE, &zero) != 0 {
            return Err(io::Error::last_os_error());
        }
        // No setuid or file capability gain across exec, also outside
        // systemd (`NoNewPrivileges=` covers the unit).
        #[cfg(target_os = "linux")]
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(io::Error::last_os_error());
        }
        // Nothing but 0, 1, 2 crosses exec, whatever the daemon left open.
        // CLOSE_RANGE_CLOEXEC (Linux 5.11) marks them instead of closing
        // them: the close-on-exec pipe through which std reports a failed
        // exec must stay open until the exec itself.
        #[cfg(target_os = "linux")]
        if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC) != 0 {
            if io::Error::last_os_error().raw_os_error() != Some(libc::ENOSYS) {
                return Err(io::Error::last_os_error());
            }
            // No close_range (an emulator, a kernel before 5.11): mark every
            // descriptor up to the soft limit, one by one.
            let mut lim = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) != 0 {
                return Err(io::Error::last_os_error());
            }
            let top = lim.rlim_cur.min(1 << 20) as libc::c_int;
            for fd in 3..top {
                // EBADF (not open) is expected and ignored.
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
    }
    Ok(())
}

/// Kills and removes the server's cgroup however its task ends (including
/// when it is dropped mid-run).
pub(super) struct CgGuard(pub(super) Option<Arc<Cgroup>>);

impl CgGuard {
    pub(super) fn take(mut self) -> Option<Arc<Cgroup>> {
        self.0.take()
    }
}

impl Drop for CgGuard {
    fn drop(&mut self) {
        if let Some(cg) = self.0.take() {
            std::thread::spawn(move || {
                let _ = cg.kill_all();
                let _ = cg.remove();
            });
        }
    }
}

struct Running {
    name: String,
    child: Child,
    cgroup: CgGuard,
    stdin_rx: mpsc::Receiver<Vec<u8>>,
    stop: CancellationToken,
}

/// One stdout line, read with at most `max` bytes held.
pub(super) enum Line {
    Complete,
    TooLong,
    /// End of the pipe; `partial`: an unterminated line was cut there.
    Eof {
        partial: bool,
    },
}

pub(super) async fn read_line_bounded<R: AsyncBufRead + Unpin>(
    r: &mut R,
    buf: &mut Vec<u8>,
    max: usize,
) -> io::Result<Line> {
    buf.clear();
    let mut over = false;
    loop {
        let chunk = r.fill_buf().await?;
        if chunk.is_empty() {
            let partial = over || !buf.is_empty();
            buf.clear();
            return Ok(Line::Eof { partial });
        }
        let (take, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        if !over {
            if buf.len() + take > max {
                over = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&chunk[..take]);
            }
        }
        r.consume(take + usize::from(done));
        if done {
            return Ok(if over { Line::TooLong } else { Line::Complete });
        }
    }
}

/// Forwards the server's stdout, one line one message, until the pipe ends.
async fn pump_stdout(
    name: String,
    stdout: tokio::process::ChildStdout,
    out: Out,
    dropped: Arc<AtomicU64>,
) {
    let mut rd = BufReader::with_capacity(64 * 1024, stdout);
    let mut buf = Vec::new();
    let mut connected = true;
    loop {
        let line = match read_line_bounded(&mut rd, &mut buf, MCP_MAX_MESSAGE_BYTES).await {
            Ok(l) => l,
            Err(_) => return,
        };
        match line {
            Line::Eof { partial } => {
                if partial {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
                return;
            }
            Line::TooLong => {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
            Line::Complete => {
                if buf.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let message = std::str::from_utf8(&buf)
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok());
                let frame = message.and_then(|message| {
                    encode(&Response::McpMessage {
                        server: name.clone(),
                        message,
                    })
                    .ok()
                });
                match frame {
                    // Once the connection is gone, keep draining the pipe
                    // so the server never blocks on it while it stops.
                    Some(b) if connected => connected = out.send(b).await.is_ok(),
                    Some(_) => {}
                    None => {
                        dropped.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    }
}

/// Keeps the last [`MCP_STDERR_TAIL`] bytes of stderr.
pub(super) async fn pump_stderr(
    stderr: tokio::process::ChildStderr,
    tail: Arc<Mutex<VecDeque<u8>>>,
) {
    let mut stderr = stderr;
    let mut buf = vec![0u8; 8192];
    loop {
        match stderr.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                let mut t = lock(&tail);
                t.extend(&buf[..n]);
                let over = t.len().saturating_sub(MCP_STDERR_TAIL);
                t.drain(..over);
            }
        }
    }
}

/// Writes the queued messages to stdin; after a write error the rest is
/// discarded (the server is exiting).
async fn pump_stdin(mut stdin: tokio::process::ChildStdin, mut rx: mpsc::Receiver<Vec<u8>>) {
    let mut open = true;
    while let Some(line) = rx.recv().await {
        if open && stdin.write_all(&line).await.is_err() {
            open = false;
        }
    }
}

pub(super) fn signal_group(pgid: Option<i32>, sig: libc::c_int) {
    if let Some(p) = pgid.filter(|p| *p > 1) {
        // SAFETY: plain system call.
        unsafe {
            libc::kill(-p, sig);
        }
    }
}

/// Kills every process of the server and waits (bounded) until its cgroup
/// is empty. Without a cgroup (tests), the process group is killed.
pub(super) async fn kill_rest(cgroup: Option<&Arc<Cgroup>>, pgid: Option<i32>) {
    match cgroup {
        Some(cg) => {
            let cg = cg.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(e) = cg.kill_all() {
                    eprintln!("neo-toolrunner: cgroup.kill of an MCP server failed: {e}");
                    let _ = cg.freeze();
                    for pid in cg.pids().unwrap_or_default() {
                        // SAFETY: plain system call.
                        unsafe {
                            libc::kill(pid, libc::SIGKILL);
                        }
                    }
                }
                let deadline = std::time::Instant::now() + EMPTY_WAIT;
                while cg.populated() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
            .await;
        }
        None => signal_group(pgid, libc::SIGKILL),
    }
}

/// Runs one server until it exits or is stopped; reports `McpExited`.
async fn run_server(daemon: Arc<McpDaemon>, r: Running, out: Out) {
    let Running {
        name,
        mut child,
        cgroup,
        stdin_rx,
        stop,
    } = r;
    let pgid = child.id().and_then(|p| i32::try_from(p).ok());
    let dropped = Arc::new(AtomicU64::new(0));
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let stdin_task = child
        .stdin
        .take()
        .map(|s| tokio::spawn(pump_stdin(s, stdin_rx)));
    let mut stdout_task = child
        .stdout
        .take()
        .map(|s| tokio::spawn(pump_stdout(name.clone(), s, out.clone(), dropped.clone())));
    let mut stderr_task = child
        .stderr
        .take()
        .map(|s| tokio::spawn(pump_stderr(s, tail.clone())));

    let grace = daemon.opts.stop_grace;
    let status: Option<ExitStatus> = tokio::select! {
        s = child.wait() => s.ok(),
        () = stop.cancelled() => {
            // The leader is not reaped yet, so its pid (the group id) cannot
            // have been reused.
            signal_group(pgid, libc::SIGTERM);
            match tokio::time::timeout(grace, child.wait()).await {
                Ok(s) => s.ok(),
                Err(_) => {
                    kill_rest(cgroup.0.as_ref(), pgid).await;
                    match tokio::time::timeout(KILL_WAIT, child.wait()).await {
                        Ok(s) => s.ok(),
                        Err(_) => {
                            let _ = child.start_kill();
                            tokio::time::timeout(KILL_WAIT, child.wait())
                                .await
                                .ok()
                                .and_then(Result::ok)
                        }
                    }
                }
            }
        }
    };
    // Whatever the server left behind goes with it.
    kill_rest(cgroup.0.as_ref(), pgid).await;
    for t in [&mut stdout_task, &mut stderr_task].into_iter().flatten() {
        if tokio::time::timeout(DRAIN_MAX, &mut *t).await.is_err() {
            t.abort();
        }
    }
    if let Some(t) = stdin_task {
        t.abort();
    }
    if let Some(cg) = cgroup.take() {
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(e) = cg.remove() {
                eprintln!("neo-toolrunner: cannot remove the cgroup of an MCP server: {e}");
            }
        })
        .await;
    }

    let (code, signal) = match status {
        Some(s) => (s.code(), s.signal()),
        None => (None, None),
    };
    let dropped = dropped.load(Ordering::Relaxed);
    let stderr_tail = {
        let t: Vec<u8> = lock(&tail).iter().copied().collect();
        // The ring may start in the middle of a character.
        let skip = t.iter().take(3).take_while(|c| **c & 0xC0 == 0x80).count();
        String::from_utf8_lossy(&t[skip..]).into_owned()
    };
    eprintln!(
        "neo-toolrunner: MCP server `{}` exited (code {code:?}, signal {signal:?}, \
         {dropped} stdout lines dropped)",
        name
    );
    // The name is free before the server hears about the exit.
    lock(&daemon.live).remove(&name);
    let exited = Response::McpExited {
        server: name,
        code,
        signal,
        stderr_tail,
        dropped_lines: dropped,
    };
    // Bounded: a connection that no longer reads must not hold the stop of
    // the others (the connection waits for every server before the next).
    let _ = tokio::time::timeout(EXITED_SEND_MAX, send(&out, &exited)).await;
}

/// Accepts connections forever, one at a time: a second one while one is
/// active is told `busy_connection` and closed.
pub async fn serve_mcp(listener: UnixListener, daemon: Arc<McpDaemon>) {
    serve_mcp_for(listener, daemon, None).await
}

/// [`serve_mcp`] for a socket the daemon binds itself: only `peer_uid` may connect (`--peer-uid`,
/// `SO_PEERCRED`), any other peer is closed without a word (see `ServerCaps::peer_uid`).
pub async fn serve_mcp_for(listener: UnixListener, daemon: Arc<McpDaemon>, peer_uid: Option<u32>) {
    let slot = Arc::new(Semaphore::new(1));
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        if !super::server::peer_allowed(&stream, peer_uid) {
            drop(stream);
            continue;
        }
        match slot.clone().try_acquire_owned() {
            Ok(permit) => {
                let daemon = daemon.clone();
                tokio::spawn(async move {
                    handle(stream, daemon).await;
                    drop(permit);
                });
            }
            Err(_) => {
                tokio::spawn(refuse(stream));
            }
        }
    }
}

/// The refusal of a request; `request` is `start`, `send` or `stop`, `seq`
/// the one of the refused start (0 otherwise).
pub(super) fn mcp_error(server: String, code: &str, request: &str, seq: u64) -> Response {
    Response::McpError {
        server: clamp(server, 64).0,
        code: code.to_string(),
        request: request.to_string(),
        seq,
    }
}

async fn handle(stream: UnixStream, daemon: Arc<McpDaemon>) {
    let (rd, mut wr) = stream.into_split();
    let (out, mut out_rx) = mpsc::channel::<Vec<u8>>(OUT_QUEUE);
    let writer = tokio::spawn(async move {
        while let Some(b) = out_rx.recv().await {
            if wr.write_all(&b).await.is_err() {
                break;
            }
        }
        let _ = wr.shutdown().await;
    });
    let mut rd = BufReader::with_capacity(8192, rd);
    let mut buf = Vec::new();
    let mut servers: JoinSet<()> = JoinSet::new();

    loop {
        while servers.try_join_next().is_some() {}
        match read_frame(&mut rd, &mut buf, MAX_FRAME).await {
            Ok(true) => {}
            Ok(false) => break,
            Err(FrameError::TooLarge) => {
                send(&out, &error("", "frame_too_large")).await;
                break;
            }
            Err(_) => break,
        }
        let req = match Request::parse(&buf) {
            Ok(r) => r,
            Err(_) => {
                send(&out, &error(&call_id_of(&buf), "bad_frame")).await;
                continue;
            }
        };
        match req {
            Request::Ping {} => send(&out, &Response::Pong).await,
            Request::NetProbe {
                seq,
                host,
                port,
                wire,
            } => {
                let out = out.clone();
                servers.spawn(async move {
                    let env = |n: &str| std::env::var(n).ok();
                    let probe =
                        crate::netprobe::probe(&host, port, wire, crate::netprobe::PATIENCE, &env)
                            .await;
                    send(&out, &Response::NetProbed { seq, probe }).await;
                });
            }
            // Role: tools run in the tool daemon, never here.
            Request::Exec { call_id, .. }
            | Request::Cancel { call_id }
            | Request::CallbackResult { call_id, .. } => {
                send(&out, &error(&clamp(call_id, 256).0, "role_refused")).await;
            }
            Request::WorkspaceDrop { .. } => send(&out, &error("", "role_refused")).await,
            Request::McpStart {
                server,
                seq,
                command,
                args,
                env,
                limits,
                network,
                files,
                require_isolation,
            } => {
                let req = StartReq {
                    server,
                    command,
                    args,
                    env,
                    limits,
                    network,
                    files,
                    require_isolation,
                };
                let name = req.server.clone();
                match daemon.start(req).await {
                    Ok(running) => {
                        // `McpStarted` goes out before any message of the
                        // server: its stdout is read from here on.
                        let started = Response::McpStarted {
                            server: name,
                            seq,
                            isolation: Some(daemon.isolation()),
                        };
                        send(&out, &started).await;
                        servers.spawn(run_server(daemon.clone(), running, out.clone()));
                    }
                    Err(code) => send(&out, &mcp_error(name, code, "start", seq)).await,
                }
            }
            Request::McpSend { server, message } => {
                if let Err(code) = daemon.send(&server, &message) {
                    send(&out, &mcp_error(server, code, "send", 0)).await;
                }
            }
            Request::McpStop { server } => {
                if let Err(code) = daemon.stop(&server) {
                    send(&out, &mcp_error(server, code, "stop", 0)).await;
                }
            }
            Request::EngineStart { run, .. } | Request::EngineStop { run } => {
                let r = Response::EngineError {
                    run: clamp(run, 64).0,
                    code: "role_refused".to_string(),
                };
                send(&out, &r).await;
            }
        }
    }

    // The connection is over: every server stops, and the next connection
    // is only served once they are all gone (each stop is bounded).
    daemon.stop_all();
    while servers.join_next().await.is_some() {}
    drop(out);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_follow_the_configuration_rule() {
        for ok in ["a", "0", "files", "my-server_2", &"a".repeat(32)] {
            assert!(valid_server_name(ok), "{ok}");
        }
        for bad in [
            "",
            "A",
            "-a",
            "_a",
            "a/b",
            "..",
            "a.b",
            "é",
            &"a".repeat(33),
        ] {
            assert!(!valid_server_name(bad), "{bad}");
        }
    }

    #[test]
    fn env_names_exclude_the_reserved_ones() {
        for ok in ["A", "_", "API_KEY", "X1", &"A".repeat(64)] {
            assert!(valid_env_name(ok), "{ok}");
        }
        for bad in [
            "",
            "a",
            "1A",
            "A-B",
            "PATH",
            "HOME",
            "LANG",
            "LD_PRELOAD",
            "LD_",
            &"A".repeat(65),
        ] {
            assert!(!valid_env_name(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn bounded_lines_never_hold_more_than_the_limit() {
        let input = b"ab\nxxxxxxxxxx\n\ncd\nunterminated".to_vec();
        let mut r = BufReader::with_capacity(3, &input[..]);
        let mut buf = Vec::new();
        let mut got = Vec::new();
        loop {
            match read_line_bounded(&mut r, &mut buf, 5).await.unwrap() {
                Line::Complete => got.push(String::from_utf8(buf.clone()).unwrap()),
                Line::TooLong => {
                    assert!(buf.capacity() <= 16);
                    got.push("<long>".into());
                }
                Line::Eof { partial } => {
                    got.push(format!("<eof {partial}>"));
                    break;
                }
            }
        }
        assert_eq!(got, ["ab", "<long>", "", "cd", "<eof true>"]);
    }
}
